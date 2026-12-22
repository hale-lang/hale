import Language.Boundary

/-! Observable attempts of a serialized service. The client sees loss
without learning which side of the update it happened on. The observer
selects the effects of the operation, independently of its call path. -/
namespace HaleCore.Retry

inductive Notice (Reply : Type) where
  | answer (value : Reply)
  | lost
  | refused

abbrev Action (S I R E : Type) := S → I → S → Notice R → List E → Prop

variable {P S T U I X R V E : Type}

abbrev Attempt (Store Event : Type) (_ : S → I → S × R) := Action Store I R Event

def Notice.map (f : R → V) : Notice R → Notice V
  | .answer r => .answer (f r)
  | .lost => .lost
  | .refused => .refused

/-- Every reported attempt must be an allowed action. In particular
this inclusion does not assert progress or existence of an answer. -/
def Simulates (observe : T → S) (run : Action T I R E) (spec : Action S I R E) : Prop :=
  ∀ s x t reply events, run s x t reply events →
    spec (observe s) x (observe t) reply events

theorem Simulates.compose {a : Action U I R E} {b : Action T I R E} {c : Action S I R E}
    {first : U → T} {second : T → S} (ab : Simulates first a b)
    (bc : Simulates second b c) : Simulates (second ∘ first) a c :=
  fun s x t r e h => bc _ _ _ _ _ (ab s x t r e h)

/-- A refusal prevents execution. Loss may hide a completed invocation
or one which never ran. An application-level error is an answer and
appears in the reply type itself. -/
def allowedWith (step : S → I → S × R) (emit stopped : S → I → List E) : Action S I R E :=
  fun s x t reply events =>
    (t = (step s x).1 ∧ (reply = .answer (step s x).2 ∨ reply = .lost) ∧ events = emit s x) ∨
    (t = s ∧ (reply = .refused ∨ reply = .lost) ∧ events = stopped s x)

/-- The observer can require a silent refusal. -/
def allowed (step : S → I → S × R) (emit : S → I → List E) : Action S I R E :=
  allowedWith step emit (fun _ _ => [])

/-- A completed operation can have a read-only admission outcome before
any physical commit. This requires evidence of the specific rejection
and an unchanged observation. A pre-execution refusal has a separate
ordered trace. Loss can obscure either case. -/
def ReportsWith (b : Boundary T I S) (f : Fn) (run : Action T I R E)
    (step : S → I → S × R) (emit stopped : S → I → List E) (reject : S → I → Prop) : Prop :=
  ∀ s x t reply events, run s x t reply events →
    ((b.committed f s x t ∨ (reject (b.observe s) x ∧ b.observe t = b.observe s)) ∧
      (reply = .answer (step (b.observe s) x).2 ∨ reply = .lost) ∧
      events = emit (b.observe s) x) ∨
    (b.observe t = b.observe s ∧ (reply = .refused ∨ reply = .lost) ∧
      events = stopped (b.observe s) x)

def Reports (b : Boundary T I S) (f : Fn) (run : Action T I R E)
    (step : S → I → S × R) (emit : S → I → List E) : Prop :=
  ReportsWith b f run step emit (fun _ _ => []) (fun _ _ => False)

theorem Implements.reportsWith {b : Boundary T I S} {f : Fn} {run : Action T I R E}
    {step : S → I → S × R} {emit stopped : S → I → List E} {reject : S → I → Prop}
    (state : Implements b f step) (info : ReportsWith b f run step emit stopped reject)
    (kept : ∀ s x, reject s x → (step s x).1 = s) :
    Simulates b.observe run (allowedWith step emit stopped) := by
  intro s x t r e h
  rcases info s x t r e h with ⟨commit | ⟨denied, same⟩, rest⟩ | skipped
  · exact .inl ⟨state _ _ _ commit, rest⟩
  · exact .inl ⟨same.trans (kept _ _ denied).symm, rest⟩
  · exact .inr skipped

theorem Implements.reports {b : Boundary T I S} {f : Fn} {run : Action T I R E}
    {step : S → I → S × R} {emit : S → I → List E}
    (state : Implements b f step) (info : Reports b f run step emit) :
    Simulates b.observe run (allowed step emit) :=
  state.reportsWith info (fun _ _ h => False.elim h)

/-- A child invocation leaves its enclosing frame untouched. A lost
reply cannot be converted to an answer by a pure result adapter. -/
def Action.child (run : Action T I R E) (prepare : P → X → I) (respond : P → X → R → V) :
    Action (P × T) X V E :=
  fun s x t reply events => t.1 = s.1 ∧ ∃ r,
    run s.2 (prepare s.1 x) t.2 r events ∧ reply = r.map (respond s.1 x)

def Action.localCall (run : Action T I R E) (prepare : X → I) (respond : X → R → V) :
    Action T X V E :=
  fun s x t reply events => ∃ r, run s (prepare x) t r events ∧ reply = r.map (respond x)

theorem Simulates.child {obs : T → S} {run : Action T I R E}
    {step : S → I → S × R} {emit stopped : S → I → List E}
    (h : Simulates obs run (allowedWith step emit stopped))
    (prepare : P → X → I) (respond : P → X → R → V) :
    Simulates (fun s => (s.1, obs s.2)) (Action.child run prepare respond)
      (allowedWith (fun s x => throughChild prepare step (fun p => respond p x) s x)
        (fun s x => emit s.2 (prepare s.1 x)) (fun s x => stopped s.2 (prepare s.1 x))) := by
  rintro s x t _ events ⟨frame, r, call, rfl⟩
  rcases h _ _ _ _ _ call with ⟨after, rfl | rfl, e⟩ | ⟨after, rfl | rfl, e⟩
  · exact .inl ⟨Prod.ext frame after, .inl rfl, e⟩
  · exact .inl ⟨Prod.ext frame after, .inr rfl, e⟩
  · exact .inr ⟨Prod.ext frame after, .inl rfl, e⟩
  · exact .inr ⟨Prod.ext frame after, .inr rfl, e⟩

theorem Simulates.localCall {obs : T → S} {run : Action T I R E}
    {step : S → I → S × R} {emit stopped : S → I → List E}
    (h : Simulates obs run (allowedWith step emit stopped))
    (prepare : X → I) (respond : X → R → V) :
    Simulates obs (Action.localCall run prepare respond)
      (allowedWith (fun s x => throughSelf prepare step (respond x) s x)
        (fun s x => emit s (prepare x)) (fun s x => stopped s (prepare x))) := by
  rintro s x t _ events ⟨r, call, rfl⟩
  rcases h _ _ _ _ _ call with ⟨after, rfl | rfl, e⟩ | ⟨after, rfl | rfl, e⟩
  · exact .inl ⟨after, .inl rfl, e⟩
  · exact .inl ⟨after, .inr rfl, e⟩
  · exact .inr ⟨after, .inl rfl, e⟩
  · exact .inr ⟨after, .inr rfl, e⟩

/-- Transfer attempts to a different representation of the same state.
The two event functions are pulled back along the inverse map. The
notice, including a possible failure, is kept exactly. -/
theorem Simulates.reindex {Store T S I R E : Type}
    {obs : Store → T} {run : Action Store I R E} {step : T → I → T × R}
    {emit stopped : T → I → List E} {pack : S → T} {unpack : T → S}
    {view : S → I → S × R}
    (h : Simulates obs run (allowedWith step emit stopped))
    (inverse : ∀ t, pack (unpack t) = t)
    (agree : ∀ t x, view (unpack t) x = (unpack (step t x).1, (step t x).2)) :
    Simulates (unpack ∘ obs) run (allowedWith view (emit ∘ pack) (stopped ∘ pack)) := by
  intro s x t r e called
  simp only [allowedWith, Function.comp_apply, agree, inverse]
  rcases h _ _ _ _ _ called with ⟨state, reply, events⟩ | ⟨state, reply, events⟩
  · exact .inl ⟨congrArg unpack state, reply, events⟩
  · exact .inr ⟨congrArg unpack state, reply, events⟩

/-- One entry per step in client order. Ordinary attempts use
`Notice R`. Private steps require a separate absence of notice. -/
inductive History {N : Type} (run : S → I → S → N → List E → Prop) (x : I) (s : S) :
    List (N × List E) → S → Prop
  | start : History run x s [] s
  | next {log t u r events} : History run x s log t → run t x u r events →
      History run x s (log ++ [(r, events)]) u

theorem Simulates.history {obs : T → S} {run : Action T I R E} {spec : Action S I R E}
    (h : Simulates obs run spec) {x : I} {s t log}
    (path : History run x s log t) : History spec x (obs s) log (obs t) := by
  induction path with
  | start => exact .start
  | next _ call ih => exact .next ih (h _ _ _ _ _ call)

/-- A completed invocation records the actual reply, including a typed
application failure. The observer is a function of the input and outcome,
not a claim about any external event source. -/
def completed (invoke : S → I → Option (S × R)) (emit : S → I → S → R → List E) :
    Action S I R E :=
  fun s x t note events => ∃ r, invoke s x = some (t, r) ∧
    note = .answer r ∧ events = emit s x t r

def outcome (step : S → I → S × R) (emit : S → I → S → R → List E)
    (s : S) (x : I) : Notice R × List E :=
  (.answer (step s x).2, emit s x (step s x).1 (step s x).2)

/-- Exact histories of deterministic calls. Every finite length occurs.
After the first call, the same state and request produce the same retry
reply. The first reply can be different. -/
def Invocations (invoke : S → I → Option (S × R)) (step : S → I → S × R) : Prop :=
  ∀ {Event : Type} (emit : S → I → S → R → List Event) x s log t,
    History (completed invoke emit) x s log t ↔
      (t = s ∧ log = []) ∨
      ∃ n, t = (step s x).1 ∧
        log = outcome step emit s x :: List.replicate n (outcome step emit (step s x).1 x)

theorem invocations {invoke : S → I → Option (S × R)} {step : S → I → S × R}
    (total : ∀ s x, invoke s x = some (step s x))
    (stable : ∀ s x, (step (step s x).1 x).1 = (step s x).1) : Invocations invoke step := by
  intro Event emit x s log t
  have once (u : S) : completed invoke emit u x (step u x).1
      (outcome step emit u x).1 (outcome step emit u x).2 :=
    ⟨(step u x).2, total u x, rfl, rfl⟩
  constructor
  · intro path
    induction path with
    | start => exact .inl ⟨rfl, rfl⟩
    | @next log v w note events _ call ih =>
      rcases call with ⟨r, result, rfl, rfl⟩
      rw [total] at result
      have state : w = (step v x).1 := congrArg Prod.fst (Option.some.inj result).symm
      have reply : r = (step v x).2 := congrArg Prod.snd (Option.some.inj result).symm
      subst w r
      rcases ih with ⟨rfl, rfl⟩ | ⟨n, rfl, rfl⟩
      · exact .inr ⟨0, rfl, rfl⟩
      · exact .inr ⟨n + 1, stable s x, by rw [List.replicate_succ']; rfl⟩
  · rintro (⟨rfl, rfl⟩ | ⟨n, rfl, rfl⟩)
    · exact .start
    induction n with
    | zero => exact .next (log := []) .start (once s)
    | succ n ih =>
      have again := once (step s x).1
      rw [stable] at again
      rw [List.replicate_succ', ← List.cons_append]
      exact .next ih again

/-- Two concrete calls witnessing a change on immediate repetition.
A different reply alone is insufficient. -/
def ChangesOnRetry (invoke : S → I → Option (S × R)) (s : S) (x : I) : Prop :=
  ∃ t r u q, invoke s x = some (t, r) ∧ invoke t x = some (u, q) ∧ u ≠ t

theorem changesOnRetry {invoke : S → I → Option (S × R)} {step : S → I → S × R}
    (total : ∀ s x, invoke s x = some (step s x))
    (s : S) (x : I) (different : (step (step s x).1 x).1 ≠ (step s x).1) :
    ChangesOnRetry invoke s x :=
  ⟨_, _, _, _, total s x, total _ x, different⟩

/-- The empty execution and a series of refusals leave the observation
unchanged. An answer guarantees the single-step state. Loss alone leaves
both possibilities open. -/
def Classified (step : S → I → S × R) (x : I) (s : S)
    (log : List (Notice R × List E)) (t : S) : Prop :=
  (t = s ∧ ∀ a ∈ log, a.1 = .refused ∨ a.1 = .lost) ∨
  (t = (step s x).1 ∧ ∃ a ∈ log, a.1 ≠ .refused)

theorem History.classify {step : S → I → S × R} {emit stopped : S → I → List E}
    (stable : ∀ s x, (step (step s x).1 x).1 = (step s x).1) {x : I} {s t log}
    (path : History (allowedWith step emit stopped) x s log t) : Classified step x s log t := by
  induction path with
  | start => exact .inl ⟨rfl, by simp⟩
  | @next log t u r events _ call ih =>
    rcases call with ⟨rfl, executed, _⟩ | ⟨rfl, skipped, _⟩
    · refine .inr ⟨?_, (r, events), by simp, ?_⟩
      · rcases ih with ⟨rfl, _⟩ | ⟨rfl, _⟩
        · rfl
        · exact stable s x
      · rcases executed with rfl | rfl <;> simp
    · rcases ih with ⟨same, silent⟩ | ⟨same, a, seen, ok⟩
      · refine .inl ⟨same, ?_⟩
        intro a member
        rcases List.mem_append.mp member with old | new
        · exact silent a old
        · rw [List.mem_singleton.mp new]
          exact skipped
      · exact .inr ⟨same, a, List.mem_append_left _ seen, ok⟩

def ServiceWith (obs : T → S) (run : Action T I R E) (step : S → I → S × R)
    (emit stopped : S → I → List E) : Prop :=
  ∀ x s log t, History run x s log t →
    History (allowedWith step emit stopped) x (obs s) log (obs t) ∧ Classified step x (obs s) log (obs t)

def Service (obs : T → S) (run : Action T I R E) (step : S → I → S × R)
    (emit : S → I → List E) : Prop :=
  ServiceWith obs run step emit (fun _ _ => [])

theorem Simulates.service {obs : T → S} {run : Action T I R E} {step : S → I → S × R}
    {emit stopped : S → I → List E} (h : Simulates obs run (allowedWith step emit stopped))
    (stable : ∀ s x, (step (step s x).1 x).1 = (step s x).1) :
    ServiceWith obs run step emit stopped :=
  fun _ _ _ _ path => ⟨h.history path, (h.history path).classify stable⟩

end HaleCore.Retry
