import HaleCore.Model

/-! Composition rules for a serialized method. Only state is observed
across immediate retries. A caller can still use both replies. -/
namespace HaleCore.Retry

variable {Parent State Store Request Input Reply Result : Type}

/-- A pure request adapter, one child call, and a pure reply adapter.
All storage except the selected child is framed by the parent. -/
def throughChild (prepare : Parent → Request → Input)
    (step : State → Input → State × Reply) (respond : Parent → Reply → Result)
    (s : Parent × State) (x : Request) : (Parent × State) × Result :=
  let outcome := step s.2 (prepare s.1 x)
  ((s.1, outcome.1), respond s.1 outcome.2)

/-- The child hypothesis is the immediate repetition law on its single
projected step. An unchanged parent supplies the same request again. -/
theorem throughChild_repeat (prepare : Parent → Request → Input)
    {step : State → Input → State × Reply} (respond : Parent → Reply → Result)
    (stable : ∀ s a, (step (step s a).1 a).1 = (step s a).1) :
    let call := throughChild prepare step respond
    ∀ s x, (call (call s x).1 x).1 = (call s x).1 := by
  intro call s x
  simp only [call, throughChild, stable]

/-- The invariant can relate parent fields and child fields. -/
theorem throughChild_preserves (prepare : Parent → Request → Input)
    {step : State → Input → State × Reply} (respond : Parent → Reply → Result)
    (inv : Parent → State → Prop)
    (kept : ∀ p s x, inv p s → inv p (step s (prepare p x)).1)
    (s : Parent × State) (x : Request) (before : inv s.1 s.2) :
    let after := (throughChild prepare step respond s x).1
    after.1 = s.1 ∧ inv after.1 after.2 :=
  ⟨rfl, kept s.1 s.2 x before⟩

/-- The external implementation declares which physical fields are
observable and which events committed. Reply loss is allowed after commit.
A failed operation before commit needs a separate argument. -/
structure Boundary (Store Input State : Type) where
  observe : Store → State
  committed : Fn → Store → Input → Store → Prop

/-- Assumption for one resolved method. Its committed actions implement
the projected logical update. No other method inherits the assumption. -/
def Implements (b : Boundary Store Input State) (f : Fn)
    (step : State → Input → State × Reply) : Prop :=
  ∀ s x t, b.committed f s x t → b.observe t = (step (b.observe s) x).1

/-- A second committed write leaves the first logical result intact.
Hidden physical state, for example a journal, may change. -/
theorem committed_repeat {b : Boundary Store Input State} {f : Fn}
    {step : State → Input → State × Reply} (contract : Implements b f step)
    (stable : ∀ s x, (step (step s x).1 x).1 = (step s x).1)
    {s t u : Store} {x : Input} (one : b.committed f s x t) (two : b.committed f t x u) :
    b.observe u = b.observe t := by
  rw [contract _ _ _ two, contract _ _ _ one, stable]

/-- Composition with the parent's observation also needs evidence that
the store cannot mutate the rest of the parent during either commit. -/
theorem framed_repeat {b : Boundary Store Input State} {f : Fn}
    {step : State → Input → State × Reply} (contract : Implements b f step)
    (stable : ∀ s x, (step (step s x).1 x).1 = (step s x).1)
    (prepare : Parent → Request → Input) (request : Request)
    {s t u : Parent × Store}
    (one : s.1 = t.1 ∧ b.committed f s.2 (prepare s.1 request) t.2)
    (two : t.1 = u.1 ∧ b.committed f t.2 (prepare t.1 request) u.2) :
    (u.1, b.observe u.2) = (t.1, b.observe t.2) := by
  have first := one.2
  rw [one.1] at first
  exact Prod.ext two.1.symm (committed_repeat contract stable first two.2)

-- An overwrite is stable on immediate repetition. Retrying after a
-- different request can erase a newer value.
private def put (old x : Nat) := (x, old)

example : ∀ s x, (put (put s x).1 x).1 = (put s x).1 := by intros; rfl
example : (put (put 0 1).1 1).2 ≠ (put 0 1).2 := by decide
example : (put (put (put 0 1).1 2).1 1).1 ≠ (put (put 0 1).1 2).1 := by decide

-- Agreement on a different method cannot justify the second commit.
private def mixed : Boundary Nat Nat Nat := {
  observe := id
  committed := fun f s x t => if f = 0 then t = x else t = s + x }

example : Implements mixed 0 put := by
  intro s x t commit
  simpa [mixed, put] using commit

example : ¬ Implements mixed 1 put := by
  intro h
  have bad : (2 : Nat) = 1 := h 1 1 2 (by simp [mixed])
  contradiction

end HaleCore.Retry
