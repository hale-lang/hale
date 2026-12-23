/- One observed invocation, including its typed rejection path, at a
   single routed receiver. Keys select independent receiver instances.
   They need not coincide with any key stored inside an instance. -/
namespace HaleCore.Retry.Partition

variable {K S I R A V E T : Type}

/-- A bundle of references to the existing invocation, specification,
    observation and failure adapters. No extra method execution. -/
structure Projection (S I R : Type) where
  invoke : S → I → Option (S × R)
  step : S → I → S × R
  reachable : S → Prop
  bounds : S → Prop
  admission : S → I → Option String
  recover : S → I → String → R
  errors : List String

structure Checked (p : Projection S I R) : Prop where
  run : ∀ s x, p.invoke s x = some (p.step s x)
  initial : ∀ s, p.reachable s → p.bounds s
  preserve : ∀ s x, p.reachable s →
    p.reachable (p.step s x).1 ∧ p.bounds (p.step s x).1
  reject : ∀ s x e, p.admission s x = some e →
    e ∈ p.errors ∧ p.invoke s x = some (s, p.recover s x e)
  repeatable : ∀ s x, (p.step (p.step s x).1 x).1 = (p.step s x).1
  loss : LostRetry p.invoke p.step (fun s x => (p.step (p.step s x).1 x).2)

structure Row (K I V : Type) where
  key : K
  input : I
  notice : Notice V

abbrev Schedule (T K I V E : Type) := T → Unit → T → Row K I V → List E → Prop

/-- Each visible attempt executes at the selected key, framing every
    other complete receiver. The result includes the original notice. -/
def routed (cell : Action A I V E) : Schedule (K → A) K I V E :=
  fun s _ t row events =>
    cell (s row.key) row.input (t row.key) row.notice events ∧
    ∀ j, j ≠ row.key → t j = s j

/-- Record all projected receiver values after the very same attempt,
    including refusal or lost acknowledgement. A label is separate from
    application events and supplies no extra storage precondition. -/
def stamp (read : T → K → S) (traffic : Schedule T K I V E)
    (s : T) (i : Unit) (t : T) (entry : Row K I V × (K → S)) (es : List E) :=
  traffic s i t entry.1 es ∧ entry.2 = read t

theorem annotate {traffic : Schedule T K I V E} {inner : Internal T Unit E}
    {s log t} (path : History (steps traffic inner) () s log t) (read : T → K → S) :
    ∃ marked, History (steps (stamp read traffic) inner) () s marked t ∧
      marked.map (fun e => (e.1.map Prod.fst, e.2)) = log := by
  induction path with
  | start => exact ⟨[], .start, rfl⟩
  | @next log t u r es _ call ih =>
    obtain ⟨prior, earlier, same⟩ := ih
    cases r with
    | none =>
      exact ⟨_, .next (r := none) (events := es) earlier call, by simp [same]⟩
    | some n =>
      exact ⟨_, .next (r := some (n, read u)) (events := es) earlier ⟨call, rfl⟩,
        by simp [same]⟩

/-- An actual invocation with the acknowledgement optionally lost.
    The private journal is empty for this execution witness. -/
def issued (p : Projection S I R) (emit : S → I → List E) : Action S I R E :=
  fun s x t n es => delivery p.invoke emit (s, ()) x (t, ()) n es

def put [DecidableEq K] (s : K → S) (k : K) (v : S) : K → S :=
  fun j => if j = k then v else s j

/-- A non-vacuous source execution on independent receivers. The
    unrelated call and both clients' effects remain in global order.
    The retry receipt comes from the first post-state. -/
def Interleaved (p : Projection S I R) : Prop :=
  ∀ {K E : Type} [DecidableEq K] (emit : S → I → List E)
    (s : K → S) (k j : K), k ≠ j → ∀ x y,
    let v := p.step (s k) x
    let w := p.step (s j) y
    let u := put (put s k v.1) j w.1
    History (routed (issued p emit)) () s
      [(⟨k, x, .lost⟩, emit (s k) x),
       (⟨j, y, .answer w.2⟩, emit (s j) y),
       (⟨k, x, .answer (p.step v.1 x).2⟩, emit v.1 x)] u ∧
    u k = v.1 ∧ u j = w.1 ∧ ∀ q, q ≠ k → q ≠ j → u q = s q

theorem Checked.interleaved (ok : Checked p) : Interleaved p := by
  intro K E inst emit s k j ne x y
  let v := p.step (s k) x
  let w := p.step (s j) y
  let t := put s k v.1
  let u := put t j w.1
  have tk : t k = v.1 := by simp [t, put]
  have tj : t j = s j := by simp [t, put, Ne.symm ne]
  have uk : u k = v.1 := by simp [u, put, ne, tk]
  have uj : u j = w.1 := by simp [u, put]
  have first : History (routed (issued p emit)) () s
      [(⟨k, x, .lost⟩, emit (s k) x)] t := by
    apply History.next (log := []) .start
    constructor
    · simp only [tk]
      exact ⟨rfl, _, ok.run _ _, .inr rfl, rfl⟩
    · intro q other
      simp [t, put, other]
  have second : History (routed (issued p emit)) () s
      [(⟨k, x, .lost⟩, emit (s k) x), (⟨j, y, .answer w.2⟩, emit (s j) y)] u := by
    apply History.next first
    constructor
    · simp only [tj, uj]
      exact ⟨rfl, _, ok.run _ _, .inl rfl, rfl⟩
    · intro q other
      simp [u, put, other]
  refine ⟨History.next second ⟨?_, fun _ _ => rfl⟩, uk, uj, ?_⟩
  · change issued p emit (u k) x (u k) (.answer (p.step v.1 x).2) (emit v.1 x)
    rw [uk]
    have retry : p.invoke v.1 x = some (v.1, (p.step v.1 x).2) := by
      rw [ok.run]
      exact congrArg some (Prod.ext (ok.repeatable _ _) rfl)
    exact ⟨rfl, _, retry, .inl rfl, rfl⟩
  · intro q hk hj
    simp [put, hk, hj]

abbrev Cells (_ : Action A I V E) (T K : Type) := T → K → A
abbrev Traffic (_ : Action A I V E) (T K : Type) := Schedule T K I V E

/-- One live session, with an explicit storage action per receiver.
    A private change has no notice, effect or observable cell update. -/
structure Routes (project : A → S) (read : T → K → A) (traffic : Schedule T K I V E)
    (inner : Internal T Unit E) (cell : Action A I V E) : Prop where
  dispatch : ∀ s t r e, traffic s () t r e →
    cell (read s r.key) r.input (read t r.key) r.notice e
  independent : ∀ s t r e, traffic s () t r e →
    ∀ k, k ≠ r.key → project (read t k) = project (read s k)
  quiet : Silent (fun t k => project (read t k)) inner

def focus [DecidableEq K] (key : K) (log : List (Row K I V × List E)) :=
  log.filterMap (fun (r, es) => if r.key = key then some (r.notice, es) else none)

/-- A later different request to the same key may overwrite it. Do not
    remove such a request merely because its key was seen before. -/
def Repeating (key : K) (x : I) (log : List (Row K I V × List E)) : Prop :=
  ∀ row ∈ log, row.1.key = key → row.1.input = x

theorem restrict [DecidableEq K] {cell : Action A I V E} {key : K} {x : I} {s t log}
    (path : History (routed cell) () s log t) (same : Repeating key x log) :
    History cell x (s key) (focus key log) (t key) := by
  induction path with
  | start => exact .start
  | @next log t u row events _ call ih =>
    have earlier := ih (fun a h e => same _ (List.mem_append_left _ h) e)
    have input := same (row, events) (by simp)
    by_cases eq : row.key = key
    · have hit := call.1
      rw [input eq, eq] at hit
      simpa [focus, List.filterMap_append, eq] using History.next earlier hit
    · rw [call.2 key (Ne.symm eq)]
      simpa [focus, List.filterMap_append, eq] using earlier

def reply (p : Projection S I R) (encode : R → V) (s : S) (x : I) :=
  ((p.step s x).1, encode (p.step s x).2)

/-- The application guard, its recovered reply and the storage notice are
    separate observations. A lost notice alone supplies no evidence that
    either execution or refusal occurred. -/
def observed (p : Projection S I R) (encode : R → V)
    (emit stopped : S → I → List E) : Action S I V E :=
  fun s x t n es =>
    (p.reachable s → p.reachable t ∧ p.bounds t) ∧
    ((∃ r, p.invoke s x = some (t, r) ∧ (n = .answer (encode r) ∨ n = .lost) ∧
        es = emit s x ∧
        ∀ e, p.admission s x = some e → e ∈ p.errors ∧ t = s ∧ r = p.recover s x e) ∨
     (t = s ∧ (n = .refused ∨ n = .lost) ∧ es = stopped s x))

variable {p : Projection S I R} {encode : R → V} {emit stopped : S → I → List E}

theorem Checked.observedStep (ok : Checked p) {s x t n es}
    (call : allowedWith (reply p encode) emit stopped s x t n es) :
    observed p encode emit stopped s x t n es := by
  rcases call with ⟨state, note, trace⟩ | ⟨state, note, trace⟩ <;> subst t
  · refine ⟨ok.preserve s x, .inl ⟨_, ok.run s x, note, trace, ?_⟩⟩
    intro e h
    obtain ⟨tag, fail⟩ := ok.reject s x e h
    have same := Option.some.inj ((ok.run s x).symm.trans fail)
    exact ⟨tag, congrArg Prod.fst same, congrArg Prod.snd same⟩
  · exact ⟨fun h => ⟨h, ok.initial s h⟩, .inr ⟨rfl, note, trace⟩⟩

theorem Checked.bounds (ok : Checked p) {s t : K → S} {log}
    (path : History (routed (observed p encode emit stopped)) () s log t) :
    ∀ k, p.reachable (s k) → p.reachable (t k) ∧ p.bounds (t k) := by
  induction path with
  | start => exact fun k h => ⟨h, ok.initial _ h⟩
  | @next log t u row events _ step ih =>
    intro k h
    by_cases eq : k = row.key
    · subst k
      exact step.1.1 (ih _ h).1
    · rw [step.2 _ eq]
      exact ih k h

/-- One consistent global path, preserving the key, request, notice and
    ordered events of every visible attempt. Per-key classification only
    applies when all of that key's attempts have the very same input. -/
structure Session [DecidableEq K] (p : Projection S I R) (encode : R → V)
    (emit stopped : S → I → List E) (read : T → K → S)
    (traffic : Schedule T K I V E) (inner : Internal T Unit E) : Prop where
  faithful : ∀ a b, encode a = encode b → a = b
  observed : ∀ s log t, History (steps traffic inner) () s log t →
    History (routed (observed p encode emit stopped)) () (read s) (visible log) (read t) ∧
    (visible log).flatMap Prod.snd = log.flatMap Prod.snd ∧
    ∀ k, p.reachable (read s k) → p.reachable (read t k) ∧ p.bounds (read t k)
  record : ∀ s log t, History (steps traffic inner) () s log t →
    ∃ marked, History (steps (stamp read traffic) inner) () s marked t ∧
      marked.map (fun e => (e.1.map Prod.fst, e.2)) = log
  states : ∀ s marked t, History (steps (stamp read traffic) inner) () s marked t →
    History (stamp id (routed (HaleCore.Retry.Partition.observed p encode emit stopped))) ()
      (read s) (visible marked) (read t)
  perKey : ∀ s log t, History (steps traffic inner) () s log t →
    ∀ key x, Repeating key x (visible log) →
      History (allowedWith (reply p encode) emit stopped) x (read s key)
        (focus key (visible log)) (read t key) ∧
      Classified (reply p encode) x (read s key) (focus key (visible log)) (read t key)

theorem bind [DecidableEq K] {read : T → K → A} {traffic : Schedule T K I V E}
    {inner : Internal T Unit E} {cell : Action A I V E} {project : A → S}
    (ok : Checked p)
    (store : Simulates project cell (allowedWith (reply p encode) emit stopped))
    (faithful : ∀ a b, encode a = encode b → a = b)
    (routes : Routes project read traffic inner cell) :
    Session p encode emit stopped (fun t k => project (read t k)) traffic inner := by
  let view := fun t k => project (read t k)
  have silent : Silent view inner := routes.quiet
  have run : ∀ s input t r e, traffic s input t r e →
      routed (allowedWith (reply p encode) emit stopped) (view s) input (view t) r e := by
    intro s _ t r e h
    exact ⟨store _ _ _ _ _ (routes.dispatch s t r e h), routes.independent s t r e h⟩
  have observedStep : ∀ a i b r e, traffic a i b r e →
      routed (observed p encode emit stopped) (view a) i (view b) r e := by
    intro a i b r e step
    have called := run a i b r e step
    exact ⟨ok.observedStep called.1, called.2⟩
  refine ⟨faithful, ?_, ?_, ?_, ?_⟩
  · intro s log t h
    obtain ⟨global, ordered⟩ := liftPath observedStep silent h
    exact ⟨global, ordered, ok.bounds global⟩
  · exact fun _ _ _ path => annotate path view
  · intro s log t h
    refine (liftPath (spec := stamp id (routed (observed p encode emit stopped))) ?_ silent h).1
    exact fun a i b r es step => ⟨observedStep a i b r.1 es step.1, step.2⟩
  · intro s log t h key x same
    have path := restrict (liftPath run silent h).1 same
    exact ⟨path, path.classify (step := reply p encode) ok.repeatable⟩

end HaleCore.Retry.Partition
