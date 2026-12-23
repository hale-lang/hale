-- Conditional observations at a reached, straight-line caller segment.
-- A reply binding is a source use. Discarding it supplies no evidence
-- about the host's delivery or the transport's acknowledgement.
namespace HaleCore.Retry.Lifecycle

abbrev Path := List String
abbrev Request := BitVec 64 × Unit

inductive Operand where
  | slot (index : Nat)
  | word (x : BitVec 64)
  | record (typeName field : String) (x : BitVec 64)
  | other (description : String)
  deriving DecidableEq

inductive Reply where
  | bind (index : Nat)
  | discard
  deriving DecidableEq

structure Call where
  site : Nat
  target : Fn
  receiver : Path
  args : List Operand
  reply : Reply
  fallback : Option Operand
  deriving DecidableEq

structure Write where
  path : Path
  delta : BitVec 64
  deriving DecidableEq

inductive Op where
  | bind (slot : Nat) (value : Operand)
  | invoke (site : Call)
  | increment (change : Write)
  | barrier (reason : String)
  deriving DecidableEq

structure Trace where
  owner : Nat
  hook : Fn
  sites : List (Nat × Fn)
  code : List Op

-- Positions in the statement trace and ordinals in the typed site
-- table are different indices. The latter table can retain calls whose
-- statement was represented as an opaque barrier.
structure Pair where
  position : Nat
  ordinal : Nat
  slot : Nat
  captured : Operand
  first : Call
  change : Option Write
  second : Call

def input : Operand → Option Request
  | .word x | .record _ _ x => some (x, ())
  | _ => none

def separate (receiver : Path) (change : Option Write) : Bool :=
  match change with
  | none => true
  | some w => !w.path.isEmpty && receiver.head? != w.path.head?

def segment (p : Pair) : List Op :=
  [.bind p.slot p.captured, .invoke p.first] ++
    (p.change.map Op.increment).toList ++ [.invoke p.second]

abbrev matchesTrace (t : Trace) (p : Pair) (f : Fn) (x : Request) : Prop :=
  (t.code.drop p.position).take (segment p).length = segment p ∧
  (t.sites.drop p.ordinal).take 2 = [(p.first.site, f), (p.second.site, f)] ∧
  p.first.site < p.second.site ∧
  p.first.target = f ∧ p.second.target = f ∧
  p.first.receiver ≠ [] ∧ p.second.receiver = p.first.receiver ∧
  p.first.args = [.slot p.slot] ∧ p.second.args = p.first.args ∧
  input p.captured = some x ∧
  p.first.fallback = none ∧ p.second.fallback = none ∧
  p.first.reply ≠ .bind p.slot ∧ p.second.reply ≠ .bind p.slot ∧
  (p.first.reply = .discard ∨ p.first.reply ≠ p.second.reply) ∧
  separate p.first.receiver p.change = true

abbrev Frame := Path → BitVec 64

def update (a : Frame) (w : Write) : Frame :=
  fun key => if key = w.path then a key + w.delta else a key

variable {S R : Type} (invoke : S → Request → Option (S × R))
  (step : S → Request → S × R)

-- Executing the selected caller region uses just the one resolved
-- endpoint. The local request is immutable. Completed calls remain
-- observable even when the caller ignores their returned value.
def save {R : Type} (target : Reply) (x : R) : List (Nat × R) :=
  match target with
  | .bind i => [(i, x)]
  | .discard => []

def run {E : Type} (emit : S → Request → S → R → List E) (f : Fn) (receiver : Path) :
    List Op → Option (Nat × Request) → S → Frame →
      Option (S × Frame × List (Nat × R) × List (Notice R × List E))
  | [], _, s, a => some (s, a, [], [])
  | .bind i v :: more, none, s, a => do
    let x ← input v
    run emit f receiver more (some (i, x)) s a
  | .increment w :: more, localArg, s, a => do
    guard (separate receiver (some w))
    run emit f receiver more localArg s (update a w)
  | .invoke c :: more, some (i, x), s, a => do
    guard (c.target == f && c.receiver == receiver &&
      c.args == [.slot i] && c.fallback.isNone)
    let (t, r) ← invoke s x
    let (u, b, kept, log) ← run emit f receiver more (some (i, x)) t a
    return (u, b, save c.reply r ++ kept, (.answer r, emit s x t r) :: log)
  | _, _, _, _ => none

def Executes (t : Trace) (p : Pair) (f : Fn) (x : Request) : Prop :=
  ∀ {E : Type} (emit : S → Request → S → R → List E) (s : S) (a : Frame),
    let v := step s x
    let w := step v.1 x
    run invoke emit f p.first.receiver ((t.code.drop p.position).take (segment p).length)
      none s a = some (v.1, (p.change.map (update a)).getD a,
        save p.first.reply v.2 ++ save p.second.reply w.2,
        [outcome step emit s x, outcome step emit v.1 x])

-- No assumption about the initial receiver state is needed at the
-- selected entry. Both actual results and all selected events remain.
def Answers (x : Request) : Prop :=
  ∀ {E : Type} (emit : S → Request → S → R → List E) s,
    let t := (step s x).1
    History (completed invoke emit) x s [outcome step emit s x, outcome step emit t x] t

-- The optional loss is a possible delivery history. Its journal really
-- changes by the projected amount, with no other private field updated.
def LossCase (p : Pair) (x : Request) : Prop :=
  ∀ w, p.change = some w → p.first.reply = .discard → p.second.reply ≠ .discard →
    ∀ {E : Type} (emit stopped : S → Request → List E) s (a : Frame),
      let t := (step s x).1
      let r := (step t x).2
      History (steps (delivery invoke emit) journal) x (s, a)
        [(some .lost, emit s x), (none, []), (some (.answer r), emit t x)] (t, update a w) ∧
      History (allowedWith step emit stopped) x s
        [(.lost, emit s x), (.answer r, emit t x)] t

structure Checked (l : Lower) (m : Model) (t : Trace) (p : Pair) (f : Fn) (x : Request) : Prop where
  selected : matchesTrace t p f x
  typed : (⟨t.hook, f⟩ : CallSite) ∈ l.callSites
  edge : (⟨.calls, t.hook, f, none⟩ : Edge) ∈ m.edges
  execution : Executes invoke step t p f x
  answers : Answers invoke step x
  loss : LossCase invoke step p x

variable {invoke step}
theorem check {l : Lower} {m : Model} {t : Trace} {p : Pair} {f : Fn} {x : Request}
    (source : matchesTrace t p f x)
    (typed : (⟨t.hook, f⟩ : CallSite) ∈ l.callSites)
    (edge : (⟨.calls, t.hook, f, none⟩ : Edge) ∈ m.edges)
    (total : ∀ s x, invoke s x = some (step s x))
    (runs : Invocations invoke step)
    (loss : LostRetry invoke step (fun s u => (step (step s u).1 u).2)) :
    Checked invoke step l m t p f x := by
  refine ⟨source, typed, edge, ?_, ?_, ?_⟩
  · obtain ⟨code, _, _, f₁, f₂, _, same, arg, again, read, a₁, a₂, _, _, _, sep⟩ := source
    intro E emit s a
    let v := (step s x).1
    have twice : History (completed invoke emit) x s
        [outcome step emit s x, outcome step emit v x] (step v x).1 :=
      .next (.next (log := []) .start ⟨_, total s x, rfl, rfl⟩)
        ⟨_, total v x, rfl, rfl⟩
    have stable : (step (step s x).1 x).1 = (step s x).1 := by
      rcases (runs emit x s _ _).mp twice with ⟨_, h⟩ | ⟨_, h, _⟩
      · cases h
      · exact h
    rw [code]
    cases change : p.change <;>
      simp [segment, change, run, read, f₁, f₂, arg, again, same, a₁, a₂, total, stable,
        outcome, guard, change ▸ sep]
  · intro E emit s
    exact (runs emit x s _ _).mpr (.inr ⟨1, rfl, rfl⟩)
  · intro w _ _ _ E emit stopped s a
    exact loss emit stopped s x a (update a w)

end HaleCore.Retry.Lifecycle
