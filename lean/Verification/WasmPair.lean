namespace HaleWasm.Trace.Dispatch
open HaleTrace hiding W
open HaleWord (W)

-- Execute the caller's decoded events. The Wasm stack belongs to the
-- caller, and both service activations share the existing live heap.
private def interact (b : Bytes) (z : Arrival) : Did → Option (W × Arrival)
  | .load p n _ => do
    return (← z.load p n,z)
  | .store p n v => do
    guard (z.frame.sp ≤ p.toNat && p.toNat+n ≤ z.top)
    let world := z.frame.world.write p.toNat n v.toNat
    return (0,{z with frame := {z.frame with world}})
  | .call f args [] _ => do
    if f == z.target then
      let [self,arg] := args | none
      let (done,h) ← resume b z.target self.toNat arg.toNat z.heap
      return (BitVec.ofNat 64 done.pointer,{z with heap := h,prior := done :: z.prior})
    guard (f == (runtime b).set)
    let (v,h) ← answer (runtime b) f args z.heap
    return (v,{z with heap := h})
  | _ => none

private def continueWith (b : Bytes) :
    List Event → Nat → (Nat → Nat) → Env → Arrival → Option (Env × Arrival)
  | [],_,_,e,z => some (e,z)
  | ev :: more,n,width,e,z => do
    let (v,u) ← interact b z (ev.did 128 width e n)
    let actual := {e with oracle := fun k => if k == n then v else e.oracle k}
    continueWith b more (n+1) (fun k => if k == n then ev.width else width k) actual u

structure Execution where
  caller : Env
  first : Env
  last : Env
  p : W
  q : W
  gap : List Did
  firstRead : Nat
  lastRead : Nat
  middle : Storage
  finish : Arrival

def followPair (b : Bytes) (i : Interval) (z : Arrival) : Option Execution := do
  let initial : Env := ⟨z.reg,fun _ => 0,fun _ => 0⟩
  let (e,u) ← continueWith b i.events 0 (fun _ => 8) initial {z with prior := []}
  let [second,first] := u.prior | none
  let gap := ((i.run e).drop 1).dropLast
  return ⟨e,first.env,second.env,BitVec.ofNat 64 first.pointer,BitVec.ofNat 64 second.pointer,
    gap,first.receipt,second.receipt,first.after,u⟩

end HaleWasm.Trace.Dispatch

namespace HaleWasm.Trace.Dispatch
open HaleTrace hiding W
open HaleWord (W)
open HaleCore.Retry HaleCore.Retry.Lifecycle

def Execution.env (e : Execution) (z : Arrival) : Env :=
  {e.caller with reg := z.reg}

def Execution.left (e : Execution) (body : Tree) :=
  (body.run 128 e.first 0 (fun _ => 8)).1

def Execution.right (e : Execution) (body : Tree) :=
  (body.run 128 e.last 0 (fun _ => 8)).1

def Arrival.held (z : Arrival) : List W := z.prior.map fun d => BitVec.ofNat 64 d.pointer

def traceCheck (i : Interval) (z : Arrival) (e : Execution) (rt : Runtime) (body : Tree) : Bool :=
  let owner := BitVec.ofNat 64 z.heap.caller
  decide (i.run (e.env z) = Did.call i.target [e.first.reg 0,e.first.reg 1] [] e.p ::
    (e.gap ++ [Did.call i.target [e.last.reg 0,e.last.reg 1] [] e.q]) ∧
    e.last.reg 0 = e.first.reg 0 ∧ owner ≠ 0 ∧ owner.toNat < 2^32 ∧
    correct rt (some owner) (e.left body ++ e.gap ++ e.right body) = true)

-- Read the repository fields in source order. Use the actual pointer
-- in memory at each boundary, even after a store or a runtime call.
def snapshot (l : Layout) (a : Env) (m : Mem) : List W :=
  (l.words a m).map m.word

def row (r : Known) : List W → Option (List W)
  | [] => some []
  | p :: ps => do return (← r p 8) :: (← row r ps)

def collect (r : Known) (l : Layout) (a : Env) : Option (List W) := do
  let base ← if l.child = 0 then some (a.reg 0) else r (l.link a) 4
  row r (fieldsAt l base)

theorem Sound.row {r : Known} {m : Mem} (ok : Sound r m) {ps xs : List W}
    (read : Dispatch.row r ps = some xs) : ps.map m.word = xs := by
  induction ps generalizing xs with
  | nil => cases read; rfl
  | cons p ps ih =>
    simp only [Dispatch.row,bind,Option.bind_eq_some_iff] at read
    obtain ⟨v,first,vs,rest,eq⟩ := read
    cases eq
    have same := ok p 8 v (by simp) first
    change m.word p &&& BitVec.allOnes 64 = v at same
    rw [BitVec.and_allOnes] at same
    rw [List.map_cons,same,ih rest]

theorem Sound.snapshot {r : Known} {m : Mem} {l : Layout} {a : Env}
    (ok : Sound r m) {words : List W} (read : collect r l a = some words) :
    Dispatch.snapshot l a m = words := by
  unfold collect at read
  unfold Dispatch.snapshot Layout.words Layout.base
  split at read
  · rename_i self
    rw [ite_eq_left self]
    exact ok.row (ps := fieldsAt l (a.reg 0)) read
  · rename_i other
    simp only [bind,Option.bind_eq_some_iff] at read
    obtain ⟨p,link,fields⟩ := read
    rw [ite_eq_right other,ok _ 4 p (by simp) link]
    exact ok.row fields

-- A completed pair includes both actual receipts. A dropped value is
-- still read from its returned storage.
structure Outcome where
  first : W
  last : W
  journal : Option W
  before : List W
  installed : List W
  final : List W
  deriving DecidableEq, Repr

def validate (i : Interval) (z : Arrival) (e : Execution) (l : Layout)
    (rt : Runtime) (body : Tree) (c : Cursor) (change : Option Write) : Option Outcome := do
  guard (traceCheck i z e rt body)
  guard (bodyCheck z.load l rt body c (e.env z) e.first change z.held e.p)
  let u ← play z.load (e.left body)
  let first ← u e.p 8
  guard (gapCheck u l rt c (e.env z) e.first (e.p :: z.held) e.gap)
  let v ← play u e.gap
  guard (bodyCheck v l rt body c (e.env z) e.last change (e.p :: z.held) e.q)
  let t ← play v (e.right body)
  let last ← t e.q 8
  let before ← collect z.load l e.first
  let installed ← collect u l e.first
  let final ← collect t l e.first
  let j ← if change.isSome then some <$> t (c.field (e.env z)) 8 else some none
  return ⟨first,last,j,before,installed,final⟩

variable {i : Interval} {z : Arrival} {e : Execution} {l : Layout} {rt : Runtime}
    {body : Tree} {c : Cursor} {change : Option Write} {y : Outcome}
    {S E : Type} {o : Observer S E} {m : Mem}

theorem Sound.full {r : Known} {p v : W} (h : Sound r m) (read : r p 8 = some v) :
    m.word p = v := by
  have eq := h p 8 v (by simp) read
  change m.word p &&& BitVec.allOnes 64 = v at eq
  rwa [BitVec.and_allOnes] at eq

-- Checks can be made once, independently of whether the transport
-- returns or loses an acknowledgement on either attempt.
theorem executes (validated : validate i z e l rt body c change = some y)
    (init : z.agrees m) (quiet : Quiet o rt) (r r' : Note)
    (left : r = .answer (some y.first) ∨ r = .lost)
    (right : r' = .answer (some y.last) ∨ r' = .lost) :
    z.current rt body e.first e.last e.gap ∧
    ∃ u v t, Executed l rt body o i (e.env z) e.first e.last ⟨m,z.held⟩ u v t e.p e.q r r' e.gap ∧
      Framed c (e.env z) change m u.mem (e.left body) ∧
      (∀ q k v, Did.store q k v ∈ e.gap → k = 8 ∧ misses q (c.slot (e.env z))) ∧
      Framed c (e.env z) change v.mem t.mem (e.right body) ∧
      Away (e.first.reg 1) (memory e.gap) ∧
      snapshot l e.first m = y.before ∧ snapshot l e.first u.mem = y.installed ∧
      snapshot l e.first t.mem = y.final ∧
      u.mem.word e.p = y.first ∧ t.mem.word e.q = y.last ∧
      (∀ j, y.journal = some j → c.read (e.env z) t.mem = j) := by
  have start : Sound z.load m := by
    intro p k v mem h
    exact init p k v (by simp at mem ⊢; exact Or.inr mem) h
  simp only [validate,bind,Option.bind_eq_some_iff] at validated
  obtain ⟨_,trace,_,one,a,run1,x,hx,_,gap,b,run2,_,two,d,run3,x',hx',pre,preEq,mid,midEq,post,postEq,finish⟩ := validated
  have yes {p : Prop} [Decidable p] {u : Unit} (h : (guard p : Option Unit) = some u) : p := by
    by_cases valid : p
    · exact valid
    · simp [guard,valid,failure] at h
  have facts := yes trace
  unfold traceCheck at facts
  dsimp only at facts
  obtain ⟨acts,same,owner,size,order⟩ := of_decide_eq_true facts
  obtain ⟨a',oneRep,oneKnown⟩ := played run1 start
  obtain ⟨b',gapRep,gapKnown⟩ := played run2 oneKnown
  obtain ⟨d',twoRep,twoKnown⟩ := played run3 gapKnown
  have out : pre = y.before ∧ mid = y.installed ∧ post = y.final ∧ x = y.first ∧ x' = y.last ∧
      ∀ j, y.journal = some j → c.read (e.env z) d' = j := by
    split at finish
    · cases hj : d (c.field (e.env z)) 8 with
      | none => simp [hj] at finish
      | some word =>
        simp [hj] at finish
        subst y
        refine ⟨rfl,rfl,rfl,rfl,rfl,?_⟩
        intro j h
        cases h
        exact twoKnown.full hj
    · cases finish
      exact ⟨rfl,rfl,rfl,rfl,rfl,by intro j h; cases h⟩
  obtain ⟨preValue,midValue,postValue,out⟩ := out
  have first := (oneKnown.full hx).trans out.1
  have last := (twoKnown.full hx').trans out.2.1
  obtain ⟨firstRun,firstFrame⟩ := bodyChecked quiet start (yes one) oneRep r (by rwa [first])
  obtain ⟨gapRun,slot,away⟩ := gapChecked quiet oneKnown (yes gap) gapRep
  obtain ⟨lastRun,lastFrame⟩ := bodyChecked quiet gapKnown (yes two) twoRep r' (by rwa [last])
  exact ⟨⟨owner,size,checked order⟩,_,_,_,⟨acts,same,firstRun,gapRun,lastRun⟩,
    firstFrame,slot,lastFrame,away,(start.snapshot preEq).trans preValue,
    (oneKnown.snapshot midEq).trans midValue,(twoKnown.snapshot postEq).trans postValue,
    first,last,out.2.2⟩
end HaleWasm.Trace.Dispatch

namespace HaleWasm.Trace.Dispatch
open HaleTrace hiding W
open HaleWord (W)

variable {S E : Type} {l : Layout} {rt : Runtime} {body : Tree} {o : Observer S E}
    {i : Interval} {env a b : Env} {s u v t : Caller} {p q : W}
    {r r' : Note} {ds : List Did}

-- Retain the actual words in newest-first order even on a completed
-- attempt whose notice the transport loses.
theorem Returned.receipts (h : Returned l rt body o a s u p r) :
    u.receipts = u.mem.word p :: s.receipts := by
  unfold Caller.receipts
  rw [h.retained,List.map_cons]
  congr 1
  exact List.map_congr_left fun w mem =>
    untouched (h.keep.kept mem) (fun _ _ h => h) (h.saved w mem)

theorem Gap.receipts (h : Gap l rt a o u v ds) : v.receipts = u.receipts := by
  unfold Caller.receipts
  rw [h.retained]
  exact List.map_congr_left fun w mem =>
    untouched (erase h.replay) (fun _ _ e => e.elim) (h.saved w mem)

theorem Executed.receipts (h : Executed l rt body o i env a b s u v t p q r r' ds) :
    t.receipts = t.mem.word q :: u.mem.word p :: s.receipts := by
  rw [h.last.receipts,h.gap.receipts,h.first.receipts]

def Arrival.receipts (z : Arrival) : List W :=
  z.prior.map fun d => BitVec.ofNat 64 d.receipt

-- These are still live allocations. A record of a past reply alone
-- cannot show that its address still holds the same bytes.
def Arrival.readable (z final : Arrival) : Bool :=
  z.prior.all fun d =>
    let p := BitVec.ofNat 64 d.pointer
    let w := BitVec.ofNat 64 d.receipt
    z.load p 8 == some w && final.load p 8 == some w

theorem Arrival.earlier {z final : Arrival} {m : Mem} (ok : z.readable final)
    (initial : z.agrees m) : (Caller.mk m z.held).receipts = z.receipts := by
  simp only [Caller.receipts,Arrival.held,Arrival.receipts,List.map_map]
  apply List.map_congr_left
  intro d mem
  have read := List.all_eq_true.mp ok d mem
  simp only [Bool.and_eq_true,beq_iff_eq] at read
  have word := initial _ 8 _ (by simp) read.1
  change _ &&& BitVec.allOnes 64 = _ at word
  rw [BitVec.and_allOnes] at word
  exact word

end HaleWasm.Trace.Dispatch

namespace HaleWasm.Trace.Dispatch
open HaleTrace hiding W
open HaleWord (W)
open HaleCore HaleCore.Retry HaleCore.Retry.Lifecycle

-- Check agreement of the independently replayed byte effects with
-- the concrete allocation log. The first receipt must still be live.
def confirmed (e : Execution) (l : Layout) (z : Arrival) (u : Cursor) (y : Outcome) : Bool :=
  let load := e.finish.load
  e.firstRead == y.first.toNat && e.lastRead == y.last.toNat &&
    load e.p 8 == some y.first && load e.q 8 == some y.last &&
    collect ({z with heap := e.middle} : Arrival).load l e.first == some y.installed &&
    collect load l e.first == some y.final &&
    match y.journal with
    | none => true
    | some j => load (u.field (e.env z)) 8 == some j

def replayPair (b : Bytes) (names : List (List Nat × HaleCommand.Service))
    (l : Layout) (body : Tree) (t : Lifecycle.Trace) (c : Pair)
    (x : Request) (source : Cursor) (xs : List Interval) : Option Outcome := do
  let (u,z,_) ← discover b names t c x source xs
  let i ← xs.find? (selected b t c u)
  let e ← followPair b i z
  let y ← validate i z e l (runtime b) body u c.change
  guard (confirmed e l z u y && z.readable e.finish)
  return y

end HaleWasm.Trace.Dispatch

namespace HaleWasm.Trace.Dispatch
open HaleTrace hiding W
open HaleWord (W)
open HaleCore HaleCore.Retry HaleCore.Retry.Lifecycle

-- Keep the store snapshots, both receipts and their notices separate.
-- The host supplies the memory at the previously checked join, and
-- the runtime contract on calls. Execution is derived from the bytes.
def Replayed {S Store : Type} (b : Bytes) (names : List (List Nat × HaleCommand.Service))
    (l : Layout) (body : Tree) (view : Env → Mem → S)
    (invoke : Invoke S) (step : MethodResult S) (t : Lifecycle.Trace)
    (c : Pair) (f : Fn) (x : Request) (source : Cursor) (xs : List Interval)
    (pack : S → Store) (method : Store → Request → Store × Option W) : Prop :=
  ∀ y, replayPair b names l body t c x source xs = some y →
    ∃ cursor pre word i e,
      discover b names t c x source xs = some (cursor,pre,word) ∧
      xs.find? (selected b t c cursor) = some i ∧ followPair b i pre = some e ∧
      confirmed e l pre cursor y = true ∧ pre.agrees pre.image ∧
      pre.readable e.finish = true ∧
      ∀ {E : Type} (o : Observer S E) (m : Mem) (r r' : Note),
      pre.agrees m → Quiet o (runtime b) →
      (r = .answer (some y.first) ∨ r = .lost) →
      (r' = .answer (some y.last) ∨ r' = .lost) →
      let s := Caller.mk m pre.held
      let env := e.env pre
      ∃ u v z, Executed l (runtime b) body o i env e.first e.last s u v z e.p e.q r r' e.gap ∧
        (m.word (e.first.reg 1),()) = x ∧ cursor.subject env m = e.first.reg 0 ∧
        (∀ j, word = some j → cursor.read env m = j) ∧
        (∀ j, y.journal = some j → cursor.read env z.mem = j) ∧
        snapshot l e.first m = y.before ∧ snapshot l e.first u.mem = y.installed ∧
        snapshot l e.first z.mem = y.final ∧
        u.mem.word e.p = y.first ∧ z.mem.word e.q = y.last ∧ z.mem.word e.p = y.first ∧
        z.receipts = y.last :: y.first :: pre.receipts ∧
        let initial := cursor.atOwner env view e.first s
        let middle := cursor.atOwner env view e.first u
        let final := cursor.atOwner env view e.first z
        method (pack initial) x = (pack middle,some y.first) ∧
        method (pack middle) x = (pack final,some y.last) ∧
        ∀ rest : Lifecycle.Frame,
        Agrees invoke step t c f x o (cursor.atOwner env view e.first s)
          (cursor.atOwner env view e.first u) (cursor.atOwner env view e.first z)
          (privateFrame cursor env m rest c.change) (privateFrame cursor env z.mem rest c.change)
          (y.first,()) (y.last,()) (events o view e.first s u e.p) (events o view e.last v z e.q) r r' ∧
        Records l (runtime b) body o view (wrap step) e.first e.last s u v z e.p e.q r r' e.gap ∧
        e.gap.flatMap (traffic o) = []

theorem Automatic.replayed {S Store : Type} {b : Bytes} {names : List (List Nat × HaleCommand.Service)}
    {l : Layout} {body : Tree} {view : Env → Mem → S}
    {invoke : Invoke S} {step : MethodResult S} {t : Lifecycle.Trace}
    {c : Pair} {f : Fn} {x : Request} {source : Cursor} {xs : List Interval}
    {pack : S → Store} {method : Store → Request → Store × Option W}
    (checked : Automatic b names l body view invoke step t c f x source xs)
    (project : ∀ s r, (pack (step s r).1, some (step s r).2.1) = method (pack s) r) :
    Replayed b names l body view invoke step t c f x source xs pack method := by
  intro y result
  simp only [replayPair,bind,Option.bind_eq_some_iff] at result
  obtain ⟨⟨cursor,pre,word⟩,start,rest⟩ := result
  dsimp only at rest
  obtain ⟨i,site,e,follow,out,valid,success⟩ := rest
  by_cases clean : (confirmed e l pre cursor out && pre.readable e.finish) = true
  case neg => simp [guard,clean,failure] at success
  have eq : out = y := by simpa [guard,clean] using success
  subst out
  simp only [Bool.and_eq_true] at clean
  obtain ⟨_,⟨j,hit,entry⟩,proved⟩ := checked cursor pre word start
  rw [site] at hit
  cases hit
  refine ⟨cursor,pre,word,i,e,start,site,follow,clean.1,pre.realized,clean.2,?_⟩
  intro E o m r r' init quiet left right
  obtain ⟨tls,u,v,z,exec,first,gap,last,away,preState,firstState,lastState,a,d,after⟩ := executes valid init quiet r r' left right
  obtain ⟨_,_,input,owner,before,path⟩ := proved i pre word site entry o e.caller e.first e.last
    ⟨m,pre.held⟩ u v z e.p e.q r r' e.gap init tls exec first gap last away
  refine ⟨u,v,z,exec,input,owner,before,after,preState,firstState,lastState,a,d,((path (fun _ => 0)).2.2.1.trans a),?_⟩
  have held := exec.receipts
  rw [a,d,Arrival.earlier clean.2 init] at held
  refine ⟨held,?_⟩
  have actual := (path (fun _ => 0)).1
  rw [a,d] at actual
  obtain ⟨_,_,_,leftStep,rightStep,_⟩ := actual
  refine ⟨?_,?_,?_⟩
  · rw [← project]
    exact congrArg (fun t : S × Receipt => (pack t.1,some t.2.1)) leftStep
  · rw [← project]
    exact congrArg (fun t : S × Receipt => (pack t.1,some t.2.1)) rightStep
  intro extra
  obtain ⟨run,logged,_,silent⟩ := path extra
  rw [a,d] at run
  exact ⟨run,logged,silent⟩

end HaleWasm.Trace.Dispatch
