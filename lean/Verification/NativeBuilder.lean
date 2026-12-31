/- A linked native writer: a recursive worker with words that prepends
   constructors to the suffix its recursive call, or a terminal helper,
   returns, as `HaleWasm.Heap.Spine`'s builder reads one for Wasm32. Its
   only observations are constructor writes, the calls that produce the
   suffix, and deep copies of the whole intermediate result. The worker,
   its terminal helper and the copier are read from their windows in the
   linked file, one tree each. -/
namespace HaleNative.Spine
open HaleTrace hiding W

abbrev Names := List (List Nat)

inductive Piece (α : Type) where
  | push (tag : Nat) (fields : List (Option α))
  | invoke (i : Nat) (word : α)
  | copy
  deriving Repr, DecidableEq

def Piece.mapWords (ev : Term → W) : Piece Term → Piece W
  | .push k fs => .push k (fs.map (Option.map ev))
  | .invoke i t => .invoke i (ev t)
  | .copy => .copy

/-- The terminal helper the writer calls at the end of its input: its
    address and its window. -/
structure Helper where
  addr : Nat
  code : List Nat
  deriving DecidableEq, Repr

-- A suffix is a pointer with a specific origin: the latest copy, the
-- recursive call or the helper. Neither a stale result nor an argument
-- can stand for a later one.
private structure Prefix where
  frame : Frame
  tail : Term := .lit 0
  rev : List (Piece Term) := []

private def Prefix.record (u : Prefix) (v : Option Cell) : Prefix :=
  {u with frame := {u.frame with sites := u.frame.sites ++ [v]}}

private def Prefix.produced (s : Prefix) (ops : List (Piece Term)) : Prefix :=
  let clean := s.frame.sites.map fun v => match v with
    | some (.block ..) => none
    | _ => v
  let u := {s with frame := {s.frame with sites := clean, writes := []},
                   tail := .result clean.length, rev := ops ++ s.rev}
  u.record (some .result)

private def part (c : Code) (s : Prefix) : Event → Option Prefix
  | .store a k v => do
    if let some .result := s.frame.get v then guard (v == s.tail)
    let t ← put s.frame a k v
    return ({s with frame := t} : Prefix).record none
  | .call i all [] => do
    let t := s.frame
    let some copier := c.copy | none
    if i == copier then
      let [v,a] := all.take 2 | none
      let some .arena := t.get a | none
      if t.writes.isEmpty then
        guard (v == s.tail)
        return s.produced [.copy]
      let .done tag fs ← finish c.output t (← t.get v) | none
      return s.produced [.copy,.push tag fs]
    let _ ← c.roles.lookup i
    let (v,u) ← call c t i all
    return ({s with frame := u} : Prefix).record v
  | _ => none

private def pieces (c : Code) : Tree → Prefix → Option (List (Piece Term))
  | .step e next,s => do pieces c next (← part c s e)
  | .ret v,s => do
    guard (s.frame.scopes.isEmpty && s.frame.writes.isEmpty && v == s.tail)
    return s.rev.reverse
  | _,_ => none

-- Finite executions only. Every intermediate copy has its own Runs
-- premise on the writer's copier.
inductive Builds (e : Entry) (names : Names) :
    List (Piece W) → Image → Image → Prop where
  | nil {x} : Builds e names [] x x
  | push {x y rest k fs} : Builds e names rest ((Row.mk k fs).image x) y →
      Builds e names (.push k fs :: rest) x y
  | copy {x y z rest} : Runs e .copy x y → Builds e names rest y z →
      Builds e names (.copy :: rest) x z

inductive WriterAction (α : Type) where
  | seed (tag : Nat) (ops : List (Piece α))
  | finish (args : List α) (ops : List (Piece α))
  | recur (args : List α) (ops : List (Piece α))
  deriving Repr, DecidableEq

/-- A writer's plan: its action, after the high products its words
    take, each named as the next variable. -/
inductive WriterPlan where
  | action (a : WriterAction Term)
  | mulh (slot : Nat) (a b : Term) (next : WriterPlan)
  | reject
  deriving Repr, DecidableEq

def WriterPlan.eval (xs : List W) : WriterPlan → Option (WriterAction W)
  | .reject => none
  | .mulh i a b next =>
    if xs.length == i then
      let ev := Term.eval 128 (fun _ => 8) (environment xs)
      next.eval (xs ++ [HaleNative.Arith.smulh (ev a) (ev b)])
    else none
  | .action a =>
    let ev := Term.eval 128 (fun _ => 8) (environment xs)
    let ops := List.map (Piece.mapWords ev)
    match a with
    | .seed tag ps => some (.seed tag (ops ps))
    | .finish ws ps => some (.finish (ws.map ev) (ops ps))
    | .recur ws ps => some (.recur (ws.map ev) (ops ps))

private inductive WriterFrame where
  | seed
  | fold (tag : Nat) (fields : List Bool)

-- The first copy in a terminal helper can cover both the first push and
-- the fresh empty suffix. Both rows must be separate and consume the
-- whole write set.
private def seedCopy (c : Code) (s : Prefix) (all : List Term) :
    Option (Nat × Prefix) := do
  let t := s.frame
  let [v,a] := all.take 2 | none
  let some .arena := t.get a | none
  let h ← inspect c.output t (← t.get v)
  if h.fields.isEmpty then
    guard (t.writes.length == 2)
    return (h.tag,s.produced [.copy])
  let some r@(.block ..) := h.link | none
  let z ← inspect c.output t r
  guard (z.fields.isEmpty && t.writes.length == 4+h.fields.length)
  guard ([h.wrapper,h.payload,z.wrapper,z.payload].eraseDups.length == 4)
  return (z.tag,s.produced [.copy,.push h.tag h.fields])

private def suffixCall (c : Code) (endId : Int) (n : Nat) (mode : WriterFrame)
    (s : Prefix) (i : Int) (all : List Term) (rest : Tree) :
    Option (WriterAction Term) := do
  let t := s.frame
  if let .seed := mode then
    let some copier := c.copy | none
    guard (i == copier)
    let (tag,u) ← seedCopy c s all
    return .seed tag (← pieces c rest u)
  guard t.writes.isEmpty
  guard (i == endId || i == c.self)
  let ops ← pieces c rest (s.produced [])
  if i == endId then
    let .fold _ [] := mode | none
    let a::vs := all.take (1+n) | none
    -- Every word the terminal takes is passed: none is read from a
    -- register the call does not list.
    guard (vs.length == n)
    let some .arena := t.get a | none
    return .finish (← vs.mapM (scalar t)) ops
  let a::x::ws := all.take (2+n) | none
  guard (ws.length == n)
  let some .arena := t.get a | none
  let .fold _ [false,true] := mode | none
  let some .child := t.get x | none
  return .recur (← ws.mapM (scalar t)) ops

private def beforeSuffix (c : Code) (mode : WriterFrame) (s : Prefix) (e : Event) :
    Option Prefix := do
  match e with
  | .load a k =>
    let .fold tag fs := mode | none
    return s.record (some (← readSlot tag fs k (← address s.frame a)))
  | .call i _ [] =>
    let _ ← c.roles.lookup i
    part c s e
  | .store .. =>
    let .seed := mode | none
    part c s e
  | _ => none

private def writerWalk (c : Code) (endId : Int) (n : Nat) (mode : WriterFrame) (slots : Nat) :
    Tree → Prefix → WriterPlan
  | .step (.call t [a, b] []) rest,s =>
    if t == mulHigh then
      match scalar s.frame a, scalar s.frame b with
      | some x, some y =>
        .mulh slots x y (writerWalk c endId n mode (slots+1) rest
          (s.record (some (.scalar (.arg slots)))))
      | _, _ => .reject
    else
      match beforeSuffix c mode s (.call t [a, b] []) with
      | some u => writerWalk c endId n mode slots rest u
      | none =>
        match suffixCall c endId n mode s t [a, b] rest with
        | some act => .action act
        | none => .reject
  | .step ev rest,s =>
    match beforeSuffix c mode s ev with
    | some u => writerWalk c endId n mode slots rest u
    | none =>
      match ev with
      | .call i all [] =>
        match suffixCall c endId n mode s i all rest with
        | some act => .action act
        | none => .reject
      | _ => .reject
  | .branch cond y no,s =>
    match test s.frame cond with
    | some t =>
      if fixed t.a && fixed t.b then
        if t.holds 128 (fun _ => 8) (environment [])
        then writerWalk c endId n mode slots y s
        else writerWalk c endId n mode slots no s
      else .reject
    | none => .reject
  | _,_ => .reject

/-- The shared ARM64 reader lists X0 to X6 at a call. A writer with six
    words passes its sixth in X7 when it calls itself, so a call also
    lists X7 as the state before it holds it, as `walkArm` does for a
    reader. The reserved call of a high product keeps its two operands. -/
private def withX7 (st : State) : Event → Event
  | .call t args passed =>
    if t == mulHigh then .call t args passed else .call t (args ++ [st.get 7]) passed
  | e => e

private def armStepX7 (noreturn quiet : List Int) (b : Nat) (c : List Nat) (pc : Nat)
    (st : State) : Option Next :=
  match Arm.step b noreturn quiet c pc st with
  | some (.emit e p s') => some (.emit (withX7 st e) p s')
  | some (.emit2 e₁ e₂ p s') => some (.emit2 (withX7 st e₁) (withX7 st e₂) p s')
  | some (.emits es p s') => some (.emits (es.map (withX7 st)) p s')
  | some (.done (.step e rest)) => some (.done (.step (withX7 st e) rest))
  | r => r

/-- The tree of the writer's code (or of its terminal helper), with the
    worker, its copier and its helper among the routines that leave the
    caller's frame as it was. -/
private def writerTree (e : Entry) (terminal : Helper) (base : Nat) (code : List Nat) : Tree :=
  let quiet := e.quiet ++ [(terminal.addr : Int)]
  if e.arm then explore (armStepX7 [] quiet) base code 256 0 {}
  else X86.followWriterSysV base code e.tables quiet

private def writerBody (e : Entry) (terminal : Helper) (mode : WriterFrame) :
    Option WriterPlan := do
  let n := e.forwarded
  guard (n ≤ 6)
  let ids : List Int := [e.worker, terminal.addr, e.copier]
  guard (ids.eraseDups.length == ids.length && ids.all fun i => (e.roles.lookup i).isNone)
  let regs := fun start => (List.range n).map fun i => Cell.scalar (.arg (start+i))
  let (base,code,cells,slots) := match mode with
    | .seed => (terminal.addr,terminal.code,Cell.arena :: regs 0,n)
    | .fold _ _ => (e.worker,e.code,[Cell.arena,.wrapper] ++ regs 1,n+1)
  guard (cells.length ≤ e.params.length)
  let c : Code := ⟨e.worker,some e.copier,e.roles,e.output⟩
  let frame : Frame := {args := e.params.zip cells, child := true}
  return writerWalk c terminal.addr n mode slots (writerTree e terminal base code) {frame}

def readSeed (e : Entry) (terminal : Helper) : WriterPlan :=
  (writerBody e terminal .seed).getD .reject

def readFold (e : Entry) (terminal : Helper) (tag : Nat) : WriterPlan :=
  match e.input[tag]? with
  | some fs => (writerBody e terminal (.fold tag fs)).getD .reject
  | none => .reject

inductive Seeds (e : Entry) (terminal : Helper) (args : List W) : Image → Prop where
  | seed {tag ops y} :
      args.length = e.forwarded →
      (readSeed e terminal).eval args = some (.seed tag ops) →
      Builds e [] ops (.node tag []) y →
      Seeds e terminal args y

inductive Folds (e : Entry) (terminal : Helper) : List W → Image → Image → Prop where
  | finish {args tag ws ops x y} :
      args.length = e.forwarded → Fits e .worker ⟨tag,[]⟩ →
      (readFold e terminal tag).eval (0::args) = some (.finish ws ops) →
      Seeds e terminal ws x → Builds e [] ops x y →
      Folds e terminal args (.node tag []) y
  | recur {args tag w ws ops xs x y} :
      args.length = e.forwarded → Fits e .worker ⟨tag,[some w,none]⟩ →
      (readFold e terminal tag).eval (w::args) = some (.recur ws ops) →
      Folds e terminal ws xs x → Builds e [] ops x y →
      Folds e terminal args (.node tag [.word w,.ref xs]) y

end HaleNative.Spine
