namespace HaleCore

/-! # The transition system (F.69, LN4)

A program's transition system `Sys` (spec/verification.md § The transition
system): a finite list of steps over natural-number counters, each counter
named by its index in the package's counter table (`MANIFEST.json`
`counters` lists the spellings: `published(Requests)`, `pending(Requests at
Server::on_request)`, `born(Server)`, …). A state gives every counter a
value; the start is all zeros. A step is one row of the model's
`transitions`: its guard, a conjunction of linear atoms `Σ c·x + k ≥ 0`,
holds, and each counter moves by an amount in the step's interval for it
(`lo ≤ x' - x ≤ hi`, `hi = none` unbounded; a counter the step does not
name stays put).

Nothing here is computed from source; the compiler derives the steps and
the generated package states them. What a temporal claim says about the
system is its denotation over `Sys.Reach` and the fair runs. -/

/-- A state: each counter's value. -/
abbrev State := Nat → Nat

/-- The start: every counter zero. -/
def State.zero : State := fun _ => 0

/-- A linear expression `Σ c·x + k` over the counters, as (counter,
coefficient) terms and a constant. -/
structure Lin where
  terms : List (Nat × Int) := []
  const : Int := 0
deriving DecidableEq, Repr

/-- The value of a linear expression at a state. -/
def Lin.eval (l : Lin) (s : State) : Int :=
  l.terms.foldr (fun t acc => t.2 * (s t.1 : Int) + acc) l.const

/-- The atom `l ≥ 0` holds at a state. -/
def Lin.holds (l : Lin) (s : State) : Prop := 0 ≤ l.eval s

instance (l : Lin) (s : State) : Decidable (l.holds s) := Int.decLe _ _

/-- How far a step moves one counter: `lo ≤ x' - x`, and `x' - x ≤ hi`
when `hi` is stated, for the step taken whole; `plo ≤ x' - x` for a step
stopped short of its sends (its lifecycle moves made, none of its sends):
the halfway states another thread can see. -/
structure Bounds where
  var : Nat
  lo : Int
  plo : Int
  hi : Option Int
deriving DecidableEq, Repr

/-- One step of the system, a `Transition`: the transition row it is (`id`, its index in
the model's `transitions`), its guard and its effect; a teardown is marked,
for a progress claim speaks of the program before it. -/
structure Transition where
  id : Nat
  guard : List Lin := []
  effect : List Bounds := []
  teardown : Bool := false
deriving DecidableEq, Repr

/-- The system: its counters (their number) and its steps. -/
structure Sys where
  vars : Nat := 0
  steps : List Transition := []
deriving Repr

/-- The guard of a step holds. -/
def Transition.enabled (st : Transition) (s : State) : Prop := ∀ g ∈ st.guard, g.holds s

/-- The bounds a step moves counter `v` within: its effect's, `0..0` when
it names none. -/
def Transition.bounds (st : Transition) (v : Nat) : Int × Option Int :=
  match st.effect.find? (fun e => e.var == v) with
  | some e => (e.lo, e.hi)
  | none => (0, some 0)

/-- The low end a step stopped short of its sends moves counter `v` by. -/
def Transition.plo (st : Transition) (v : Nat) : Int :=
  match st.effect.find? (fun e => e.var == v) with
  | some e => e.plo
  | none => 0

/-- `s'` is a state taking the step at `s` can reach: the guard holds at
`s`, and every counter moves within its bounds. -/
def Transition.fires (st : Transition) (s s' : State) : Prop :=
  st.enabled s ∧ ∀ v, (st.bounds v).1 ≤ (s' v : Int) - (s v : Int)
    ∧ ∀ h, (st.bounds v).2 = some h → (s' v : Int) - (s v : Int) ≤ h

/-- `s'` is a state the step passes through, or ends in having sent less:
the guard holds at `s`, and every counter moves at least `plo` and at most
`hi`. Every `fires` is one. -/
def Transition.part (st : Transition) (s s' : State) : Prop :=
  st.enabled s ∧ ∀ v, st.plo v ≤ (s' v : Int) - (s v : Int)
    ∧ ∀ h, (st.bounds v).2 = some h → (s' v : Int) - (s v : Int) ≤ h

/-- The states the system reaches from the start, each step taken whole. -/
inductive Sys.Reach (sys : Sys) : State → Prop where
  | start : Sys.Reach sys State.zero
  | step {s s' : State} (st : Transition) : st ∈ sys.steps → Sys.Reach sys s → st.fires s s' → Sys.Reach sys s'

/-- The states the program passes through: the reachable states and every
state a step reaches stopped short of its sends, from any of them. A safety
claim speaks of these (spec/verification.md § The transition system). -/
inductive Sys.Seen (sys : Sys) : State → Prop where
  | start : Sys.Seen sys State.zero
  | step {s s' : State} (st : Transition) : st ∈ sys.steps → Sys.Seen sys s → st.part s s' → Sys.Seen sys s'

end HaleCore
