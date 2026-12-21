/- Observable behavior of one closed invocation of main. Runtime handles
   are abstract non-null values outside the machine integer range. Arithmetic
   on them, an uninitialized read or a partial pointer load fails replay. -/
namespace HaleCommand

inductive Output where
  | signed (value : Nat)
  | line (input : HaleText.Text) (ops : List HaleText.Op) (value : HaleText.Text)
  deriving DecidableEq, Repr

structure Result where
  output : Output
  fields : List (List Nat)
  commits : Nat
  exitCode : Nat
  deriving DecidableEq, Repr

def agrees (program : Result) (machine : Option Result) : Prop :=
  machine = some program

theorem transfer {program : Result} {machine : Option Result}
    (checked : agrees program machine) (P : Result → Prop) (proof : P program) :
    ∃ observed, machine = some observed ∧ P observed :=
  ⟨program,checked,proof⟩

def queue : Nat := 2^64
def child : Nat := queue + 1
def handle (i : Nat) := queue + 2 + i

structure Cell where
  address : Nat
  width : Nat
  value : Option Nat
  deriving Repr

abbrev Store := List Cell

def load (p n : Nat) : Store → Option Nat
  | [] => none
  | c :: rest => do
    if p+n ≤ c.address || c.address+c.width ≤ p then return ← load p n rest
    -- An unknown constructor write masks every intersecting read until
    -- a newer known store completely supplies the requested bytes.
    let v ← c.value
    if c.address == p && n == c.width then return v
    guard (c.address ≤ p && p+n ≤ c.address+c.width && v < queue)
    return (v >>> (8*(p-c.address))) % (2^(8*n))

inductive Phase where
  | fresh | environment | root | pending | installed | ready | printed
  | closed | queueClosed | finished
  deriving BEq, Repr

structure World where
  phase : Phase := .fresh
  quarantined : Option Nat := none
  memory : Store := []
  arenas : Nat := 0
  active : Bool := false
  commits : Nat := 0
  observed : Option Result := none
  literal : Option HaleText.Text := none
  flow : HaleText.Flow := {}
  released : Nat := 0
  deriving Repr

def World.write (s : World) (p n v : Nat) :=
  {s with memory := ⟨p,n,some v⟩ :: s.memory}

/-- A callee may overwrite every byte below the stack pointer it
    receives, and a native CALL stores its return address there.
    Reads of that range need a newer known store. -/
def World.forget (s : World) (lo hi : Nat) : World :=
  if lo < hi then {s with memory := ⟨lo,hi-lo,none⟩ :: s.memory} else s

def World.receiver (s : World) (width i : Nat) : Option Nat := do
  let c ← s.memory.find? (fun c => c.value == some (handle (i+1)) && c.width == width)
  guard (load c.address width s.memory == some (handle (i+1)))
  return c.address

/-- Pairs of byte offset and storage width. Keep the source projection
    order independent of the back end's physical field permutation. -/
abbrev Layout := List (List (Nat × Nat))

def World.observe (s : World) (width value : Nat) (layout : Layout) : Option World := do
  guard (s.phase == .ready)
  guard (s.literal.isNone && value < queue && s.observed.isNone && !s.active && s.arenas == layout.length+1)
  let mut fields := []
  for offsets in layout, i in [0:layout.length] do
    let p ← s.receiver width i
    let mut row := []
    for (off,n) in offsets do
      guard (n ∈ [1,2,4,8] && off ≥ width && off%n == 0)
      let v ← load (p+off) n s.memory
      guard (v < 2^(8*n))
      row := v :: row
    fields := row.reverse :: fields
  return {s with phase := .printed, observed := some ⟨.signed value,fields.reverse,s.commits,0⟩}

def World.finish (s : World) (exitCode : Nat) : Option Result := do
  guard (s.phase == .finished && s.quarantined.isNone && !s.active && s.released+1 == s.arenas)
  let o ← s.observed
  guard (s.commits == o.commits && exitCode < 2^32)
  return {o with exitCode}

inductive Service where
  | create | subregion | destroy | makeQueue | setQueue | closeQueue
  | setter | releaseEntry | release (owners : List Nat) | quarantine | zero | print
  | env | quiet | test | getenv | configure
  | transform (op : HaleText.Op) | clone | putLine
  deriving BEq, Repr

def World.firstTextArg (s : World) (k : Service) : Bool :=
  match k with
  | .transform _ => s.literal.isSome && s.flow.ops.isEmpty
  | _ => false

-- The two decoders validate the literal at its actual address before
-- substituting the abstract input token. Replay the same ownership
-- protocol for inlined calls and for calls at the private entry.
def World.textCall (s : World) (k : Service) (args : List Nat) :
    Option (World × Option Nat) := do
  guard (s.phase == .ready && s.arenas == 1 && s.observed.isNone)
  let literal ← s.literal
  if k == .putLine then
    let [v] := args | none
    let ops ← s.flow.finish v
    let observed := Output.line literal ops (HaleText.applyAll ops literal)
    return ({s with phase := .printed, observed := some ⟨observed,[],0,0⟩},none)
  let role ← match k with
    | .subregion => some HaleText.Service.enter
    | .setter => some .set
    | .transform op => some (.transform op)
    | .clone => some .clone
    | .destroy => some .leave
    | _ => none
  let (flow,value) ← s.flow.call role args
  return ({s with flow, active := flow.stage != .finished},value)

/-- The runtime contract for a quiescent process with successful calls.
    Arguments are in logical order. No runtime function may update a
    private receiver through an alias or produce undeclared output. -/
def service (s : World) (width : Nat) (k : Service) (args : List Nat) :
    Option (World × Option Nat) := do
  if s.literal.isSome && s.phase == .ready && k != .quiet then
    return ← s.textCall k args
  match k, args with
  | .env, _ =>
    guard (s.phase == .fresh)
    return ({s with phase := .environment},none)
  | .create, [_] =>
    guard ((s.phase == .environment || s.phase == .ready) && !s.active)
    let phase := if s.arenas == 0 then Phase.root else Phase.ready
    return ({s with phase, arenas := s.arenas+1},some (handle s.arenas))
  | .makeQueue, [] =>
    guard (s.phase == .root)
    return ({s with phase := .pending},some queue)
  | .setQueue, [q] =>
    guard (q == queue && s.phase == .pending)
    return ({s with phase := .installed},none)
  | .closeQueue, [q] =>
    guard (q == queue && s.phase == .closed)
    return ({s with phase := .queueClosed},none)
  | .setter, [p] =>
    guard (p == handle 0 && !s.active && s.phase == .ready)
    return ({s with commits := s.commits+1},none)
  | .subregion, [p] =>
    guard (p == handle 0 && !s.active && s.phase == .ready)
    return ({s with active := true},some child)
  | .destroy, [p] =>
    if s.active then
      guard (p == child)
      return ({s with active := false},none)
    guard (p == handle 0 && s.phase == .printed && s.released+1 == s.arenas)
    return ({s with phase := .closed},none)
  | .releaseEntry, [p] =>
    guard (s.phase == .installed && load p width s.memory == some (handle 0))
    return ({s with phase := .ready},none)
  | .quarantine, [p] =>
    guard (s.phase == .printed && s.quarantined.isNone && s.released+1 < s.arenas)
    let base ← s.receiver width (s.arenas-s.released-2)
    guard (p == base)
    return ({s with quarantined := some p},some 0)
  | .release owners, [p] =>
    guard (s.quarantined == some p && owners.contains (s.arenas-s.released-2))
    return ({s with quarantined := none, released := s.released+1},none)
  | .test, [] =>
    guard (s.phase == .queueClosed)
    return ({s with phase := .finished},some 0)
  | .quiet, _ => return (s,none)
  | _,_ => none

end HaleCommand
