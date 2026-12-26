/- Pure execution of typed structural expressions. Requests identify
a resolved routine together with its fully evaluated arguments. A frame
passes a value to its continuation before the next evaluation starts. -/
namespace HaleIR.Structural

inductive Code (Req : Type → Type) : Type → Type 1 where
  | ret {A : Type} (a : A) : Code Req A
  | call {A : Type} (r : Req A) : Code Req A
  | bind {A B : Type} (code : Code Req A) (k : A → Code Req B) : Code Req B
  | guard {A : Type} (p : Prop) (yes no : Code Req A) : Code Req A

variable {Req : Type → Type}
abbrev Bodies (Req : Type → Type) := (A : Type) → Req A → Code Req A

/-- Finite call-by-value evaluation. A derivation requires a result
from every actual call. Only the chosen branch needs to execute. -/
inductive Runs (body : Bodies Req) : {A : Type} → Code Req A → A → Prop where
  | ret {A} (v : A) : Runs body (.ret v) v
  | invoke {A} {r : Req A} {v : A} (step : Runs body (body A r) v) :
      Runs body (.call r) v
  | bind {A B} {c : Code Req A} {k : A → Code Req B} {x y}
      (first : Runs body c x) (next : Runs body (k x) y) :
      Runs body (.bind c k) y
  | yes {A} {p : Prop} {a b : Code Req A} {v}
      (test : p) (run : Runs body a v) : Runs body (.guard p a b) v
  | no {A} {p : Prop} {a b : Code Req A} {v}
      (test : ¬ p) (run : Runs body b v) : Runs body (.guard p a b) v

/-- Evaluating the expression reaches this call. A later part of an
    expression is reached only with the value the earlier part has. -/
inductive Makes (body : Bodies Req) : {A : Type} → Code Req A → (Σ A : Type, Req A) → Prop where
  | call {A} (r : Req A) : Makes body (.call r) ⟨A,r⟩
  | inside {A} {r : Req A} {q} (m : Makes body (body A r) q) : Makes body (.call r) q
  | first {A B} {c : Code Req A} {k : A → Code Req B} {q} (m : Makes body c q) :
      Makes body (.bind c k) q
  | next {A B} {c : Code Req A} {k : A → Code Req B} {x q}
      (run : Runs body c x) (m : Makes body (k x) q) : Makes body (.bind c k) q
  | yes {A} {p : Prop} {a b : Code Req A} {q} (test : p) (m : Makes body a q) :
      Makes body (.guard p a b) q
  | no {A} {p : Prop} {a b : Code Req A} {q} (test : ¬ p) (m : Makes body b q) :
      Makes body (.guard p a b) q

variable {body : Bodies Req} {A : Type}

theorem Runs.select {p : Prop} [Decidable p] {a b : Code Req A} {v w : A}
    (left : Runs body a v) (right : Runs body b w) :
    Runs body (.guard p a b) (if p then v else w) := by
  split
  · exact .yes ‹_› left
  · exact .no ‹_› right

theorem Runs.unique {c : Code Req A} {a b : A} (h : Runs body c a) (k : Runs body c b) :
    a = b := by
  induction h with
  | ret => cases k; rfl
  | invoke _ ih => cases k with | invoke k => exact ih k
  | bind _ _ ih next =>
    cases k with
    | bind first second =>
      have same := ih first
      subst_vars
      exact next second
  | yes eq _ ih =>
    cases k with
    | yes _ h => exact ih h
    | no ne _ => exact False.elim (ne eq)
  | no ne _ ih =>
    cases k with
    | yes eq _ => exact False.elim (ne eq)
    | no _ h => exact ih h

/-- The model value exists as an execution result and is unique. -/
def Projects (body : Bodies Req) (r : Req A) (v : A) : Prop :=
  ∀ x, Runs body (.call r) x ↔ x = v

theorem Runs.projects {r : Req A} {v : A} (h : Runs body (.call r) v) :
    Projects body r v := by
  intro x
  exact ⟨fun e => e.unique h, fun eq => eq.symm ▸ h⟩

/-- Substitute one total call for another only with explicit equality
of their observed returns. The two calls can use different programs. -/
theorem Projects.substitute {Other : Type → Type} {other : Bodies Other}
    {r : Req A} {s : Other A} {a b : A}
    (impl : Projects body r a) (spec : Projects other s b) (equal : a = b) (x : A) :
    Runs body (.call r) x ↔ Runs other (.call s) x := by
  rw [impl x, spec x, equal]

/-- A one-valued indicator suffices for equality. A zero indicator
makes no claim about the two results. In particular, an incompatible
constructor can be ignored only on a proved unreachable path. -/
def Certified (x y : A) (ok : BitVec 64) : Prop := ok = 1#64 → x = y

namespace Certified

theorem proven {x y : BitVec 64} (h : x = y) : Certified x y 1#64 := fun _ => h

theorem join {x y z : BitVec 64} (apart : x &&& y = 0#64) (merge : x ||| y = z) :
    x + y = z := (BitVec.add_eq_or_of_and_eq_zero x y apart).trans merge

theorem complement {x y z : BitVec 64} (sub : x &&& z = x) (flip : x ^^^ z = y) :
    x + y = z := by
  rw [← flip]
  apply join
  all_goals
    apply BitVec.eq_of_getLsbD_eq
    intro i _
    have h := congrArg (fun (v : BitVec 64) => v.getLsbD i) sub
    simp only [BitVec.getLsbD_and, BitVec.getLsbD_or, BitVec.getLsbD_xor, BitVec.getLsbD_zero] at *
    cases hx : x.getLsbD i <;> cases hz : z.getLsbD i <;> simp_all

theorem same (x : A) : Certified x x 1#64 := fun _ => rfl

theorem skip (x y : A) : Certified x y 0#64 := by
  intro impossible
  contradiction

theorem words (x y : BitVec 64) :
    Certified x y (if x = y then 1#64 else 0#64) := by
  unfold Certified
  split <;> simp_all

theorem left {p : Prop} [Decidable p] {x y z : A} {a b : BitVec 64}
    (t : Certified x z a) (f : Certified y z b) :
    Certified (if p then x else y) z (if p then a else b) := by
  by_cases h : p
  · simpa [h] using t
  · simpa [h] using f

theorem right {p : Prop} [Decidable p] {x y z : A} {a b : BitVec 64}
    (t : Certified z x a) (f : Certified z y b) :
    Certified z (if p then x else y) (if p then a else b) := by
  by_cases h : p
  · simpa [h] using t
  · simpa [h] using f

-- A common predicate may depend on data outside the finite word
-- observation. Both subproofs must hold, irrespective of its value.
theorem shared {p : Prop} [Decidable p] {x y z w : A} {a b : BitVec 64}
    (t : Certified x z a) (f : Certified y w b) :
    Certified (if p then x else y) (if p then z else w)
      (if a = 1#64 then b else 0#64) := by
  intro h
  split at h
  · rw [t ‹a = 1#64›, f h]
  · contradiction

theorem aligned {p q : Prop} [Decidable p] [Decidable q] {x y z w : A} {a b : BitVec 64}
    (agree : p ↔ q) (t : Certified x z a) (f : Certified y w b) :
    Certified (if p then x else y) (if q then z else w)
      (if a = 1#64 then b else 0#64) := by
  intro valid
  split at valid
  · rw [t ‹a = 1#64›, f valid]
    by_cases h : p
    · simp [h, agree.mp h]
    · simp [h, mt agree.mpr h]
  · contradiction

theorem app {B : Type} {f g : A → B} {x y : A} {a b : BitVec 64}
    (hf : Certified f g a) (hx : Certified x y b) :
    Certified (f x) (g y) (if a = 1#64 then b else 0#64) := by
  unfold Certified
  split
  · intro hb
    exact congr (hf ‹_›) (hx hb)
  · intro impossible
    contradiction

theorem checked {x y : A} {a : BitVec 64} (one : a = 1#64) (proof : Certified x y a) :
    x = y := proof one

end Certified

/-- A producer preserves a reader's state for any residual count that
fits. The explicit upper bound is on the natural size of the prefix.
Composition passes the previous residual to each successive step. -/
structure Advances {B : Type} (read : A → BitVec 64 → B)
    (before after : A) (count : BitVec 64) (limit : Nat) : Prop where
  size : count.toNat ≤ limit
  run (k : BitVec 64) : k.toNat + limit < 2^64 →
    read after (k + count) = read before k

namespace Advances

variable {B : Type} {read : A → BitVec 64 → B}
  {x y z : A} {n m : BitVec 64} {b c : Nat}

theorem stop (read : A → BitVec 64 → B) (x : A) :
    Advances read x x 0#64 0 where
  size := by decide
  run k _ := by rw [BitVec.add_zero]

theorem single (read : A → BitVec 64 → B) (x y : A)
    (step : ∀ k : BitVec 64, k + 1#64 ≠ 0#64 → read y (k + 1#64) = read x k) :
    Advances read x y 1#64 1 where
  size := by decide
  run k room := by
    apply step
    intro bad
    have eq := congrArg BitVec.toNat bad
    rw [BitVec.toNat_add] at eq
    change (k.toNat + 1) % 2^64 = 0 at eq
    rw [Nat.mod_eq_of_lt room] at eq
    omega

theorem chain (left : Advances read x y n b) (right : Advances read y z m c) :
    Advances read x z (n + m) (b + c) where
  size := by
    rw [BitVec.toNat_add]
    exact Nat.le_trans (Nat.mod_le _ _) (Nat.add_le_add left.size right.size)
  run k room := by
    have le : (k + n).toNat ≤ k.toNat + b := by
      rw [BitVec.toNat_add]
      exact Nat.le_trans (Nat.mod_le _ _) (Nat.add_le_add_left left.size _)
    rw [← BitVec.add_assoc, right.run (k + n) (by omega), left.run k (by omega)]

theorem widen (h : Advances read x y n b) (limit : Nat) (le : b ≤ limit) :
    Advances read x y n limit where
  size := Nat.le_trans h.size le
  run k room := h.run k (by omega)

theorem complete (h : Advances read x y n b) (small : b < 2^64) :
    read y n = read x 0#64 := by
  simpa only [BitVec.zero_add] using h.run 0#64 (by simpa using small)

end Advances

/-- The builder's result consists of the exact same constructor applied
a bounded number of times to the original suffix. No reader is involved.
Even if an intermediate bound is large, the final theorem requires that
the natural number of steps fits in the counter word. -/
structure Builds (push : A → A) (before after : A) (count : BitVec 64) (limit : Nat) : Prop where
  size : count.toNat ≤ limit
  result : limit < 2^64 → after = Nat.repeat push count.toNat before

namespace Builds

variable {push : A → A} {x y z : A} {n m : BitVec 64} {b c : Nat}

theorem stop (push : A → A) (x : A) : Builds push x x 0#64 0 where
  size := by decide
  result _ := rfl

theorem single (push : A → A) (x : A) : Builds push x (push x) 1#64 1 where
  size := by decide
  result _ := rfl

private theorem append (push : A → A) (x : A) (i j : Nat) :
    Nat.repeat push (i + j) x = Nat.repeat push j (Nat.repeat push i x) := by
  induction j with
  | zero => rfl
  | succ j ih => rw [Nat.add_succ, Nat.repeat.eq_2, Nat.repeat.eq_2, ih]

theorem chain (left : Builds push x y n b) (right : Builds push y z m c) :
    Builds push x z (n + m) (b + c) where
  size := by
    rw [BitVec.toNat_add]
    exact Nat.le_trans (Nat.mod_le _ _) (Nat.add_le_add left.size right.size)
  result small := by
    have fit := Nat.lt_of_le_of_lt (Nat.add_le_add left.size right.size) small
    rw [right.result (by omega), left.result (by omega), BitVec.toNat_add,
      Nat.mod_eq_of_lt fit, append]

theorem widen (h : Builds push x y n b) (limit : Nat) (le : b ≤ limit) :
    Builds push x y n limit where
  size := Nat.le_trans h.size le
  result small := h.result (Nat.lt_of_le_of_lt le small)

theorem complete (h : Builds push x y n b) (small : b < 2^64) (count : n = m) :
    y = Nat.repeat push m.toNat x := by
  rw [← count]
  exact h.result small

/-- Consumption is a consequence of the builder equation and the
one-step reader law on arbitrary suffixes. The same builder equation
can instead be applied to a different consumer. -/
theorem consume {B : Type} (push : A → A) (read : A → BitVec 64 → B)
    (x : A) (n : BitVec 64)
    (step : ∀ y k, k + 1#64 ≠ 0#64 → read (push y) (k + 1#64) = read y k) :
    read (Nat.repeat push n.toNat x) n = read x 0#64 := by
  have loop (i : Nat) : Advances read x (Nat.repeat push i x) (.ofNat 64 i) i := by
    induction i with
    | zero => exact Advances.stop read x
    | succ i ih =>
      rw [Nat.repeat, BitVec.ofNat_add]
      exact ih.chain (Advances.single read _ _ (step _))
  have h := loop n.toNat
  rw [BitVec.ofNat_toNat, BitVec.setWidth_eq] at h
  exact h.complete n.isLt

end Builds

/-- An exact bit expression and an upper bound on its set of positions. -/
def Packed (x y m : BitVec 64) : Prop := x = y ∧ y &&& m = y

namespace Packed
variable {x y m a b n : BitVec 64}

theorem low (x m : BitVec 64) : Packed (x &&& m) (x &&& m) m :=
  ⟨rfl, by rw [BitVec.and_assoc, BitVec.and_self]⟩

theorem scale (k : Nat) (p : Packed x y m) :
    Packed (x * BitVec.twoPow 64 k) (y <<< k) (m <<< k) := by
  exact ⟨by rw [p.1, BitVec.mul_twoPow_eq_shiftLeft],
    by rw [← BitVec.shiftLeft_and_distrib, p.2]⟩

theorem sum (p : Packed x y m) (q : Packed a b n) (h : m &&& n = 0#64) :
    Packed (x + a) (y ||| b) (m ||| n) := by
  have apart : y &&& b = 0#64 := by
    calc
      _ = (y &&& m) &&& (n &&& b) := by rw [BitVec.and_comm n, p.2, q.2]
      _ = _ := by rw [BitVec.and_assoc, ← BitVec.and_assoc m, h]; simp
  refine ⟨by rw [p.1, q.1, BitVec.add_eq_or_of_and_eq_zero y b apart], ?_⟩
  apply BitVec.eq_of_getLsbD_eq
  intro i _
  have u := congrArg (fun (v : BitVec 64) => v.getLsbD i) p.2
  have v := congrArg (fun (v : BitVec 64) => v.getLsbD i) q.2
  simp only [BitVec.getLsbD_and, BitVec.getLsbD_or] at *
  cases hy : y.getLsbD i <;> cases hb : b.getLsbD i <;> simp_all

theorem value (p : Packed x y m) : x = y := p.1

end Packed
end HaleIR.Structural
