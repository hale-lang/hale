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

def Piece.atWord (x : W) : Piece Term → Piece W
  | .push k fs => .push k (fs.map (Option.map (Term.eval 128 (fun _ => 8) (environment [x]))))
  | .invoke i t => .invoke i (t.eval 128 (fun _ => 8) (environment [x]))
  | .copy => .copy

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

def helper (b : Bytes) (e : Entry) (names : Names) (i : Nat) : Option (List (Piece Term)) := do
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
      helper b e names i = some ops → Builds b e names (ops.map (Piece.atWord w)) x y →
      Builds b e names rest y z → Builds b e names (.invoke i w :: rest) x z

def BuildsWith (b : Bytes) (e : Entry) (names : Names) (i : Nat) (w : W) (x y : Image) : Prop :=
  ∃ ops, helper b e names i = some ops ∧ Builds b e names (ops.map (Piece.atWord w)) x y

theorem BuildsWith.thenBuild {b e ns i w x y z rest}
    (a : BuildsWith b e ns i w x y) (h : Builds b e ns rest y z) :
    Builds b e ns (.invoke i w :: rest) x z := by
  obtain ⟨ops,found,steps⟩ := a
  exact .invoke found steps h


theorem BuildsWith.ofSteps {b e names i w x y ts}
    (h : (helper b e names i).map (List.map (Piece.atWord w)) = some ts)
    (steps : Builds b e names ts x y) : BuildsWith b e names i w x y := by
  cases found : helper b e names i with
  | none => simp [found] at h
  | some ops =>
    simp only [found, Option.map_some, Option.some.injEq] at h
    exact ⟨ops,found,h.symm ▸ steps⟩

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
