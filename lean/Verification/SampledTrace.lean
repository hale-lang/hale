/- Ordered observations of a sampled command. The tape supplies an answer
   only on a successful draw. A driver first sees a request, then either
   refuses with an error and post-state, or accepts the resulting event.
   A refusal commits no event and execution stops at that request. -/
namespace HaleIR.Sampling.Host

inductive Request where
  | draw (bound : Nat)
  | line (text : String)
  deriving DecidableEq, Repr

inductive Event where
  | draw (bound value : Nat)
  | line (text : String)
  deriving DecidableEq, Repr

def Event.request : Event → Request
  | .draw b _ => .draw b
  | .line x => .line x

def Event.written : Event → Option String
  | .draw _ _ => none
  | .line x => some x

structure Outcome (σ ε : Type) where
  completed : List Event
  state : σ
  failure : Option (Request × ε)
  deriving DecidableEq, Repr

abbrev Driver (σ ε : Type) := σ → Request → Except (ε × σ) (Event → σ)

variable {σ ε : Type} {k : Nat}

def prepend (xs : List Event) (r : Outcome σ ε) : Outcome σ ε :=
  {r with completed := xs ++ r.completed}

def run (h : Driver σ ε) (s : σ) : List Event → Outcome σ ε
  | [] => ⟨[], s, none⟩
  | x :: xs => match h s x.request with
    | .error (e,q) => ⟨[], q, some (x.request, e)⟩
    | .ok next => prepend [x] (run h (next x) xs)

/-- Successful transitions over a prefix, with all intermediate states. -/
inductive Commits (h : Driver σ ε) : σ → List Event → σ → Prop where
  | done (s) : Commits h s [] s
  | step {s x xs q next} : h s x.request = .ok next → Commits h (next x) xs q →
      Commits h s (x :: xs) q

/-- Independently specified outcomes. The first failed request is outside
    the completed prefix. No later call can contribute to the post-state. -/
inductive Observed (h : Driver σ ε) (s : σ) : List Event → Outcome σ ε → Prop where
  | success {xs q} : Commits h s xs q → Observed h s xs ⟨xs, q, none⟩
  | stopped {xs x ys p q e} : Commits h s xs p → h p x.request = .error (e,q) →
      Observed h s (xs ++ x :: ys) ⟨xs, q, some (x.request,e)⟩

variable {h : Driver σ ε} {s p q : σ} {xs ys : List Event} {x : Event} {e : ε}

theorem continue_run (ok : Commits h s xs p) (rest : List Event) :
    run h s (xs ++ rest) = prepend xs (run h p rest) := by
  induction ok with
  | done => rfl
  | step head _ ih => rw [List.cons_append, run, head]; simp only [ih]; rfl

theorem stop (ok : Commits h s xs p) (refusal : h p x.request = .error (e,q)) :
    run h s (xs ++ x :: ys) = ⟨xs, q, some (x.request,e)⟩ := by
  rw [continue_run ok, run, refusal]
  simp [prepend]

theorem observed (h : Driver σ ε) (s : σ) (plan : List Event) :
    Observed h s plan (run h s plan) := by
  induction plan generalizing s with
  | nil => exact .success (.done s)
  | cons a tail ih =>
    rw [run]
    cases response : h s a.request with
    | error pair =>
      obtain ⟨err,post⟩ := pair
      exact .stopped (x := a) (ys := tail) (.done s) response
    | ok next =>
      change Observed h s (a :: tail) (prepend [a] (run h (next a) tail))
      have more := ih (next a)
      generalize run h (next a) tail = result at more ⊢
      cases more with
      | success ok => exact .success (.step response ok)
      | stopped ok refused => exact .stopped (.step response ok) refused

theorem correct (r : Outcome σ ε) : run h s xs = r ↔ Observed h s xs r := by
  constructor
  · rintro rfl
    exact observed _ _ _
  · intro ok
    cases ok with
    | success path =>
      have complete := continue_run path []
      simpa [prepend, run] using complete
    | stopped path refused => exact stop path refused

/-- Operation order of the projected command, using its actual update. -/
def schedule (d : Sweep k) (t : Tape) : List Event :=
  d.prefixLines.map Event.line ++ d.rows.flatMap fun p =>
    (t p).map (Event.draw d.domain) ++ [.line (toString (d.pixel p (t p)))]

/-- The required observation takes a header, ordered positions, bound and
    specified signal. It has no reference to a loop body or state layout. -/
def expected (header : List String) (points : List Position) (bound : Nat)
    (signalAt : Position → Nat → BitVec 64) (t : Tape) : List Event :=
  header.map Event.line ++ points.flatMap fun p =>
    (t p).map (Event.draw bound) ++ [.line (toString (amount (signalAt p) (t p)))]

variable {d : Sweep k} {spec : Body k} {t : Tape}

def plan (d : Sweep k) (spec : Body k) (t : Tape) :=
  expected d.prefixLines d.rows d.domain (d.source spec) t

theorem aligned (model : Rendered d spec) (ok : d.valid t) :
    schedule d t = plan d spec t := by
  unfold schedule plan expected
  apply congrArg (_ ++ ·)
  rw [List.flatMap_def, List.flatMap_def]
  apply congrArg List.flatten
  apply List.map_congr_left
  intro p hp
  rw [model.pixel p (t p) (ok p hp).1]

theorem lines (d : Sweep k) (t : Tape) :
    (schedule d t).filterMap Event.written = d.output t := by
  unfold schedule Sweep.output Sweep.lines
  rw [List.filterMap_append]
  congr 1
  · induction d.prefixLines with
    | nil => rfl
    | cons x xs ih => exact congrArg (x :: ·) ih
  · induction d.rows with
    | nil => rfl
    | cons p ps ih =>
      have draws : ((t p).map (Event.draw d.domain)).filterMap Event.written = [] := by
        induction t p with
        | nil => rfl
        | cons _ _ eq => exact eq
      rw [List.flatMap_cons, List.filterMap_append, ih, List.filterMap_append, draws]
      rfl

theorem count (ok : d.valid t) :
    (schedule d t).length = d.prefixLines.length + d.rows.length * (d.draws + 1) := by
  unfold schedule
  rw [List.length_append, List.length_map]
  apply congrArg (_ + ·)
  unfold Sweep.valid at ok
  generalize d.rows = ps at ok ⊢
  induction ps with
  | nil => simp
  | cons p ps ih =>
    have len := (ok p (by simp)).1
    have tail := ih (fun a ha => ok a (by simp [ha]))
    rw [List.flatMap_cons, List.length_append, tail, List.length_append, List.length_map,
      len, List.length_cons, List.length_cons, List.length_nil, Nat.succ_mul]
    omega

private theorem interleave {ps : List Position} {a b : Position → String}
    (dom : Nat) (t : Tape) (same : ps.map a = ps.map b) :
    (ps.flatMap fun p => (t p).map (Event.draw dom) ++ [.line (a p)]) =
      ps.flatMap fun p => (t p).map (Event.draw dom) ++ [.line (b p)] := by
  induction ps with
  | nil => rfl
  | cons p ps ih =>
    have pair := List.cons.inj same
    rw [List.flatMap_cons, List.flatMap_cons, pair.1, ih pair.2]

/-- Compare commands without identifying their argument lists, update
    functions or proofs. Agreement on writes alone is insufficient. -/
structure Equivalent {m : Nat} (a : Sweep k) (b : Sweep m) : Prop where
  accepted : ∀ t, a.valid t ↔ b.valid t
  effects : ∀ {σ ε : Type} (h : Driver σ ε) s t, a.valid t →
    run h s (schedule a t) = run h s (schedule b t)

theorem equivalent {m : Nat} {b : Sweep m}
    (header : d.prefixLines = b.prefixLines) (points : d.rows = b.rows)
    (requests : d.draws = b.draws) (domain : d.domain = b.domain)
    (writes : ∀ t, d.valid t → d.output t = b.output t) : Equivalent d b := by
  constructor
  · intro t
    unfold Sweep.valid
    rw [points, requests, domain]
  intro σ ε h s t valid
  have same := writes t valid
  unfold Sweep.output Sweep.lines at same
  rw [header, points] at same
  unfold schedule
  rw [header, points, domain, interleave _ t (List.append_cancel_left same)]

structure Certified (d : Sweep k) (spec : Body k) : Prop where
  aligned : ∀ t, d.valid t → schedule d t = plan d spec t
  lines : ∀ t, (schedule d t).filterMap Event.written = d.output t
  count : ∀ t, d.valid t →
    (schedule d t).length = d.prefixLines.length + d.rows.length * (d.draws + 1)
  outcomes : ∀ {σ ε : Type} {h : Driver σ ε} {s t r}, d.valid t →
    (run h s (schedule d t) = r ↔ Observed h s (plan d spec t) r)
  failure : ∀ {σ ε : Type} {h : Driver σ ε} {s t before x after p q e},
    d.valid t → plan d spec t = before ++ x :: after →
    Commits h s before p → h p x.request = .error (e,q) →
    run h s (schedule d t) = ⟨before, q, some (x.request,e)⟩
  substitute : ∀ {m : Nat} {b : Sweep m}, d.prefixLines = b.prefixLines →
    d.rows = b.rows → d.draws = b.draws → d.domain = b.domain →
    (∀ t, d.valid t → d.output t = b.output t) → Equivalent d b

theorem certified (model : Rendered d spec) : Certified d spec := by
  refine ⟨fun _ => aligned model, lines d, fun _ => count, ?_, ?_, equivalent⟩
  · intro σ ε h s t r valid
    rw [aligned model valid]
    exact correct r
  · intro σ ε h s t before x after p q e valid atCall path refusal
    rw [aligned model valid, atCall]
    exact stop path refusal

end HaleIR.Sampling.Host
