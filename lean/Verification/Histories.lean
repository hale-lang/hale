/- A serialized unit method has one commit per successful call.
   The witness lists calls in commit order. Intervals of two calls may
   overlap, but the order must never invert a completed call. -/
namespace HaleHistory
abbrev W := BitVec 64
structure Call where
  start : Nat
  commit : Nat
  finish : Nat
  arg : W
  starts : start ≤ commit
  ends : commit ≤ finish

def ordered (xs : List Call) := xs.Pairwise fun a b => a.commit < b.commit
def realTime (xs : List Call) := xs.Pairwise fun a b => ¬ b.finish < a.start

def states (update : W → W → W) (initial : W) : List Call → List W
  | [] => [initial]
  | x :: rest => initial :: states update (update initial x.arg) rest

def linearizable (update spec : W → W → W) :=
  ∀ (xs : List Call) (s : W), ordered xs → realTime xs ∧ states update s xs = states spec s xs

theorem byCommit {update spec : W → W → W} (step : ∀ s x, update s x = spec s x) :
    linearizable update spec := by
  intro xs s order
  constructor
  · exact List.Pairwise.imp (fun {a b} h => by
      have := a.starts
      have := b.ends
      omega) order
  · rw [show update = spec from funext fun s => funext (step s)]
end HaleHistory

namespace HaleHistory
/-- Within one serialized incarnation, interrupts before the commit
    can cause a retry. On resume the committed ledger survives. -/
inductive Event where
  | deliver
  | refused
  | loseAck
  | acknowledge
  | resume
  deriving DecidableEq

structure Rule where
  initial : Bool
  suppress : Bool
  mark : Bool
  reply : W

structure Session where
  seen : Bool
  replies : List W
  acked : Bool

def react (r : Rule) (s : Session) : Event → Session
  | .deliver => if r.suppress && s.seen then s
      else ⟨r.mark, r.reply :: s.replies, false⟩
  | .acknowledge => {s with acked := s.seen}
  | .loseAck => {s with acked := false}
  | .resume | .refused => s

def session (r : Rule) : List Event → Session
  | [] => ⟨r.initial,[],false⟩
  | e :: earlier => react r (session r earlier) e

def once (key : W) (r : Rule) :=
  ∀ history : List Event,
    let s := session r history
    s.replies = (if Event.deliver ∈ history then [key] else []) ∧
    (s.acked = true → s.replies = [key])

theorem deduplicated (key : W) : once key ⟨false,true,true,key⟩ := by
  let r : Rule := ⟨false,true,true,key⟩
  have inv (xs : List Event) :
      let s := session r xs
      (s.seen = true ↔ Event.deliver ∈ xs) ∧
      s.replies = (if s.seen then [key] else []) ∧ (s.acked = true → s.seen = true) := by
    induction xs with
    | nil => simp [session,r]
    | cons e xs ih =>
      simp only [session]
      cases hs : (session r xs).seen <;> cases e <;> simp_all [react,r]
  intro history
  specialize inv history
  simp only [r] at inv
  exact ⟨by simp only [inv.2.1, inv.1], fun h => by simp only [inv.2.1, inv.2.2 h, ite_true]⟩

/-- A restart may occur between deliveries, or when a first reply
    becomes visible. Histories are newest first, as in session. -/
inductive Attempt where
  | live (e : Event)
  | restart
  | atPublication

structure Storage where
  retains : Bool  -- committed markers survive replacement
  atomicCommit : Bool  -- no gap between publication and the marker

def Attempt.event : Attempt → Event
  | .live e => e
  | .restart => .loseAck
  | .atPublication => .deliver

def recovered (r : Rule) (p : Storage) : List Attempt → Session
  | [] => ⟨r.initial,[],false⟩
  | a :: earlier =>
    let prev := recovered r p earlier
    let next := react r prev a.event
    match a with
    | .live _ => next
    | .restart => if p.retains then next else {next with seen := r.initial}
    | .atPublication =>
        if r.suppress && prev.seen then prev
        else if p.retains && p.atomicCommit then next
        else {next with seen := if p.retains then prev.seen else r.initial}

def recoveryOnce (key : W) (r : Rule) (p : Storage) :=
  ∀ h : List Attempt,
    let s := recovered r p h
    s.replies = (if Event.deliver ∈ h.map Attempt.event then [key] else []) ∧
    (s.acked = true → s.replies = [key])

def retryAfterRestart : List Attempt :=
  [.live .deliver, .restart, .live .loseAck, .live .deliver]

def retryAfterPublication : List Attempt := [.live .deliver, .atPublication]

/-- Classify the four storage policies for the actual projected handler.
    The reverse direction uses two finite counterexamples. -/
theorem recovery_iff (key : W) (p : Storage) :
    recoveryOnce key ⟨false,true,true,key⟩ p ↔ p.retains = true ∧ p.atomicCommit = true := by
  let r : Rule := ⟨false,true,true,key⟩
  constructor
  · intro h
    rcases p with ⟨_ | _, _ | _⟩
    · have bad := (h retryAfterRestart).1
      simp [retryAfterRestart, recovered, react, Attempt.event] at bad
    · have bad := (h retryAfterRestart).1
      simp [retryAfterRestart, recovered, react, Attempt.event] at bad
    · have bad := (h retryAfterPublication).1
      simp [retryAfterPublication, recovered, react, Attempt.event] at bad
    · exact ⟨rfl,rfl⟩
  · rintro ⟨retains,atomic⟩ h
    have same : recovered r p h = session r (h.map Attempt.event) := by
      induction h with
      | nil => rfl
      | cons a xs ih =>
        cases a with
        | live e => simp only [recovered, List.map_cons, session, ih, Attempt.event]
        | restart => simp [recovered, session, ih, retains, Attempt.event]
        | atPublication =>
          simp only [recovered, List.map_cons, session, ih, Attempt.event, retains, atomic]
          cases hs : (session r (List.map Attempt.event xs)).seen <;> simp [react,hs]
    change (recovered r p h).replies = _ ∧ ((recovered r p h).acked = true → (recovered r p h).replies = _)
    rw [same]
    exact deduplicated key _
end HaleHistory

namespace HaleHistory
/-- Membership in the least set closed under the constructors and writes
    of one projected locus. P is the curried type of a state predicate. -/
def reachable {P : Type} (closed atState : P → Prop) : Prop :=
  ∀ predicate, closed predicate → atState predicate
end HaleHistory
