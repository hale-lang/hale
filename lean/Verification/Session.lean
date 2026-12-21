/- Projection of a live keyed handler. A successful dispatch observes
   the payload before the store to the one-byte sent flag. A rejected
   dispatch takes the panic edge and cannot fall through to that store. -/
namespace HaleSession
open HaleHistory
structure Handler where
  offset : Nat
  payload : HaleHistory.W
  key : HaleHistory.W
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

def certified (code : Option Handler) (off : Nat) (k : HaleHistory.W) :=
  ∃ h, code = some h ∧ h.offset = off ∧ h.key = k ∧
    once k h.rule ∧ ∀ xs : List Action,
      let s := schedule h xs
      s.1.visible = session h.rule s.2 ∧
      s.1.replies = (if Event.deliver ∈ s.2 then [k] else []) ∧
      (s.1.acked = true → s.1.replies = [k])

theorem checked {code : Option Handler} {off : Nat} {k : HaleHistory.W}
    (decoded : code = some ⟨off,k,k⟩) (src : once k ⟨false,true,true,k⟩) :
    certified code off k := by
  let h : Handler := ⟨off,k,k⟩
  refine ⟨h, decoded, rfl, rfl, src, ?_⟩
  intro xs
  have sim := refinement h xs
  refine ⟨sim, ?_⟩
  have hist : once k h.rule := src
  have facts := hist (schedule h xs).2
  rw [← sim] at facts
  exact facts
end HaleSession
