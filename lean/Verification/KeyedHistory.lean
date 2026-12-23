/- A serialized handler has one finite private set of committed keys
   and one stream of publications. Histories and streams are newest
   first. The three selectors come from distinct source operations.
   A refused delivery publishes nothing and never marks a key. -/
namespace HaleHistory.Keyed

structure Rule where
  guard : W → W
  reply : W → W
  insert : W → W

structure State where
  ledger : List W
  replies : List W
  acked : W → Bool

def empty : State := ⟨[], [], fun _ => false⟩

def State.atKey (s : State) (k : W) : Session :=
  ⟨s.ledger.contains k, s.replies.filter (fun x => decide (x = k)), s.acked k⟩

def State.setAck (s : State) (k : W) (value : Bool) : State :=
  {s with acked := fun x => if x = k then value else s.acked x}

def publish (r : Rule) (s : State) (k : W) : State :=
  {s.setAck k false with replies := r.reply k :: s.replies}

def mark (r : Rule) (s : State) (k : W) : State :=
  {s with ledger := s.ledger.insert (r.insert k)}

def step (r : Rule) (s : State) (k : W) : Event → State
  | .deliver => if r.guard k ∈ s.ledger then s else mark r (publish r s k) k
  | .refused | .resume => s
  | .loseAck => s.setAck k false
  | .acknowledge => s.setAck k (s.ledger.contains k)

abbrev History := List (W × Event)

def run (r : Rule) : History → State
  | [] => empty
  | (k, e) :: earlier => step r (run r earlier) k e

def restrict (k : W) : History → List Event
  | [] => []
  | (a, e) :: earlier =>
    if a = k then e :: restrict k earlier else restrict k earlier

def single (k : W) : HaleHistory.Rule := ⟨false, true, true, k⟩

def direct : Rule := ⟨id, id, id⟩

theorem same (s : State) (k : W) (e : Event) :
    (step direct s k e).atKey k = react (single k) (s.atKey k) e := by
  cases e with
  | deliver =>
    by_cases h : k ∈ s.ledger
    · simp [step, direct, h, react, single, State.atKey]
    · simp [step, direct, h, react, single, State.atKey, mark, publish,
        State.setAck]
  | _ => simp [step, react, State.atKey, State.setAck]

theorem other (s : State) (a b : W) (e : Event) (ne : a ≠ b) :
    (step direct s a e).atKey b = s.atKey b := by
  cases e with
  | deliver =>
    by_cases h : a ∈ s.ledger
    · simp [step, direct, h]
    · simp [step, direct, h, State.atKey, mark, publish, State.setAck,
        ne, Ne.symm ne]
  | _ => simp [step, State.atKey, State.setAck, Ne.symm ne]

theorem project (h : History) (k : W) :
    (run direct h).atKey k = session (single k) (restrict k h) := by
  induction h with
  | nil => simp [run, empty, State.atKey, session, single, restrict]
  | cons pair xs ih =>
    obtain ⟨a,e⟩ := pair
    by_cases eq : a = k
    · subst a
      simp only [run, restrict, ite_true, same, ih, session]
    · simp only [run, restrict, ite_eq_right eq, other _ _ _ _ eq, ih]

/-- The global stream records each successful insertion in order.
    No delivery on an already committed key can duplicate a reply. -/
theorem stream (h : History) :
    (run direct h).replies = (run direct h).ledger ∧ (run direct h).ledger.Nodup := by
  induction h with
  | nil => simp [run, empty]
  | cons pair earlier ih =>
    obtain ⟨a,e⟩ := pair
    rw [run]
    generalize run direct earlier = s at *
    cases e with
    | deliver =>
      by_cases hit : a ∈ s.ledger
      · simpa [step, direct, hit] using ih
      · simp [step, direct, hit, mark, publish, State.setAck,
          ih.1, ih.2]
    | _ => exact ih

theorem membership (h : History) (k : W) :
    k ∈ (run direct h).ledger ↔ Event.deliver ∈ restrict k h := by
  induction h with
  | nil => simp [run, empty, restrict]
  | cons pair xs ih =>
    obtain ⟨a,e⟩ := pair
    rw [run, restrict]
    generalize run direct xs = s at *
    by_cases eq : a = k
    · subst a
      cases e with
      | deliver =>
        by_cases hit : k ∈ s.ledger <;> simp [step, direct, hit, mark, publish, State.setAck]
      | _ => simpa [step, State.setAck] using ih
    · rw [ite_eq_right eq]
      cases e with
      | deliver =>
        by_cases hit : a ∈ s.ledger <;>
          simpa [step, direct, hit, mark, publish, State.setAck, Ne.symm eq] using ih
      | _ => exact ih

def Exact (s : Session) (k : W) (events : List Event) : Prop :=
  s.replies = (if Event.deliver ∈ events then [k] else []) ∧
  (s.acked = true → s.replies = [k])

theorem once (h : History) (k : W) : Exact ((run direct h).atKey k) k (restrict k h) := by
  rw [project]
  exact deduplicated k _

/-- A restart replaces the whole receiver, dropping all volatile acknowledgments.
    A publication cut is local to a fresh reply. With a retained but non-atomic
    ledger the reply can survive without its marker. Losing storage can erase
    *all* keys, never the stream already visible to observers. -/
inductive Attempt where
  | live (key : W) (event : Event)
  | restart
  | atPublication (key : W)

def recoverStep (r : Rule) (p : Storage) (s : State) : Attempt → State
  | .live k e => step r s k e
  | .restart => ⟨if p.retains then s.ledger else [], s.replies, fun _ => false⟩
  | .atPublication k =>
    if r.guard k ∈ s.ledger then s
    else
      let visible := publish r s k
      if p.retains then
        if p.atomicCommit then mark r visible k else visible
      else ⟨[], visible.replies, fun _ => false⟩

def recover (r : Rule) (p : Storage) : List Attempt → State
  | [] => empty
  | a :: earlier => recoverStep r p (recover r p earlier) a

def attempts (k : W) : List Attempt → List HaleHistory.Attempt
  | [] => []
  | .live a e :: xs => if a = k then .live e :: attempts k xs else attempts k xs
  | .restart :: xs => .restart :: attempts k xs
  | .atPublication a :: xs =>
    if a = k then .atPublication :: attempts k xs else attempts k xs

/-- Retention alone suffices for projection. A publication cut on a
    different key cannot erase this key's marker under this premise.
    Failed atomicity is still visible in the single-key history. -/
theorem recoveryProject (p : Storage) (kept : p.retains = true) (h : List Attempt) (k : W) :
    (recover direct p h).atKey k = HaleHistory.recovered (single k) p (attempts k h) := by
  induction h with
  | nil => simp [recover, empty, State.atKey, recovered, single, attempts]
  | cons a xs ih =>
    rw [recover]
    cases a with
    | live b e =>
      by_cases eq : b = k
      · subst b
        simp only [recoverStep, attempts, ite_true, same, ih, recovered, HaleHistory.Attempt.event]
      · simp only [recoverStep, attempts, ite_eq_right eq, other _ _ _ _ eq, ih]
    | restart =>
      simp only [recoverStep, attempts, recovered, kept, ite_true, ← ih, HaleHistory.Attempt.event]
      rfl
    | atPublication b =>
      by_cases eq : b = k
      · subst b
        simp only [attempts, ite_true, recovered, ← ih, HaleHistory.Attempt.event]
        generalize recover direct p xs = s
        by_cases hit : k ∈ s.ledger
        · simp [recoverStep, direct, hit, single, State.atKey]
        · cases atomic : p.atomicCommit <;>
            simp [recoverStep, direct, kept, atomic, hit, react, single,
              mark, publish, State.atKey, State.setAck]
      · simp only [attempts, ite_eq_right eq, ← ih]
        generalize recover direct p xs = s
        by_cases hit : b ∈ s.ledger
        · simp [recoverStep, direct, hit]
        · cases atomic : p.atomicCommit <;>
            simp [recoverStep, direct, kept, atomic, hit, mark, publish,
              State.atKey, State.setAck, eq, Ne.symm eq]

def onlyKey (k : W) : HaleHistory.Attempt → Attempt
  | .live e => .live k e
  | .restart => .restart
  | .atPublication => .atPublication k

theorem attempts_single (k : W) (xs : List HaleHistory.Attempt) :
    attempts k (xs.map (onlyKey k)) = xs := by
  induction xs with
  | nil => rfl
  | cons a xs ih => cases a <;> simp [onlyKey, attempts, ih]

def recoveryOnce (r : Rule) (p : Storage) :=
  ∀ h k, Exact ((recover r p h).atKey k) k ((attempts k h).map HaleHistory.Attempt.event)

theorem recovery_iff (p : Storage) :
    recoveryOnce direct p ↔ p.retains = true ∧ p.atomicCommit = true := by
  constructor
  · intro all
    have kept : p.retains = true := by
      cases h : p.retains with
      | true => rfl
      | false =>
        have bad := (all (retryAfterRestart.map (onlyKey 0)) 0).1
        simp [retryAfterRestart, onlyKey, recover, recoverStep, h, step, direct,
          empty, mark, publish, State.setAck, State.atKey, attempts, HaleHistory.Attempt.event] at bad
    apply (HaleHistory.recovery_iff 0 p).mp
    intro xs
    have one := all (xs.map (onlyKey 0)) 0
    rw [recoveryProject p kept, attempts_single] at one
    exact one
  · intro good h k
    rw [recoveryProject p good.1]
    exact (HaleHistory.recovery_iff k p).mpr good _

/-- The operation-level transition, per-key observations and storage
    theorem apply to the very same three projected selectors. -/
structure Checked (r : Rule) : Prop where
  guard : ∀ k, r.guard k = k
  reply : ∀ k, r.reply k = k
  insert : ∀ k, r.insert k = k
  delivery : ∀ s k, step r s k .deliver = if k ∈ s.ledger then s else
    {s.setAck k false with ledger := k :: s.ledger, replies := k :: s.replies}
  same : ∀ s k e, (step r s k e).atKey k = react (single k) (s.atKey k) e
  other : ∀ s a b e, a ≠ b → (step r s a e).atKey b = s.atKey b
  project : ∀ h k, (run r h).atKey k = session (single k) (restrict k h)
  stream : ∀ h, (run r h).replies = (run r h).ledger ∧ (run r h).ledger.Nodup
  membership : ∀ h k, k ∈ (run r h).ledger ↔ Event.deliver ∈ restrict k h
  once : ∀ h k, Exact ((run r h).atKey k) k (restrict k h)
  recoveryProject : ∀ p : Storage, p.retains = true → ∀ h k,
    (recover r p h).atKey k = recovered (single k) p (attempts k h)
  recovery : ∀ p : Storage, recoveryOnce r p ↔ p.retains = true ∧ p.atomicCommit = true

theorem checked (r : Rule) (guard : ∀ k, r.guard k = k) (reply : ∀ k, r.reply k = k)
    (insert : ∀ k, r.insert k = k) : Checked r := by
  have actual : r = direct := by
    have g : r.guard = id := funext guard
    have p : r.reply = id := funext reply
    have i : r.insert = id := funext insert
    cases r
    simp_all [direct]
  subst r
  refine ⟨guard, reply, insert, ?_, same, other, project, stream, membership, once,
    recoveryProject, recovery_iff⟩
  intro s k
  by_cases hit : k ∈ s.ledger <;> simp [step, direct, hit, mark, publish, State.setAck]

/-- A domain stays on a request identifier even when a backend represents
    two unrelated domains with the same integer width. -/
structure Identity (domain : String) where
  bits : W
deriving DecidableEq

variable {d : String}

def forget (h : List (Identity d × Event)) : History :=
  h.map fun (k,e) => (k.bits,e)

def events (k : Identity d) : List (Identity d × Event) → List Event
  | [] => []
  | (a,e) :: earlier =>
    if a = k then e :: events k earlier else events k earlier

theorem bits_eq (a b : Identity d) : a.bits = b.bits ↔ a = b := by
  cases a
  cases b
  simp

theorem restrict_forget (h : List (Identity d × Event)) (k : Identity d) :
    restrict k.bits (forget h) = events k h := by
  induction h with
  | nil => rfl
  | cons pair earlier ih =>
    obtain ⟨a,e⟩ := pair
    simp only [forget] at ih
    simp only [forget, List.map_cons, restrict, bits_eq, events, ih]

/-- One checked word transition serves both the linked handler and the
    typed observation. Restriction compares the original identities. -/
structure Identified (domain : String) (r : Rule) : Prop where
  raw : Checked r
  faithful : ∀ a b : Identity domain, a.bits = b.bits ↔ a = b
  other : ∀ s (a b : Identity domain) e, a ≠ b →
    (step r s a.bits e).atKey b.bits = s.atKey b.bits
  once : ∀ (h : List (Identity domain × Event)) (k : Identity domain),
    let s := (run r (forget h)).atKey k.bits
    let replies := s.replies.map (Identity.mk (domain := domain))
    replies = (if Event.deliver ∈ events k h then [k] else []) ∧
      (s.acked = true → replies = [k])

theorem identified (domain : String) {r : Rule} (hr : Checked r) : Identified domain r := by
  refine ⟨hr, bits_eq, ?_, ?_⟩
  · intro s a b e ne
    exact hr.other _ _ _ _ (fun eq => ne ((bits_eq a b).mp eq))
  · intro h k
    have obs := hr.once (forget h) k.bits
    rw [restrict_forget] at obs
    obtain ⟨pub, ack⟩ := obs
    dsimp only
    constructor
    · rw [pub]
      split <;> rfl
    · intro ok
      rw [ack ok]
      rfl

end HaleHistory.Keyed
