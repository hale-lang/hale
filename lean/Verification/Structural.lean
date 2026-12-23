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

end HaleIR.Structural
