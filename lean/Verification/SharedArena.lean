/- Successful shared allocations within one head. Native code surrounds
   the bump with the same arena mutex. Wasm has a non-shared memory
   and a single, non-reentrant agent. Keep the load and store separate
   so a competing acquisition can occur between them. -/
namespace HaleArena
open HaleMemory

inductive Gate where
  | mutex (offset : Nat)
  | singleAgent
  deriving DecidableEq

inductive Phase where
  | idle
  | entered (worker : Nat)
  | pending (worker : Nat) (snapshot : Chunk) (size align : Nat)
  | stored (worker : Nat)

inductive Access where
  | enter (worker : Nat)
  | blocked (worker : Nat)
  | read (worker size align : Nat)
  | store (worker pointer : Nat)
  | leave (worker : Nat)

def allowed (g : Gate) (w : Nat) : Prop :=
  match g with
  | .mutex _ => True
  | .singleAgent => w = 0

def consistent (c : Chunk) (phase : Phase) : Prop :=
  match phase with
  | .pending _ snapshot _ _ => snapshot = c
  | _ => True

/-- Executions finite up to any point, including the interval between a
    cursor load and a store. A contender can block, never write through
    another worker's acquisition. A successful store uses the snapshot,
    not a premise that the snapshot equals the current cursor. -/
inductive Schedule (l : Layout) (g : Gate) : Chunk → Phase → List Access → List Span → Chunk → Phase → Prop where
  | stop {c phase} : Schedule l g c phase [] [] c phase
  | enter {c w actions xs last finish} : allowed g w →
      Schedule l g c (.entered w) actions xs last finish →
      Schedule l g c .idle (.enter w :: actions) xs last finish
  | blocked {c phase actions xs last finish off w} : g = .mutex off → phase ≠ .idle →
      Schedule l g c phase actions xs last finish →
      Schedule l g c phase (.blocked w :: actions) xs last finish
  | read {c w n a actions xs last finish} :
      Schedule l g c (.pending w c n a) actions xs last finish →
      Schedule l g c (.entered w) (.read w n a :: actions) xs last finish
  | store {c w n a snapshot p u actions xs last finish} :
      Valid l snapshot n a → bump l snapshot n a = some (p,u) →
      Schedule l g {c with used := u} (.stored w) actions xs last finish →
      Schedule l g c (.pending w snapshot n a) (.store w p :: actions) (⟨p,nonzero n⟩ :: xs) last finish
  | leave {c w actions xs last finish} : Schedule l g c .idle actions xs last finish →
      Schedule l g c (.stored w) (.leave w :: actions) xs last finish

theorem serialize {l g c phase actions xs last finish} (s : Schedule l g c phase actions xs last finish)
    (valid : consistent c phase) : Trace l c xs last ∧ consistent last finish := by
  induction s with
  | stop => exact ⟨.nil _,valid⟩
  | enter _ _ ih => exact ih trivial
  | blocked _ _ _ ih => exact ih valid
  | read _ ih => exact ih (by rfl)
  | store ok step _ ih =>
    simp only [consistent] at valid
    subst_vars
    exact ⟨.cons ok step (ih trivial).1, (ih trivial).2⟩
  | leave _ ih => exact ih trivial

def serialized (code : Option (Layout × Gate)) (l : Layout) (g : Gate) : Prop :=
  code = some (l,g) ∧ ∀ c actions xs last finish, Schedule l g c .idle actions xs last finish →
    Trace l c xs last ∧ xs.Pairwise Span.disjoint ∧ consistent last finish

theorem serialized_checked {code : Option (Layout × Gate)} {l : Layout} {g : Gate}
    (decoded : code = some (l,g)) : serialized code l g := by
  refine ⟨decoded,?_⟩
  intro c actions xs last finish schedule
  obtain ⟨trace,valid⟩ := serialize schedule trivial
  exact ⟨trace,(separated trace).1,valid⟩

end HaleArena
