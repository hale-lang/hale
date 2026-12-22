/- Framed call semantics shared by language results and emitted packages. -/
namespace HaleCore.Retry

variable {Parent State Request Input Reply Result : Type}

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

/-- An inferred frame invariant over the entire parent projection for one
serialized step, independent of the child result or request. -/
def frames (step : Parent × State → Request → (Parent × State) × Reply) : Prop :=
  ∀ s x, (step s x).1.1 = s.1

/-- A method on the same receiver adapts values without reading or
writing any storage outside the callee. -/
def throughSelf (prepare : Request → Input)
    (step : State → Input → State × Reply) (respond : Reply → Result)
    (s : State) (x : Request) : State × Result :=
  let outcome := step s (prepare x)
  (outcome.1, respond outcome.2)

theorem throughSelf_repeat (prepare : Request → Input)
    {step : State → Input → State × Reply} (respond : Reply → Result)
    (stable : ∀ s a, (step (step s a).1 a).1 = (step s a).1) :
    let call := throughSelf prepare step respond
    ∀ s x, (call (call s x).1 x).1 = (call s x).1 :=
  fun s x => stable s (prepare x)

end HaleCore.Retry
