namespace HaleRetry

/-- Immediate repetition of a serialized method with the same request.
The first call's post-state is the second call's pre-state. Either call
may issue a different reply. No intervening operation is quantified. -/
def idempotent {State Request Reply : Type} (step : State → Request → State × Reply) : Prop :=
  ∀ s x, (step (step s x).1 x).1 = (step s x).1

/-- Two complete observations of the same serialized call. The state
encoding is recoverable. The reply map is explicit even when the two
interfaces use different representations of a single word. -/
structure Agrees {S T A R O : Type} (pack : S → T) (unpack : T → S) (reply : R → O)
    (run : S → A → S × R) (spec : T → A → T × O) : Prop where
  restore : ∀ s, unpack (pack s) = s
  repack : ∀ t, pack (unpack t) = t
  step : ∀ s a, (pack (run s a).1, reply (run s a).2) = spec (pack s) a

theorem Agrees.repetition {S T A R O : Type} {pack : S → T} {unpack : T → S}
    {reply : R → O} {run : S → A → S × R} {spec : T → A → T × O}
    (same : Agrees pack unpack reply run spec) (stable : idempotent spec) :
    idempotent run := by
  intro s a
  have state (u : S) : pack (run u a).1 = (spec (pack u) a).1 :=
    congrArg Prod.fst (same.step u a)
  have post : pack (run (run s a).1 a).1 = pack (run s a).1 := by
    rw [state, state, stable]
  simpa only [same.restore] using congrArg unpack post

theorem Agrees.observation {S T A R O : Type} {pack : S → T} {unpack : T → S}
    {reply : R → O} {run : S → A → S × R} {spec : T → A → T × O}
    (same : Agrees pack unpack reply run spec) (t : T) (x : A) :
    ((run (unpack t) x).1, reply (run (unpack t) x).2) =
      (unpack (spec t x).1, (spec t x).2) := by
  have h := same.step (unpack t) x
  rw [same.repack] at h
  rw [← h, same.restore]
variable {State Request Reply Error : Type}

/-- Admission precedes the storage operation. An explicit refusal
returns the old state and its error. Success runs the entire update. -/
def guarded (reject : State → Request → Option Error)
    (commit : State → Request → State × Reply) (s : State) (x : Request) :
    State × Except Error Reply :=
  match reject s x with
  | some e => (s, .error e)
  | none => ((commit s x).1, .ok (commit s x).2)

theorem guarded_rejection (reject : State → Request → Option Error)
    (commit : State → Request → State × Reply) (s : State) (x : Request)
    (refused : reject s x ≠ none) : (guarded reject commit s x).1 = s := by
  cases h : reject s x with
  | none => exact False.elim (refused h)
  | some e => simp [guarded, h]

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
