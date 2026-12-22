import HaleCore.Model
import HaleCore.Temporal
import HaleCore.Progress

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

/-- The address class of a `require listens` claim (F.69, GH #2227). The
model states each listener's membership in the class; the class is named
so a theorem's statement reads as the law does. -/
inductive AddressClass where
  | loopback
deriving DecidableEq, Repr

/-- Whether a stated listener row is in the class. -/
def AddressClass.admits : AddressClass → ListenRow → Bool
  | .loopback, r => r.loopback

/-- Whether a construction row is clean of `forbid builds(G, ty { fields })`
(F.69, GH #2224): it builds a known type other than `ty` that is not an
interior able to build `ty`, or it sets none of the named fields. A row of
`ty` itself, of a type the compiler could not resolve, or — when `ty` is the
standard library's (`stdTy`) — of a standard-library locus (an interior,
whose defaults may hand a field on to a `ty` it builds) is clean only when
its fields are disjoint from the law's: the walk cannot see what such a type
does with a field it is handed, so it fails closed. -/
def BuildRow.clean (r : BuildRow) (ty : TypeName) (stdTy : Bool) (fields : List Field) : Bool :=
  (match r.ty with
    | some t => t != ty && !(r.interior && stdTy)
    | none => false)
  || r.fields.all (fun f => !fields.contains f)

/-- Every construction row of an owner is clean. -/
def Model.cleanOwner (m : Model) (o : Owner) (ty : TypeName) (fields : List Field) : Bool :=
  (m.buildsOf o).all (fun r => r.clean ty (m.stdTypes.contains ty) fields)

/-- Whether a locus's row is evaluated by a build supplying `supplied`:
every row but one in the default of a supplied param. -/
def BuildRow.evaluatedUnder (r : BuildRow) (supplied : List Field) : Bool :=
  match r.param with
  | some p => !supplied.contains p
  | none => true

/-- Whether a run row is evaluated by a build supplying `supplied`. -/
def RunRow.evaluatedUnder (r : RunRow) (supplied : List Field) : Bool :=
  match r.param with
  | some p => !supplied.contains p
  | none => true

/-- Every row a build of a locus evaluates is clean. -/
def Model.cleanBuilt (m : Model) (lb : LocusBuild) (ty : TypeName) (fields : List Field) : Bool :=
  (m.buildsOf (.locus lb.locus)).all (fun r => !r.evaluatedUnder lb.supplied || r.clean ty (m.stdTypes.contains ty) fields)

/-- What evaluating an owner runs: its run rows, and the run rows every
build of its evaluates. -/
def Model.runTargets (m : Model) (o : Owner) : List Fn :=
  (m.runsOf o).map (·.fn)
  ++ (m.builtFrom o).flatMap (fun lb =>
      ((m.runsOf (.locus lb.locus)).filter (fun r => r.evaluatedUnder lb.supplied)).map (·.fn))

/-- The roots of the construction walk for a group: its functions, and what
its own loci run. -/
def Model.buildRoots (m : Model) (g : Group) : List Fn :=
  m.groupFns g ++ (m.groupLoci g).flatMap (fun l => m.runTargets (.locus l))

/-- One step of the construction walk: a call from `a` to `b`, or `b` run
by evaluating `a`'s body. -/
def BStep (m : Model) (a b : Fn) : Prop :=
  (∃ e ∈ m.edges, e.kind = .calls ∧ e.src = a ∧ e.dst = b)
  ∨ b ∈ m.runTargets (.fn a)

/-- Zero or more construction-walk steps. -/
inductive BReach (m : Model) : Fn → Fn → Prop where
  | refl (a : Fn) : BReach m a a
  | step {a b c : Fn} : BReach m a b → BStep m b c → BReach m a c

/-! ## Explicit information flow (F.69, GH #2226)

`forbid flows(T.f, args(G))` and `forbid flows(T, args(G))` read the
data-dependence graphs: within a declaration, a value depends on another
along the stated edges; across a call, an argument is the callee's input,
and the call's value depends on an argument whose input the callee's
return depends on (its summary). A summary is a relation `R` between a
function and an input: `Summarizes m R` says it covers every input whose
value a function's return depends on, through the function's own edges
and the summaries of what it calls. The law holds when some summary
relation leaves no source value reaching a sink, a store or a call the
walk cannot follow; the taint below grows with `R`, so a law clean under
some summarizing `R` is clean under the least one, the program's own. -/

/-- Whether a call path lies under one of the modules: a proper extension
of one (`std::log::Logger::info` under `std::log`). -/
def underModule (mods : List (List String)) (path : List String) : Bool :=
  mods.any (fun mo => mo.isPrefixOf path && decide (mo.length < path.length))

/-- Whether a call site calls a member of the sink group: a function of it,
or a standard-library call under one of its modules. -/
def Model.sinkSite (m : Model) (sinks : Group) (mods : List (List String)) (s : Site) : Bool :=
  (m.calleesOf s).any (fun
    | .fn f => (m.groupFns sinks).contains f
    | .outside p => underModule mods p
    | .unknown => false)

/-- Whether a call site has a callee the walk cannot follow. -/
def Model.unknownSite (m : Model) (s : Site) : Bool :=
  (m.calleesOf s).any (fun | .unknown => true | _ => false)

/-- Whether a call site leaves the program: a standard-library call, or one
the walk cannot follow. -/
def Model.leavesSite (m : Model) (s : Site) : Bool :=
  (m.calleesOf s).any (fun | .fn _ => false | _ => true)

/-- Whether a value is a source of `forbid flows(ty[.field], args(sinks))`.
For a field: a read of the field on a receiver of the type, or one the
checker left untyped; and an argument holding the type (or untyped) handed
to a sink or to a call that leaves the program, which may read the field
out of it. For a whole type: a value holding the type, or one the checker
left untyped; and an argument holding it handed to a sink. -/
def FNode.source (m : Model) (ty : TypeName) (field : Option Field) (sinks : Group) (mods : List (List String)) (r : FNode) : Bool :=
  let holdsTy := match r.holds with
    | some ts => ts.contains ty
    | none => true
  let atSink := match r.site with
    | some (s, _) => m.sinkSite sinks mods s
    | none => false
  let leaves := match r.site with
    | some (s, _) => m.leavesSite s
    | none => false
  match field with
  | some f =>
      (match r.read with
        | some (recv, f') => f' == f && (recv == some ty || recv == none)
        | none => false)
      || (r.kind == .arg && holdsTy && (atSink || leaves))
  | none => (r.kind == .value && holdsTy) || (r.kind == .arg && holdsTy && atSink)

/-- Whether a value is one a source must not reach: a store, or an argument
of a sink or of a call the walk cannot follow. -/
def FNode.bad (m : Model) (sinks : Group) (mods : List (List String)) (r : FNode) : Bool :=
  r.kind == .store
  || (match r.site with
    | some (s, _) => m.sinkSite sinks mods s || m.unknownSite s
    | none => false)

/-- One step of dependence within a declaration under the summary `R`: an
edge, or a call's value from an argument whose input a callee returns. -/
def FStep (m : Model) (R : List (Fn × Nat)) (a b : Node) : Prop :=
  (a, b) ∈ m.fedges
  ∨ ∃ s i f, m.argAt a = some (s, i) ∧ FCallee.fn f ∈ m.calleesOf s ∧ (f, i) ∈ R ∧ m.resultOf s = some b

/-- Zero or more steps within a declaration. -/
inductive SReach (m : Model) (R : List (Fn × Nat)) : Node → Node → Prop where
  | refl (a : Node) : SReach m R a a
  | step {a b c : Node} : SReach m R a b → FStep m R b c → SReach m R a c

/-- `R` covers every input whose value a function's return depends on. -/
def Summarizes (m : Model) (R : List (Fn × Nat)) : Prop :=
  ∀ f i n r, m.inputOf f i = some n → m.retOf f = some r → SReach m R n r → (f, i) ∈ R

/-- The values a source reaches within its declaration, and through the
return of the function it is in to every call of that function. -/
inductive FUp (m : Model) (R : List (Fn × Nat)) (src : Node → Prop) : Node → Prop where
  | source {n : Node} : src n → FUp m R src n
  | step {a b : Node} : FUp m R src a → FStep m R a b → FUp m R src b
  | ret {a b : Node} {f : Fn} {s : Site} : FUp m R src a → m.retOf f = some a → FCallee.fn f ∈ m.calleesOf s → m.resultOf s = some b → FUp m R src b

/-- The values an argument a source reaches hands into a callee, and what
they reach there; they go back out only through the caller's summary. -/
inductive FDown (m : Model) (R : List (Fn × Nat)) (src : Node → Prop) : Node → Prop where
  | enterUp {a b : Node} {s : Site} {i : Nat} {f : Fn} : FUp m R src a → m.argAt a = some (s, i) → FCallee.fn f ∈ m.calleesOf s → m.inputOf f i = some b → FDown m R src b
  | enterDown {a b : Node} {s : Site} {i : Nat} {f : Fn} : FDown m R src a → m.argAt a = some (s, i) → FCallee.fn f ∈ m.calleesOf s → m.inputOf f i = some b → FDown m R src b
  | step {a b : Node} : FDown m R src a → FStep m R a b → FDown m R src b

/-- The sources of a `forbid flows` law, as a predicate on values. -/
def Model.flowSource (m : Model) (ty : TypeName) (field : Option Field) (sinks : Group) (mods : List (List String)) (n : Node) : Prop :=
  ∃ r ∈ m.fnodes, r.id = n ∧ r.source m ty field sinks mods = true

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
  /-- No selected path from an unmasked, phase-selected source to a
  destination. A shared root is a path of length zero. -/
  | forbidReaches (src dst : Group) (via : Via) (avoiding : List Fn) (during : Option Phase)
  /-- `forbid reaches(SRC, effects(C)) [via { … }] [during P] [avoiding G]`:
  no such path ends at a function performing one of the class's atoms. -/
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
  /-- `require listens(all G, loopback)`: every listener a member of the
  group builds binds a constant address of the class. -/
  | requireListens (group : Group) (cls : AddressClass)
  /-- `forbid builds(G, T { f, … })`: no construction site a body of the
  group reaches — the group's own functions and loci, every function those
  call, every locus they build and the hooks building it runs — sets a
  named field of `T`. -/
  | forbidBuilds (group : Group) (ty : TypeName) (fields : List Field)
  /-- `forbid flows(T.f, args(G))` / `forbid flows(T, args(G))`: no value
  data-dependent on a source — a read of the field, a value holding the
  type — is passed as an argument or a receiver to a member of the group
  (a function of it, a call under one of its stdlib modules `mods`), and
  none reaches a place or a call the walk cannot follow. -/
  | forbidFlows (ty : TypeName) (field : Option Field) (sinks : Group) (mods : List (List String))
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
  /-- `bound C <= N on paths from G` (and `@budget(C = N)`): there is a
  consistent accounting of the walked graph from the group's functions —
  one weight per reachable vertex, each its own carried sites plus the
  sum of its ungrouped successors' and the maximum of each dispatch
  group's, no hole and no loop-nested successor carrying a site — under
  which every root weighs at most `limit`. -/
  | bound (group : Group) (atoms : List Atom) (limit : Nat)
  /-- `@effects(causes: {…})` on a function: every handler a publish
  reachable from the function (through calls and bus deliveries) can
  deliver to has known effects inside `allowed`. -/
  | causes (root : Fn) (allowed : List Atom)
  /-- `@effects(depends: {…})` on a locus: every subject a locus upstream
  of it (reflexively, through `upstream`) subscribes is declared. -/
  | depends (locus : Locus) (declared : List Subject)
  /-- `require always(P)` (F.69, LN4): every fact of `P` (each `≥ 0`,
  over the counters of the program's transition system) holds at every
  state the system reaches. -/
  | always (facts : List Lin)
  /-- `require before(e₁, e₂)` (F.69, LN4): wherever the count `e₂` has
  grown past zero, `e₁` has. -/
  | before (e₁ e₂ : Lin)
  /-- `forbid concurrent(e₁, e₂)` (F.69, LN4): no state the system
  reaches has a step of `e₁` and a step of `e₂` (by index into its steps)
  both enabled. -/
  | apart (as bs : List Nat)
  /-- `require eventually(P) under fair(G)` (F.69, LN4): from every
  reachable state at which the `born` facts hold (the static tower is
  born, nothing is torn down), every run that takes no teardown and is
  weakly fair to the steps `G` reaches a state where every fact of `P`
  holds. -/
  | eventually (P : List Lin) (G : List Nat) (born : List Lin)
  /-- `require conserves(C) across G` (F.69, LN4): every step of `G`
  taken from a reachable state leaves `C` where it was. -/
  | conserves (C : Lin) (G : List Nat)
deriving DecidableEq, Repr

/-- The walk masks vertices before testing or traversing them, including
the starting vertices. Only the starting vertices are phase-filtered. -/
def Model.reachRoots (m : Model) (g : Group) (during : Option Phase) (avoid : List Fn) : List Fn :=
  (m.roots g during).filter (fun a => !avoid.contains a)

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

/-- Zero or more upstream steps between loci. -/
inductive Up (m : Model) : Locus → Locus → Prop where
  | refl (l : Locus) : Up m l l
  | step {a b c : Locus} : Up m a b → (⟨b, c⟩ : Upstream) ∈ m.upstream → Up m a c

/-! ## The site-count accounting

`bound`'s denotation is the existence of a weight table `W` over the
vertices the walk reaches that solves the site-count equations: a vertex
weighs what it carries plus what its successors weigh (summed, except
that the alternatives of one dispatch site contribute their maximum), no
reachable vertex has a hole, and a successor reached inside a loop
weighs nothing. Any such solution is at least the least one, which is
the number of carrier sites one invocation can run through, so a root
weighing at most `N` in some solution runs through at most `N` sites. -/

/-- The weight of a vertex under a table, zero when the table lacks it. -/
def wOf (W : List (Vertex × Nat)) (v : Vertex) : Nat :=
  match W.find? (fun p => p.1 == v) with
  | some p => p.2
  | none => 0

def WalkEvent.targets : WalkEvent → List Vertex
  | .call t _ _ => [t]
  | .publish ts _ => ts
  | .hole => []

def WalkEvent.inLoop : WalkEvent → Bool
  | .call _ l _ => l
  | .publish _ l => l
  | .hole => false

def WalkEvent.isHole : WalkEvent → Bool
  | .hole => true
  | _ => false

/-- The dispatch groups a vertex's events name, each once. -/
def groupsOf (evs : List WalkEvent) : List Nat :=
  (evs.filterMap (fun | .call _ _ (some g) => some g | _ => none)).eraseDups

/-- What a vertex's successors contribute: ungrouped calls and publishes
by their sum, each dispatch group by its maximum. -/
def contrib (W : List (Vertex × Nat)) (evs : List WalkEvent) : Nat :=
  (evs.map (fun
    | .call t _ none => wOf W t
    | .publish ts _ => (ts.map (wOf W)).sum
    | _ => 0)).sum
  + ((groupsOf evs).map (fun g =>
      (evs.filterMap (fun
        | .call t _ (some g') => if g' == g then some (wOf W t) else none
        | _ => none)).foldl max 0)).sum

/-- One if the vertex carries one of the atoms. -/
def ownOf (atoms : List Atom) (row : WalkVertex) : Nat :=
  if row.atoms.any (fun a => atoms.contains a) then 1 else 0

/-- A vertex's row satisfies the equations at weight `w`. -/
def rowOk (W : List (Vertex × Nat)) (atoms : List Atom) (row : WalkVertex) (w : Nat) : Bool :=
  row.events.all (fun ev =>
    !ev.isHole
    && ev.targets.all (fun t => W.any (fun p => p.1 == t))
    && (!ev.inLoop || ev.targets.all (fun t => wOf W t == 0)))
  && w == ownOf atoms row + contrib W row.events

/-- `W` is a solution over the walked graph with every root in it. -/
def foldOk (m : Model) (atoms : List Atom) (roots : List Fn) (W : List (Vertex × Nat)) : Bool :=
  roots.all (fun r => W.any (fun p => p.1 == r))
  && W.all (fun p =>
      m.walk.any (fun row => row.v == p.1)
      && (m.walk.filter (fun row => row.v == p.1)).all (fun row => rowOk W atoms row p.2))

/-- What a claim says about a model. -/
def Claim.holds (m : Model) : Claim → Prop
  | .forbidReaches s d v av during =>
      ∀ a ∈ m.reachRoots s during av, ∀ b ∈ m.groupFns d, ¬ Reach m v av a b
  | .forbidReachesEffects s atoms v av during =>
      ∀ a ∈ m.reachRoots s during av, ∀ b, m.carriesAny b atoms = true → ¬ Reach m v av a b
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
  | .requireListens g cls =>
      ∀ r ∈ m.listensOf g, cls.admits r = true
  | .forbidBuilds g ty fields =>
      (∀ l ∈ m.groupLoci g, m.cleanOwner (.locus l) ty fields = true
          ∧ ∀ lb ∈ m.builtFrom (.locus l), m.cleanBuilt lb ty fields = true)
      ∧ ∀ a ∈ m.buildRoots g, ∀ b, BReach m a b →
          m.cleanOwner (.fn b) ty fields = true
          ∧ ∀ lb ∈ m.builtFrom (.fn b), m.cleanBuilt lb ty fields = true
  | .forbidFlows ty field sinks mods =>
      ∃ R, Summarizes m R ∧ ∀ r ∈ m.fnodes,
        (FUp m R (m.flowSource ty field sinks mods) r.id ∨ FDown m R (m.flowSource ty field sinks mods) r.id) →
          r.bad m sinks mods = false
  | .requireAttributed c =>
      ∀ r ∈ m.attribution, c ∈ r.classes → r.fn ∈ m.userClassed
  | .separateDomains a b =>
      ∀ p ∈ m.placedOf a, ∀ q ∈ m.placedOf b, p.domain ≠ q.domain
  | .coverSeed s g =>
      ∀ t ∈ m.seedTopicsOf s, ∃ l ∈ m.groupLoci g, l ∈ m.endpointLoci false t
  | .bound g atoms limit =>
      ∃ W, foldOk m atoms (m.groupFns g) W = true ∧ ∀ r ∈ m.groupFns g, wOf W r ≤ limit
  | .causes root allowed =>
      ∀ h, (∃ p, Reach m ⟨true, true⟩ [] root p ∧ ∃ e ∈ m.edges, e.kind = .bus ∧ e.src = p ∧ e.dst = h) →
        ∀ a ∈ m.effectsOf h, a ∈ allowed
  | .depends l declared =>
      ∀ l', Up m l l' → ∀ s ∈ m.subjectsOf l', s ∈ declared
  | .always P => m.sys.always P
  | .before e₁ e₂ => m.sys.before e₁ e₂
  | .apart as bs => m.sys.apart as bs
  | .eventually P G born => m.sys.eventually P G born
  | .conserves C G => m.sys.conserves C G

end HaleCore
