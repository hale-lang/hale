import Language.Boundary

namespace HaleCore.Retry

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

-- Committing an overwrite can change a journal on each attempt.
private def logged : Boundary (Nat × Nat) Nat Nat := {
  observe := Prod.fst
  committed := fun f s x t => f = 3 ∧ t = (x, s.2 + 1) }

private theorem logged_put : Implements logged 3 put := by
  intro s x t step
  rw [step.2]
  rfl

example : AfterCommit logged 3 := logged_put.retries (by intros; rfl)
example : Retries logged 3 42 (42,1) (42,9) :=
  .next (t := (42,8)) (.inr rfl) (.next (.inl ⟨rfl, rfl⟩) (.done _))

-- Without a known first commit a retry can change the observed state.
example : Retries logged 3 42 (0,1) (42,2) ∧ logged.observe (0,1) ≠ logged.observe (42,2) :=
  ⟨.next (.inl ⟨rfl, rfl⟩) (.done _), by decide⟩

-- An increment does not supply the repetition law.
example : ¬ AfterCommit mixed 1 := by
  intro h
  have wrong : (2 : Nat) = 1 := h 0 1 1 2 (by simp [mixed])
    (.next (.inl (by simp [mixed])) (.done _))
  contradiction

-- A different parent would prepare a different request on the retry.
example : ¬ (logged.child 5 3 Nat.add).committed 5 (1,0,0) 2 (2,3,1) :=
  fun h => (by decide : (2 : Nat) ≠ 1) h.2.1

end HaleCore.Retry
