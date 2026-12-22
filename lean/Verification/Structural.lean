/- Pure execution of typed structural expressions. Requests identify
a resolved routine together with its fully evaluated arguments. A frame
passes a value to its continuation before the next evaluation starts. -/
namespace HaleIR.Structural

inductive Code (Req : Type → Type) : Type → Type 1 where
  | ret {A : Type} (a : A) : Code Req A
  | call {A : Type} (r : Req A) : Code Req A
  | bind {A B : Type} (code : Code Req A) (k : A → Code Req B) : Code Req B
  | guard {A : Type} (x y : BitVec 64) (yes no : Code Req A) : Code Req A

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
  | yes {A} {x y : BitVec 64} {a b : Code Req A} {v}
      (eq : x = y) (run : Runs body a v) : Runs body (.guard x y a b) v
  | no {A} {x y : BitVec 64} {a b : Code Req A} {v}
      (ne : x ≠ y) (run : Runs body b v) : Runs body (.guard x y a b) v

variable {body : Bodies Req} {A : Type}

theorem Runs.select {x y : BitVec 64} {a b : Code Req A} {v w : A}
    (left : Runs body a v) (right : Runs body b w) :
    Runs body (.guard x y a b) (if x = y then v else w) := by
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

end HaleIR.Structural
