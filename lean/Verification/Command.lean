/- Observable behavior of one closed invocation of main. Runtime handles
   are abstract non-null values outside the machine integer range. Arithmetic
   on them, an uninitialized read or a partial pointer load fails replay. -/
namespace HaleCommand

structure Result where
  output : Nat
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
  value : Nat
  deriving Repr

abbrev Store := List Cell

def load (p n : Nat) : Store → Option Nat
  | [] => none
  | c :: rest => do
    if c.address == p && n == c.width then return c.value
    if p+n ≤ c.address || c.address+c.width ≤ p then load p n rest
    else if c.address ≤ p && p+n ≤ c.address+c.width && c.value < queue then
      return (c.value >>> (8*(p-c.address))) % (2^(8*n))
    else none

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
  released : Nat := 0
  deriving Repr

def World.write (s : World) (p n v : Nat) :=
  {s with memory := ⟨p,n,v⟩ :: s.memory}

def World.receiver (s : World) (width i : Nat) : Option Nat := do
  let c ← s.memory.find? (fun c => c.value == handle (i+1) && c.width == width)
  guard (load c.address width s.memory == some (handle (i+1)))
  return c.address

/-- Pairs of byte offset and storage width. Keep the source projection
    order independent of the back end's physical field permutation. -/
abbrev Layout := List (List (Nat × Nat))

def World.observe (s : World) (width value : Nat) (layout : Layout) : Option World := do
  guard (s.phase == .ready)
  guard (value < queue && s.observed.isNone && !s.active && s.arenas == layout.length+1)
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
  return {s with phase := .printed, observed := some ⟨value,fields.reverse,s.commits,0⟩}

def World.finish (s : World) (exitCode : Nat) : Option Result := do
  guard (s.phase == .finished && s.quarantined.isNone && !s.active && s.released+1 == s.arenas)
  let o ← s.observed
  guard (s.commits == o.commits && exitCode < 2^32)
  return {o with exitCode}

inductive Service where
  | create | subregion | destroy | makeQueue | setQueue | closeQueue
  | setter | releaseEntry | release (owners : List Nat) | quarantine | zero | print
  | env | quiet | test | getenv | configure
  deriving BEq, Repr

/-- The runtime contract for a quiescent process with successful calls.
    Arguments are in logical order. No runtime function may update a
    private receiver through an alias or produce undeclared output. -/
def service (s : World) (width : Nat) (k : Service) (args : List Nat) :
    Option (World × Option Nat) := do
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
