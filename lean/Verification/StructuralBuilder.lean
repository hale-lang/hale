/- A retained word-to-prefix helper prepends to a live immutable suffix.
   Its only observations are constructor writes, typed calls passing that
   suffix, and deep copies of the entire intermediate result. -/
namespace HaleWasm.Heap.Spine
open HaleTrace hiding W
open HaleWord (W)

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

def Piece.atWord (x : W) : Piece Term → Piece W :=
  Piece.mapWords (Term.eval 128 (fun _ => 8) (environment [x]))

private structure Group where
  code : Code
  helperIds : List Nat
  tree : Tree

private def group (b : Bytes) (e : Entry) (names : Names) (which : Option Nat) :
    Option Group := do
  let m ← openModule b
  let worker ← privateIndex b e.name
  let copier ← privateIndex b e.copier
  let roles ← Trace.roles b
  let ids ← names.mapM (privateIndex b)
  guard ((worker :: copier :: ids).all fun i => (roles.lookup (i : Int)).isNone)
  guard ((worker :: copier :: ids).eraseDups.length == 2+ids.length)
  let _ ← entryBody m copier [96,2,127,127,1,127]
  let _ ← entryBody m worker [96,2,127,127,1,127]
  let f ← match which with
    | none => some worker
    | some j => do
      let h ← ids[j]?
      let _ ← entryBody m h [96,3,127,126,127,1,127]
      pure h
  let create := roles.findSome? fun (i,r) => match r with
    | .create => some i.toNat
    | _ => none
  let tree ← Trace.structuralBody b f [0] create
  return ⟨⟨worker,some copier,roles,e.output⟩,ids,tree⟩

-- A suffix is a pointer with a specific origin. A stale result or
-- the original argument cannot replace a later helper or copy result.
private structure Prefix where
  frame : Frame := { args := [.arena,.scalar (.arg 0),.result], child := true }
  scopes : List (Nat × Bool) := []
  tail : Term := .arg 2
  rev : List (Piece Term) := []

private def Prefix.record (u : Prefix) (v : Option Cell) : Prefix :=
  {u with frame := {u.frame with sites := u.frame.sites ++ [v]}}

private def Prefix.produced (s : Prefix) (ops : List (Piece Term)) : Prefix :=
  let clean := s.frame.sites.map fun v => match v with
    | some (.block ..) => none
    | _ => v
  let u := {s with frame := {s.frame with sites := clean, writes := []}, tail := .result clean.length, rev := ops ++ s.rev}
  u.record (some .result)

private def part (g : Group) (s : Prefix) : Event → Option Prefix
  | .store a k v => do
    if let some .result := s.frame.get v then guard (v == s.tail)
    let t ← put s.frame a k v
    return ({s with frame := t} : Prefix).record none
  | .call i args [] => do
    let t := s.frame
    let some copier := g.code.copy | none
    if i == copier then
      let [v,a] := args | none
      let some .arena := t.get a | none
      if t.writes.isEmpty then
        guard (v == s.tail)
        return s.produced [.copy]
      let .done tag fs ← finish g.code.output t (← t.get v) | none
      return s.produced [.copy,.push tag fs]
    if i ≥ 0 && g.helperIds.contains i.toNat then
      let [a,w,v] := args | none
      let some .arena := t.get a | none
      guard (v == s.tail && t.writes.isEmpty)
      return s.produced [.invoke (g.helperIds.idxOf i.toNat) (← scalar t w)]
    match ← g.code.roles.lookup i, args with
    | .create,[a] =>
      let some .arena := t.get a | none
      return ({s with scopes := (t.sites.length,false)::s.scopes} : Prefix).record (some .scratch)
    | .set,[a] =>
      let some .arena := t.get a | none
      let (j,false)::rest := s.scopes | none
      return ({s with scopes := (j,true)::rest} : Prefix).record none
    | .release,[.result j] =>
      let (k,true)::rest := s.scopes | none
      guard (k == j)
      return ({s with scopes := rest} : Prefix).record none
    | .alloc,_ =>
      let (v,_) ← call g.code t i args
      return s.record v
    | _,_ => none
  | _ => none

private def pieces (g : Group) : Tree → Prefix → Option (List (Piece Term))
  | .step e next,s => do pieces g next (← part g s e)
  | .ret v,s => do
    guard (s.scopes.isEmpty && s.frame.writes.isEmpty && v == s.tail)
    return s.rev.reverse
  | _,_ => none

def writerHelper (b : Bytes) (e : Entry) (names : Names) (i : Nat) : Option (List (Piece Term)) := do
  let g ← group b e names (some i)
  pieces g g.tree {}

-- Finite executions only. Every intermediate copy has its own Runs
-- premise and every nested use follows the resolved helper body.
inductive Builds (b : Bytes) (e : Entry) (names : Names) :
    List (Piece W) → Image → Image → Prop where
  | nil {x} : Builds b e names [] x x
  | push {x y rest k fs} : Builds b e names rest ((Row.mk k fs).image x) y →
      Builds b e names (.push k fs :: rest) x y
  | copy {x y z rest} : Runs b e .copy x y → Builds b e names rest y z →
      Builds b e names (.copy :: rest) x z
  | invoke {x y z rest i w ops} :
      writerHelper b e names i = some ops → Builds b e names (ops.map (Piece.atWord w)) x y →
      Builds b e names rest y z → Builds b e names (.invoke i w :: rest) x z

def BuildsWith (b : Bytes) (e : Entry) (names : Names) (i : Nat) (w : W) (x y : Image) : Prop :=
  ∃ ops, writerHelper b e names i = some ops ∧ Builds b e names (ops.map (Piece.atWord w)) x y

theorem BuildsWith.thenBuild {b e ns i w x y z rest}
    (a : BuildsWith b e ns i w x y) (h : Builds b e ns rest y z) :
    Builds b e ns (.invoke i w :: rest) x z := by
  obtain ⟨ops,found,steps⟩ := a
  exact .invoke found steps h


theorem BuildsWith.ofSteps {b e names i w x y ts}
    (h : (writerHelper b e names i).map (List.map (Piece.atWord w)) = some ts)
    (steps : Builds b e names ts x y) : BuildsWith b e names i w x y := by
  cases found : writerHelper b e names i with
  | none => simp [found] at h
  | some ops =>
    simp only [found, Option.map_some, Option.some.injEq] at h
    exact ⟨ops,found,h.symm ▸ steps⟩

/- A stateful writer obtains its suffix from a fresh end node, a
   terminal helper, or the recursive call. Once that suffix exists the
   ordinary prefix reader checks every store and copy through return. -/
inductive WriterAction (α : Type) where
  | seed (tag : Nat) (ops : List (Piece α))
  | finish (args : List α) (ops : List (Piece α))
  | recur (args : List α) (ops : List (Piece α))
  deriving Repr, DecidableEq

inductive WriterPlan where
  | action (a : WriterAction Term)
  | srem (slot : Nat) (dividend : Term) (divisor : Nat) (next : WriterPlan)
  | reject
  deriving Repr

def WriterPlan.eval (xs : List W) : WriterPlan → Option (WriterAction W)
  | .reject => none
  | .srem i v k next =>
    if xs.length == i then
      let x := Term.eval 128 (fun _ => 8) (environment xs) v
      next.eval (xs ++ [x.srem (BitVec.ofNat 64 k)])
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
  | wrap (name : List Nat)

-- The first copy in a terminal helper can cover both the first push
-- and the fresh empty suffix. Both rows must be separate and consume
-- the entire write set. Keep the head symbolic, including flag tests.
private def seedCopy (g : Group) (s : Prefix) (args : List Term) :
    Option (Nat × Prefix) := do
  let t := s.frame
  let [v,a] := args | none
  let some .arena := t.get a | none
  let h ← inspect g.code.output t (← t.get v)
  if h.fields.isEmpty then
    guard (t.writes.length == 2)
    return (h.tag,s.produced [.copy])
  let some r@(.block ..) := h.link | none
  let z ← inspect g.code.output t r
  guard (z.fields.isEmpty && t.writes.length == 4+h.fields.length)
  guard ([h.wrapper,h.payload,z.wrapper,z.payload].eraseDups.length == 4)
  return (z.tag,s.produced [.copy,.push h.tag h.fields])

private def suffixCall (g : Group) (endId : Nat) (mode : WriterFrame)
    (s : Prefix) (i : Int) (args : List Term) (rest : Tree) :
    Option (WriterAction Term) := do
  let t := s.frame
  if let .seed := mode then
    let some copier := g.code.copy | none
    guard (i == copier)
    let (tag,u) ← seedCopy g s args
    return .seed tag (← pieces g rest u)
  guard t.writes.isEmpty
  let a::vs := args | none
  let some .arena := t.get a | none
  guard (i == endId || i == g.code.self)
  let ops ← pieces g rest (s.produced [])
  if i == endId then
    let .fold _ [] := mode | none
    return .finish (← vs.mapM (scalar t)) ops
  let x::ws := vs | none
  match mode with
  | .fold _ [false,true] =>
    let some .child := t.get x | none
  | .wrap _ =>
    let some .wrapper := t.get x | none
  | _ => none
  return .recur (← ws.mapM (scalar t)) ops

private def beforeSuffix (g : Group) (mode : WriterFrame) (s : Prefix) (e : Event) :
    Option Prefix := do
  match e with
  | .load a k =>
    let .fold tag fs := mode | none
    return s.record (some (← readSlot tag fs k (← address s.frame a)))
  | .call i _ [] =>
    let _ ← g.code.roles.lookup i
    part g s e
  | .store .. =>
    let .seed := mode | none
    part g s e
  | _ => none

private def writerWalk (g : Group) (endId : Nat) (mode : WriterFrame) (slots : Nat) :
    Tree → Prefix → WriterPlan
  | .step (.call (-129) [v,.lit k] []) rest,s =>
    match scalar s.frame v with
    | some x =>
      if k > 0 && k < 2^64 then
        .srem slots x k (writerWalk g endId mode (slots+1) rest (s.record (some (.scalar (.arg slots)))))
      else .reject
    | none => .reject
  | .step ev rest,s =>
    match beforeSuffix g mode s ev with
    | some t => writerWalk g endId mode slots rest t
    | none =>
      match ev with
      | .call i args [] =>
        match suffixCall g endId mode s i args rest with
        | some a => .action a
        | none => .reject
      | _ => .reject
  | .branch cond y n,s =>
    match test s.frame cond with
    | some c =>
      if fixed c.a && fixed c.b then
        if c.holds 128 (fun _ => 8) (environment [])
        then writerWalk g endId mode slots y s
        else writerWalk g endId mode slots n s
      else .reject
    | none => .reject
  | _,_ => .reject

private def writerGroup (b : Bytes) (e : Entry) (terminal : List Nat) (mode : WriterFrame) :
    Option (Group × Nat × List Cell × Nat) := do
  let n := e.forwarded
  guard (n ≤ 30)
  let m ← openModule b
  let worker ← privateIndex b e.name
  let last ← privateIndex b terminal
  let copier ← privateIndex b e.copier
  let roles ← Trace.roles b
  let ws := List.replicate n 126
  let _ ← entryBody m worker ([96,2+n,127,127] ++ ws ++ [1,127])
  let _ ← entryBody m last ([96,1+n,127] ++ ws ++ [1,127])
  let _ ← entryBody m copier [96,2,127,127,1,127]
  let regs := fun start => (List.range n).map fun i => Cell.scalar (.arg (start+i))
  let (f,args,slots,extra) ← match mode with
    | .seed => pure (last,.arena :: regs 0,n,[])
    | .fold _ _ => pure (worker,[.arena,.wrapper] ++ regs 1,n+1,[])
    | .wrap name => do
      let wrap ← privateIndex b name
      let _ ← entryBody m wrap [96,2,127,127,1,127]
      pure (wrap,[.arena,.wrapper],0,[wrap])
  let ids := worker :: last :: copier :: extra
  guard (ids.eraseDups.length == ids.length && ids.all fun i => (roles.lookup (i : Int)).isNone)
  let create := roles.findSome? fun (i,r) => match r with
    | .create => some i.toNat
    | _ => none
  let tree ← Trace.structuralBody b f [0] create
  let g : Group := ⟨⟨worker,some copier,roles,e.output⟩,[],tree⟩
  return (g,last,args,slots)

private def writerBody (b : Bytes) (e : Entry) (terminal : List Nat) (mode : WriterFrame) :
    Option WriterPlan := do
  let (g,last,args,slots) ← writerGroup b e terminal mode
  return writerWalk g last mode slots g.tree {frame := {args,child := true}}

def readSeed (b : Bytes) (e : Entry) (terminal : List Nat) : WriterPlan :=
  (writerBody b e terminal .seed).getD .reject

def readFold (b : Bytes) (e : Entry) (terminal : List Nat) (tag : Nat) : WriterPlan :=
  match e.input[tag]? with
  | some fs => (writerBody b e terminal (.fold tag fs)).getD .reject
  | none => .reject

def readWrapped (b : Bytes) (e : Entry) (terminal name : List Nat) : WriterPlan :=
  (writerBody b e terminal (.wrap name)).getD .reject

inductive Seeds (b : Bytes) (e : Entry) (terminal : List Nat) (args : List W) : Image → Prop where
  | seed {tag ops y} :
      args.length = e.forwarded →
      (readSeed b e terminal).eval args = some (.seed tag ops) →
      Builds b e [] ops (.node tag []) y →
      Seeds b e terminal args y

inductive Folds (b : Bytes) (e : Entry) (terminal : List Nat) : List W → Image → Image → Prop where
  | finish {args tag ws ops x y} :
      args.length = e.forwarded → Fits e .worker ⟨tag,[]⟩ →
      (readFold b e terminal tag).eval (0::args) = some (.finish ws ops) →
      Seeds b e terminal ws x → Builds b e [] ops x y →
      Folds b e terminal args (.node tag []) y
  | recur {args tag w ws ops xs x y} :
      args.length = e.forwarded → Fits e .worker ⟨tag,[some w,none]⟩ →
      (readFold b e terminal tag).eval (w::args) = some (.recur ws ops) →
      Folds b e terminal ws xs x → Builds b e [] ops x y →
      Folds b e terminal args (.node tag [.word w,.ref xs]) y

inductive Wraps (b : Bytes) (e : Entry) (terminal name : List Nat) (input : Image) : Image → Prop where
  | wrap {args ops x y} :
      (readWrapped b e terminal name).eval [] = some (.recur args ops) →
      Folds b e terminal args input x → Builds b e [] ops x y →
      Wraps b e terminal name input y

-- A caller may inline the prefix between the writer and the reader.
-- Follow the exact site through both calls. The reader receives the
-- newest copied prefix, and its result has a different copier.
abbrev PipeAction := List W × List (Piece W) × List W × List (Piece W)

private def pipeWalk (g sink : Group) :
    Tree → Prefix → Option (List W) → Option PipeAction
  | .step ev rest,s,initial => do
    if let .call i args [] := ev then
      if i == g.code.self || i == sink.code.self then
        let a::x::ws := args | none
        let some .arena := s.frame.get a | none
        guard s.frame.writes.isEmpty
        let ev := Term.eval 128 (fun _ => 8) (environment [])
        let vals := (← ws.mapM (scalar s.frame)).map ev
        let u := s.produced []
        if i == g.code.self then
          guard initial.isNone
          let some .wrapper := s.frame.get x | none
          pipeWalk g sink rest u (some vals)
        else
          let some seeds := initial | none
          guard (x == s.tail)
          let out ← pieces sink rest {u with rev := []}
          return (seeds,s.rev.reverse.map (Piece.mapWords ev),vals,out.map (Piece.mapWords ev))
      else
        if initial.isNone then guard (g.code.roles.lookup i).isSome
        pipeWalk g sink rest (← part g s ev) initial
    else
      guard initial.isSome
      pipeWalk g sink rest (← part g s ev) initial
  | _,_,_ => none

def readPiped (b : Bytes) (e : Entry) (terminal : List Nat) (reader : Entry)
    (arity : Nat) (name : List Nat) : Option PipeAction := do
  guard (e.output == reader.input && arity ≤ 30)
  let (g,last,args,_) ← writerGroup b e terminal (.wrap name)
  let m ← openModule b
  let scan ← privateIndex b reader.name
  let copy ← privateIndex b reader.copier
  let wrap ← privateIndex b name
  let some prior := g.code.copy | none
  let ids := [wrap,g.code.self,last,prior,scan,copy]
  guard (ids.eraseDups.length == ids.length)
  guard ([scan,copy].all fun i => (g.code.roles.lookup (i : Int)).isNone)
  let _ ← entryBody m scan ([96,2+arity,127,127] ++ List.replicate arity 126 ++ [1,127])
  let _ ← entryBody m copy [96,2,127,127,1,127]
  -- The empty layout permits copies but no additional constructor.
  let sink := {g with code := ⟨scan,some copy,g.code.roles,[]⟩}
  pipeWalk g sink g.tree {frame := {args,child := true}} none

inductive Pipes (b : Bytes) (e : Entry) (terminal : List Nat) (reader : Entry)
    (arity : Nat) (name : List Nat) (x : Image) : Image → Prop where
  | fold {seeds ops args copies u v w y} :
      readPiped b e terminal reader arity name = some (seeds,ops,args,copies) →
      Folds b e terminal seeds x u → Builds b e [] ops u v →
      Processes b reader args v w → Builds b reader [] copies w y →
      Pipes b e terminal reader arity name x y

-- A dispatch row is the exact helper index, its word and its suffix
-- (none for the recursive result, some tag for a nullary constructor).
-- It describes a call, never the output of that call.
private inductive Dispatch where
  | ready
  | called (site : Nat) (row : Plan)
  | copied (site : Nat) (row : Plan)

private def routeStep (g : Group) (tag : Nat) (fs : List Bool) (s : Frame) (d : Dispatch)
    (ev : Event) : Option (Frame × Dispatch) := do
  let some copier := g.code.copy | none
  if let .call i args [] := ev then
    if i ≥ 0 && g.helperIds.contains i.toNat then
      let .ready := d | none
      let [a,w,v] := args | none
      let some .arena := s.get a | none
      let suffix ← if s.child then do
        let some .result := s.get v | none
        guard s.writes.isEmpty
        pure none
      else do
        let .done t [] ← finish g.code.output s (← s.get v) | none
        pure (some (Term.lit t))
      let p := Plan.done (g.helperIds.idxOf i.toNat) [some (← scalar s w),suffix]
      return ({s with sites := s.sites ++ [some .copied]}, .called s.sites.length p)
    if i == copier then
      let .called j p := d | none
      let [.result k,a] := args | none
      guard (j == k)
      let some .arena := s.get a | none
      return ({s with sites := s.sites ++ [some .copied]}, .copied s.sites.length p)
  match d,ev with
  | .ready,_ => pure ()
  | .copied ..,.call f _ [] =>
    let some .release := g.code.roles.lookup f | none
  | _,_ => none
  let (a,t) ← step g.code tag fs s ev
  return ({t with sites := t.sites ++ [a]},d)

private def choose (g : Group) (tag : Nat) (fs : List Bool) : Tree → Frame → Dispatch → Plan
  | .step ev tail,s,d =>
    match routeStep g tag fs s d ev with
    | none => .reject
    | some (u,v) => choose g tag fs tail u v
  | .branch c y n,s,d =>
    match test s c with
    | none => .reject
    | some t =>
      if fixed t.a && fixed t.b then
        if t.holds 128 (fun _ => 8) (environment [])
        then choose g tag fs y s d else choose g tag fs n s d
      else .fork t (choose g tag fs y s d) (choose g tag fs n s d)
  | .ret (.result i),s,.copied j p => if i == j && !s.live then p else .reject
  | _,_,_ => .reject

def route (b : Bytes) (e : Entry) (names : Names) (tag : Nat) : Plan :=
  match group b e names none,e.input[tag]? with
  | some g,some fs => choose g tag fs g.tree {args := [.arena,.wrapper]} .ready
  | _,_ => .reject

inductive Writes (b : Bytes) (e : Entry) (ns : Names) : Image → Image → Prop where
  | leaf {tag i w t y v} :
      Fits e .worker ⟨tag,[]⟩ →
      (route b e ns tag).eval [] = some ⟨i,[some w,some t]⟩ →
      BuildsWith b e ns i w (.node t.toNat []) y →
      Runs b e .copy y v → Writes b e ns (.node tag []) v
  | next {tag x i w xs u y v} :
      Fits e .worker ⟨tag,[some x,none]⟩ →
      (route b e ns tag).eval [x,0] = some ⟨i,[some w,none]⟩ →
      Writes b e ns xs u → BuildsWith b e ns i w u y →
      Runs b e .copy y v → Writes b e ns (.node tag [.word x,.ref xs]) v

def ProcessWrites (b : Bytes) (writer : Entry) (names : Names) (reader : Entry)
    (args : List W) (x z : Image) : Prop :=
  ∃ y, Writes b writer names x y ∧ Processes b reader args y z

-- The caller has to justify every specialized operation of every
-- reachable helper. Checking only its name or the observed byte is
-- insufficient, even for a helper with no branches.
theorem onMask (m : Nat) (p : W → Bool)
    (all : (List.range (m+1)).all (fun n => p (BitVec.ofNat 64 n)))
    (x : W) : p (x &&& BitVec.ofNat 64 m) := by
  simp only [List.all_eq_true,List.mem_range] at all
  let v := x &&& BitVec.ofNat 64 m
  have hl : v.toNat < m+1 := by
    unfold v
    rw [BitVec.toNat_and]
    exact Nat.lt_succ_of_le (Nat.le_trans Nat.and_le_right (Nat.mod_le m _))
  have h := all v.toNat hl
  rw [BitVec.ofNat_toNat,BitVec.setWidth_eq] at h
  exact h

end HaleWasm.Heap.Spine
