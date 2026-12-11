//! Relation tables — typed rows, each with its own fields, proof
//! obligations, and (later) witness rendering.
//!
//! Two laws:
//!
//! 1. **Resolved rows only.** An unresolved callee, computed
//!    subject, or dynamic endpoint is a [`Hole`], never a row with a
//!    stringly placeholder — the fail-closed vocabulary depends on
//!    unknowns being typed residue, not fake edges.
//! 2. **Facts, not conclusions.** Direct-call eligibility, static
//!    dispatch buckets, and placement specialization are lowering
//!    plans derived FROM these rows (Change 8); they never appear
//!    here as if authored.
//!
//! [`Hole`]: crate::hole::Hole

use crate::ids::{
    EntityRef,
    BindingId, FunctionId, GroupId, LocusDeclId, LocusInstanceId, PayloadContractId, PhaseId,
    ProvenanceId, SeedId, SubjectId, ThreadDomainId, TopicId,
};
use crate::keys::{Capacity, KeyDomain, KeyPredicate, PublishDisposition, ShedPolicy};

/// `member_of(function, locus)`.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct MemberOf {
    /// The member.
    pub function: FunctionId,
    /// The locus declaring it.
    pub locus: LocusDeclId,
    /// The member's declaration site.
    pub provenance: ProvenanceId,
}

/// `listens(owner, transport, address)` (F.69, GH #2227): one site where
/// a declaration of the program builds a listening transport — a
/// `std::http::Server`, a `std::io::tcp::Listener` or `Acceptor`, a
/// `std::io::udp::Reader`, a `std::io::udp::bind` call, or the transport
/// of an `api::serve` site — with the address it binds, as the checker
/// could read it at compile time. The owner is the function whose body
/// holds the site (a method, a hook, a free fn), or the locus itself for
/// a site in a `params` default or another member no function owns.
/// `require listens(all G, loopback)` quantifies over these rows.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Listens {
    /// The declaration that builds the listener: a `Function` or a
    /// `LocusDecl`, never another kind.
    pub owner: EntityRef,
    /// The listener as the author names it (`std::http::Server`,
    /// `api::serve`, `std::io::udp::bind`): display text, never a join key.
    pub transport: String,
    /// The address bound, as far as the checker can see it.
    pub address: ListenAddress,
    /// The site: the literal, the call or the serve site.
    pub provenance: ProvenanceId,
}

/// Where a listener binds, as the checker read it (F.69, GH #2227).
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub enum ListenAddress {
    /// A TCP or UDP host, a compile-time constant: a string literal, a
    /// `const` of one, the stdlib's default for a field the literal
    /// leaves out, or the host half of an `api::serve` transport's
    /// `bind:`.
    Host(String),
    /// A Unix socket path, a compile-time constant: loopback by nature.
    Unix(String),
    /// An address the checker cannot prove constant; the text says why
    /// ("it reads `self.host`"). Fails every address class.
    Unknown(String),
}

impl ListenAddress {
    /// Whether the address is in the `loopback` class: a Unix socket, or
    /// a constant host that is `localhost`, an IPv4 address in
    /// `127.0.0.0/8`, `::1`, or the IPv4-mapped form of one of those. An
    /// unknown address is in no class.
    pub fn is_loopback(&self) -> bool {
        match self {
            ListenAddress::Unix(_) => true,
            ListenAddress::Host(h) => is_loopback_host(h),
            ListenAddress::Unknown(_) => false,
        }
    }
}

/// Whether a constant host spelling names the loopback interface:
/// `localhost` (any case), an IPv4 address whose first octet is 127, the
/// IPv6 `::1` (bracketed or not, any zero spelling), or an IPv4-mapped
/// IPv6 address of a loopback IPv4 address. A hostname other than
/// `localhost` resolves at run time and is not one.
pub fn is_loopback_host(host: &str) -> bool {
    let h = host.trim();
    let h = h.strip_prefix('[').and_then(|r| r.strip_suffix(']')).unwrap_or(h);
    if h.eq_ignore_ascii_case("localhost") {
        return true;
    }
    match h.parse::<std::net::IpAddr>() {
        Ok(std::net::IpAddr::V4(v4)) => v4.is_loopback(),
        Ok(std::net::IpAddr::V6(v6)) => v6.is_loopback() || v6.to_ipv4_mapped().is_some_and(|v4| v4.is_loopback()),
        Err(_) => false,
    }
}

/// `builds(owner, type, fields)` (F.69, GH #2224): one site where a
/// declaration of the program constructs a value of a struct or locus
/// type and sets fields of it — a literal `T { f: … }` by the fields it
/// writes, or a later assignment `x.f = …` through a receiver the walk can
/// type (`how`). The owner is the function whose body holds the site (a
/// method, a hook, a free fn), or the locus itself for a site in a
/// `params` default or another member no function owns. A literal of a
/// program record type evaluates the defaults of the fields it leaves
/// out, so the literals those defaults hold are the builder's sites too.
/// `forbid builds(G, T { f })` quantifies over these rows, transitively
/// through the calls and the locus builds the group's bodies make.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Builds {
    /// The declaration that holds the site: a `Function` or a
    /// `LocusDecl`, never another kind.
    pub owner: EntityRef,
    /// The type constructed, as far as the checker resolved it.
    pub ty: BuiltType,
    /// The fields the site sets, sorted and distinct. Empty for a literal
    /// that sets none (`L { }`), stated for the locus build the walk
    /// follows into `L`'s defaults and hooks.
    pub fields: Vec<String>,
    /// How the fields are set.
    pub how: BuildKind,
    /// For a site a locus owns in the default of one of its params, that
    /// param: a literal of the locus that supplies the param never
    /// evaluates the default, so the site is not built through it.
    /// `None` for every other site.
    pub default_of: Option<String>,
    /// The literal, or the assignment.
    pub provenance: ProvenanceId,
}

/// The type a construction site builds (F.69, GH #2224).
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub enum BuiltType {
    /// A type the checker resolved: `name` is the canonical post-merge
    /// symbol (a program type's or locus's raw name, an imported seed's
    /// mangled name, a stdlib locus's runtime name) and `display` the
    /// author's spelling. `opaque` marks a standard-library locus: an
    /// interior whose `params` defaults and hooks the walk does not enter,
    /// so what it does with a field it is handed is unseen.
    Known {
        name: String,
        display: String,
        opaque: bool,
    },
    /// A literal whose type path the checker could not resolve to a
    /// declaration; the text says what was written. Its fields are set
    /// on a type the walk cannot see: a law naming any of them is
    /// uncertified.
    Unknown(String),
}

impl BuiltType {
    /// The canonical name, when the type is known.
    pub fn name(&self) -> Option<&str> {
        match self {
            BuiltType::Known { name, .. } => Some(name),
            BuiltType::Unknown(_) => None,
        }
    }

    /// The author's spelling, or what was written.
    pub fn display(&self) -> &str {
        match self {
            BuiltType::Known { display, .. } => display,
            BuiltType::Unknown(w) => w,
        }
    }
}

/// How a construction site sets its fields (F.69, GH #2224).
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub enum BuildKind {
    /// An explicit field of a literal, `T { f: … }`.
    Literal,
    /// An assignment after construction, `x.f = …`, through a receiver
    /// the walk typed as `T`.
    Assign,
    /// A call an evaluated default makes (a locus param's default, or a
    /// default a literal or a call leaves, evaluated by its builder or its
    /// caller), which no call row of a function states: `ty` is the
    /// function called (`Known` by its raw name) or `Unknown` with why the
    /// walk cannot follow it, and `fields` is empty. The construction walk
    /// steps into the function.
    Call,
}

impl BuildKind {
    /// The verb a diagnostic uses.
    pub fn verb(self) -> &'static str {
        match self {
            BuildKind::Literal => "builds",
            BuildKind::Assign => "assigns",
            BuildKind::Call => "calls",
        }
    }
}

/// A value of one declaration's data-dependence graph (F.69, GH #2226).
/// Every node is local to its owner (a `Function`, or a `LocusDecl` for
/// a root no function owns); a call's nodes and the sites are numbered
/// by the owner's walk, in source order.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub enum FlowNode {
    /// A declared parameter of the owner, by position.
    Param(u32),
    /// `self`: a method's or hook's receiver, a locus root's locus.
    SelfValue,
    /// What the owner hands back to its caller: a `return`'s value, the
    /// body's tail, a `fail`'s payload.
    Ret,
    /// An argument of call site `call`, by position.
    Arg { call: u32, index: u32 },
    /// The receiver of call site `call`, a method call's.
    Receiver { call: u32 },
    /// The value call site `call` evaluates to.
    Result { call: u32 },
    /// A field read `e.f` (its row says of which type and which field).
    Read { site: u32 },
    /// A value the body obtains other than through a parameter, a call or
    /// a field read: a literal, a failure handler's payload, a name or a
    /// default the walk did not resolve (its row says which).
    Value { site: u32 },
    /// A place the walk does not follow a value out of (its row says
    /// which): a field of the locus, a write through a parameter, a bus
    /// hop's payload, a form's cell, a violation's payload.
    Store { site: u32 },
}

/// What a node's value's type holds (F.69, GH #2226).
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub enum FlowType {
    /// The checker typed the value: every named type it holds — its own,
    /// a generic's arguments, a record's or an enum's field and payload
    /// types, transitively; a locus, a handle on its state, holds itself
    /// alone — by canonical name, sorted.
    Typed(Vec<String>),
    /// The checker left the value untyped; the text says where. A source
    /// type may be in it, so it fails every law it could break closed.
    Untyped(String),
}

/// What a node is, beyond its place in the graph (F.69, GH #2226).
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub enum FlowDetail {
    /// Nothing more: a parameter, `self`, the return, an argument, a
    /// receiver, a call's value.
    Plain,
    /// A field read: the receiver's type by canonical name (`None` when
    /// the checker left it untyped) and the field read.
    Read { receiver: Option<String>, field: String },
    /// A value or a store, with what it is in the author's terms.
    Note(String),
}

/// `flow_nodes(owner, node)` (F.69, GH #2226): one value of a
/// declaration's data-dependence graph, with its type as the checker gave
/// it. Complete by construction: a value the checker left untyped is a
/// row typed `Untyped`, never a hole.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct FlowNodeRow {
    /// A `Function` or a `LocusDecl`, never another kind.
    pub owner: EntityRef,
    /// The value, local to the owner.
    pub node: FlowNode,
    /// The value's type; `None` for the return and a store, whose types
    /// no law reads.
    pub ty: Option<FlowType>,
    /// What the value is beyond its place: a field read's receiver type
    /// and field, a value's or a store's note.
    pub detail: FlowDetail,
    /// The expression, the binding or the declaration.
    pub provenance: ProvenanceId,
}

/// Whom a call site calls, to the data-dependence walk (F.69, GH #2226).
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub enum FlowCallee {
    /// A function of the program: its arguments are its parameters, its
    /// receiver its `self`, its return the call's value.
    Function(FunctionId),
    /// A standard-library or builtin function or member, an enum
    /// constructor, by its public path: the walk does not enter it, and
    /// the call's value depends on every argument and the receiver.
    Outside(String),
    /// A callee the walk cannot follow, and why (a function value, a
    /// method on an untyped receiver): its value depends on every
    /// argument, and what it does with them is unseen.
    Unknown(String),
}

/// `flow_calls(owner, call, callee)` (F.69, GH #2226): one call site of a
/// declaration's data-dependence graph. A call through an interface is a
/// row per method that can serve it, all sharing `call`.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct FlowCall {
    /// The declaration whose body holds the call: a `Function` or a
    /// `LocusDecl`.
    pub owner: EntityRef,
    /// The call's ordinal in the owner's walk, which its `Arg`,
    /// `Receiver` and `Result` nodes carry.
    pub call: u32,
    /// Whom it calls.
    pub callee: FlowCallee,
    /// The call expression.
    pub provenance: ProvenanceId,
}

/// `flow_edges(owner, from, to)` (F.69, GH #2226): `to`'s value depends
/// on `from`'s, by explicit data flow within the owner — an assignment, a
/// binding, a field read of a dependent receiver, an operator, a literal's
/// field, a standard-library call's argument. A step across a call is the
/// call row's, never an edge.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct FlowEdge {
    /// The declaration both ends belong to.
    pub owner: EntityRef,
    /// The value depended on.
    pub from: FlowNode,
    /// The value that depends on it.
    pub to: FlowNode,
}

/// The host half of an `api::serve` transport's `bind:` (`host:port`),
/// as the api runtime reads it (`__api_bind_host`): the text before the
/// last colon when there is one and it is not the first character, else
/// the runtime's default, `127.0.0.1`. A bracketed IPv6 host keeps its
/// brackets, which [`is_loopback_host`] strips.
pub fn bind_host(bind: &str) -> String {
    match bind.rfind(':') {
        Some(colon) if colon > 0 => bind[..colon].to_string(),
        _ => "127.0.0.1".to_string(),
    }
}

/// `phase_of(function, phase)`.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct PhaseOf {
    /// The hook, mode, or handler.
    pub function: FunctionId,
    /// The lifecycle phase it runs in.
    pub phase: PhaseId,
    /// The hook's declaration site.
    pub provenance: ProvenanceId,
}

/// `declared_in(entity, seed)`.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct DeclaredIn {
    /// The declared entity, in whichever sort it belongs to.
    pub entity: crate::ids::EntityRef,
    /// The seed that declares it.
    pub seed: SeedId,
    /// The declaration site, in that seed's file.
    pub provenance: ProvenanceId,
}

/// `realizes(instance, locus_decl)`.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Realizes {
    /// The statically exact instance.
    pub instance: LocusInstanceId,
    /// The declaration it realizes.
    pub decl: LocusDeclId,
    /// The param or literal that gives the instance birth.
    pub provenance: ProvenanceId,
}

/// `owns(parent_instance, child_instance)` — the lifecycle tree.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Owns {
    /// The owning instance.
    pub parent: LocusInstanceId,
    /// The owned instance. One child has exactly one parent.
    pub child: LocusInstanceId,
    /// The param or birth expression establishing ownership.
    pub provenance: ProvenanceId,
}

/// How a resolved call dispatches. The *fact* of the mechanism —
/// which lowering flavor it gets (direct call, static bucket, local
/// queue) is a `DispatchPlan` conclusion, not a model row.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub enum DispatchKind {
    Direct,
    /// Dispatch through an interface, fanned to a conformer in the
    /// closed world. `interface` is the contract's canonical name;
    /// one authored site yields one row per conformer.
    Interface {
        interface: String,
    },
    /// A contracted through-stdlib path: the artifact deliberately
    /// hides stdlib interiors, but the endpoints are exact.
    ViaStdlib,
}

/// `calls(caller, callee)` at SITE grain — resolved calls only
/// (law 1 above). One row per call site: two sites sharing
/// endpoints but differing in loop/boundedness facts are two rows,
/// each with its own provenance span (witnesses point at sites).
/// `site` is the 0-based source-order ordinal of the site within
/// its caller — stable under source motion as long as relative
/// order holds, which is the same stability class as the shape
/// hash. Endpoint-grained projections (the artifact's merged
/// `calls` relation) are DERIVED by conservative merge: `in_loop`
/// and `unbounded` OR together, never dropped.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Call {
    /// The caller.
    pub from: FunctionId,
    /// The resolved callee. Unresolved callees are holes, never rows.
    pub to: FunctionId,
    /// How this site reaches the callee. An interface site yields one
    /// row per conformer, all sharing `site`.
    pub dispatch: DispatchKind,
    /// Source-order site ordinal within `from` (see above).
    pub site: u32,
    /// The site sits inside a loop.
    pub in_loop: bool,
    /// The site's per-activation repetition is not statically
    /// bounded (the topology model keeps loop and unbounded as
    /// separate facts; so does this schema).
    pub unbounded: bool,
    /// The call expression — what a witness points at.
    pub provenance: ProvenanceId,
}

/// `publishes(function, subject)` at SITE grain, with the site's
/// key domain and declared loss disposition. The endpoint identity
/// is the WIRE SUBJECT — literal (`publish "orders.created"`) and
/// declared-topic publishes are both real endpoints; when a
/// declared topic exists, `declared_topic` links it (and its
/// subject must agree — validated). Synthesizing a fake Topic for
/// a literal subject would corrupt the declared-topic sort and the
/// legacy hash. One function may publish one subject from several
/// sites with DIFFERENT dispositions — each its own row.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Publish {
    /// The function containing the send.
    pub function: FunctionId,
    /// The wire subject sent to. This, not `declared_topic`, is what
    /// delivery joins on.
    pub subject: SubjectId,
    /// `Some` when a declared topic covers this endpoint; its
    /// subject must equal `subject`.
    pub declared_topic: Option<TopicId>,
    /// The endpoint's payload contract. A literal endpoint carries
    /// its `of type T` here (the checked fact BusGraph keeps); a
    /// declared endpoint's payload must agree with its topic's
    /// (validated).
    pub payload: PayloadContractId,
    /// Source-order site ordinal within `function`.
    pub site: u32,
    /// The send is loop-nested (GH #476 Change 5d — a bus carrier
    /// reached from inside a loop repeats per iteration).
    pub in_loop: bool,
    /// `Some` iff the declared topic is keyed (validated both
    /// ways) — an undeclared or unkeyed endpoint has no key domain
    /// to invent.
    pub key_domain: Option<KeyDomain>,
    /// What the send declared should happen if the cell cannot be
    /// delivered.
    pub disposition: PublishDisposition,
    /// The send expression (`T <- v`).
    pub provenance: ProvenanceId,
}

/// `subscribes(topic, handler)` with the subscription's key
/// predicate and bounds — the raw facts `may_deliver`/`must_deliver`
/// derive from.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Subscribe {
    /// The wire subject or pattern — wildcard subscriptions
    /// (`subscribe "orders.**"`) are subject-only endpoints.
    pub subject: SubjectId,
    /// `Some` when a declared topic covers this endpoint; subjects
    /// must agree (validated).
    pub declared_topic: Option<TopicId>,
    /// The endpoint's payload contract (`of type T` on literal /
    /// wildcard subscriptions; must agree with a declared topic's
    /// payload).
    pub payload: PayloadContractId,
    /// The method the delivered cell invokes.
    pub handler: FunctionId,
    /// Source-order ordinal of the subscription declaration within
    /// its locus's bus block — two subscriptions of one topic by
    /// one handler with different filters are two rows.
    pub site: u32,
    /// The filter half of delivery — which keys this subscription
    /// accepts.
    pub key_predicate: KeyPredicate,
    /// The subscription's declared queue bound, if any.
    pub capacity: Capacity,
    /// What to drop when that bound is reached.
    pub shed: ShedPolicy,
    /// The `subscribe` clause in the locus's bus block.
    pub provenance: ProvenanceId,
}

/// `member_of_group(group, member)` — one row per RESOLVED group
/// member (loci and free fns; globs enumerated). This is the
/// normalized grain judgments quantify over. It is deliberately
/// NOT the authored grain: the legacy artifact hashes the selector
/// list AS WRITTEN (`lib::*` stays unexpanded), so projection
/// reads [`GroupSelector`] — `{ lib::* }` and `{ lib::A, lib::B }`
/// may resolve to identical membership yet MUST keep distinct
/// shapes.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct GroupMember {
    /// The group.
    pub group: GroupId,
    /// One resolved member. Globs arrive here already enumerated.
    pub member: crate::ids::EntityRef,
    /// The selector that admitted this member.
    pub provenance: ProvenanceId,
}

/// One authored selector of a group declaration, in authored order
/// (`ordinal`). The authored spelling is the fact the legacy hash
/// covers; `GroupMember` carries the resolution.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum SelectorForm {
    /// A single named member — canonical reference plus the
    /// authored display spelling (`DeltaStore`, `lib::A`).
    Named {
        member: crate::ids::EntityRef,
        display: String,
    },
    /// A trailing glob over a seed's exports, kept UNEXPANDED as
    /// authored (`lib::*`) — a zero-member glob is still a
    /// selector row even though it contributes no members.
    SeedGlob { seed: SeedId, display: String },
    /// `role R`, kept as authored: the handlers a holder of the role may
    /// call, resolved into `GroupMember` rows as method-grained
    /// `Function` members (`role reader`).
    Role { role: String, display: String },
    /// `std::log::*`, kept as authored: a stdlib module, whose bodies
    /// are absorbed stdlib interiors rather than entities, so it adds
    /// no `GroupMember` row. A walk masks (`avoiding`) or stops at
    /// (a `forbid reaches` target) every absorbed node the module
    /// declares, by [`crate::AbsorbedNode::decl`].
    StdModule { module: String, display: String },
    /// `program`, the built-in group: every fn-bearing declaration of
    /// the closing entrypoint's own seed, resolved into `GroupMember`
    /// rows like a named member.
    Program,
    /// F.69 (GH #2223): a set difference's base when it is a declared
    /// group (`group g = wide except { … }`); `Program` is the base
    /// when it is the built-in. The base's members are the group's
    /// `GroupMember` rows before the exclusions.
    Base { group: GroupId, display: String },
    /// F.69 (GH #2223): one exclusion of a set difference, as authored
    /// (`cli_commands`, `main`, `lib::*`). Its resolution is the group's
    /// `group_exclusions` rows; the `GroupMember` rows already leave
    /// them out.
    Except { display: String },
}

/// `group_selector(group, ordinal)` — the authored selector list.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct GroupSelector {
    /// The group this selector belongs to.
    pub group: GroupId,
    /// 0-based authored position — the artifact hashes the list
    /// ordered, so order is a semantic fact.
    pub ordinal: u32,
    /// The selector as authored — named member or unexpanded glob.
    pub selector: SelectorForm,
    /// The selector's position in the group declaration.
    pub provenance: ProvenanceId,
}

/// A known-DEAD interface dispatch: a call through an interface no
/// locus in the closed world conforms to. NOT a hole — an
/// uninhabited interface has no values, so the site contributes no
/// edge and does not prevent certification (`exact_calls` stays
/// claimable). Retained as a row because a conformer appearing
/// later must change the model shape — exactly why the topology
/// artifact records it inside the hashed half.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct DeadInterfaceCall {
    /// The caller holding the uninhabited dispatch.
    pub from: FunctionId,
    /// Source-order site ordinal within `from`.
    pub site: u32,
    /// The uninhabited interface's canonical name.
    pub interface: String,
    /// The dispatched method name.
    pub method: String,
    /// The call expression, retained so a later conformer has a site to
    /// attach to.
    pub provenance: ProvenanceId,
}

/// `declares_publish(locus, subject)` — a DECLARED publisher end
/// (`bus { publish Orders; }`), distinct from [`Publish`]'s
/// site-grained send expressions. The `require publishes(...)`
/// claim semantics quantify over declared ends: a locus that
/// declares the end but never sends still publishes in the
/// endpoint sense, and dropping this row while claiming
/// `exact_bus_endpoints` was review round 7's catch.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct DeclaresPublish {
    /// The locus declaring the end.
    pub locus: LocusDeclId,
    /// The declared wire subject.
    pub subject: SubjectId,
    /// `Some` when a declared topic covers the end; subject and
    /// payload agreement validated exactly as for `Publish`.
    pub declared_topic: Option<TopicId>,
    /// The end's payload contract.
    pub payload: PayloadContractId,
    /// The `publish` clause in the bus block.
    pub provenance: ProvenanceId,
}

/// `placed_in(instance, thread_domain)`.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct PlacedIn {
    /// The placed instance.
    pub instance: LocusInstanceId,
    /// The thread domain it runs on.
    pub domain: ThreadDomainId,
    /// The placement clause, or the inheriting parent's.
    pub provenance: ProvenanceId,
}

/// A resolved CPU set (sorted, deduplicated core indices).
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct CoreSet(pub Vec<u32>);

/// `affined_to(thread_domain, cores)`.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct AffinedTo {
    /// The thread domain being pinned.
    pub domain: ThreadDomainId,
    /// The resolved cores, sorted and deduplicated.
    pub cores: CoreSet,
    /// The affinity clause.
    pub provenance: ProvenanceId,
}

/// `binds(topic, binding)` — the topic crosses a process boundary
/// through this transport.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct TopicBinding {
    /// The topic that crosses the boundary.
    pub topic: TopicId,
    /// The transport it crosses through.
    pub binding: BindingId,
    /// The binding declaration.
    pub provenance: ProvenanceId,
}

/// A supervision policy as declared (ops vocabulary + retry bound),
/// kept as authored strings at Change 1 — the artifact already
/// serializes this row shape (schema 1.10).
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct SupervisionPolicy {
    /// The recovery operations the handler body performs, as authored
    /// (`restart`, `quarantine`, ...), in source order.
    pub ops: Vec<String>,
    /// The literal as WRITTEN — i64 like the legacy artifact, which
    /// serializes any int literal the parser accepted (`for
    /// 4294967296` is check-clean; a narrower type here silently
    /// truncated it — review round 13).
    pub retry_bound: Option<i64>,
}

/// What an `on_failure` handler supervises. Usually a declared
/// locus — but transport supervision is shipped surface (GH #233:
/// `on_failure(t: std::bus::UnixTransport, err: ClosureViolation)`),
/// and a substrate type is not a locus declaration. External
/// carries the canonical type name rather than pretending.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub enum SupervisedRef {
    Locus(LocusDeclId),
    /// A supervised non-locus (substrate transport, external
    /// boundary), by canonical type name.
    External(String),
}

/// `supervises(parent, child, error_type, policy)` — one row per
/// `on_failure` handler. Two handlers supervising the same child
/// for DIFFERENT error types are distinct policies (the schema-1.10
/// supervision section is per-handler), so the error type is part
/// of the row and its canonical key.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Supervises {
    /// The supervising locus — the one declaring `on_failure`.
    pub parent: LocusDeclId,
    /// What is supervised. Usually a locus declaration; a supervised
    /// transport is `External`.
    pub child: SupervisedRef,
    /// The handled error/violation type's canonical name.
    pub error_type: String,
    /// The recovery vocabulary and retry bound this handler declares.
    pub policy: SupervisionPolicy,
    /// Authored declaration order across the bundle walk. Handler
    /// order is an authored fact the legacy artifact depends on:
    /// its encoder collects handlers in source order and
    /// stable-sorts by (locus, child) only, so handlers sharing
    /// both serialize in authored order, not error-type order
    /// (review round 11). PART OF THE CANONICAL KEY: two handlers
    /// with identical (parent, child, error_type) signatures are
    /// check-clean and both serialize in the legacy artifact, so
    /// the model must hold both rows (review round 14).
    pub authored_ordinal: u32,
    /// The `on_failure` declaration.
    pub provenance: ProvenanceId,
}

/// One per-call COST the model can see inside a function body
/// (GH #476 Change 5h) — what the quantitative `@budget` laws
/// count over.
///
/// Site-grained on purpose, exactly like `Publish`: a per-call
/// budget is a statement about ONE invocation, so whether the site
/// sits inside a loop is the difference between a finite count and
/// an unbounded one. Collapsing sites to a per-function total
/// before the judgment throws away the site that saturates.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct CostSite {
    /// The function the cost is attributed to.
    pub function: FunctionId,
    /// Which cost this is — and therefore its grain: `Alloc`/`Block`
    /// are occurrences, `FrameBytes` is one row per function.
    pub dimension: CostDimension,
    /// How much this site costs, in the dimension's own unit.
    pub amount: u64,
    /// Inside a loop — a per-call bound cannot survive it.
    pub in_loop: bool,
    /// The allocation or blocking site. For `FrameBytes`, the
    /// function's own declaration. Part of the row's canonical key,
    /// since cost rows carry no site ordinal.
    pub provenance: ProvenanceId,
}

/// The cost dimensions the model records DIRECTLY. Deliberately
/// short: `publish` and `fanout` are NOT here, because
/// `relations.publishes` plus the delivery join already answer
/// them, and a second copy would be a second authority.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub enum CostDimension {
    /// One arena allocation the summary can see.
    Alloc,
    /// One blocking operation.
    Block,
    /// This function's own stack frame, in bytes — an estimate from
    /// declared shapes, not measured from codegen. Recorded once
    /// per function, never inside a loop.
    FrameBytes,
}

impl CostDimension {
    pub fn as_str(self) -> &'static str {
        match self {
            CostDimension::Alloc => "alloc",
            CostDimension::Block => "block",
            CostDimension::FrameBytes => "frame_bytes",
        }
    }
}

#[cfg(test)]
mod bind_tests {
    use super::*;
    #[test]
    fn an_ipv6_bind_splits_at_the_last_colon_and_is_loopback_in_brackets() {
        assert_eq!(bind_host("[::1]:9000"), "[::1]");
        assert!(is_loopback_host("[::1]"));
        assert!(is_loopback_host("::1"));
        assert!(!is_loopback_host("[::]"));
        assert_eq!(bind_host("127.0.0.1:8080"), "127.0.0.1");
        assert_eq!(bind_host("9000"), "127.0.0.1");
        // no host before the port: the loopback, as the hubs bind it
        assert_eq!(bind_host(":9000"), "127.0.0.1");
    }
}

/// `runs_under(instance, principal)` (F.69, LN4; F.41's second phase).
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct RunsUnder {
    /// The statically exact instance.
    pub instance: LocusInstanceId,
    /// The principal it runs under.
    pub principal: crate::ids::PrincipalId,
    /// Its declaration names the principal (`@runs_under(P)`); otherwise
    /// it is inherited down the `owns` tree.
    pub declared: bool,
    /// The annotation, or the instance's birth when inherited.
    pub provenance: ProvenanceId,
}

/// What triggers a step of the transition system (F.69, LN4).
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub enum Trigger {
    /// `fn main`'s body, once.
    Main,
    /// The evaluation of an instance's params' defaults — the calls they
    /// make — while its fields are built, before a later field exists and
    /// before its `birth`; once per instance.
    Settle,
    /// An instance's birth: its `birth` hook runs, its fields built.
    /// Exact instances are born once each; a locus a step builds
    /// (`Transition::spawns`) once per build.
    Birth,
    /// An instance's `run`, once per birth.
    Run,
    /// A delivery from the subscription `(subject, handler, site)` to an
    /// instance of the handler's locus: the handler runs to completion.
    Deliver { subject: SubjectId, handler: FunctionId, site: u32 },
    /// An instance's teardown: its `drain` and `dissolve` hooks, once per
    /// birth.
    Teardown,
    /// A lifecycle hook the owner runs for a child it accepts or releases
    /// (`accept`, `release`), any number of times.
    Hook { phase: String },
    /// An `on_failure` handler, any number of times.
    Failure { handler: FunctionId },
    /// A surface row's handler, called from outside, any number of times.
    Serve { handler: FunctionId },
    /// A message arriving from outside on a topic bound to a transport,
    /// any number of times.
    Ingress { subject: SubjectId },
}

/// How many times a step publishes one subject (F.69, LN4): at least `lo`
/// and at most `hi` (`None`: no bound — a send in a loop, through
/// recursion or a call in a loop).
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct TransitionOutput {
    /// The subject sent to.
    pub subject: SubjectId,
    /// The sends every completed run makes: the step's own definite ones.
    pub lo: u32,
    /// The sends a run makes at most; `None` for no bound.
    pub hi: Option<u32>,
    /// The first of the step's send sites of the subject (`T <- v`), by
    /// provenance; an arrival's binding.
    pub site: ProvenanceId,
}

/// `transitions(locus, trigger)` (F.69, LN4; F.41's second phase): the
/// transition one step is — input event to output set.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Transition {
    /// The locus whose instance takes the step; `None` for `fn main` and
    /// an ingress.
    pub locus: Option<LocusDeclId>,
    /// What triggers the step.
    pub trigger: Trigger,
    /// The functions the step runs first, in order (a birth's `birth`
    /// hook, a teardown's `drain` then `dissolve`, a delivery's handler);
    /// empty for a step that runs no code of the program (a locus with
    /// no `birth` hook still settles its params).
    pub functions: Vec<FunctionId>,
    /// What it publishes, sorted by subject; a subject it never
    /// publishes has no row.
    pub outputs: Vec<TransitionOutput>,
    /// The loci it builds outside the static tower (a locus literal in
    /// a body it runs), sorted: each any number of times.
    pub spawns: Vec<LocusDeclId>,
    /// The fields of its locus it writes (`self.f = …`, in its functions
    /// and the methods of its locus they call), sorted: state the
    /// transition system abstracts away.
    pub writes: Vec<String>,
    /// Why the outputs are not the whole truth, when they are not: a call
    /// or a publish the walk cannot see through (a computed subject, an
    /// indirect call, an unanalyzed body), named with where. A step with
    /// an unknown output may publish anything.
    pub unknown: Option<String>,
    /// The declaration that triggers it: the hook, the handler, the
    /// subscription, the binding.
    pub provenance: ProvenanceId,
}
