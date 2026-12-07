namespace HaleCore

/-! # The model

The projection of a Hale program's canonical model (spec/model.md, F.40)
that the LN1 claim families read. Every sort is named by its row index
in the model's own table — a function by its `functions` index, a locus
declaration by its `loci` index, a topic by its `topics` index, a group
by its `groups` index, an instance by its `locus_instances` index — so a
row here is a row there, and the emitter's `-- L_<sort>_<index>` comment
beside each number is the only place a display spelling appears.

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

/-- The model a package states. -/
structure Model where
  edges : List Edge := []
  groups : List GroupRow := []
  publishersAt : List EndpointRow := []
  subscribersAt : List EndpointRow := []
  registrations : List Registration := []
  routes : List Route := []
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

end Model

end HaleCore
