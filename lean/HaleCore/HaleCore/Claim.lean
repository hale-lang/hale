import HaleCore.Model

namespace HaleCore

/-! # Claims and what they mean

The certified claim vocabulary as an inductive syntax, and its
denotation `Claim.holds : Model → Claim → Prop`. The denotation is the
specification: `check_sound` (HaleCore.Check) says a certificate the
checker accepts implies it. Every quantifier ranges over a finite list of
the model, so each proposition is about rows the package states. -/

/-- Which relations a reachability claim walks (`via { calls, bus }`). -/
structure Via where
  calls : Bool
  bus : Bool
deriving DecidableEq, Repr

/-- Whether an edge is of a selected kind. -/
def Via.selects (v : Via) : EdgeKind → Bool
  | .calls => v.calls
  | .bus => v.bus

/-- The comparison of a `count` claim. -/
inductive Cmp where
  | eq
  | le
  | ge
deriving DecidableEq, Repr

/-- `a ⋈ b`. -/
def Cmp.holds : Cmp → Nat → Nat → Prop
  | .eq, a, b => a = b
  | .le, a, b => a ≤ b
  | .ge, a, b => a ≥ b

/-- The decision of `a ⋈ b`. -/
def Cmp.decide : Cmp → Nat → Nat → Bool
  | .eq, a, b => a == b
  | .le, a, b => a ≤ b
  | .ge, a, b => a ≥ b

/-- One granted edge of an `only edges` boundary: the relation and, for a
bus hop, the topic it is declared under. -/
structure Grant where
  kind : EdgeKind
  topic : Option Topic
deriving DecidableEq, Repr

/-- The claims. Each constructor is one of today's claim forms; the
compiler lowers a law row to one of these (or to nothing, when the row
is not certified). -/
inductive Claim where
  /-- `forbid reaches(SRC, DST) [via { … }] [during P] [avoiding G]`: no path
  of one or more selected edges from a root of `src` (its functions, in
  phase `during` when one is named) to a function of `dst` that steps
  into a function of `avoiding`. -/
  | forbidReaches (src dst : Group) (via : Via) (avoiding : List Fn) (during : Option Phase)
  /-- `forbid reaches(SRC, effects(C)) [via { … }] [during P] [avoiding G]`:
  no such path from a root of `src` to a function carrying one of the
  class's atoms. -/
  | forbidReachesEffects (src : Group) (atoms : List Atom) (via : Via) (avoiding : List Fn) (during : Option Phase)
  /-- `only edges A -> B { … }`: every edge from a function of `src` to a
  function of `dst` is one of the grants. -/
  | onlyEdges (src dst : Group) (grants : List Grant)
  /-- `require publishes|subscribes(some G, topic T)`: a locus of `group`
  is at that end of `topic`. -/
  | requireEndpoint (publishers : Bool) (group : Group) (topic : Topic)
  /-- `count publishers|subscribers(topic T) ⋈ N`: the number of distinct
  loci at that end of `topic`. -/
  | count (publishers : Bool) (topic : Topic) (cmp : Cmp) (n : Nat)
  /-- `cover keys(topic T in LO..=HI): delivered_to(exactly_one G)`: every
  key of the interval reaches exactly one registration of `group`. -/
  | coverKeys (topic : Topic) (lo hi : Nat) (group : Group)
  /-- `require no_silent_loss(topic T)`: the topic's route is stated and
  no boundary on it loses a message without telling someone. -/
  | noSilentLoss (topic : Topic)
  /-- `require no_silent_loss(all G)`: the group has a route, and every
  route a member publishes or subscribes is stated and lossless. -/
  | noSilentLossGroup (group : Group)
  /-- `require sealed(all G)`: every locus of the group is declared
  `@sealed`. -/
  | requireSealed (group : Group)
  /-- `require attributed(all C)`: every function that directly performs
  an operation of the built-in class carries a user-declared class. -/
  | requireAttributed (cls : Atom)
  /-- `require separate_domains(all A, all B)`: no placed instance of a
  locus of `a` shares an execution domain with a placed instance of a
  locus of `b`. -/
  | separateDomains (a b : Group)
  /-- `cover topic in seed(a): subscribed_by(some G)`: every topic the
  seed declares has a subscriber among the group's loci. -/
  | coverSeed (seed : Seed) (group : Group)
deriving DecidableEq, Repr

/-- One step of the reachability graph: a selected edge from `a` to `b`
whose target is not avoided. -/
def Step (m : Model) (v : Via) (avoid : List Fn) (a b : Fn) : Prop :=
  ∃ e ∈ m.edges, v.selects e.kind = true ∧ e.src = a ∧ e.dst = b ∧ b ∉ avoid

/-- Zero or more steps. -/
inductive Reach (m : Model) (v : Via) (avoid : List Fn) : Fn → Fn → Prop where
  | refl (a : Fn) : Reach m v avoid a a
  | step {a b c : Fn} : Reach m v avoid a b → Step m v avoid b c → Reach m v avoid a c

/-- One or more steps: `a` reaches `b` along a path. -/
def ReachPos (m : Model) (v : Via) (avoid : List Fn) (a b : Fn) : Prop :=
  ∃ c, Step m v avoid a c ∧ Reach m v avoid c b

/-- Whether a filter takes a key (`fallback` takes none here; the recipient
computation gives it the keys no listed filter takes). -/
def KeyFilter.takes : KeyFilter → Nat → Bool
  | .any, _ => true
  | .keys ks, k => ks.contains k
  | .fallback, _ => false

/-- The recipients of key `k` on `t` among the registrations of `g`'s loci:
every unfiltered registration, every registration whose listed keys
include `k`, and — when no listed filter of ANY registration of `t` takes
`k` — every fallback registration. This is `key_routing::recipients`'s
rule at instance grain, counted inside the group as `route_coverage`
counts it: a filter outside the group still decides whether the fallback
hears the key. -/
def Model.recipients (m : Model) (t : Topic) (g : Group) (k : Nat) : List Registration :=
  let all := m.registrations.filter (fun r => r.topic == t)
  let inGroup := fun (r : Registration) => (m.groupLoci g).contains r.locus
  let unkeyed := (all.filter (fun r => r.filter == .any)).filter inGroup
  let keyedAll := all.filter (fun r => match r.filter with
    | .keys ks => ks.contains k
    | _ => false)
  let fallbacks := (all.filter (fun r => r.filter == .fallback)).filter inGroup
  unkeyed ++ keyedAll.filter inGroup ++ (if keyedAll.isEmpty then fallbacks else [])

/-- The keys `lo..=hi`. -/
def keysIn (lo hi : Nat) : List Nat := List.range' lo (hi + 1 - lo)

/-- What a claim says about a model. -/
def Claim.holds (m : Model) : Claim → Prop
  | .forbidReaches s d v av during =>
      ∀ a ∈ m.roots s during, ∀ b ∈ m.groupFns d, ¬ ReachPos m v av a b
  | .forbidReachesEffects s atoms v av during =>
      ∀ a ∈ m.roots s during, ∀ b, m.carriesAny b atoms = true → ¬ ReachPos m v av a b
  | .onlyEdges s d grants =>
      ∀ e ∈ m.edges, e.src ∈ m.groupFns s → e.dst ∈ m.groupFns d →
        (⟨e.kind, e.topic⟩ : Grant) ∈ grants
  | .requireEndpoint p g t =>
      ∃ l ∈ m.groupLoci g, l ∈ m.endpointLoci p t
  | .count p t c n =>
      c.holds (m.endpointLoci p t).length n
  | .coverKeys t lo hi g =>
      ∀ k ∈ keysIn lo hi, (m.recipients t g k).length = 1
  | .noSilentLoss t =>
      ∃ r ∈ m.routes, r.topic = t ∧ r.lossless = true
  | .noSilentLossGroup g =>
      m.routesOf g ≠ [] ∧ ∀ t ∈ m.routesOf g, ∃ r ∈ m.routes, r.topic = t ∧ r.lossless = true
  | .requireSealed g =>
      ∀ l ∈ m.groupLoci g, l ∈ m.sealed
  | .requireAttributed c =>
      ∀ r ∈ m.attribution, c ∈ r.classes → r.fn ∈ m.userClassed
  | .separateDomains a b =>
      ∀ p ∈ m.placedOf a, ∀ q ∈ m.placedOf b, p.domain ≠ q.domain
  | .coverSeed s g =>
      ∀ t ∈ m.seedTopicsOf s, ∃ l ∈ m.groupLoci g, l ∈ m.endpointLoci false t

end HaleCore
