/- Pure execution before substitution. Each binding adds a fresh slot.
   The original operands, the call target and argument order survive
   in the program. An expression body is a separate observation. -/
namespace HaleIR

inductive Program : Nat → Type where
  | result {n : Nat} (x : Expr n .word) : Program n
  | save {n : Nat} (x : Expr n .word) (next : Program (n + 1)) : Program n
  | call {n k : Nat} (fn : Fn) (body : Program k) (args : Fin k → Expr n .word)
      (next : Program (n + 1)) : Program n
  | branch {n : Nat} (test : Expr n .flag) (yes no : Program n) : Program n

namespace Program

def extend {n : Nat} {A : Type} (s : Fin n → A) (x : A) (i : Fin (n + 1)) : A :=
  if h : i.val < n then s ⟨i.val, h⟩ else x

def run : {n : Nat} → Program n → Inputs n → BitVec 64
  | _, .result x, ρ => eval ρ x
  | _, .save x next, ρ => run next (extend ρ (eval ρ x))
  | _, .call _ body args next, ρ =>
      run next (extend ρ (run body (fun i => eval ρ (args i))))
  | _, .branch p y z, ρ => if (eval ρ p : Bool) then run y ρ else run z ρ

def project : {n : Nat} → Program n → Expr n .word
  | _, .result x => x
  | _, .save x next => subst (extend Expr.arg x) (project next)
  | _, .call _ body args next =>
      subst (extend Expr.arg (subst args (project body))) (project next)
  | _, .branch p y z => .choose p (project y) (project z)

theorem eval_extend {n : Nat} (ρ : Inputs n) (x : Expr n .word) :
    (fun i => eval ρ (extend Expr.arg x i)) = extend ρ (eval ρ x) := by
  funext i
  simp only [extend]
  split <;> rfl

/-- A simulation for every program, independent of how its final
expression was discovered. Both call arguments and returns are
evaluated in their own environments. -/
theorem correct {n : Nat} (code : Program n) (ρ : Inputs n) :
    eval ρ (project code) = run code ρ := by
  induction code with
  | result => rfl
  | save x next ih => rw [project, eval_subst, eval_extend, ih, run]
  | call f body args next inner outer =>
    rw [project, eval_subst, eval_extend, eval_subst, inner, outer, run]
  | branch p y z hy hz => simp only [project, eval, run, hy, hz]

end Program

/-- A concrete routine and a proposed observation of the same entry. -/
structure Routine (n : Nat) where
  fn : Fn
  code : Program n

def Projects {n : Nat} (impl : Routine n) (b : Body n) : Prop :=
  impl.fn = b.fn ∧ SameWord (Program.run impl.code) (fun ρ => eval ρ b.code)

theorem Projects.checked {n : Nat} {impl : Routine n} {b : Body n}
    (id : impl.fn = b.fn) (same : Program.project impl.code = b.code) : Projects impl b :=
  ⟨id, fun ρ _ => by rw [← same]; exact (Program.correct impl.code ρ).symm⟩

/-- A comparison of the actual routines needs evidence for both
projections and the exact result relation on the two bodies. -/
theorem Projects.transfer {n : Nat} {a b : Routine n} {x y : Body n}
    (ha : Projects a x) (hb : Projects b y)
    (agree : ∀ ρ, eval ρ x.code = eval ρ y.code) :
    SameWord (Program.run a.code) (Program.run b.code) :=
  fun ρ h => (ha.2 ρ h).trans ((agree ρ).trans (hb.2 ρ h).symm)

end HaleIR
