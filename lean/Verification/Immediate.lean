namespace HaleRetry

/-- Immediate repetition of a serialized method with the same request.
The first call's post-state is the second call's pre-state. Either call
may issue a different reply. No intervening operation is quantified. -/
def idempotent {State Request Reply : Type} (step : State → Request → State × Reply) : Prop :=
  ∀ s x, (step (step s x).1 x).1 = (step s x).1

end HaleRetry
