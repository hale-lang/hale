namespace HaleWasm.Trace
open HaleTrace hiding W
open HaleWord (W)

-- The offset of the child link in the parent and the offsets of
-- state words in the child, listed in model order.
structure Layout where
  child : Nat
  offsets : List Nat

def Layout.link (l : Layout) (e : Env) := e.reg 0 + BitVec.ofNat 64 l.child
-- A zero offset denotes fields on self. Every actual child pointer
-- follows the four-byte header and therefore has positive offset.
def Layout.base (l : Layout) (e : Env) (m : Mem) :=
  if l.child = 0 then e.reg 0 else m.word (l.link e) &&& mask 4

theorem Layout.agree (l : Layout) (e : Env) (m n : Mem)
    (fixed : n.word (l.link e) &&& mask 4 = m.word (l.link e) &&& mask 4) :
    l.base e n = l.base e m := by simp only [Layout.base, fixed]

def Layout.words (l : Layout) (e : Env) (m : Mem) :=
  l.offsets.map fun o => l.base e m + BitVec.ofNat 64 o

def Layout.keep (l : Layout) (e : Env) (m : Mem) (a b : Mem) : Prop :=
  b.word (l.link e) &&& mask 4 = a.word (l.link e) &&& mask 4 ∧
  b.word (e.reg 1) = a.word (e.reg 1) ∧
  b.word (e.reg 0) &&& mask 4 = a.word (e.reg 0) &&& mask 4 ∧
  b.word (l.base e m) &&& mask 4 = a.word (l.base e m) &&& mask 4 ∧
  ∀ p ∈ l.words e m, b.word p = a.word p

-- The physical footprint of a returned word must have come from a
-- recognized allocator, not an unconstrained call result.
def allocated (targets : List Int) : List Did → List W
  | [] => []
  | .call t [_,size,_] _ p :: ds =>
    if targets.contains t && size == 8 then p :: allocated targets ds else allocated targets ds
  | _ :: ds => allocated targets ds

-- The host returns the effective caller on a query. Releasing the
-- active override clears it, just as a zero setter does. No call is assumed to have the desired arguments.
def truthful (rt : Runtime) (current : Option W) : List Did → Prop
  | [] => True
  | .call f xs _ r :: ds =>
    if f = rt.query then
      r ≠ 0 ∧ (current = none ∨ current = some r) ∧ truthful rt (some r) ds
    else if f = rt.set then
      -- A zero setter clears the override. The effective fallback
      -- may be nonzero, so constrain it at the next query.
      truthful rt (if xs.head? = some 0 then none else xs.head?) ds
    else if f = rt.create then r ≠ 0 ∧ truthful rt current ds
    else if f = rt.release then
      truthful rt (if xs.head? = current then none else current) ds
    else truthful rt current ds
  | _ :: ds => truthful rt current ds

structure Live (l : Layout) (rt : Runtime) (e : Env) (m n : Mem) (ds : List Did) : Prop where
  queries : truthful rt none ds
  steps : Steps (l.keep e m) [] m ds n
  -- The host supplies valid live objects in one Wasm32 address space.
  self : e.reg 0 ≠ 0 ∧ (e.reg 0).toNat + l.child + 4 ≤ 2^32
  requestBytes : e.reg 1 ≠ 0 ∧ (e.reg 1).toNat + 8 ≤ 2^32
  parent : m.word (e.reg 0) &&& mask 4 ≠ 0
  childHeader : m.word (l.base e m) &&& mask 4 ≠ 0
  child : l.base e m ≠ 0 ∧ ∀ k ∈ l.offsets, (l.base e m).toNat + k + 8 ≤ 2^32
  returned : ∀ f xs vs r, Did.call f xs vs r ∈ ds → r.toNat < 2^32
  receipts : ∀ p ∈ allocated rt.alloc ds, p ≠ 0 ∧ p.toNat + 8 ≤ 2^32 ∧ p.toNat % 16 = 0
  header : ∀ p ∈ l.words e m ++ allocated rt.alloc ds, misses p (e.reg 0)
  childFrame : ∀ p ∈ l.words e m ++ allocated rt.alloc ds, misses p (l.base e m)
  input : ∀ p ∈ l.words e m ++ allocated rt.alloc ds, apartW p (e.reg 1)
  link : ∀ p ∈ l.words e m ++ allocated rt.alloc ds, misses p (l.link e)
  separate : ∀ p ∈ l.words e m, ∀ q ∈ l.words e m, p ≠ q → apartW p q
  fresh : ∀ p ∈ allocated rt.alloc ds, ∀ q ∈ l.words e m, apartW p q
  distinct : (allocated rt.alloc ds).Nodup
  apart : ∀ p ∈ allocated rt.alloc ds, ∀ q ∈ allocated rt.alloc ds, p ≠ q → apartW p q


def Fits (l : Layout) (targets : List Int) (e : Env) (m : Mem) (ds : List Did) : Prop :=
  ∀ p k x, Did.store p k x ∈ ds →
    k = 8 ∧ (p ∈ l.words e m ∨ p ∈ allocated targets ds)

variable {l : Layout} {rt : Runtime} {e : Env} {m n : Mem} {ds : List Did}

theorem Live.replay (live : Live l rt e m n ds) : Replay (l.keep e m) m ds n :=
  live.steps.replay

theorem Live.request (live : Live l rt e m n ds) (fits : Fits l rt.alloc e m ds) :
    n.word (e.reg 1) = m.word (e.reg 1) := by
  have each : ∀ q k v, Did.store q k v ∈ ds → k = 8 ∧ apartW q (e.reg 1) := by
    intro q k v h
    obtain ⟨rfl,area⟩ := fits _ _ _ h
    exact ⟨rfl,live.input q (List.mem_append.mpr area)⟩
  apply untouched live.replay (fun _ _ h => h.2.1)
  clear live fits
  induction ds with
  | nil => trivial
  | cons d ds ih =>
    have rest := ih (fun q k v mem => each q k v (List.mem_cons_of_mem d mem))
    cases d with
    | store q k v =>
      have h := each q k v List.mem_cons_self
      exact ⟨h.1,h.2,rest⟩
    | _ => exact rest

theorem Live.arena (live : Live l rt e m n ds) :
    Before (e.reg 0) 4 (m.word (e.reg 0) &&& mask 4) ds :=
  before live.replay (fun _ _ h => h.2.2.1)

theorem Live.header_fixed (live : Live l rt e m n ds) (fits : Fits l rt.alloc e m ds) :
    n.word (e.reg 0) &&& mask 4 = m.word (e.reg 0) &&& mask 4 := by
  apply unchanged live.replay (fun _ _ h => h.2.2.1)
  intro p k v h
  obtain ⟨width,area⟩ := fits p k v h
  exact ⟨width,live.header p (List.mem_append.mpr area)⟩

theorem Live.child_fixed (live : Live l rt e m n ds) (fits : Fits l rt.alloc e m ds) :
    n.word (l.base e m) &&& mask 4 = m.word (l.base e m) &&& mask 4 := by
  apply unchanged live.replay (fun _ _ h => h.2.2.2.1)
  intro p k v h
  obtain ⟨width,area⟩ := fits p k v h
  exact ⟨width,live.childFrame p (List.mem_append.mpr area)⟩

theorem Live.inputs (live : Live l rt e m n ds) :
    Before (l.link e) 4 (m.word (l.link e) &&& mask 4) ds ∧ Before (e.reg 1) 8 (m.word (e.reg 1)) ds := by
  refine ⟨before live.replay (fun _ _ h => h.1), ?_⟩
  rw [← mask_eight (m.word (e.reg 1))]
  apply before live.replay
  intros a b h
  rw [h.2.1]

theorem whole_of_mem {p : W}
    (all : ∀ q k v, Did.store q k v ∈ ds → k = 8 ∧ (q = p ∨ apartW q p)) : Whole p ds := by
  induction ds with
  | nil => trivial
  | cons d tail ih =>
    have rest := ih (fun q k v mem => all q k v (List.mem_cons_of_mem d mem))
    cases d with
    | store q k v =>
      have h := all q k v List.mem_cons_self
      exact ⟨h.1,h.2,rest⟩
    | _ => exact rest

theorem Live.fixed (live : Live l rt e m n ds) (fits : Fits l rt.alloc e m ds) :
    l.base e n = l.base e m := by
  apply Layout.agree
  apply unchanged live.replay (fun _ _ h => h.1)
  intro p k v h
  obtain ⟨width,area⟩ := fits p k v h
  exact ⟨width,live.link p (List.mem_append.mpr area)⟩

theorem Live.words (live : Live l rt e m n ds) (fits : Fits l rt.alloc e m ds)
    (p : W) (mem : p ∈ l.words e m) : Flow p (m.word p) ds (n.word p) := by
  apply flow live.replay (fun _ _ h => h.2.2.2.2 p mem)
  apply whole_of_mem
  intro q k v evt
  obtain ⟨rfl,hq⟩ := fits q k v evt
  by_cases ne : q = p
  · exact ⟨rfl,.inl ne⟩
  refine ⟨rfl,.inr ?_⟩
  rcases hq with old|new
  · exact live.separate q old p mem ne
  · exact live.fresh q new p mem

theorem Live.answer (live : Live l rt e m n ds) (fits : Fits l rt.alloc e m ds)
    (p : W) (mem : p ∈ allocated rt.alloc ds) (store : ∃ x, Did.store p 8 x ∈ ds) :
    Written p (n.word p) ds := by
  apply written (live.steps.initialized p) _ store
  apply whole_of_mem
  intro q k v evt
  obtain ⟨rfl,hq⟩ := fits q k v evt
  by_cases ne : q = p
  · exact ⟨rfl,.inl ne⟩
  refine ⟨rfl,.inr ?_⟩
  rcases hq with old|new
  · exact And.symm (live.fresh p mem q old)
  · exact live.apart q new p mem ne


theorem Live.observations (live : Live l rt e m n ds)
    (fits : Fits l rt.alloc e m ds)
    (initialized : ∀ p ∈ allocated rt.alloc ds, ∃ x, Did.store p 8 x ∈ ds) :
    l.base e n = l.base e m ∧
    (∀ p ∈ l.words e m, Flow p (m.word p) ds (n.word p)) ∧
    (∀ p ∈ allocated rt.alloc ds, Written p (n.word p) ds) ∧
    (∀ p ∈ allocated rt.alloc ds, ∀ q ∈ l.words e m, p ≠ q) ∧
    (allocated rt.alloc ds).Nodup ∧ (∀ q ∈ l.words e m, e.reg 1 ≠ q) := by
  refine ⟨live.fixed fits,live.words fits,fun p mem => live.answer fits p mem (initialized p mem),
    ?_,live.distinct,?_⟩
  case refine_2 =>
    intro q mem same
    have h := (live.input q (List.mem_append_left _ mem)).1
    subst q
    bv_omega
  intro p mem q hit same
  subst q
  have h := (live.fresh p mem p hit).1
  bv_omega

theorem signedZero (x : W) (h : x.toInt = 0) : x = 0 :=
  BitVec.eq_of_toInt_eq (by simpa using h)

end HaleWasm.Trace

namespace HaleWasm.Trace
open HaleTrace hiding W
open HaleWord (W)
-- Follow the effective caller handle, even when it was initially
-- supplied by the runtime's fallback. Only the *first* query before
-- any setter identifies the owner. Track fresh results and initialized
-- words in separate lists so later calls cannot justify earlier stores.
structure History where
  owner : Option W := none
  current : Option W := none
  children : List W := []
  issued : List W := []
  written : List W := []

def initialized (s : History) (p : W) : Prop :=
  p ∈ s.issued ∧ p ∈ s.written

-- The scalar profile does not dereference the request or allocate
-- a receipt. Both profiles must close every nested region and restore
-- the effective caller before returning.
def routed (rt : Runtime) (l : Layout) (e : Env) (m : Mem) (p : Option W) :
    History → List Did → Prop
  | s, [] =>
    (s.owner.isSome ∨ (p = none ∧ l.child = 0)) ∧ s.current = s.owner ∧ s.children = [] ∧
      match p with
      | some q => initialized s q
      | none => s.issued = []
  | s, .store q k _ :: ds =>
    k = 8 ∧ (q ∈ l.words e m ∨ q ∈ s.issued) ∧
    routed rt l e m p {s with written := q :: s.written} ds
  | s, .load q k _ :: ds =>
    ((k = 4 ∧ (q = e.reg 0 ∨ q = l.link e)) ∨
     (k = 8 ∧ ((p.isSome ∧ q = e.reg 1) ∨ q ∈ l.words e m ∨ initialized s q))) ∧
    routed rt l e m p s ds
  | s, .call f args passed r :: ds =>
    passed = [] ∧
    if f = rt.query then
      args = [] ∧ (s.current = none ∨ s.current = some r) ∧ routed rt l e m p
        {s with owner := s.owner.or (some r), current := s.current.or (some r)} ds
    else if f = rt.set then
      ∃ a, args = [a] ∧ s.owner.isSome ∧ (some a = s.owner ∨ a ∈ s.children) ∧
           routed rt l e m p {s with current := some a} ds
    else if f = rt.create then
      args = [m.word (e.reg 0) &&& mask 4] ∧
      routed rt l e m p {s with children := r :: s.children} ds
    else if f = rt.release then
      ∃ a tail, args = [a] ∧ s.children = a :: tail ∧
        routed rt l e m p {s with children := tail} ds
    else if f = rt.contains then
      (∃ caller q, s.owner = some caller ∧ args = [caller,q] ∧ initialized s q) ∧
      routed rt l e m p s ds
    else
      f ∈ rt.alloc ∧ (∃ caller, s.owner = some caller ∧ args = [caller,8,16]) ∧
      routed rt l e m p {s with issued := r :: s.issued} ds

end HaleWasm.Trace
