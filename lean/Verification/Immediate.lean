namespace HaleRetry

/-- Immediate repetition of a serialized method with the same request.
The first call's post-state is the second call's pre-state. Either call
may issue a different reply. No intervening operation is quantified. -/
def idempotent {State Request Reply : Type} (step : State → Request → State × Reply) : Prop :=
  ∀ s x, (step (step s x).1 x).1 = (step s x).1

variable {State Request Reply Error : Type}

/-- Admission precedes the storage operation. An explicit refusal
returns the old state and its error. Success runs the entire update. -/
def guarded (reject : State → Request → Option Error)
    (commit : State → Request → State × Reply) (s : State) (x : Request) :
    State × Except Error Reply :=
  match reject s x with
  | some e => (s, .error e)
  | none => ((commit s x).1, .ok (commit s x).2)

def errorsPreserve (step : State → Request → State × Except Error Reply) : Prop :=
  ∀ s x e, (step s x).2 = .error e → (step s x).1 = s

theorem guarded_errors (reject : State → Request → Option Error)
    (commit : State → Request → State × Reply) :
    errorsPreserve (guarded reject commit) := by
  intro s x e
  cases h : reject s x <;> simp [guarded, h]

/-- The first rejection repeats. After a success a second rejection
preserves the first post-state, and a second success uses repetition
of the update. No stability of reply or admission is required. -/
theorem guarded_repeat (reject : State → Request → Option Error)
    {commit : State → Request → State × Reply}
    (h : ∀ s x, reject s x = none → reject (commit s x).1 x = none →
      (commit (commit s x).1 x).1 = (commit s x).1) :
    idempotent (guarded reject commit) := by
  intro s x
  cases first : reject s x with
  | some e => simp [guarded, first]
  | none =>
    cases second : reject (commit s x).1 x with
    | some e => simp [guarded, first, second]
    | none => simp [guarded, first, second, h s x first second]

end HaleRetry
