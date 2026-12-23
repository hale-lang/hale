/- A request carries an arbitrary value at each resolved field name.
   Only actual reads matter. A reply has a distinguished correlation
   field and a finite map of the remaining observable fields. The
   private collection is observed at its index, as in Keyed.State. -/
namespace HaleHistory.Keyed.Records

abbrev Request := String → W
abbrev Reply := W × List (String × W)
abbrev Log := List (Request × Event)

inductive Operand where
  | field (name : String)
  | literal (value : W)

def Operand.read : Operand → Request → W
  | .field name, x => x name
  | .literal w, _ => w

structure Body where
  key : String
  guard : Operand
  correlation : Operand
  fields : List (String × Operand)
  insert : Operand

def Body.answer (p : Body) (x : Request) : Reply :=
  (p.correlation.read x, p.fields.map fun (name, op) => (name, op.read x))

def Body.keys (p : Body) (h : Log) : History := h.map fun (x,e) => (x p.key, e)

/-- The request selected by the oldest delivery of k, in a newest-first
    log. This observation mentions neither the collection nor the guard. -/
def first (key : String) (k : W) : Log → Option Request
  | [] => none
  | (x, e) :: earlier =>
    (first key k earlier).or (if x key = k ∧ e = .deliver then some x else none)

structure Store where
  indices : List W
  replies : List Reply
  acked : W → Bool

def Store.view (s : Store) : State := ⟨s.indices, s.replies.map Prod.fst, s.acked⟩

def Store.notice (s : Store) (k : W) (b : Bool) : Store :=
  {s with acked := fun j => if j = k then b else s.acked j}

def invoke (p : Body) (s : Store) (x : Request) : Event → Store
  | .deliver =>
    if p.guard.read x ∈ s.indices then s else
      {s.notice (x p.key) false with
        replies := p.answer x :: s.replies, indices := s.indices.insert (p.insert.read x)}
  | .refused | .resume => s
  | .loseAck => s.notice (x p.key) false
  | .acknowledge => s.notice (x p.key) (s.indices.contains (x p.key))

def execute (p : Body) : Log → Store
  | [] => ⟨[], [], fun _ => false⟩
  | (x, e) :: earlier => invoke p (execute p earlier) x e

structure Selects (p : Body) : Prop where
  guard : ∀ x, p.guard.read x = x p.key
  correlation : ∀ x, p.correlation.read x = x p.key
  insert : ∀ x, p.insert.read x = x p.key
  distinct : (p.key :: p.fields.map Prod.fst).Nodup

variable {p : Body}

theorem transition (ok : Selects p) (s : Store) (x : Request) (e : Event) :
    (invoke p s x e).view = step direct s.view (x p.key) e := by
  cases e with
  | deliver =>
    by_cases hit : x p.key ∈ s.indices <;>
      simp [invoke, step, direct, ok.guard, ok.insert, hit, mark, publish, State.setAck,
        Store.view, Store.notice, Body.answer, ok.correlation]
  | _ => rfl

theorem history (ok : Selects p) (h : Log) :
    (execute p h).view = run direct (p.keys h) := by
  induction h with
  | nil => rfl
  | cons pair earlier ih =>
    obtain ⟨x,e⟩ := pair
    rw [execute, transition ok, ih]
    rfl

theorem present (p : Body) (h : Log) (k : W) :
    (first p.key k h).isSome = true ↔ Event.deliver ∈ restrict k (p.keys h) := by
  induction h with
  | nil => simp [first, Body.keys, restrict]
  | cons pair earlier ih =>
    obtain ⟨x,e⟩ := pair
    simp only [Body.keys] at ih
    by_cases eq : x p.key = k <;> cases e <;>
      simp [first, Body.keys, restrict, eq, ih]

theorem receipt (ok : Selects p) (h : Log) (k : W) :
    (execute p h).replies.filter (fun y => decide (y.1 = k)) =
      (first p.key k h).toList.map p.answer := by
  induction h with
  | nil => rfl
  | cons pair earlier ih =>
    obtain ⟨x,e⟩ := pair
    have seen : k ∈ (execute p earlier).indices ↔ (first p.key k earlier).isSome = true := by
      change k ∈ (execute p earlier).view.ledger ↔ _
      rw [history ok, membership, present]
    cases e with
    | deliver =>
      by_cases eq : x p.key = k
      · cases prev : first p.key k earlier <;>
          simp [prev] at seen <;>
          rw [prev] at ih <;>
          simp [execute, invoke, first, prev, ok.guard, eq, seen, Body.answer,
            ok.correlation, ih]
      · by_cases hit : x p.key ∈ (execute p earlier).indices <;>
          simp [execute, invoke, first, ok.guard, hit, Body.answer, ok.correlation, eq, ih]
    | _ => simp [execute, invoke, Store.notice, first, ih]

/-- The key-only observation and the complete receipt use the same run.
    Resending a changed record cannot replace the first reply. -/
structure Projects (p : Body) : Prop where
  selects : Selects p
  step : ∀ s x e, (invoke p s x e).view = Keyed.step direct s.view (x p.key) e
  runs : ∀ h, (execute p h).view = run direct (p.keys h)
  replies : ∀ h k, (execute p h).replies.filter (fun y => decide (y.1 = k)) =
    (first p.key k h).toList.map p.answer
  keys : Checked direct

theorem projects (p : Body) (ok : Selects p) : Projects p :=
  ⟨ok, transition ok, history ok, receipt ok,
    checked direct (fun _ => rfl) (fun _ => rfl) (fun _ => rfl)⟩

end HaleHistory.Keyed.Records
