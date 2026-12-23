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
