import Language.Private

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

-- Refusal, rejection and loss have different observable meanings.
private def issued (s x : Nat) : List Nat := [s, x]

example : allowed put issued 2 4 4 (.answer 2) [2, 4] := .inl ⟨rfl, .inl rfl, rfl⟩
example : allowed put issued 2 4 2 .lost [] := .inr ⟨rfl, .inr rfl, rfl⟩
example : allowed put issued 2 4 4 .lost [2, 4] := .inl ⟨rfl, .inr rfl, rfl⟩

-- Equal post-states cannot justify a changed reply or different effects.
example : ¬ allowed put issued 2 4 4 (.answer 4) [2, 4] := by simp [allowed, allowedWith, put]
example : ¬ allowed put issued 2 4 4 (.answer 2) [4, 2] := by simp [allowed, allowedWith, put, issued]
example : ¬ allowed put issued 2 4 4 .refused [] := by simp [allowed, allowedWith, put]
example : ¬ allowed put issued 2 4 7 .lost [] := by simp [allowed, allowedWith, put]

-- A pre-execution failure can be externally visible. It must leave
-- the observed receiver alone and produce precisely the stated trace.
private def unavailable (_ x : Nat) : List Nat := [0, x]
example : allowedWith put issued unavailable 2 4 2 .refused [0,4] :=
  .inr ⟨rfl, .inl rfl, rfl⟩
example : ¬ allowedWith put issued unavailable 2 4 2 .refused [] := by
  simp [allowedWith, unavailable]
example : ¬ allowedWith put issued unavailable 2 4 4 .refused [0,4] := by
  simp [allowedWith, unavailable]
example : ¬ allowedWith put issued unavailable 2 4 2 .lost [4,0] := by
  simp [allowedWith, unavailable, issued]

-- An early typed rejection can return an answer without any committed
-- write. Neither a fabricated rejection nor a state change qualifies.
private def closed : Boundary Nat Nat Nat :=
  ⟨id, fun _ _ _ _ => False⟩
private def reject (s x : Nat) : Nat × Except Nat Nat := (s, .error x)
private def denied (delta : Nat) : Action Nat Nat (Except Nat Nat) Nat :=
  fun s x t reply events => t = s + delta ∧ reply = .answer (.error x) ∧ events = issued s x
private theorem refusal : ReportsWith closed 5 (denied 0) reject issued unavailable
    (fun _ _ => True) := by
  rintro s x t r e ⟨rfl,rfl,rfl⟩
  exact .inl ⟨.inr ⟨trivial, rfl⟩, .inl rfl, rfl⟩

example : Simulates closed.observe (denied 0) (allowedWith reject issued unavailable) :=
  Implements.reportsWith (by intro _ _ _ h; exact False.elim h) refusal (by intros; rfl)
example : ¬ ReportsWith closed 5 (denied 1) reject issued unavailable (fun _ _ => True) := by
  intro h
  have step := h 2 4 3 (.answer (.error 4)) [2,4] ⟨rfl,rfl,rfl⟩
  simp [closed] at step
example : ¬ ReportsWith closed 5 (denied 0) reject issued unavailable (fun _ _ => False) := by
  intro h
  have step := h 2 4 2 (.answer (.error 4)) [2,4] ⟨rfl,rfl,rfl⟩
  simp [closed] at step

-- A private step cannot erase a notice, change an observed word,
-- or issue even one event in the selected trace.
example : visible ([(some (.lost : Notice Nat), []), (none, []),
    (some .refused, [4]), (some (.answer 7), [1,2])] : List (_ × List Nat)) =
    [(.lost, []), (.refused, [4]), (.answer 7, [1,2])] := rfl

-- Loss of the reply does not permit changing the observed state
-- attached to that row, even when a later attempt would overwrite it.
example : ¬ withState id (allowed put issued) 2 4 4 (.lost, 2) [2,4] := by
  intro h
  have bad : (2 : Nat) = 4 := h.2
  contradiction

example : ¬ Silent (id : Nat → Nat) (fun s (_ : Nat) t (events : List Nat) =>
    t = s + 1 ∧ events = []) := by
  intro h
  have bad : (1 : Nat) = 0 := (h 0 0 1 [] ⟨rfl,rfl⟩).1
  contradiction

example : ¬ Silent (id : Nat → Nat) (fun s (_ : Nat) t (events : List Nat) =>
    t = s ∧ events = [3]) := by
  intro h
  have bad : [3] = ([] : List Nat) := (h 0 0 0 [3] ⟨rfl,rfl⟩).2
  contradiction

-- Refusal before the operation, acknowledgement loss after it, and
-- an answer on the next execution. The reply changes on repetition.
example : History (allowed put issued) 4 2
    [(.refused, []), (.lost, [2,4]), (.answer 4, [4,4])] 4 := by
  have a : History (allowed put issued) 4 2 [(.refused, [])] 2 :=
    .next (log := []) .start (.inr ⟨rfl, .inl rfl, rfl⟩)
  have b : History (allowed put issued) 4 2 [(.refused, []), (.lost, [2,4])] 4 :=
    .next a (.inl ⟨rfl, .inr rfl, rfl⟩)
  exact .next b (.inl ⟨rfl, .inl rfl, rfl⟩)

end HaleCore.Retry
