/- A loop over one input can carry a second immutable list. A scalar
   query follows that list independently. Calls on the primary child
   must use the checked new head and link it to the previous list. -/
namespace HaleWasm.Heap.Spine
open HaleTrace hiding W
open HaleWord (W)

structure Query where
  name : List Nat
  layout : Layout
  key : Nat

private structure Accumulator where
  code : Code
  -- Only an updating worker can invoke a separate lookup.
  lookup : Option (Nat × Query)

-- Finish a fresh state record and retire its two writable blocks.
-- Keep an unused output allocation hoisted above the update.
private def takeHead (layout : Layout) (s : Frame) (head : Term)
    (trimmed : Bool := false) :
    Option (Nat × Term × Frame) := do
  let r ← inspect layout s (← s.get head)
  match trimmed,r.link with
  | false,some .held | true,some .result => pure ()
  | _,_ => none
  let [some w, none] := r.fields | none
  guard (s.writes.length == 4)
  let sites := s.sites.map fun v => match v with
    | some (.block i _) => if i == r.wrapper || i == r.payload then none else v
    | _ => v
  return (r.tag,w,{s with sites, writes := []})

private def advanceState (q : Query) (s : Frame) (args : List Term) :
    Option (Option Cell × Frame) := do
  guard (!s.child && s.result.isNone && args.length == s.args.length)
  let arena::tail::head::words := args | none
  let some .arena := s.get arena | none
  let some .child := s.get tail | none
  let (tag,w,next) ← takeHead q.layout s head
  let more ← words.mapM (scalar s)
  return (some .result, {next with child := true, arguments := .lit tag :: w :: more})

-- Query calls return the same scalar only at the very same immutable
-- pointer and key. The new state is not visible until the recursive call.
private def accumulatorStep (a : Accumulator) (tag : Nat) (fs : List Bool) (s : Frame)
    (ev : Event) : Option (Option Cell × Frame) := do
  if let some (auxiliary,q) := a.lookup then
    if let .call f args [] := ev then
      if f == a.code.self then return ← advanceState q s args
      if f == auxiliary then
        let [arena,held,key] := args | none
        let some .arena := s.get arena | none
        let some .held := s.get held | none
        guard ((← scalar s key) == .arg (q.key+1))
        return (some (.scalar (.arg 0)),s)
  else
    if let .store .. := ev then none
    if let .call f args [] := ev then
      if f == a.code.self then return ← descend s args
  step a.code tag fs s ev

private def walk (a : Accumulator) (tag : Nat) (fs : List Bool) : Tree → Frame → Plan
  | .ret v,s =>
    if s.live then .reject
    else if a.lookup.isNone then
      if s.child then
        match s.get v with
        | some .result => .resume s.arguments none
        | _ => .reject
      else
        match scalar s v with
        | some w => .done 0 [some w]
        | _ => .reject
    else
      match s.get v, s.result with
      | some .copied,some p => p
      | _,_ => .reject
  | .step ev rest,s =>
    match accumulatorStep a tag fs s ev with
    | none => .reject
    | some (v,t) => walk a tag fs rest {t with sites := t.sites ++ [v]}
  | .branch b y n,s =>
    match test s b with
    | none => .reject
    | some t =>
      if fixed t.a && fixed t.b then
        if t.holds 128 (fun _ => 8) (environment [])
        then walk a tag fs y s else walk a tag fs n s
      else .fork t (walk a tag fs y s) (walk a tag fs n s)
  | _,_ => .reject

private def inspectWorker (b : Bytes) (a : Accumulator) (layout : Layout) (tag : Nat)
    (args : List Cell) : Option Plan := do
  let create := a.code.roles.findSome? fun (i,r) => match r with
    | .create => some i.toNat
    | _ => none
  let fs ← layout[tag]?
  guard (fs.count true ≤ 1)
  let tree ← Trace.structuralBody b a.code.self [0] create
  return walk a tag fs tree {args}

-- The first scalar slot is the word of the current constructor. A
-- second payload word would alias a register, so reject such layouts.
-- A scalar result has no copier. Only the checked self call and the
-- module's arena roles are admissible.
def readScalar (b : Bytes) (name : List Nat) (layout : Layout) (arity tag : Nat) :
    Option Plan := do
  guard (arity ≤ 30)
  let fs ← layout[tag]?
  guard (fs.isEmpty || fs == [false,true])
  let m ← openModule b
  let h ← privateIndex b name
  let roles ← Trace.roles b
  guard (roles.lookup (h : Int)).isNone
  let _ ← entryBody m h ([96,2+arity,127,127] ++ List.replicate arity 126 ++ [1,126])
  let args := [Cell.arena,.wrapper] ++ (List.range arity).map fun j => .scalar (.arg (j+1))
  inspectWorker b ⟨⟨h,none,roles,[]⟩,none⟩ layout tag args

private def traceAccumulator (b : Bytes) (e : Entry) (q : Query) (reading : Bool)
    (tag : Nat) : Option Plan := do
  let m ← openModule b
  guard (e.forwarded ≤ 29 && q.key < e.forwarded)
  let f ← privateIndex b e.name
  let g ← privateIndex b e.copier
  let h ← privateIndex b q.name
  let roles ← Trace.roles b
  guard ([f,g,h].eraseDups.length == 3 && [f,g,h].all (fun i => (roles.lookup (i : Int)).isNone))
  let _ ← entryBody m f ([96,3+e.forwarded,127,127,127] ++ List.replicate e.forwarded 126 ++ [1,127])
  let _ ← entryBody m g [96,2,127,127,1,127]
  let _ ← entryBody m h [96,3,127,127,126,1,126]
  if reading then return ← readScalar b q.name q.layout 1 tag
  let args := [Cell.arena,.wrapper,.held] ++ (List.range e.forwarded).map fun j => .scalar (.arg (j+1))
  inspectWorker b ⟨⟨f,some g,roles,e.output⟩,some (h,q)⟩ e.input tag args

def accumulated (b : Bytes) (e : Entry) (q : Query) (reading : Bool) (tag : Nat) : Plan :=
  (traceAccumulator b e q reading tag).getD .reject

def lookupStep (b : Bytes) (e : Entry) (q : Query) (r : Row) (key : W) : Option Action := do
  guard (r.fields.isEmpty || r.fields.map Option.isNone == [false,true])
  act [r.words.headD 0,key] (accumulated b e q true r.tag)

inductive Reads (b : Bytes) (e : Entry) (q : Query) : Image → W → W → Prop where
  | stop {r : Row} {key x w} :
    q.layout[r.tag]? = some (r.fields.map Option.isNone) →
    lookupStep b e q r key = some (.stop ⟨0,[some w]⟩) →
    Reads b e q (r.image x) key w
  | next {r : Row} {key x key' w} :
    q.layout[r.tag]? = some (r.fields.map Option.isNone) →
    lookupStep b e q r key = some (.resume [key'] none) → r.fields.contains none →
    Reads b e q x key' w → Reads b e q (r.image x) key w

-- The lookup is total on each finite state. Supplying its result in
-- the environment does not require an instruction to call it on a path
-- where the result is unused. A used result requires an actual call.
inductive Accumulates (b : Bytes) (e : Entry) (q : Query) :
    Image → Image → List W → Image → Prop where
  | stop {tag fields xs state} {ws : List W} {key w r z} :
    Fits e .worker ⟨tag,fields⟩ → (fields = [] ∨ fields = [none]) →
    ws.length = e.forwarded → ws[q.key]? = some key → Reads b e q state key w →
    act (w::ws) (accumulated b e q false tag) = some (.stop r) → r.fields.all Option.isSome →
    Runs b e .copy (r.image (.word 0)) z →
    Accumulates b e q ((Row.mk tag fields).image xs) state ws z
  | emit {tag xs state} {ws : List W} {key w t v more r y z} :
    Fits e .worker ⟨tag,[none]⟩ →
    ws.length = e.forwarded → ws[q.key]? = some key → Reads b e q state key w →
    act (w::ws) (accumulated b e q false tag) = some (.resume (t::v::more) (some r)) →
    q.layout[t.toNat]? = some [false,true] → r.fields.contains none →
    Accumulates b e q xs (.node t.toNat [.word v,.ref state]) more y →
    Runs b e .copy (r.image y) z →
    Accumulates b e q (.node tag [.ref xs]) state ws z

-- An unsigned range comparison may implement a low-mask equality.
theorem withinMask (k : W) (n : Nat) (h : k.toNat + 1 = 2^n) (x : W) :
    x &&& k = x ↔ x.toNat < 2^n := by
  have hk : k.toNat = 2^n - 1 := by omega
  have hm : (x &&& k).toNat = x.toNat % 2^n := by
    rw [BitVec.toNat_and,hk,Nat.and_two_pow_sub_one_eq_mod]
  constructor
  · intro hx
    rw [← hx,hm]
    exact Nat.mod_lt _ (by omega)
  · intro lt
    apply BitVec.eq_of_toNat_eq
    rw [hm,Nat.mod_eq_of_lt lt]

end HaleWasm.Heap.Spine
