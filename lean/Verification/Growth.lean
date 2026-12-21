/- Reached on the first request or a miss in the current head. The
   provider may be a per-thread pool, NUMA allocator or system allocator.
   Its contract is stated separately from the new head computation. -/
namespace HaleArena
open HaleMemory

structure Policy where
  fixed : Bool
  standard : Nat
  total : Nat
  limit : Nat

inductive Decision where
  | fixed
  | overLimit
  | request (size : Nat)
  deriving DecidableEq

def capacity (policy : Policy) (n a : Nat) :=
  max (nonzero n + alignment a) policy.standard

def decideGrowth (l : Layout) (policy : Policy) (n a : Nat) : Decision :=
  let need := (nonzero n + alignment a) % 2^l.bits
  let cap := if need > policy.standard then need else policy.standard
  if policy.fixed then .fixed
  else if policy.limit == 0 || (policy.total + cap) % 2^l.bits ≤ policy.limit then
    .request cap
  else .overLimit

def decision (policy : Policy) (n a : Nat) : Decision :=
  let cap := capacity policy n a
  if policy.fixed then .fixed
  else if policy.limit ≠ 0 ∧ policy.limit < policy.total + cap then .overLimit
  else .request cap

theorem budget {l : Layout} {policy : Policy} {n a : Nat}
    (fit : policy.total + capacity policy n a < 2^l.bits) :
    decideGrowth l policy n a = decision policy n a := by
  have small : nonzero n + alignment a < 2^l.bits := by unfold capacity at fit; omega
  have larger : (if nonzero n + alignment a > policy.standard then
      nonzero n + alignment a else policy.standard) = capacity policy n a := by
    unfold capacity; split <;> omega
  unfold decideGrowth decision
  simp only [Nat.mod_eq_of_lt small, larger, Nat.mod_eq_of_lt fit, Bool.or_eq_true,
    beq_iff_eq, decide_eq_true_eq]
  split
  · rfl
  · split <;> split <;> first | rfl | omega

/-- The provider returns a live empty chunk of the requested size.
    Previous spans need not be below the new address. -/
structure Provided (l : Layout) (fresh : Chunk) (requested : Nat) (old : List Span) : Prop where
  live : 0 < fresh.address
  empty : fresh.used = 0
  exactSize : fresh.capacity = requested
  mapped : l.base fresh + fresh.capacity ≤ 2^l.bits
  separate : ∀ b ∈ old, b.disjoint ⟨fresh.address,l.header+fresh.capacity⟩

/-- There is no second capacity check on the grow path. -/
def install (l : Layout) (policy : Policy) (fresh : Chunk) (n a : Nat) :=
  let base := l.base fresh
  let raw := base + fresh.used + alignment a - 1
  let off := ((raw % 2^l.bits) &&& (2^l.bits - alignment a)) - base
  ((base+off) % 2^l.bits, (off+nonzero n) % 2^l.bits, (policy.total+fresh.capacity) % 2^l.bits)

def growthSafe (l : Layout) (policy : Policy) (fresh : Chunk) (old : List Span) (n a : Nat) :=
  let (p,u,total) := install l policy fresh n a
  let span : Span := ⟨p,nonzero n⟩
  p % alignment a = 0 ∧ span.inside ⟨l.base fresh,fresh.capacity⟩ ∧
    span.stop = l.base fresh + u ∧ u ≤ fresh.capacity ∧
    total = policy.total + fresh.capacity ∧ (policy.limit = 0 ∨ total ≤ policy.limit) ∧
    (∀ b ∈ old, b.disjoint span ∧ ∀ m x y, replace (replace m b x) span y =
      replace (replace m span y) b x) ∧
    ∀ tail last, Trace l {fresh with used := u} tail last → old.Pairwise Span.disjoint →
      (old ++ span :: tail).Pairwise Span.disjoint

theorem acquired {l : Layout} {policy : Policy} {fresh : Chunk} {old : List Span} {n a size : Nat}
    (fit : policy.total + capacity policy n a < 2^l.bits)
    (power : ∃ k, alignment a = 2^k)
    (request : decideGrowth l policy n a = .request size)
    (provider : Provided l fresh size old) :
    let actual := install l policy fresh n a
    Valid l fresh n a ∧ (reserve l fresh n a).stop ≤ l.base fresh + fresh.capacity ∧
    bump l fresh n a = some (actual.1,actual.2.1) ∧
    actual.2.2 = policy.total + fresh.capacity ∧ (policy.limit = 0 ∨ actual.2.2 ≤ policy.limit) := by
  rw [budget fit] at request
  unfold decision at request
  simp only at request
  split at request
  · contradiction
  split at request
  · contradiction
  rename_i permitted
  have hs := Decision.request.inj request
  have cap := provider.exactSize.trans hs.symm
  have enough : nonzero n + alignment a ≤ fresh.capacity := by rw [cap]; unfold capacity; omega
  have mapped := provider.mapped
  have empty := provider.empty
  have ok : Valid l fresh n a :=
    ⟨provider.live,by omega,mapped,power,by
      have sizePos : 0 < nonzero n := by unfold nonzero; omega
      have alignPos : 0 < alignment a := by obtain ⟨k,h⟩ := power; rw [h]; exact Nat.two_pow_pos _
      omega⟩
  have g := geometry ok
  have within : (reserve l fresh n a).stop ≤ l.base fresh + fresh.capacity := by
    have sz : (reserve l fresh n a).size = nonzero n := rfl
    unfold Span.stop; omega
  let actual := install l policy fresh n a
  let p := actual.1
  let u := actual.2.1
  let total := actual.2.2
  have step : bump l fresh n a = some (p,u) := by
    have entry := simulates ok
    simp only [ite_eq_left within] at entry
    simp only [bump] at entry ⊢
    split <;> first | rfl | (rename_i miss; rw [ite_eq_right miss] at entry; contradiction)
  have exactTotal : total = policy.total + fresh.capacity :=
    Nat.mod_eq_of_lt (show policy.total + fresh.capacity < 2^l.bits by rw [cap]; exact fit)
  exact ⟨ok,within,step,exactTotal,by change policy.limit = 0 ∨ total ≤ policy.limit; omega⟩

theorem installed {l : Layout} {policy : Policy} {fresh : Chunk} {old : List Span} {n a size : Nat}
    (fit : policy.total + capacity policy n a < 2^l.bits)
    (power : ∃ k, alignment a = 2^k)
    (request : decideGrowth l policy n a = .request size)
    (provider : Provided l fresh size old) :
    growthSafe l policy fresh old n a := by
  let actual := install l policy fresh n a
  let p := actual.1
  let u := actual.2.1
  let total := actual.2.2
  have ⟨ok,_,step,exactTotal,permitted⟩ := acquired fit power request provider
  have ⟨start,aligned,finish,_,used,_⟩ := (safe ok).2 p u step
  change _ ∧ (l.base fresh ≤ p ∧ _) ∧ p + nonzero n = l.base fresh + u ∧ u ≤ fresh.capacity ∧ total = _ ∧ (policy.limit = 0 ∨ total ≤ policy.limit) ∧ _
  have apart : ∀ b ∈ old, ∀ x : Span,
      l.base fresh ≤ x.start → x.stop ≤ l.base fresh + fresh.capacity → b.disjoint x := by
    intro b prior x lo hi
    have d := provider.separate b prior
    simp only [Span.disjoint,Span.stop,Layout.base] at d lo hi ⊢
    omega
  refine ⟨aligned,⟨by omega,?_⟩,finish,used,exactTotal,permitted,?_,?_⟩
  · change p + nonzero n ≤ l.base fresh + fresh.capacity
    omega
  · intro b prior
    have disjoint := apart b prior ⟨p,nonzero n⟩ (by simp; omega)
      (by simp only [Span.stop]; omega)
    exact ⟨disjoint,commute disjoint⟩
  · intro tail last rest previous
    have trace := separated (Trace.cons ok step rest)
    refine List.pairwise_append.mpr ⟨previous,trace.1,?_⟩
    intro b prior x hx
    have ⟨lo,hi⟩ := trace.2 x hx
    exact apart b prior x (by omega) hi

def growth (code : Option Layout) (l : Layout) : Prop :=
  code = some l ∧ ∀ policy n a, policy.total + capacity policy n a < 2^l.bits →
    decideGrowth l policy n a = decision policy n a ∧
    ∀ size fresh old, (∃ k, alignment a = 2^k) →
      decideGrowth l policy n a = .request size → Provided l fresh size old →
      growthSafe l policy fresh old n a

theorem growth_checked {code : Option Layout} {l : Layout} (decoded : code = some l) :
    growth code l :=
  ⟨decoded,fun _ _ _ fit => ⟨budget fit,fun _ _ _ pow req ok => installed fit pow req ok⟩⟩

end HaleArena
