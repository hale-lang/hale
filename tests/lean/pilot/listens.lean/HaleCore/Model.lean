import HaleCore.Sys

namespace HaleCore

/-! # The model

The projection of a Hale program's canonical model (spec/model.md, F.40)
that the certified claim families read. Every sort is named by its row
index in the model's own table — a function by its `functions` index, a
locus declaration by its `loci` index, a topic by its `topics` index, a
group by its `groups` index, an instance by its `locus_instances` index,
a phase by its `phases` index, a seed by its `seeds` index, an execution
domain by its `thread_domains` index — so a row here is a row there, and
the emitter's `-- L_<sort>_<index>` comment beside each number is the
only place a display spelling appears. An effect-class atom is named by
its index in the package's own atom table (`MANIFEST.json` `atoms`),
which lists the spellings once.

The tables are finite lists in the model's canonical order. Nothing here
is computed from source; the compiler derives these rows and the
generated package states them. -/

/-- A function, by its `functions` index. -/
abbrev Fn := Nat
/-- A locus declaration, by its `loci` index. -/
abbrev Locus := Nat
/-- A topic, by its `topics` index. -/
abbrev Topic := Nat
/-- A claim group, by its `groups` index. -/
abbrev Group := Nat
/-- An arranged instance, by its `locus_instances` index. -/
abbrev Instance := Nat
/-- A lifecycle phase, by its `phases` index. -/
abbrev Phase := Nat
/-- An imported seed, by its `seeds` index. -/
abbrev Seed := Nat
/-- An execution domain, by its `thread_domains` index. -/
abbrev Domain := Nat
/-- An effect-class atom, by its index in the package's atom table. -/
abbrev Atom := Nat
/-- A wire subject, by its `subjects` index. -/
abbrev Subject := Nat
/-- A vertex of the walked graph: a function by its index, or an interior
vertex (a node of an absorbed stdlib body or a locus build the judgment
walks) by `functions.length + its offset`. -/
abbrev Vertex := Nat

/-- The relation an edge of the reachability graph comes from: a `calls`
row, or a bus hop a publish row and a subscribe row of one wire subject
make together. -/
inductive EdgeKind where
  | calls
  | bus
deriving DecidableEq, Repr

/-- One edge of the reachability graph, at set grain: a call from `src` to
`dst`, or a bus hop from a publishing function to a subscribing handler,
carrying the topic the hop is declared under when it is. -/
structure Edge where
  kind : EdgeKind
  src : Fn
  dst : Fn
  topic : Option Topic
deriving DecidableEq, Repr

/-- A claim group's resolved members: the functions a reachability claim
starts or ends at (a locus member expands to its summarized functions)
and the loci an endpoint claim counts. -/
structure GroupRow where
  group : Group
  fns : List Fn
  loci : List Locus
deriving DecidableEq, Repr

/-- A locus that publishes (`bus { publish T; }`) or subscribes to a topic:
the grain `require publishes`, `require subscribes` and `count` read. -/
structure EndpointRow where
  topic : Topic
  locus : Locus
deriving DecidableEq, Repr

/-- Which keys one registration of a keyed topic receives: every key
(`subscribe T as h`), the listed keys (`where key == 3`, or a replica
filter's instance index), or the keys no other registration takes
(`where key == _`). -/
inductive KeyFilter where
  | any
  | keys (ks : List Nat)
  | fallback
deriving DecidableEq, Repr

/-- One arranged instance's subscription to a keyed topic. -/
structure Registration where
  topic : Topic
  locus : Locus
  inst : Instance
  filter : KeyFilter
deriving DecidableEq, Repr

/-- The loss account of one topic's wire subject: whether the topic
swallows unmatched keys, the subscribers on the wire that shed under
load, and the sends on the wire that may discard. -/
structure Route where
  topic : Topic
  swallow : Bool
  shedding : List Fn
  discarding : List Fn
deriving DecidableEq, Repr

/-- A function and the lifecycle phase its body belongs to (`phase_of`):
what a `during <phase>` filter selects a root by. -/
structure PhaseRow where
  fn : Fn
  phase : Phase
deriving DecidableEq, Repr

/-- A function and effect-class atoms of it: those it performs or declares
itself (`directEffects`), or the known lower bound of everything it
reaches (`effects`). -/
structure LabelRow where
  fn : Fn
  atoms : List Atom
deriving DecidableEq, Repr

/-- The built-in classes a function DIRECTLY performs an operation of
(`Function.attribution`): the sites `require attributed(all C)` asks a
purpose of. -/
structure AttributionRow where
  fn : Fn
  classes : List Atom
deriving DecidableEq, Repr

/-- An arranged instance of a locus and the execution domain it is
placed in (`realizes` joined with `placed_in`). -/
structure Placement where
  inst : Instance
  locus : Locus
  domain : Domain
deriving DecidableEq, Repr

/-- A topic declared in an imported seed (`declared_in`). -/
structure SeedTopic where
  seed : Seed
  topic : Topic
deriving DecidableEq, Repr

/-- A function that publishes a topic from its body (`publishes`), at
function grain: how a free function of a group contributes a route. -/
structure FnPublish where
  fn : Fn
  topic : Topic
deriving DecidableEq, Repr

/-- One successor event of a walked vertex, as `bound` counts it: a call
(loop-nested or not; alternatives of one dispatch site share a group and
count by their maximum, an ungrouped call by its sum), a publish to the
handlers and bound adapter sends that take it, or a hole — an
unfollowable call, a computed subject, a truncated interior — past which
nothing is counted. -/
inductive WalkEvent where
  | call (to : Vertex) (inLoop : Bool) (group : Option Nat)
  | publish (takers : List Vertex) (inLoop : Bool)
  | hole
deriving DecidableEq, Repr

/-- A vertex of the walked graph: the atoms its body carries and its
successor events. -/
structure WalkVertex where
  v : Vertex
  atoms : List Atom
  events : List WalkEvent
deriving DecidableEq, Repr

/-- A locus and a wire subject one of its subscriptions names. -/
structure LocusSubject where
  locus : Locus
  subject : Subject
deriving DecidableEq, Repr

/-- `locus` has an upstream `src`: a publish that can deliver into one of
`locus`'s subscriptions is made by a function `src` owns, or by one such
a function transitively calls. -/
structure Upstream where
  locus : Locus
  src : Locus
deriving DecidableEq, Repr

/-- F.69 (GH #2223): a group declared as a set difference,
`group g = base except { … }`. The compiler states the group's members
(`GroupRow`) and, here, what it subtracted them from: `base`'s row and the
excluded functions and loci. `HaleCore.Check.defOk` holds the stated
members to the difference, so the subtraction is the kernel's to re-check,
not the compiler's to assert. -/
structure GroupDef where
  group : Group
  base : Group
  exFns : List Fn
  exLoci : List Locus
deriving DecidableEq, Repr

/-- The declaration that builds a listener (F.69, GH #2227): the function
whose body holds the site, or the locus for a site in a member no function
owns (a `params` default). A function of a group is in `groupFns`, a locus
in `groupLoci`, so a listener is a group's by the grain its owner has. -/
inductive Owner where
  | fn (f : Fn)
  | locus (l : Locus)
deriving DecidableEq, Repr

/-- One listener site (F.69, GH #2227): its owner and whether the address
it binds is a compile-time constant in the loopback class (`127.0.0.0/8`,
`::1`, `localhost`, a Unix socket path). An address the compiler could not
read is stated as not loopback: nothing is proved about it. -/
structure ListenRow where
  owner : Owner
  loopback : Bool
deriving DecidableEq, Repr

/-- A type a construction site builds (F.69, GH #2224), by its index in
the package's type table (`MANIFEST.json` `types`, which lists the
spellings once). -/
abbrev TypeName := Nat
/-- A field of a constructed value, by its index in the package's field
table (`MANIFEST.json` `fields`). -/
abbrev Field := Nat

/-- One construction site (F.69, GH #2224): its owner, the type it builds
(`none` for a literal whose type the compiler could not resolve), whether
that type is a standard-library locus — an interior whose `params`
defaults and hooks the walk does not enter — and the fields it sets (an
explicit field of the literal, or the field an assignment through a typed
receiver writes), and — for a row a locus owns in the default of one of its
params — that param: a literal supplying the param never evaluates it. -/
structure BuildRow where
  owner : Owner
  ty : Option TypeName
  interior : Bool
  fields : List Field
  param : Option Field
deriving DecidableEq, Repr

/-- Evaluating an owner's code builds a program locus (F.69, GH #2224),
with the params the literal supplies: a literal in a function's body or in
a locus's rows, or — transitively — a literal in a default such a build
evaluates. Building the locus evaluates its rows but the defaults of the
supplied params, and runs what its `runs` rows name. -/
structure LocusBuild where
  src : Owner
  locus : Locus
  supplied : List Field
deriving DecidableEq, Repr

/-- Evaluating an owner runs a function no call edge states (F.69,
GH #2224): a lifecycle hook building a locus runs (`birth` and `run` at
the literal, `drain` and `dissolve` when it goes), or a function a default
the owner evaluates calls — in a locus param's default (`param`), or in a
default a function's body leaves to a literal or a call. -/
structure RunRow where
  src : Owner
  fn : Fn
  param : Option Field
deriving DecidableEq, Repr

/-- A value of a declaration's data-dependence graph (F.69, GH #2226), by
its index in the package's flow table. -/
abbrev Node := Nat
/-- A call site of the data-dependence graph, by its index in the package's
call-site table. -/
abbrev Site := Nat

/-- What a value of the data-dependence graph is to a `forbid flows` law. -/
inductive FKind where
  /-- A parameter, `self`, a call's value, a field read, a literal or another
  value a body obtains: what a source can be. -/
  | value
  /-- An argument or a receiver of a call site: what a sink is. -/
  | arg
  /-- What a function hands back to its caller. -/
  | ret
  /-- A place the walk does not follow a value out of: a field of the locus,
  a write through a parameter, a bus hop's payload, a form's cell. -/
  | store
deriving DecidableEq, Repr

/-- One value of the data-dependence graph (F.69, GH #2226): its kind, the
named types it holds among the package's type table (`none` when the
checker left it untyped, which may hold any), and where it stands: a read of
a field the package's field table names (the receiver's type, `none` when
untyped, and the field); an argument (input `i + 1`) or the receiver
(input 0) of a call site; a parameter (input `i + 1`) or `self` (input 0)
of a function; a function's return; a call site's value. -/
structure FNode where
  id : Node
  kind : FKind
  holds : Option (List TypeName)
  read : Option (Option TypeName × Field)
  site : Option (Site × Nat)
  input : Option (Fn × Nat)
  ret : Option Fn
  result : Option Site
deriving DecidableEq, Repr

/-- Whom a call site calls (F.69, GH #2226): a function of the program; a
standard-library or builtin function by its public path (the edges say what
its value depends on); or a callee the walk cannot follow. -/
inductive FCallee where
  | fn (f : Fn)
  | outside (path : List String)
  | unknown
deriving DecidableEq, Repr

/-- One callee of a call site; a call through an interface has one per
method that can serve it. -/
structure FCall where
  site : Site
  callee : FCallee
deriving DecidableEq, Repr

/-- The model a package states. -/
structure Model where
  edges : List Edge := []
  groups : List GroupRow := []
  /-- The groups that are set differences (F.69, GH #2223). -/
  groupDefs : List GroupDef := []
  publishersAt : List EndpointRow := []
  subscribersAt : List EndpointRow := []
  /-- Route membership of literal endpoints on a declared wire.
  Excluded from named endpoint, count and coverage claims. -/
  literalPublishers : List EndpointRow := []
  literalSubscribers : List EndpointRow := []
  registrations : List Registration := []
  routes : List Route := []
  /-- The loci declared `@sealed`. -/
  sealed : List Locus := []
  /-- The listeners the program's declarations build (F.69, GH #2227). -/
  listens : List ListenRow := []
  /-- The construction sites the program's declarations hold (F.69,
  GH #2224). -/
  builds : List BuildRow := []
  /-- The program loci each owner's code builds. -/
  locusBuilds : List LocusBuild := []
  /-- What evaluating each owner runs beyond its call edges. -/
  runs : List RunRow := []
  /-- The types of the type table that are the standard library's: the
  ones an interior (a standard-library locus) can build. -/
  stdTypes : List TypeName := []
  /-- The values of the program's data-dependence graphs (F.69, GH #2226),
  one row per value, each id once. -/
  fnodes : List FNode := []
  /-- The explicit dependences within each declaration: `(from, to)`. -/
  fedges : List (Node × Node) := []
  /-- Each call site's callees. -/
  fcalls : List FCall := []
  phaseOf : List PhaseRow := []
  /-- The atoms each function performs or declares itself, its callees'
  left out (`Function.direct_effects`): what `effects(<class>)` in target
  position tests a function against, as the judgment does. -/
  directEffects : List LabelRow := []
  attribution : List AttributionRow := []
  /-- The functions that carry an author-written user effect class
  (`Function.carries_user_class`). -/
  userClassed : List Fn := []
  placements : List Placement := []
  seedTopics : List SeedTopic := []
  fnPublishes : List FnPublish := []
  /-- The walked graph `bound` counts over. -/
  walk : List WalkVertex := []
  /-- The derived effect atoms of a function (its known lower bound). -/
  effects : List LabelRow := []
  locusSubjects : List LocusSubject := []
  upstream : List Upstream := []
  /-- The program's transition system (F.69, LN4): stated for a package
  with a temporal law, empty otherwise. -/
  sys : Sys := {}
deriving Repr

namespace Model

/-- The functions of a group; none for a group the model lacks. -/
def groupFns (m : Model) (g : Group) : List Fn :=
  match m.groups.find? (fun r => r.group == g) with
  | some r => r.fns
  | none => []

/-- The loci of a group; none for a group the model lacks. -/
def groupLoci (m : Model) (g : Group) : List Locus :=
  match m.groups.find? (fun r => r.group == g) with
  | some r => r.loci
  | none => []

/-- The publisher or the subscriber endpoints. -/
def endpoints (m : Model) (publishers : Bool) : List EndpointRow :=
  if publishers then m.publishersAt else m.subscribersAt

/-- The distinct loci at one end of a topic, in table order. -/
def endpointLoci (m : Model) (publishers : Bool) (t : Topic) : List Locus :=
  (((m.endpoints publishers).filter (fun r => r.topic == t)).map (·.locus)).eraseDups

/-- Whether a function's body belongs to a phase. -/
def inPhase (m : Model) (f : Fn) (p : Phase) : Bool :=
  m.phaseOf.any (fun r => r.fn == f && r.phase == p)

/-- The roots of a reachability claim: the functions of the source
group, narrowed to a phase when the claim says `during`. -/
def roots (m : Model) (g : Group) (during : Option Phase) : List Fn :=
  match during with
  | none => m.groupFns g
  | some p => (m.groupFns g).filter (fun f => m.inPhase f p)

/-- Whether a function carries one of the atoms (`effects(<class>)`,
the class expanded to its atoms). -/
def carriesAny (m : Model) (f : Fn) (atoms : List Atom) : Bool :=
  m.directEffects.any (fun r => r.fn == f && r.atoms.any (fun a => atoms.contains a))

/-- The topics declared in a seed, in table order. -/
def seedTopicsOf (m : Model) (s : Seed) : List Topic :=
  ((m.seedTopics.filter (fun r => r.seed == s)).map (·.topic)).eraseDups

/-- The routes of a group: every topic a locus of the group publishes
or subscribes, and every topic a function of the group publishes
(`route_loss::group_routes`, at topic grain). -/
def routesOf (m : Model) (g : Group) : List Topic :=
  let loci := m.groupLoci g
  let fns := m.groupFns g
  let atLoci := (m.publishersAt ++ m.subscribersAt ++ m.literalPublishers ++ m.literalSubscribers).filter (fun r => loci.contains r.locus)
  let byFn := m.fnPublishes.filter (fun r => fns.contains r.fn)
  (atLoci.map (·.topic) ++ byFn.map (·.topic)).eraseDups

/-- The known effect atoms of a function. -/
def effectsOf (m : Model) (f : Fn) : List Atom :=
  match m.effects.find? (fun r => r.fn == f) with
  | some r => r.atoms
  | none => []

/-- The loci upstream of one locus. -/
def upstreamOf (m : Model) (l : Locus) : List Locus :=
  (m.upstream.filter (fun u => u.locus == l)).map (·.src)

/-- The subjects a locus subscribes. -/
def subjectsOf (m : Model) (l : Locus) : List Subject :=
  (m.locusSubjects.filter (fun r => r.locus == l)).map (·.subject)

/-- The placed instances of a group's loci. -/
def placedOf (m : Model) (g : Group) : List Placement :=
  m.placements.filter (fun p => (m.groupLoci g).contains p.locus)

/-- Whether a listener's owner is a member of a group: a function among the
group's functions, a locus among its loci. -/
def ownsIn (m : Model) (g : Group) : Owner → Bool
  | .fn f => (m.groupFns g).contains f
  | .locus l => (m.groupLoci g).contains l

/-- The listeners a group's members build. -/
def listensOf (m : Model) (g : Group) : List ListenRow :=
  m.listens.filter (fun r => m.ownsIn g r.owner)

/-- The construction sites an owner holds (F.69, GH #2224). -/
def buildsOf (m : Model) (o : Owner) : List BuildRow :=
  m.builds.filter (fun r => r.owner == o)

/-- The program loci evaluating an owner builds, each with the params
supplied. -/
def builtFrom (m : Model) (o : Owner) : List LocusBuild :=
  m.locusBuilds.filter (fun r => r.src == o)

/-- What evaluating an owner runs beyond its call edges. -/
def runsOf (m : Model) (o : Owner) : List RunRow :=
  m.runs.filter (fun r => r.src == o)

/-- A value's row; `none` for a value the model lacks. -/
def fnode (m : Model) (n : Node) : Option FNode :=
  m.fnodes.find? (fun r => r.id == n)

/-- A call site's callees. -/
def calleesOf (m : Model) (s : Site) : List FCallee :=
  (m.fcalls.filter (fun c => c.site == s)).map (·.callee)

/-- The call site and input an argument or a receiver binds. -/
def argAt (m : Model) (n : Node) : Option (Site × Nat) :=
  (m.fnode n).bind (·.site)

/-- A call site's value. -/
def resultOf (m : Model) (s : Site) : Option Node :=
  (m.fnodes.find? (fun r => r.result == some s)).map (·.id)

/-- A function's input: `self` at 0, its parameter `i` at `i + 1`. -/
def inputOf (m : Model) (f : Fn) (i : Nat) : Option Node :=
  (m.fnodes.find? (fun r => r.input == some (f, i))).map (·.id)

/-- A function's return. -/
def retOf (m : Model) (f : Fn) : Option Node :=
  (m.fnodes.find? (fun r => r.ret == some f)).map (·.id)

/-- The values that depend on `n` directly, within its declaration. -/
def fsucc (m : Model) (n : Node) : List Node :=
  (m.fedges.filter (fun e => e.1 == n)).map (·.2)

end Model

/-- A route that loses nothing silently. -/
def Route.lossless (r : Route) : Bool :=
  !r.swallow && r.shedding.isEmpty && r.discarding.isEmpty

end HaleCore
