import HaleCore.Model
import Language.Adapter

/-! Composition rules for a serialized method. Only state is observed
across immediate retries. A caller can still use both replies. -/
namespace HaleCore.Retry

variable {Parent State Store Request Input Reply Result : Type}

/-- The external implementation declares which physical fields are
observable and which events committed. Reply loss is allowed after commit.
A failed operation before commit needs a separate argument. -/
structure Boundary (Store Input State : Type) where
  observe : Store → State
  committed : Fn → Store → Input → Store → Prop

/-- Assumption for one resolved method. Its committed actions implement
the projected logical update. No other method inherits the assumption. -/
def Implements (b : Boundary Store Input State) (f : Fn)
    (step : State → Input → State × Reply) : Prop :=
  ∀ s x t, b.committed f s x t → b.observe t = (step (b.observe s) x).1

/-- A second committed write leaves the first logical result intact.
Hidden physical state, for example a journal, may change. -/
theorem committed_repeat {b : Boundary Store Input State} {f : Fn}
    {step : State → Input → State × Reply} (contract : Implements b f step)
    (stable : ∀ s x, (step (step s x).1 x).1 = (step s x).1)
    {s t u : Store} {x : Input} (one : b.committed f s x t) (two : b.committed f t x u) :
    b.observe u = b.observe t := by
  rw [contract _ _ _ two, contract _ _ _ one, stable]

/-- Composition with the parent's observation also needs evidence that
the store cannot mutate the rest of the parent during either commit. -/
theorem framed_repeat {b : Boundary Store Input State} {f : Fn}
    {step : State → Input → State × Reply} (contract : Implements b f step)
    (stable : ∀ s x, (step (step s x).1 x).1 = (step s x).1)
    (prepare : Parent → Request → Input) (request : Request)
    {s t u : Parent × Store}
    (one : s.1 = t.1 ∧ b.committed f s.2 (prepare s.1 request) t.2)
    (two : t.1 = u.1 ∧ b.committed f t.2 (prepare t.1 request) u.2) :
    (u.1, b.observe u.2) = (t.1, b.observe t.2) := by
  have first := one.2
  rw [one.1] at first
  exact Prod.ext two.1.symm (committed_repeat contract stable first two.2)

/-- A method may be implemented by a single dispatch through its own
receiver or a child. A child keeps the parent's frame. The boundary
is indexed by the identities of both the caller and the callee. -/
def Boundary.child (b : Boundary Store Input State) (caller target : Fn)
    (prepare : Parent → Request → Input) :
    Boundary (Parent × Store) Request (Parent × State) where
  observe s := (s.1, b.observe s.2)
  committed f s x t :=
    f = caller ∧ t.1 = s.1 ∧ b.committed target s.2 (prepare s.1 x) t.2

def Boundary.localCall (b : Boundary Store Input State) (caller target : Fn)
    (prepare : Request → Input) : Boundary Store Request State where
  observe := b.observe
  committed f s x t := f = caller ∧ b.committed target s (prepare x) t

theorem Implements.child {b : Boundary Store Input State} {target : Fn}
    {step : State → Input → State × Reply} (h : Implements b target step)
    (caller : Fn) (prepare : Parent → Request → Input)
    (respond : Parent → Request → Reply → Result) :
    Implements (b.child caller target prepare) caller
      (fun s x => throughChild prepare step (fun p => respond p x) s x) := by
  intro s x t commit
  exact Prod.ext commit.2.1 (h _ _ _ commit.2.2)

theorem Implements.localCall {b : Boundary Store Input State} {target : Fn}
    {step : State → Input → State × Reply} (h : Implements b target step)
    (caller : Fn) (prepare : Request → Input) (respond : Request → Reply → Result) :
    Implements (b.localCall caller target prepare) caller
      (fun s x => throughSelf prepare step (respond x) s x) :=
  fun _ _ _ commit => h _ _ _ commit.2

/-- After a known commit, a retry can itself commit or leave the
observable state as it was. A lost acknowledgement can hide which
alternative happened. An error code alone proves neither. -/
inductive Retries (b : Boundary Store Input State) (f : Fn) (x : Input) :
    Store → Store → Prop
  | done (s : Store) : Retries b f x s s
  | next {s t u : Store} : (b.committed f s x t ∨ b.observe t = b.observe s) →
      Retries b f x t u → Retries b f x s u

def AfterCommit (b : Boundary Store Input State) (f : Fn) : Prop :=
  ∀ s x t u, b.committed f s x t → Retries b f x t u → b.observe u = b.observe t

/-- The induction hypothesis keeps the observed post-state fixed even
if a retry changed the underlying journal. -/
theorem Implements.retries {b : Boundary Store Input State} {f : Fn}
    {step : State → Input → State × Reply} (h : Implements b f step)
    (stable : ∀ s x, (step (step s x).1 x).1 = (step s x).1) : AfterCommit b f := by
  intro s x t u first rest
  have post := h _ _ _ first
  clear first
  induction rest with
  | done => rfl
  | @next a b' c call _ ih =>
    have same : b.observe b' = b.observe a := by
      rcases call with commit | unchanged
      · rw [h _ _ _ commit, post, stable]
      · exact unchanged
    exact (ih (same.trans post)).trans same

/-- Two stores that both implement the same transition at the same
input and initial observation agree after a commit. Their journals,
return values, failure behavior and side effects are outside this view. -/
theorem Implements.agree {Other : Type} {a : Boundary Store Input State}
    {b : Boundary Other Input State} {f g : Fn}
    {step : State → Input → State × Reply} (ha : Implements a f step)
    (hb : Implements b g step) {s t : Store} {p q : Other} {x : Input}
    (same : a.observe s = b.observe p) (left : a.committed f s x t)
    (right : b.committed g p x q) : a.observe t = b.observe q := by
  rw [ha _ _ _ left, hb _ _ _ right, same]

end HaleCore.Retry
