import Language.Attempt

/-! Each concrete step has either a client notice or no notice.
A lost reply is a client notice. The latter case is private only
if the state observation and the entire selected trace are preserved. -/
namespace HaleCore.Retry

variable {S T I R E P N : Type}

abbrev Internal (T I E : Type) := T → I → T → List E → Prop

def steps (run : T → I → T → N → List E → Prop) (inner : Internal T I E)
    (s : T) (x : I) (t : T) (note : Option N) (events : List E) : Prop :=
  match note with
  | some n => run s x t n events
  | none => inner s x t events

/-- All visible transitions use the same state projection as the
intervening steps. No internal event may escape this projection. -/
def Silent (obs : T → S) (inner : Internal T I E) : Prop :=
  ∀ s x t events, inner s x t events → obs t = obs s ∧ events = []

theorem Silent.map {obs : T → S} {inner : Internal T I E}
    (quiet : Silent obs inner) (f : S → P) : Silent (f ∘ obs) inner := by
  intro s x t events h
  have q := quiet s x t events h
  exact ⟨congrArg f q.1, q.2⟩

def visible (trail : List (Option N × List E)) : List (N × List E) :=
  trail.filterMap fun entry => entry.1.map fun n => (n, entry.2)

/-- A single abstract run, with a shared intermediate state at every
join. Erasing internal steps preserves the concatenated ordered events
as well as each visible notice and its own list of events. -/
private theorem liftPath {obs : T → S} {run : T → I → T → N → List E → Prop}
    {spec : S → I → S → N → List E → Prop} {inner : Internal T I E}
    (h : ∀ s x t n events, run s x t n events → spec (obs s) x (obs t) n events)
    (quiet : Silent obs inner)
    {x : I} {s t trail} (path : History (steps run inner) x s trail t) :
    History spec x (obs s) (visible trail) (obs t) ∧
    (visible trail).flatMap Prod.snd = trail.flatMap Prod.snd := by
  induction path with
  | start => exact ⟨.start, rfl⟩
  | @next log t u n events _ call ih =>
    cases n with
    | none =>
      obtain ⟨same, empty⟩ := quiet t x u events call
      rw [same, empty]
      simpa [visible, List.filterMap_append] using ih
    | some n =>
      have next := History.next ih.1 (h t x u n events call)
      constructor
      · simpa [visible, List.filterMap_append] using next
      · have ordered := ih.2
        simp [visible] at ordered
        simp [visible, List.filterMap_append, ordered]

theorem Simulates.explain {obs : T → S} {run : Action T I R E} {spec : Action S I R E}
    {inner : Internal T I E} (h : Simulates obs run spec) (quiet : Silent obs inner)
    {x : I} {s t trail} (path : History (steps run inner) x s trail t) :
    History spec x (obs s) (visible trail) (obs t) ∧
    (visible trail).flatMap Prod.snd = trail.flatMap Prod.snd :=
  liftPath h quiet path

/-- Record the post-state even on loss and refusal. This is an
observation of that transition, never a new application event. -/
def withState (obs : T → S) (run : Action T I R E)
    (s : T) (x : I) (t : T) (row : Notice R × S) (events : List E) : Prop :=
  run s x t row.1 events ∧ row.2 = obs t

/-- Recording states does not require a stronger runtime assumption.
Each row uses the actual post-state of the same concrete path. -/
theorem History.record {run : Action T I R E} {inner : Internal T I E}
    {x : I} {s t trail} (path : History (steps run inner) x s trail t) (obs : T → S) :
    ∃ log, History (steps (withState obs run) inner) x s log t ∧
      log.map (fun e => (e.1.map Prod.fst, e.2)) = trail := by
  induction path with
  | start => exact ⟨[], .start, rfl⟩
  | @next log t u n events _ call ih =>
    obtain ⟨prior, earlier, same⟩ := ih
    cases n with
    | none =>
      exact ⟨_, .next (r := none) (events := events) earlier call, by simp [same]⟩
    | some n =>
      exact ⟨_, .next (r := some (n, obs u)) (events := events) earlier ⟨call, rfl⟩,
        by simp [same]⟩

structure PrivateService (obs : T → S) (run : Action T I R E) (inner : Internal T I E)
    (step : S → I → S × R) (emit stopped : S → I → List E) : Prop where
  attempts : ∀ x s trail t, History (steps run inner) x s trail t →
    History (allowedWith step emit stopped) x (obs s) (visible trail) (obs t) ∧
    Classified step x (obs s) (visible trail) (obs t) ∧
    (visible trail).flatMap Prod.snd = trail.flatMap Prod.snd
  record : ∀ x s trail t, History (steps run inner) x s trail t →
    ∃ log, History (steps (withState obs run) inner) x s log t ∧
      log.map (fun e => (e.1.map Prod.fst, e.2)) = trail
  states : ∀ x s trail t, History (steps (withState obs run) inner) x s trail t →
    History (withState id (allowedWith step emit stopped)) x (obs s) (visible trail) (obs t)

theorem Simulates.privateService {obs : T → S} {run : Action T I R E}
    {inner : Internal T I E} {step : S → I → S × R} {emit stopped : S → I → List E}
    (h : Simulates obs run (allowedWith step emit stopped)) (quiet : Silent obs inner)
    (stable : ∀ s x, (step (step s x).1 x).1 = (step s x).1) :
    PrivateService obs run inner step emit stopped := by
  constructor
  · intro x s trail t path
    obtain ⟨execution, ordered⟩ := h.explain quiet path
    exact ⟨execution, execution.classify stable, ordered⟩
  · exact fun _ _ _ _ path => path.record obs
  · intro x s trail t path
    refine (liftPath (spec := withState id (allowedWith step emit stopped)) ?_ quiet path).1
    exact fun u i v n events call => ⟨h u i v n.1 events call.1, call.2⟩

/-- A model of completed calls with possible acknowledgement loss.
The private journal can be any type. Its contents never enter the
method signature or the observation supplied by the author. -/
def delivery (invoke : S → I → Option (S × R)) (emit : S → I → List E) :
    Action (S × P) I R E :=
  fun s x t note events => t.2 = s.2 ∧ ∃ r,
    invoke s.1 x = some (t.1, r) ∧ (note = .answer r ∨ note = .lost) ∧ events = emit s.1 x

def journal : Internal (S × P) I E :=
  fun s _ t events => t.1 = s.1 ∧ events = []

theorem journal_silent : Silent Prod.fst (journal : Internal (S × P) I E) :=
  fun _ _ _ _ h => h

theorem delivered {invoke : S → I → Option (S × R)} {step : S → I → S × R}
    (total : ∀ s x, invoke s x = some (step s x)) (emit stopped : S → I → List E) :
    Simulates Prod.fst (delivery invoke emit : Action (S × P) I R E)
      (allowedWith step emit stopped) := by
  rintro s x t note events ⟨_, r, call, reply, ordered⟩
  rw [total] at call
  unfold allowedWith
  rw [Option.some.inj call]
  exact .inl ⟨rfl, reply, ordered⟩

/-- An executed first write, a private journal change, and an answered
retry. The concrete and abstract histories use the same first result as
the retry's input state. Neither drops the loss from the visible log. -/
def LostRetry (invoke : S → I → Option (S × R)) (step : S → I → S × R)
    (receipt : S → I → R) : Prop :=
  ∀ {Journal Event : Type} (emit stopped : S → I → List Event) (s : S) (x : I) (a b : Journal),
    let t := (step s x).1
    History (steps (delivery invoke emit) journal) x (s, a)
      [(some .lost, emit s x), (none, []), (some (.answer (receipt s x)), emit t x)] (t, b) ∧
    History (allowedWith step emit stopped) x s
      [(.lost, emit s x), (.answer (receipt s x), emit t x)] t

theorem lostRetry {invoke : S → I → Option (S × R)} {step : S → I → S × R}
    (total : ∀ s x, invoke s x = some (step s x))
    (stable : ∀ s x, (step (step s x).1 x).1 = (step s x).1) :
    LostRetry invoke step (fun s x => (step (step s x).1 x).2) := by
  intro Journal Event emit stopped s x a b
  let t := (step s x).1
  have first : History (steps (delivery invoke emit) journal) x (s, a)
      [(some .lost, emit s x)] (t, a) :=
    .next (log := []) .start ⟨rfl, _, total s x, .inr rfl, rfl⟩
  have hidden : History (steps (delivery invoke emit) journal) x (s, a)
      [(some .lost, emit s x), (none, [])] (t, b) :=
    .next first ⟨rfl, rfl⟩
  have second : invoke t x = some (t, (step t x).2) := by
    rw [total]
    exact congrArg some (Prod.ext (stable s x) rfl)
  have path : History (steps (delivery invoke emit) journal) x (s, a)
      [(some .lost, emit s x), (none, []), (some (.answer (step t x).2), emit t x)] (t, b) :=
    .next hidden ⟨rfl, _, second, .inl rfl, rfl⟩
  exact ⟨path, ((delivered total emit stopped).explain journal_silent path).1⟩

end HaleCore.Retry
