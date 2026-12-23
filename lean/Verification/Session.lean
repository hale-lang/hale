/- A live receiver serializes the interval from acquisition through the
   ledger store. Publication is the observation point. Failed dispatch
   terminates separately. Recovery and durable storage are external. -/
namespace HaleSession
open HaleHistory
structure Handler where
  payload : HaleHistory.W
  deriving DecidableEq

def Handler.rule (h : Handler) : Rule := ⟨false,true,true,h.payload⟩

/-- Thread IDs can interleave requests, acquisition attempts, publication
    and stores. A second worker can submit but cannot consume a receiver
    between a successful publication and its ledger store. -/
inductive Action where
  | submit
  | enter (worker : Nat)
  | publish (worker : Nat)
  | store (worker : Nat)
  | loseAck
  | acknowledge

inductive Phase where
  | idle
  | held (worker : Nat)
  | published (worker : Nat)
  deriving DecidableEq

structure Machine where
  pending : Nat
  phase : Phase
  seen : Bool
  replies : List HaleHistory.W
  acked : Bool

def Machine.visible (s : Machine) : Session :=
  let marked := match s.phase with
    | .published _ => true
    | _ => s.seen
  ⟨marked, s.replies, s.acked⟩

def advance (h : Handler) (s : Machine) : Action → Machine × List Event
  | .submit => ({s with pending := s.pending+1}, [])
  | .enter w =>
    if s.phase = .idle ∧ 0 < s.pending then
      ({s with pending := s.pending-1, phase := .held w}, [])
    else (s,[])
  | .publish w =>
    if s.phase = .held w then
      if s.seen then ({s with phase := .idle},[.deliver])
      else ({s with phase := .published w, replies := h.payload :: s.replies, acked := false},[.deliver])
    else (s,[])
  | .store w =>
    if s.phase = .published w then ({s with phase := .idle, seen := true},[])
    else (s,[])
  | .loseAck => ({s with acked := false},[.loseAck])
  | .acknowledge => ({s with acked := s.visible.seen},[.acknowledge])

theorem simulates (h : Handler) (s : Machine) (a : Action) :
    (advance h s a).1.visible =
      (advance h s a).2.foldr (fun e state => react h.rule state e) s.visible := by
  cases s with
  | mk n p flag replies ack =>
    cases a <;> cases p <;> cases flag <;>
      simp only [advance] <;> (repeat' split) <;> first | rfl | simp_all

def schedule (h : Handler) : List Action → Machine × List Event
  | [] => (⟨0,.idle,false,[],false⟩,[])
  | a :: earlier =>
    let before := schedule h earlier
    let next := advance h before.1 a
    (next.1,next.2 ++ before.2)

theorem refinement (h : Handler) (xs : List Action) :
    (schedule h xs).1.visible = session h.rule (schedule h xs).2 := by
  induction xs with
  | nil => rfl
  | cons a xs ih =>
    simp only [schedule, simulates, ih]
    generalize (advance h (schedule h xs).1 a).2 = events
    induction events with
    | nil => rfl
    | cons e es step => simp [List.foldr,session,step]

/-- A worker that has published still owns the receiver. A contender
    cannot consume a retry before the ledger store. -/
theorem exclusive (h : Handler) (s : Machine) (owner contender : Nat)
    (held : s.phase = .published owner) :
    advance h s (.enter contender) = (s, []) := by
  simp [advance, held]

theorem once_live (h : Handler) (xs : List Action) :
    let s := schedule h xs
    s.1.visible = session h.rule s.2 ∧
    s.1.replies = (if Event.deliver ∈ s.2 then [h.payload] else []) ∧
    (s.1.acked = true → s.1.replies = [h.payload]) := by
  have sim := refinement h xs
  refine ⟨sim, ?_⟩
  have hist : once h.payload h.rule := deduplicated h.payload
  have facts := hist (schedule h xs).2
  rw [← sim] at facts
  exact facts
end HaleSession

namespace HaleSession

/-- An abort has no successor worker state. Keep the previously committed
ledger and the dispatch attempts distinct from what reached observers.
The external system supplies the actual deliveries of the failed call. -/
structure Abort where
  marker : Bool
  attempts : List HaleHistory.W
  replies : List HaleHistory.W

def failed (h : Handler) (s : Machine) (delivered : List HaleHistory.W) : Abort :=
  ⟨s.seen, [h.payload], delivered ++ s.replies⟩

/-- Failed publication is possible only on the worker's first visit to
an unset marker. A contract can constrain actual external deliveries. -/
def Aborts (h : Handler) (s : Machine) (w : Nat) (contract : HaleHistory.W → List HaleHistory.W → Prop)
    (result : Abort) : Prop :=
  s.phase = .held w ∧ s.seen = false ∧
  ∃ ds, contract h.payload ds ∧ result = failed h s ds

def noDelivery (_ : HaleHistory.W) (ds : List HaleHistory.W) : Prop := ds = []

theorem Aborts.no_reply {h : Handler} {s : Machine} {w : Nat} {result : Abort}
    (stop : Aborts h s w noDelivery result) :
    result.marker = false ∧ result.attempts = [h.payload] ∧ result.replies = s.replies := by
  obtain ⟨_, clear, ds, silent, rfl⟩ := stop
  exact ⟨clear, rfl, by simp [failed, show ds = [] from silent]⟩

/-- The same failure with a visible reply is consistent with an
unrestricted external system. -/
theorem visible_failure (h : Handler) (s : Machine) (w : Nat)
    (held : s.phase = .held w) (clear : s.seen = false) :
    ∃ result, Aborts h s w (fun _ _ => True) result ∧ result.replies ≠ s.replies := by
  refine ⟨failed h s [h.payload], ⟨held, clear, _, trivial, rfl⟩, ?_⟩
  simp [failed]

end HaleSession
