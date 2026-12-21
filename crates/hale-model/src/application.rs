//! The application-horizon root: one checked, closed application.
//!
//! Determinism is a law here, not a convention: every table is
//! canonically sorted and deduplicated, checked by
//! [`ApplicationModel::validate`]. Canonical iteration is what makes
//! hashing, artifact projection, diffing, and rendering stable
//! without forcing hot in-memory operations through ordered maps —
//! sorting happens once, at the boundary where a model is finished.

use crate::capability::Capabilities;
use crate::entity::{
    Binding, Declaration, EffectClassDecl, Function, Group,
    InterfaceDecl, LocusDecl, LocusInstance, PayloadContract, Phase,
    Seed, Subject, ThreadDomain, Topic, TypeDecl,
};
use crate::hole::Hole;
use crate::ids::{EntityRef, FunctionId, ProvenanceId, TopicId};
use crate::claim_ir::{ClaimIrError, ClaimIrTable, ClaimRow};
use crate::provenance::{Provenance, ProvenanceTable};
use crate::relation::{
    AffinedTo, Call, DeadInterfaceCall, DeclaredIn, DeclaresPublish,
    Builds, CostSite, FlowCall, FlowCallee, FlowDetail, FlowEdge, FlowNode, FlowNodeRow, FlowType, GroupMember, GroupSelector, Listens, MemberOf, Owns, PhaseOf, PlacedIn,
    Publish, Realizes, SelectorForm, Subscribe, Supervises, TopicBinding,
};

/// The meaning of the model's rows. Bumped when a row's
/// interpretation changes — a schema addition is not a semantics
/// bump; a reinterpretation is.
pub const MODEL_SEMANTICS_V1: u32 = 1;

/// Named hash algorithms over a model. The replay-compatibility law
/// (crate docs): the first artifact encoder reproduces
/// `TopologyShapeV1` byte-for-byte over the corpus before any
/// cutover; richer identities are new *named* variants with a
/// recording-format transition — the existing `u64` is never
/// silently reinterpreted. (The projection itself is Change 3;
/// naming the algorithm is Change 1, so nothing can ship an unnamed
/// hash in the meantime.)
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ModelHashKind {
    /// The legacy topology artifact shape hash: FNV-1a 64 over the
    /// canonical serialized model half, exactly as
    /// `hale-types::topology` emits it today.
    TopologyShapeV1,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct ModelHeader {
    /// `ANALYSIS_SEMANTICS_VERSION` at derivation. Bumped when a
    /// judgment's MEANING changes, so evidence produced under older
    /// semantics is refused rather than silently reinterpreted.
    pub semantics: u32,
    /// The application entrypoint (main locus name, or `main`).
    pub entrypoint: String,
}

/// A free-form label on an entity (`labels` in the artifact).
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct LabelRow {
    /// What carries the label.
    pub at: EntityRef,
    /// The label text — a declared effect class, a marker the frontier
    /// assigns.
    pub label: String,
    /// Where the label was attached.
    pub provenance: ProvenanceId,
}

/// A quantitative fact (loop weights, cost classes) attached to an
/// entity. Change 1 keeps the metric vocabulary open; the
/// quantitative-judgment migration (Change 5d) closes it.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct WeightRow {
    /// What the measurement is attributed to.
    pub at: EntityRef,
    /// Which measurement this is.
    pub metric: String,
    /// The measurement, in the metric's own unit.
    pub value: u64,
    /// The site the measurement came from.
    pub provenance: ProvenanceId,
}

#[derive(Clone, Default, Debug)]
pub struct Entities {
    /// Free fns, methods, lifecycle hooks, failure handlers.
    pub functions: Vec<Function>,
    /// Locus DECLARATIONS — what may exist, not what does.
    pub loci: Vec<LocusDecl>,
    /// Statically exact instances in the main arrangement (`App.w`,
    /// `App.workers[3]`).
    pub locus_instances: Vec<LocusInstance>,
    /// Declared topics.
    pub topics: Vec<Topic>,
    /// Wire subjects and patterns — delivery identity. A query that
    /// decides delivery joins here.
    pub subjects: Vec<Subject>,
    /// Payload contracts. Deliberately a different sort from the
    /// subject that carries them.
    pub payloads: Vec<PayloadContract>,
    /// Lifecycle phases.
    pub phases: Vec<Phase>,
    /// Imported seeds.
    pub seeds: Vec<Seed>,
    /// Pools and their placement.
    pub thread_domains: Vec<ThreadDomain>,
    /// Transport bindings, each with a role.
    pub bindings: Vec<Binding>,
    /// Resolved claim groups.
    pub groups: Vec<Group>,
    /// Type declarations.
    pub types: Vec<TypeDecl>,
    /// Interface declarations.
    pub interfaces: Vec<InterfaceDecl>,
    /// Declared/referenced USER effect classes (GH #476 Change 4).
    pub effect_classes: Vec<EffectClassDecl>,
    /// Seed-membership-only declarations (const, ring layout,
    /// target) — the rest of the nameable universe.
    pub declarations: Vec<Declaration>,
    /// GH #1417: the surfaces, by name, each with its contract digest.
    pub surfaces: Vec<crate::surface::Surface>,
    /// GH #1417: every surface's rows, by surface and member.
    pub surface_rows: Vec<crate::surface::SurfaceRow>,
    /// F.69 (LN4): the principals, sorted by name: every declared one and
    /// the program's own (`implicit`).
    pub principals: Vec<crate::entity::Principal>,
}

#[derive(Clone, Default, Debug)]
pub struct Relations {
    /// Function → its declaring locus.
    pub member_of: Vec<MemberOf>,
    /// Function → the lifecycle phase it runs in.
    pub phase_of: Vec<PhaseOf>,
    /// Entity → the seed declaring it.
    pub declared_in: Vec<DeclaredIn>,
    /// Instance → the declaration it realizes.
    pub realizes: Vec<Realizes>,
    /// The lifecycle tree, parent instance → child.
    pub owns: Vec<Owns>,
    /// SITE-grained call edges. Collapsing these to a set computes
    /// reachability where the language means executions.
    pub calls: Vec<Call>,
    /// Dispatches through an interface nothing conforms to — not holes,
    /// and not edges.
    pub dead_interface_calls: Vec<DeadInterfaceCall>,
    /// SITE-grained sends, with key domain and loss disposition.
    pub publishes: Vec<Publish>,
    /// Declared publisher ends (`bus { publish T; }`) — the
    /// endpoint grain `require publishes(...)` quantifies over,
    /// distinct from the site-grained sends above.
    pub declares_publish: Vec<DeclaresPublish>,
    /// Subscriptions with their key predicate and bounds — the filter
    /// half of delivery.
    pub subscribes: Vec<Subscribe>,
    /// Instance → thread domain.
    pub placed_in: Vec<PlacedIn>,
    /// Thread domain → its pinned cores.
    pub affined_to: Vec<AffinedTo>,
    /// Topic → the transport it crosses a process boundary through.
    pub binds: Vec<TopicBinding>,
    /// Supervision edges, one row per `on_failure` handler.
    pub supervises: Vec<Supervises>,
    /// Resolved group membership, globs enumerated. The authored
    /// spelling lives in `group_selectors`.
    pub group_members: Vec<GroupMember>,
    /// The AUTHORED selector lists (legacy-hash grain), alongside
    /// the resolved `group_members` (judgment grain).
    pub group_selectors: Vec<GroupSelector>,
    /// F.69 (GH #2223): the members a set difference leaves out, one
    /// row per excluded entity, for the groups whose `Group::base` is
    /// `Some`. `group_members` of such a group are exactly its base's
    /// members less these rows; the generated Lean package re-checks
    /// that equation.
    pub group_exclusions: Vec<GroupMember>,
    /// Per-call cost sites (Change 5h), sorted by
    /// (function, dimension, provenance).
    pub costs: Vec<CostSite>,
    /// F.69 (GH #2227): every site where a declaration builds a
    /// listening transport, with the address it binds as the checker
    /// read it, sorted by (owner, provenance). Complete by construction:
    /// a site whose address the checker cannot read is a row whose
    /// address is `Unknown`, never a hole and never left out.
    pub listens: Vec<Listens>,
    /// F.69 (GH #2224): every site where a declaration constructs a
    /// struct or locus value and the fields it sets, sorted by (owner,
    /// provenance, how). Complete by construction: a literal whose type
    /// the checker cannot resolve is a row whose type is `Unknown`, never
    /// a hole and never left out.
    pub builds: Vec<Builds>,
    /// F.69 (GH #2226): every value of every declaration's
    /// data-dependence graph, sorted by (owner, node). Complete by
    /// construction: a value the checker left untyped is a row typed
    /// `Untyped`, a place the walk does not follow a value out of a
    /// `Store` row, never a hole and never left out.
    pub flow_nodes: Vec<FlowNodeRow>,
    /// F.69 (GH #2226): every call site of those graphs with its callee,
    /// sorted by (owner, call, callee). A callee the walk cannot follow
    /// is a row whose callee is `Unknown`, never a hole.
    pub flow_calls: Vec<FlowCall>,
    /// F.69 (GH #2226): the explicit data dependences within each owner,
    /// sorted by (owner, to, from); both ends are nodes of the owner.
    pub flow_edges: Vec<FlowEdge>,
    /// F.69 (LN4; F.41's second phase): one row per statically exact
    /// instance, the principal it runs under — its declaration's
    /// `@runs_under`, or its parent instance's, the program's for a root.
    /// Sorted by instance; complete: every instance has exactly one.
    pub runs_under: Vec<crate::relation::RunsUnder>,
    /// F.69 (LN4; F.41's second phase): every step the program can take,
    /// the transition each is — what triggers it (a locus's birth, its
    /// `run`, a delivery to a subscription's handler, its teardown, a
    /// lifecycle hook, a failure handler, a surface row, `fn main`, a
    /// message from outside on a bound topic) and what it does: the
    /// subjects it publishes and how many times, the loci it builds, the
    /// fields of its locus it writes. Sorted by (locus, trigger). Complete:
    /// a step whose outputs the walk cannot see in full is a row whose
    /// `unknown` says why, never a hole and never left out.
    pub transitions: Vec<crate::relation::Transition>,
}

/// The Change-3 bridge, quarantined in one named structure: the
/// EXACT membership of legacy serialized sorts that are narrower
/// than the model's universe, so `TopologyShapeV1` can be projected
/// from the model alone (no summary/AST side channel). Deleted when
/// One subject's dispatch-gate facts (GH #476 Change 8) — copied
/// verbatim from the BusGraph's soundness gates.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DispatchGate {
    /// The BusGraph's subject key (site spelling).
    pub subject: String,
    /// Static-bucket eligible (closed world).
    pub static_eligible: bool,
    /// Direct-call eligible (same-thread + quiet + closed world).
    pub direct_eligible: bool,
    /// The direct-call gate's third leg: the subject's payload is flat
    /// (pointer-free POD), so a direct call can hand the publisher's
    /// live storage to each handler.
    pub payload_flat: bool,
    /// The gate's reason when not static-eligible.
    pub ineligible_reason: Option<String>,
    /// Publisher locus displays (site grain, deduped).
    pub publisher_loci: Vec<String>,
    /// Subscriber (locus display, handler) pairs.
    pub subscribers: Vec<(String, String)>,
}

/// the legacy artifact schema is versioned past.
#[derive(Clone, Debug, Default)]
pub struct Analyses {
    /// Closed value fragment by canonical free function name. An absent
    /// body or unsupported expression never proves a property.
    pub proof_bodies: crate::proof::Facts,
    /// The program's dispatch plan (GH #476 Change 8), as the model
    /// holds it (F.40 phase 4, S9): the one plan lowering lowers,
    /// derived once per snapshot from the bus graph's gates and the
    /// arrangement's domains, projected onto the subjects the model's
    /// bus sites name and the loci it declares
    /// ([`crate::dispatch_plan::DispatchPlan::projected`]). A conclusion,
    /// not a model row: no table of the model hashes it.
    pub dispatch_plan: crate::dispatch_plan::DispatchPlan,
    /// What a merged-summary walk sees INSIDE stdlib bodies
    /// reachable from a user fn: interior fail-closed holes (with
    /// the stdlib fn's display for the diagnostic), and user→user
    /// re-emergence edges with their interior witness path. The
    /// reachability judgment walks this to reason about paths that
    /// leave user code and come back. Sorted by (from, site).
    pub stdlib_absorption: Vec<StdlibAbsorption>,
    /// GH #2220: what a locus literal of a program's fn runs, one entry
    /// per literal, in the shape of [`StdlibAbsorption`]: `site` places
    /// it among its fn's call sites (the number of calls written before
    /// it), node 0 is the build (`Reads { }`), whose events are the
    /// locus's lifecycle hooks and what its `params` defaults and
    /// `birth_check` evaluate. A `forbid reaches` walk takes the literal
    /// as a step to node 0. Kept apart from the absorption, whose laws
    /// (one dispatch per call site, every re-emergence a `ViaStdlib`
    /// row) are about calls, and a literal is none.
    pub constructions: Vec<StdlibAbsorption>,
    /// GH #2255: each imported `main locus`'s own world, by the alias
    /// its seed arrived under: the functions an interface call judged for
    /// its law never dispatches into, those its seed and the seeds it
    /// imports do not declare (the importer's own, another imported
    /// main's). Empty when the load recorded no seed graph.
    pub imported_worlds: Vec<ImportedWorld>,
    /// GH #2256: the adapters the main locus binds a subject to
    /// (`bindings { T: Out { } }`), each by its bound wire subject and
    /// its `send`, which the runtime calls for every publish on the
    /// subject, the program's own or one inside a stdlib body. A walk
    /// takes such a publish as a bus step to the `send`, as to a
    /// subscriber's handler. An imported main's bindings bind nothing in
    /// the importing program, but its own clauses are judged in its own
    /// world (GH #2217), where they do: each row says whose main bound it.
    /// Sorted.
    pub bound_sends: Vec<BoundSend>,
}

/// One imported `main locus`'s world ([`Analyses::imported_worlds`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ImportedWorld {
    /// The alias the main's seed arrived under: its clauses report as
    /// `alias::claim`.
    pub alias: String,
    /// The functions outside its world, sorted.
    pub outside: Vec<FunctionId>,
    /// The locus declarations outside its world, sorted (F.69, GH #2226:
    /// a host locus's own roots — a param's default — are no part of an
    /// imported main's world, functions or not).
    pub outside_loci: Vec<crate::ids::LocusDeclId>,
}

impl Analyses {
    /// The `send`s a publish on `wire` (a wire subject, or a pattern
    /// bounding a computed one) is handed to (GH #2256), in the world of
    /// `main`: the closing main's (`None`), or the imported main's that
    /// arrived under that alias.
    pub fn bound_sends_for<'a>(&'a self, wire: &'a str, main: Option<&'a str>) -> impl Iterator<Item = FunctionId> + 'a {
        self.bound_sends.iter().filter(move |b| b.main.as_deref() == main && b.takes(wire)).map(|b| b.send)
    }
}

impl BoundSend {
    /// Whether a publish on `wire` is handed to this adapter. The
    /// runtime hands it a publish whose subject IS the bound subject
    /// (`lotus_bus_remote_fanout` compares them exactly), so a concrete
    /// wire takes it when the two are equal, and a pattern bounding a
    /// computed subject when it admits a concrete bound subject. A
    /// binding whose subject is itself a pattern takes no concrete
    /// publish.
    pub fn takes(&self, wire: &str) -> bool {
        let pattern = |s: &str| s.contains('*');
        self.subject == wire
            || (pattern(wire) && !pattern(&self.subject) && crate::subjects_can_overlap(&self.subject, wire))
    }
}

/// One adapter binding ([`Analyses::bound_sends`]).
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct BoundSend {
    /// The bound wire subject.
    pub subject: String,
    /// The adapter's `send`.
    pub send: FunctionId,
    /// Whose main locus binds it: `None` for the closing program's, the
    /// alias an imported main arrived under for its own.
    pub main: Option<String>,
}

/// One user call site whose callee is a stdlib body (or a stdlib
/// conformer alternative of an interface dispatch): the interior
/// GRAPH the evaluator's merged-summary walk would traverse. Kept
/// as a graph — not a flattened summary — because BFS layering
/// decides which of a hole and a hit fires first, and the judgment
/// must replay the evaluator's order exactly.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StdlibAbsorption {
    /// The user function whose call site enters the stdlib interior
    /// this row describes.
    pub from: FunctionId,
    /// The authored site ordinal within `from` (stdlib calls consume
    /// ordinals like every authored site), so the judgment can
    /// interleave the entry edge at the evaluator's BFS position.
    pub site: u32,
    /// Dispatch rendering of the ENTRY step (a stdlib conformer
    /// alternative of an interface dispatch), when it is one.
    pub entry_dispatch: Option<(String, String)>,
    /// The entry call's loop nesting — a carrier reached through a
    /// loop-nested stdlib entry repeats per iteration, and the
    /// evaluator reads it off the real edge (review: looped stdlib
    /// entries).
    pub entry_in_loop: bool,
    /// The entry call's dispatch group (shared by the alternatives
    /// of one dispatch site — `bound` folds them with MAX).
    pub entry_group: Option<u32>,
    /// The entry call's authored span.
    pub entry_provenance: ProvenanceId,
    /// `Some(subject)` when the entry is no call but a DELIVERY: the
    /// program's publish at `site` (a publish site of `from`, numbered
    /// among its publishes, not its calls) reaching the handler of a
    /// stdlib subscriber the program builds, node 0. A walk enters it
    /// as a bus step from the publish, never at a call site.
    pub entry_bus: Option<String>,
    /// Interior vertices, discovery order; node 0 is the entry.
    pub nodes: Vec<AbsorbedNode>,
}

/// One interior stdlib vertex: its display spelling and its body's
/// walk-relevant events, in body order (the evaluator collects call
/// edges and returns at the FIRST unfollowable one, then scans
/// publish sites — the judgment replays this sequence under the
/// claim's via masks).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AbsorbedNode {
    /// e.g. `std::io::tcp::Stream::send` (demangled like every
    /// witness spelling).
    pub display: String,
    /// The stdlib declaration the fn belongs to, in the stdlib's own
    /// spelling: its locus (`__StdLogStdoutSink`) for a method, else
    /// the fn (`__log_clock`). What a `std::log::*` group member
    /// matches ([`crate::SelectorForm::StdModule`]).
    pub decl: String,
    /// The stdlib fn's declared carrier classes (rendered) — the
    /// `bound` count's per-node contribution (GH #476 Change 5d;
    /// `std::secret` bodies carry `secret_use`).
    pub carries: Vec<String>,
    /// The stdlib fn's DIRECT effect classes (the evaluator applies
    /// `direct_effects` to every visited FnKey, stdlib included —
    /// an `effects(C)` destination can be satisfied INSIDE a
    /// stdlib body; review: stdlib effect sinks).
    pub direct_effects: Vec<String>,
    /// What the walk saw in this interior body, in walk order — calls,
    /// publishes, and the residue where it could not follow.
    pub events: Vec<AbsorbedEvent>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AbsorbedEvent {
    /// A resolved call edge — interior or re-emergent.
    Call {
        target: AbsorbedTarget,
        /// (interface display, method) when the edge is a dispatch
        /// alternative.
        dispatch: Option<(String, String)>,
        /// Loop-nested at the call site (a carrier past it repeats
        /// per iteration — `bound`'s unbounded rule).
        in_loop: bool,
        /// Dispatch-group id: alternatives of ONE dispatch site
        /// share it, and a `bound` count takes their MAX, not sum.
        group: Option<u32>,
    },
    /// An unfollowable call edge (fires under `via { calls }`).
    CallHole(AbsorbedHoleKind),
    /// A publish to a known subject (fans out under `via { bus }`).
    Publish {
        /// Canonical spelling for delivery matching (topic name for
        /// a declared-topic reference, wire text otherwise).
        subject: String,
        /// TYPED topic identity when the interior publish speaks a
        /// declared topic — a literal wire address whose text
        /// collides with a topic name stays `None` (round 6: hole
        /// coverage must not re-conflate the identities the model
        /// keeps apart).
        declared_topic: Option<TopicId>,
        /// The publish sits inside a loop (5d bound walks).
        in_loop: bool,
    },
    /// A publish to a computed subject (fires under `via { bus }`).
    ///
    /// Carries the wildcard publish patterns declared by the locus
    /// whose body contains the send. The language requires such a
    /// declaration for a computed subject, and the publish site
    /// enforces it at runtime, so the patterns BOUND which subjects
    /// this hole can address: a hole declared `io.tcp.**` cannot
    /// explain a publisher of `app.order`.
    ///
    /// Without that bound a single stdlib I/O call withdrew
    /// publish-completeness from the whole program — `std::io::tcp`
    /// logs to a runtime-chosen subject, so calling `recv_bytes`
    /// made every topic's publisher set unprovable and degraded
    /// every judgment family (downstream handoff).
    ///
    /// Empty means unconstrained: no pattern was recoverable, so the
    /// hole addresses anything, as before.
    PublishHole { patterns: Vec<String> },
    /// A delivery from a publish of this body (the `Publish` or the
    /// bounded `PublishHole` just before it) to a STDLIB subscriber the
    /// program instantiates: the subscriber's handler is an interior
    /// vertex of this entry (fans out under `via { bus }`). A stdlib
    /// handler is no model function, so without this the walk lost the
    /// path at the publish (`Logger.info` → `log.**` →
    /// `StdoutSink::on_event` → `println`).
    Deliver {
        /// Index into `nodes`: the subscriber's handler.
        target: u32,
        /// The subscription's subject, as the stdlib declares it.
        subject: String,
        /// The publish sits inside a loop.
        in_loop: bool,
    },
    /// The absorption walk hit its step ceiling before settling —
    /// explicit residue, never silent exhaustion (a judgment
    /// treating a truncated interior as fully explored would
    /// certify an absence it cannot see).
    Truncated,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AbsorbedTarget {
    /// Another interior vertex (index into `nodes`).
    Interior(u32),
    /// Re-emergence at a user fn.
    User(FunctionId),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AbsorbedHoleKind {
    /// An indirect call (fn-typed value).
    IndirectCall,
    /// A method call on an untypable receiver.
    OpaqueCall { callee: String },
}

/// The verdict vocabulary, mirrored from the evaluator's
/// (`hale-types::verdict::Verdict`) — a conformance test pins the
/// two, since this crate cannot depend on it.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum VerdictIr {
    Holds,
    Violated,
    Uncertified,
    Invalid,
}

impl VerdictIr {
    /// The artifact's spelling of the verdict.
    pub fn as_str(self) -> &'static str {
        match self {
            VerdictIr::Holds => "holds",
            VerdictIr::Violated => "violated",
            VerdictIr::Uncertified => "uncertified",
            VerdictIr::Invalid => "invalid",
        }
    }

    /// The verdict a stated word names; `None` outside the four.
    pub fn from_word(word: &str) -> Option<VerdictIr> {
        [
            VerdictIr::Holds,
            VerdictIr::Violated,
            VerdictIr::Uncertified,
            VerdictIr::Invalid,
        ]
        .into_iter()
        .find(|v| v.as_str() == word)
    }

    /// Only `Holds` passes: a law that could not be checked has not
    /// been satisfied.
    pub fn passed(self) -> bool {
        matches!(self, VerdictIr::Holds)
    }

    /// The order aggregation keeps: holds < uncertified < violated <
    /// invalid.
    fn severity(self) -> u8 {
        match self {
            VerdictIr::Holds => 0,
            VerdictIr::Uncertified => 1,
            VerdictIr::Violated => 2,
            VerdictIr::Invalid => 3,
        }
    }
}

/// A certificate-judged law row's verdict: the most severe of its
/// certificates' results (`Holds` over none), unless the law is
/// statically invalid — an unresolved operand, an undeclared or
/// cyclic class — which dominates every replayed result.
///
/// One rule for both sides of the artifact: the judgment computes a
/// row's verdict with it from the evidence sidecar, and admission
/// recomputes it from the certificates an artifact states.
pub fn certificate_row_verdict(
    results: impl IntoIterator<Item = VerdictIr>,
    statically_invalid: bool,
) -> VerdictIr {
    if statically_invalid {
        return VerdictIr::Invalid;
    }
    results
        .into_iter()
        .max_by_key(|v| v.severity())
        .unwrap_or(VerdictIr::Holds)
}

/// The topology artifact's document verdict.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum DocumentVerdict {
    /// Every law holds and law selection raised nothing.
    Clean,
    /// Anything else.
    LawFailed,
}

impl DocumentVerdict {
    /// The artifact's spelling.
    pub fn as_str(self) -> &'static str {
        match self {
            DocumentVerdict::Clean => "clean",
            DocumentVerdict::LawFailed => "law_failed",
        }
    }
}

/// The document verdict over every verdict the document states (its
/// `claims` rows, `lowered` rows and application-tier law rows) and
/// its law-selection issues: `Clean` only when every one passed and
/// there are no issues. The emitter writes it and admission
/// recomputes it, both with this.
pub fn document_verdict(
    verdicts: impl IntoIterator<Item = VerdictIr>,
    issues: usize,
) -> DocumentVerdict {
    let mut verdicts = verdicts.into_iter();
    if issues == 0 && verdicts.all(VerdictIr::passed) {
        DocumentVerdict::Clean
    } else {
        DocumentVerdict::LawFailed
    }
}

/// GH #476 Change 5e: one pointwise certificate's EVIDENCE — the
/// fn-grained outcome the existing certificate engines produce
/// (the artifact has carried these as lowered claim rows since
/// #392 §8). The engines stay the one analysis authority
/// (extract-and-call, like `direct_effects`); Change 6 formalizes
/// this into the typed evidence artifact rows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CertificateEvidence {
    /// The lowered claim form, display voice — the artifact's
    /// `lowered` row spelling.
    pub form: String,
    /// This certificate's verdict.
    pub result: VerdictIr,
    /// The engine's diagnostics for this certificate, in emission
    /// order: (message, span provenance).
    pub diags: Vec<(String, ProvenanceId)>,
}

/// The evidence SIDECAR for one lowered law table — deliberately
/// OUTSIDE [`ApplicationModel`] (review: the model must not carry a
/// cached prior judgment of itself). Rows key by the ClaimIr
/// ordinal and typed subject; `model_shape` ties the sidecar to the
/// exact model it was derived beside, so stale evidence is
/// structurally refusable.
#[derive(Clone, Debug, Default)]
pub struct EvidenceTable {
    /// `TopologyShapeV1` of the model this evidence was derived
    /// with — a judgment refuses evidence whose shape disagrees
    /// with the model it is asked to judge.
    pub model_shape: u64,
    /// [`ClaimIrTable::semantic_digest`] of the law table this
    /// evidence answers. The topology shape does NOT hash
    /// annotation laws — two programs with identical topology but
    /// different `@effects` classes share a `model_shape`, so the
    /// sidecar must also be tied to the LAW it certifies (review
    /// round 2).
    pub law_digest: u64,
    /// Digest of the ANALYSIS INPUTS outside the model — the
    /// stdlib source the certificate engines walk and the compiler
    /// version that produced the evidence. Engine inputs not
    /// represented in the topology hash cannot be covered by
    /// `model_shape` (review round 3); the producer computes it,
    /// and validation requires the judging toolchain to agree.
    pub inputs_digest: u64,
    /// Digest of the model's ANALYSIS COVERAGE (round 10) — the
    /// function-grain `analyzed` bits and locus-grain `analyzable`
    /// bits the producer's synthesis decisions depend on.
    /// `TopologyShapeV1` deliberately excludes coverage (recording
    /// compatibility), so two models differing only in coverage
    /// share a `model_shape` — this digest is what stops a
    /// synthetic `Holds` sidecar from validating against a model
    /// for which derivation would have produced no report.
    pub coverage_digest: u64,
    /// One row per law that generates certificates, keyed by its
    /// ordinal in the claim table.
    pub rows: Vec<EvidenceRow>,
    /// Spans for the diagnostics the rows carry. Separate from the
    /// model's own table because evidence outlives a single derivation.
    pub provenance: ProvenanceTable,
}

impl ApplicationModel {
    /// The relevant (non-failure) members a locus OWNS — from the
    /// closed `owner` account, which `member_of` must mirror
    /// exactly (validated). Shared by the model validator and the
    /// sidecar API, so coverage is judged from one relation.
    pub fn locus_members_analyzed(
        &self,
        lid: crate::ids::LocusDeclId,
    ) -> bool {
        self.entities
            .functions
            .iter()
            .filter(|f| {
                f.owner == Some(lid)
                    && !matches!(
                        f.kind,
                        crate::entity::FunctionKind::FailureHandler
                    )
            })
            .all(|f| f.analyzed)
    }

    /// The OWNERSHIP + COVERAGE laws (round 15) — one shared
    /// validator: `member_of` is a total, exclusive partition
    /// agreeing with `Function::owner` (a free fn owns nothing
    /// and appears in no row; every other kind has exactly one
    /// row, at its canonical owner), and every coverage law from
    /// rounds 10–14. `ApplicationModel::validate` calls this, and
    /// so does `EvidenceTable::validate` — a model whose
    /// ownership account is corrupted cannot certify anything,
    /// digests notwithstanding.
    pub fn validate_coverage(&self) -> Result<(), ModelError> {
        let e = &self.entities;
        // Ownership partition: rows per function.
        let mut rows_of: std::collections::BTreeMap<
            u32,
            Vec<crate::ids::LocusDeclId>,
        > = std::collections::BTreeMap::new();
        for m in &self.relations.member_of {
            rows_of
                .entry(m.function.0)
                .or_default()
                .push(m.locus);
        }
        for (i, f) in e.functions.iter().enumerate() {
            let rows = rows_of
                .get(&(i as u32))
                .map(Vec::as_slice)
                .unwrap_or(&[]);
            let free =
                matches!(f.kind, crate::entity::FunctionKind::Free);
            if free != f.owner.is_none() {
                return Err(ModelError::CoverageLaw {
                    index: i,
                    law: "free functions own nothing; every \
                          other kind has a canonical owner",
                });
            }
            match f.owner {
                None => {
                    if !rows.is_empty() {
                        return Err(ModelError::CoverageLaw {
                            index: i,
                            law: "a free function appears in no \
                                  member_of row",
                        });
                    }
                }
                Some(owner) => {
                    if rows.len() != 1 || rows[0] != owner {
                        return Err(ModelError::CoverageLaw {
                            index: i,
                            law: "member_of is a total exclusive \
                                  partition agreeing with the \
                                  canonical owner",
                        });
                    }
                    // Round 16: ownership is anchored to the
                    // ENTITY IDENTITY, not merely its relational
                    // mirror — the owner named by the field must
                    // be the locus encoded in the function's own
                    // canonical name and display. A coordinated
                    // repoint (owner + row + both analyzability
                    // flags) is refused HERE: `Hidden::poke`
                    // cannot canonically be owned by `App`.
                    let Some(l) = e.loci.get(owner.index())
                    else {
                        return Err(ModelError::DanglingId {
                            table: "functions.owner",
                            index: i,
                        });
                    };
                    let raw_ok = f
                        .name
                        .strip_prefix(&l.name)
                        .is_some_and(|r| r.starts_with("::"));
                    let disp_ok = f
                        .display
                        .strip_prefix(&l.display)
                        .is_some_and(|r| r.starts_with("::"));
                    if !raw_ok || !disp_ok {
                        return Err(ModelError::CoverageLaw {
                            index: i,
                            law: "the canonical owner is the \
                                  locus encoded in the \
                                  function's own identity",
                        });
                    }
                }
            }
            if f.summarized && !f.analyzed {
                return Err(ModelError::CoverageLaw {
                    index: i,
                    law: "summarized implies analyzed",
                });
            }
            if f.analyzed && !f.summarized {
                return Err(ModelError::CoverageLaw {
                    index: i,
                    law: "analyzed implies summarized — the \
                          walked set is the summary set",
                });
            }
            if matches!(
                f.kind,
                crate::entity::FunctionKind::FailureHandler
            ) && f.analyzed
            {
                return Err(ModelError::CoverageLaw {
                    index: i,
                    law: "failure handlers are never analyzed",
                });
            }
        }
        // Unanalyzed-residue law.
        {
            let holed: std::collections::BTreeSet<u32> = self
                .holes
                .iter()
                .filter(|h| {
                    h.kind == crate::hole::HoleKind::UnanalyzedBody
                })
                .filter_map(|h| match h.at {
                    crate::ids::EntityRef::Function(f) => {
                        Some(f.0)
                    }
                    _ => None,
                })
                .collect();
            for (i, f) in e.functions.iter().enumerate() {
                let has_hole = holed.contains(&(i as u32));
                if f.analyzed && has_hole {
                    return Err(ModelError::CoverageLaw {
                        index: i,
                        law: "an analyzed body carries no \
                              UnanalyzedBody residue",
                    });
                }
                if !f.analyzed && !has_hole {
                    return Err(ModelError::CoverageLaw {
                        index: i,
                        law: "an unanalyzed body retains its \
                              UnanalyzedBody residue",
                    });
                }
            }
        }
        // Locus-grain law, from the closed owner account.
        for (i, l) in e.loci.iter().enumerate() {
            let expect = self.locus_members_analyzed(
                crate::ids::LocusDeclId(i as u32),
            );
            if l.analyzable != expect {
                return Err(ModelError::CoverageLaw {
                    index: i,
                    law: "locus analyzability derives from its \
                          member coverage",
                });
            }
        }
        Ok(())
    }

    /// The functions a behavior summary exists for, in canonical
    /// order — what the artifact's fn-keyed sections range over.
    ///
    /// This used to be a stored table (`legacy.topology_v1_fns`)
    /// beside `Function.summarized`, which is the same fact written
    /// twice: the model's own coverage law existed only to assert
    /// the two agreed. Derived here instead, so they cannot.
    pub fn summarized_fns(
        &self,
    ) -> impl Iterator<Item = crate::ids::FunctionId> + '_ {
        self.entities
            .functions
            .iter()
            .enumerate()
            .filter(|(_, f)| f.summarized)
            .map(|(i, _)| crate::ids::FunctionId(i as u32))
    }

    /// F.69 (GH #2223): the functions a set-difference group subtracts at
    /// the function grain — its `group_exclusions` rows that name a
    /// function. A difference whose base holds a locus and a role's
    /// handlers of it can subtract the handlers (`mixed except { readers }`)
    /// while the locus stays a member for the locus-grain claims; every
    /// expansion of a group to its functions takes these out again, so the
    /// kept locus does not put the excluded handlers back.
    pub fn group_excluded_fns(
        &self,
        group: crate::ids::GroupId,
    ) -> std::collections::BTreeSet<FunctionId> {
        self.relations
            .group_exclusions
            .iter()
            .filter(|x| x.group == group)
            .filter_map(|x| match x.member {
                EntityRef::Function(f) => Some(f),
                _ => None,
            })
            .collect()
    }

    /// The model's analysis-coverage identity (round 10): fnv1a64
    /// over every locus's `analyzable` bit and every function's
    /// `analyzed` bit, in canonical entity order. Evidence
    /// derivation stamps it; the judgment refuses a sidecar whose
    /// coverage disagrees with the judged model.
    pub fn analysis_coverage_digest(&self) -> u64 {
        let mut h = hale_graph::identity::Fnv64::new();
        let mut eat = |bytes: &[u8]| h.write(bytes);
        for l in &self.entities.loci {
            eat(l.name.as_bytes());
            eat(&[0, u8::from(l.analyzable)]);
        }
        for f in &self.entities.functions {
            eat(f.name.as_bytes());
            eat(&[
                1,
                u8::from(f.analyzed),
                u8::from(f.summarized),
                matches!(
                    f.kind,
                    crate::entity::FunctionKind::FailureHandler
                ) as u8,
            ]);
            // Ownership is coverage-bearing (round 15): moving a
            // member changes which locus's coverage it counts
            // toward.
            match f.owner {
                Some(l) => eat(&l.0.to_le_bytes()),
                None => eat(&[0xff; 4]),
            }
        }
        h.finish()
    }
}

impl EvidenceTable {
    /// Structural laws against the judged pair: the shape must
    /// match the model, the law digest must match the table, and
    /// ordinals must be unique and in the law table's range,
    /// subjects must agree with the ClaimIr row's resolution, and
    /// diagnostic provenance must resolve.
    pub fn validate(
        &self,
        model: &ApplicationModel,
        model_shape: u64,
        table: &ClaimIrTable,
        inputs_digest: u64,
    ) -> Result<(), ClaimIrError> {
        // Round 15: the SAME ownership/coverage validator the
        // model runs — a corrupted ownership account (a deleted or
        // moved member_of row, an upgraded coverage bit) cannot
        // certify anything, digests notwithstanding.
        if model.validate_coverage().is_err() {
            return Err(ClaimIrError::InvalidProvenanceRecord {
                index: usize::MAX,
            });
        }
        if self.model_shape != model_shape
            || self.law_digest != table.semantic_digest()
            || self.inputs_digest != inputs_digest
            || self.coverage_digest
                != model.analysis_coverage_digest()
        {
            return Err(ClaimIrError::InvalidProvenanceRecord {
                index: usize::MAX,
            });
        }
        // Source-snapshot tie: the sidecar's source units (path +
        // content digest) must exactly equal BOTH the judged
        // model's and the law table's (review rounds 3–4) — the
        // three artifacts must describe one snapshot, or stale
        // offsets render against the wrong source bases.
        let unit_mismatch =
            |a: &[crate::provenance::SourceUnit],
             b: &[crate::provenance::SourceUnit]| {
                a.len() != b.len()
                    || a.iter().zip(b.iter()).any(|(x, y)| {
                        x.path != y.path || x.digest != y.digest
                    })
            };
        if unit_mismatch(
            &self.provenance.sources,
            &model.provenance.sources,
        ) || unit_mismatch(
            &self.provenance.sources,
            &table.provenance.sources,
        ) {
            return Err(ClaimIrError::InvalidProvenanceRecord {
                index: usize::MAX,
            });
        }
        // Round 12: coverage is BINDING, not advisory — a
        // certificate payload for a subject whose typed coverage
        // says no report can exist (an unanalyzed fn, an
        // unanalyzable locus) is refused here, so the judgment can
        // never consume it. A matching digest proves the sidecar
        // repeated the model's bits; this proves its evidence
        // obeys them.
        let claim_by_ordinal: std::collections::BTreeMap<
            u32,
            &ClaimRow,
        > = table.rows.iter().map(|r| (r.ordinal, r)).collect();
        for (i, row) in self.rows.iter().enumerate() {
            if row.certs.is_empty() {
                continue;
            }
            let eligible = match claim_by_ordinal
                .get(&row.ordinal)
                .map(|c| &c.law)
            {
                Some(
                    crate::claim_ir::ClaimIr::EffectForbid {
                        at, ..
                    }
                    | crate::claim_ir::ClaimIr::EffectOnly {
                        at, ..
                    }
                    | crate::claim_ir::ClaimIr::EffectPublishSet {
                        at, ..
                    }
                    | crate::claim_ir::ClaimIr::NoPanic { at }
                    // Change 5h: a budget contract is eligible on
                    // exactly the same terms — its subject must be
                    // a fn the engines actually analyzed and
                    // summarized, or no report about it can exist.
                    | crate::claim_ir::ClaimIr::AllocBudget {
                        at, ..
                    }
                    | crate::claim_ir::ClaimIr::QuantBudget {
                        at, ..
                    },
                ) => at.0.is_some_and(|f| {
                    // Round 14: eligibility requires the HASHED
                    // anchor too — a coverage bit upgraded on an
                    // otherwise-unvalidated model still fails
                    // here (analyzed without summarized is not a
                    // reportable subject).
                    model
                        .entities
                        .functions
                        .get(f.index())
                        .is_some_and(|f| {
                            f.analyzed && f.summarized
                        })
                }),
                Some(
                    crate::claim_ir::ClaimIr::PhaseEffects {
                        locus,
                        ..
                    },
                ) => locus.0.is_some_and(|lid| {
                    // Round 14: the locus bit alone is not
                    // trusted — the member coverage must agree
                    // (recomputed from the typed member_of
                    // relation), so flipping `analyzable` over an
                    // unanalyzed member cannot make its phases
                    // reportable.
                    let flag = model
                        .entities
                        .loci
                        .get(lid.index())
                        .is_some_and(|l| l.analyzable);
                    flag && model.locus_members_analyzed(lid)
                }),
                _ => false,
            };
            if !eligible {
                return Err(
                    ClaimIrError::InvalidProvenanceRecord {
                        index: i,
                    },
                );
            }
        }
        let law_rows = table.rows.len();
        let by_ordinal: std::collections::BTreeMap<u32, &ClaimRow> =
            table.rows.iter().map(|r| (r.ordinal, r)).collect();
        let mut seen = std::collections::BTreeSet::new();
        for (i, row) in self.rows.iter().enumerate() {
            if row.ordinal as usize >= law_rows
                || !seen.insert(row.ordinal)
            {
                return Err(ClaimIrError::NonContiguousOrdinal {
                    index: i,
                });
            }
            if row
                .subject
                .is_some_and(|f| f.index() >= model.entities.functions.len())
            {
                return Err(ClaimIrError::DanglingId {
                    index: i,
                    what: "evidence subject",
                });
            }
            // Per-row law binding (review round 3): each stored
            // certificate's form must agree POSITIONALLY with the
            // exact forms its ClaimIr row produces — a table-wide
            // digest cannot see two same-subject rows exchanging
            // their certificate payloads. A SHORT row (an
            // unresolved subject the engines never saw) stays a
            // per-row judgment concern; a LONGER row or any form
            // disagreement is a malformed sidecar.
            let expected = by_ordinal
                .get(&row.ordinal)
                .map(|r| r.certificate_forms())
                .unwrap_or_default();
            if row.certs.len() > expected.len()
                || row
                    .certs
                    .iter()
                    .zip(expected.iter())
                    .any(|(c, (_, form))| c.form != *form)
            {
                return Err(ClaimIrError::NameDisagreement {
                    index: i,
                    what: "evidence certificate form",
                });
            }
            for c in &row.certs {
                for (_, pid) in &c.diags {
                    if pid.index() >= self.provenance.records.len() {
                        return Err(
                            ClaimIrError::DanglingProvenance {
                                index: i,
                            },
                        );
                    }
                }
            }
        }
        // Record contents resolve (incl. inverted ForeignSpan).
        let src_len = self.provenance.sources.len();
        for (i, r) in self.provenance.records.iter().enumerate() {
            match r {
                Provenance::Source { source, span } => {
                    if source.index() >= src_len || span.0 > span.1 {
                        return Err(
                            ClaimIrError::InvalidProvenanceRecord {
                                index: i,
                            },
                        );
                    }
                }
                Provenance::ForeignSpan { span } => {
                    if span.0 > span.1 {
                        return Err(
                            ClaimIrError::InvalidProvenanceRecord {
                                index: i,
                            },
                        );
                    }
                }
                Provenance::Synthetic { .. } => {}
            }
        }
        Ok(())
    }
}

/// The certificates of ONE ClaimIr row (a multi-class assert has
/// one certificate per class, in class order).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EvidenceRow {
    /// The ClaimIr ordinal this evidence answers.
    pub ordinal: u32,
    /// The annotated fn, as the ClaimIr row resolves it.
    pub subject: Option<FunctionId>,
    /// The certificates this law generates, in the order its
    /// `certificate_forms` renders them — the position IS the
    /// certificate ordinal.
    pub certs: Vec<CertificateEvidence>,
}

#[derive(Clone, Debug)]
pub struct ApplicationModel {
    /// Identity and versioning: what produced this model and under
    /// which semantics.
    pub header: ModelHeader,
    /// The eighteen entity tables. A row's id is its index here.
    pub entities: Entities,
    /// The twenty-five relation tables. Read each one's grain before
    /// counting.
    pub relations: Relations,
    /// Labels attached to entities — declared effect classes and
    /// frontier markers.
    pub labels: Vec<LabelRow>,
    /// Numeric measurements attributed to entities.
    pub weights: Vec<WeightRow>,
    /// Everything the derivation could not determine, as typed residue.
    /// Absence of a hole is a positive claim, which is why
    /// `capabilities` is stated rather than inferred.
    pub holes: Vec<Hole>,
    /// Which relation families are COMPLETE. The dual of `holes`, and
    /// stated positively on purpose: a model that never noticed a gap
    /// does not get to claim exactness by default.
    pub capabilities: Capabilities,
    /// Source spans every row points into.
    pub provenance: ProvenanceTable,
    /// Analysis products the model carries but does not derive
    /// itself — the bus graph's dispatch gates and the stdlib
    /// interiors a reachability walk needs. Not a compatibility
    /// bridge: these are facts about the program that no other
    /// table holds.
    pub analyses: Analyses,
}

/// A violated model law. `validate` returns the FIRST violation —
/// builders fix laws one at a time; consumers treat any error as
/// "this value is not a model".
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum ModelError {
    /// A table (or set-like nested vector) is not canonically
    /// sorted + deduplicated by its semantic key. Carries the table
    /// name and the first offending index.
    NotCanonical { table: &'static str, index: usize },
    /// A row references an ID outside its table.
    DanglingId { table: &'static str, index: usize },
    /// A row's provenance ID is out of range.
    DanglingProvenance { table: &'static str, index: usize },
    /// A provenance record's contents are unresolvable: a dangling
    /// `SourceId` or an inverted span.
    InvalidProvenanceRecord { index: usize },
    /// A hole that hides no relation family is not a hole.
    EmptyHole { index: usize },
    /// A capability claims exactness while a hole hides that
    /// family — the two accounts of completeness drifted.
    CapabilityContradiction { capability: &'static str },
    /// A row carries an inline `Unknown` (key domain / predicate)
    /// with no typed hole hiding KEY_FILTERS at its anchor — an
    /// unknown may not hide inside an otherwise resolved row.
    UnrepresentedUnknown { table: &'static str, index: usize },
    /// A zero capacity: `Bounded(0)` / a zero topic bound is
    /// excluded by the settled bounds design (GH #255).
    InvalidBound { table: &'static str, index: usize },
    /// A locus instance's `decl` field and its `realizes` row
    /// disagree — two authorities for one fact drifted.
    RealizesDisagrees { index: usize },
    /// A locus instance has no (or more than one) `realizes` row:
    /// the relational projection is not total.
    RealizesIncomplete { instance: usize },
    /// The replicas of one `replicas = K` field are not a
    /// contiguous, unique, 0-based index set. Replica indices are
    /// what codegen bakes and what a keyed subscriber registers
    /// under, so `[3, 3, 3]` (the count repeated) or a gap is a
    /// model that names instances the runtime does not have.
    /// Carries the field's instance-path base.
    ReplicaIndicesNotContiguous { base: String },
    /// A `binds` row joins a topic and a binding whose subjects
    /// disagree — the entity attribute and the relation repeat one
    /// fact and drifted.
    BindingSubjectDisagrees { index: usize },
    /// A `where key == _` (Fallback) subscription on a topic whose
    /// `on_unmatched` policy is not `fallback` — the `_` sentinel
    /// is legal only on fallback topics (resolve-time law,
    /// mirrored in the schema).
    IllegalFallback { index: usize },
    /// A coverage law is violated (round 11): `summarized ⇒
    /// analyzed`, `FailureHandler ⇒ ¬analyzed`, or the legacy fn
    /// sort disagrees with the summarized set.
    CoverageLaw { index: usize, law: &'static str },
    /// A topic declares `on_unmatched: fallback` but has no
    /// Fallback subscription — the policy's required catch is
    /// missing.
    FallbackUncovered { topic: usize },
    /// The keyed-ness of a publish/subscription disagrees with its
    /// topic: a key domain on an unkeyed topic (or none on a keyed
    /// one), or a keyed predicate (`EqLiteral`/`EqReplica`/
    /// `Fallback`/`Unknown`) filtering an unkeyed topic.
    KeyContract { table: &'static str, index: usize },
    /// A bus row's `declared_topic` names a topic whose subject
    /// differs from the row's own subject — one endpoint, two
    /// addresses.
    DeclaredTopicDisagrees { table: &'static str, index: usize },
    /// A bus row's payload contract differs from its declared
    /// topic's — one endpoint, two shapes.
    EndpointPayloadDisagrees { table: &'static str, index: usize },
}

impl ApplicationModel {
    /// Check every model law. A value that fails is not a model and
    /// must not be judged, hashed, projected, or composed.
    ///
    /// Canonical keys (strictly increasing — sorted AND
    /// deduplicated; attributes outside the key are merged by the
    /// builder, never duplicated into extra rows):
    ///
    /// | table            | key                              |
    /// |------------------|----------------------------------|
    /// | entity tables    | canonical name / path / pattern  |
    /// | `payloads`       | (shape, hash)                    |
    /// | `bindings`       | (subject, transport, role)       |
    /// | `member_of`      | (function, locus)                |
    /// | `phase_of`       | (function, phase)                |
    /// | `declared_in`    | (entity, seed)                   |
    /// | `realizes`       | (instance, decl)                 |
    /// | `owns`           | (parent, child)                  |
    /// | `calls`          | (from, to, dispatch, site)       |
    /// | `publishes`      | (function, subject, site)        |
    /// | `declares_publish` | (locus, subject, declared_topic) |
    /// | `subscribes`     | (subject, handler, site)         |
    /// | `dead_interface_calls` | (from, site)               |
    /// | `placed_in`      | (instance)                       |
    /// | `affined_to`     | (domain)                         |
    /// | `binds`          | (topic, binding)                 |
    /// | `supervises`     | (parent, child, error_type)      |
    /// | `group_members`  | (group, member)                  |
    /// | `group_selectors`| (group, ordinal)                 |
    /// | `labels`         | (at, label)                      |
    /// | `weights`        | (at, metric)                     |
    /// | `holes`          | (at, kind, reason)               |
    /// | nested key sets  | `KeyDomain::Exact`, `CoreSet`    |
    /// EVERY relation family some unresolved residue hides —
    /// typed hole rows AND stdlib-absorption residue (a CallHole
    /// is an unfollowable call, a PublishHole an unprovable
    /// publish, a Truncated frontier hides everything beyond it).
    /// Exactness and holes are dual accounts that may not
    /// disagree, wherever the hole lives; the capability law and
    /// per-family adequacy both read this one mask (rounds 8, 2).
    pub fn unresolved_relation_mask(
        &self,
    ) -> crate::hole::RelationSet {
        let mut m = crate::hole::RelationSet(0);
        for h in &self.holes {
            m = m.union(h.hides);
        }
        for a in &self.analyses.stdlib_absorption {
            for n in &a.nodes {
                for ev in &n.events {
                    match ev {
                        crate::AbsorbedEvent::CallHole(_) => {
                            m = m
                                .union(crate::hole::RelationSet::CALLS)
                                .union(
                                    crate::hole::RelationSet::EFFECTS,
                                )
                                // Change 5h round 3: the CANONICAL
                                // mask, which `validate` enforces
                                // capability consistency against.
                                // The builder's private account
                                // already withdrew COSTS here; this
                                // one did not, so a hand-built or
                                // mutated model could set
                                // `exact_costs = true` over an
                                // absorbed call hole and validate
                                // clean. Every consumer is entitled
                                // to rely on `validate()`.
                                .union(crate::hole::RelationSet::COSTS);
                        }
                        // Still withdraws PUBLISHES program-globally:
                        // `exact_publishes` means the publish account
                        // is complete for the WHOLE program, and a
                        // bounded hole still leaves it incomplete
                        // under its own pattern. The precision lives
                        // in `publish_hole_can_address`, which the
                        // subject-specific questions consult.
                        crate::AbsorbedEvent::PublishHole { .. } => {
                            m = m.union(
                                crate::hole::RelationSet::PUBLISHES,
                            );
                        }
                        crate::AbsorbedEvent::Truncated => {
                            m = m
                                .union(crate::hole::RelationSet::CALLS)
                                .union(
                                    crate::hole::RelationSet::PUBLISHES,
                                )
                                .union(
                                    crate::hole::RelationSet::EFFECTS,
                                )
                                .union(crate::hole::RelationSet::COSTS);
                        }
                        _ => {}
                    }
                }
            }
        }
        m
    }

    /// Can an unresolved publish reach `subject`?
    ///
    /// `exact_publishes` is one bit for the whole program, so a
    /// single computed-subject publish anywhere made every topic's
    /// publisher set unprovable. But the language requires a
    /// computed publish to be declared under a wildcard pattern, and
    /// the publish site enforces it, so a hole declared `io.tcp.**`
    /// provably cannot produce a publisher of `app.order`.
    ///
    /// Subject-specific questions — how many publishers does this
    /// topic have, can this subject reach that locus — ask this
    /// instead of reading the global bit, so an unrelated stdlib
    /// hole no longer withdraws an answer it cannot affect
    /// (downstream handoff).
    ///
    /// Conservative in both directions that matter: a hole with no
    /// recoverable pattern addresses anything, and a `Truncated`
    /// interior may contain a publish that was never even seen, so
    /// it also answers true.
    pub fn publish_hole_can_address(&self, subject: &str) -> bool {
        self.analyses
            .stdlib_absorption
            .iter()
            .any(|a| self.absorbed_publish_can_address(a, subject))
            // A fn-grain hole that withdraws PUBLISHES carries no
            // pattern, so it is unbounded by construction.
            || self.holes.iter().any(|h| {
                h.hides.intersects(crate::hole::RelationSet::PUBLISHES)
            })
    }

    /// [`Self::publish_hole_can_address`] for ONE stdlib interior: can
    /// the residue of the interior `a` enters publish to `subject`?
    /// Split out so a judgment can name the user function whose call
    /// carries the residue, not only answer that some residue exists.
    pub fn absorbed_publish_can_address(
        &self,
        a: &StdlibAbsorption,
        subject: &str,
    ) -> bool {
        for n in &a.nodes {
            for ev in &n.events {
                match ev {
                    crate::AbsorbedEvent::PublishHole { patterns } => {
                        // `subject` may itself be a pattern — a
                        // subscription can be declared on
                        // `log.**` — so this is set OVERLAP, not
                        // "does this subject match". Asking the
                        // narrower question let a hole on
                        // `log.**` slip past a subscriber on
                        // `log.**`.
                        if patterns.is_empty()
                            || patterns.iter().any(|p| {
                                crate::subjects_can_overlap(
                                    p, subject,
                                )
                            })
                        {
                            return true;
                        }
                    }
                    // An unfollowable interior call may reach a
                    // publish that was never seen, and a
                    // truncated interior may contain one — both
                    // are unbounded, so neither can be scoped by
                    // a pattern.
                    crate::AbsorbedEvent::CallHole(_)
                    | crate::AbsorbedEvent::Truncated => {
                        return true
                    }
                    // An interior publish whose subject the model
                    // has no row for also counts as residue at
                    // the judgment (it cannot be joined to an
                    // endpoint), so it must be answered for here
                    // too — bounded by its own subject text,
                    // which the absorption did record. Missing
                    // this let a `std::log::Logger` publish, whose
                    // computed `log.<path>` resolves to no
                    // subject row, slip past a subscriber on
                    // `log.**`.
                    crate::AbsorbedEvent::Publish {
                        subject: s,
                        declared_topic,
                        ..
                    } => {
                        // Resolve exactly as the judgment does. A
                        // subject text the model has no row for is
                        // an address it cannot reason about — the
                        // absorption records the send's subject
                        // EXPRESSION, so a computed one arrives
                        // here as the variable's name (`subj`).
                        // Comparing that as if it were a wire
                        // subject matches nothing and would
                        // certify straight through the publish it
                        // stands for.
                        let resolves = declared_topic.is_some()
                            || self
                                .entities
                                .subjects
                                .iter()
                                .any(|row| row.pattern == *s);
                        if !resolves
                            || crate::subjects_can_overlap(
                                s, subject,
                            )
                        {
                            return true;
                        }
                    }
                    _ => {}
                }
            }
        }
        false
    }

    pub fn validate(&self) -> Result<(), ModelError> {
        let e = &self.entities;
        let prov_len = self.provenance.records.len();

        // --- provenance record contents resolve (incl. inverted
        // ForeignSpan — an accepted-but-unrenderable record is the
        // same defect as a dangling SourceId; review round 5).
        let src_len = self.provenance.sources.len();
        for (i, rec) in self.provenance.records.iter().enumerate() {
            match rec {
                Provenance::Source { source, span } => {
                    if source.index() >= src_len || span.0 > span.1 {
                        return Err(ModelError::InvalidProvenanceRecord { index: i });
                    }
                }
                Provenance::ForeignSpan { span } => {
                    if span.0 > span.1 {
                        return Err(ModelError::InvalidProvenanceRecord { index: i });
                    }
                }
                Provenance::Synthetic { .. } => {}
            }
        }

        // --- canonical order: entity tables sort by canonical name.
        check_sorted_keys("functions", e.functions.iter().map(|f| &f.name))?;
        for (i, f) in e.functions.iter().enumerate() {
            // direct_effects is a sorted set (unlike `effects`,
            // whose declaration order is semantic in the artifact).
            if f.direct_effects.windows(2).any(|w| w[0] >= w[1]) {
                return Err(ModelError::NotCanonical {
                    table: "functions.direct_effects",
                    index: i,
                });
            }
        }
        check_sorted_keys("loci", e.loci.iter().map(|l| &l.name))?;
        check_sorted_keys("locus_instances", e.locus_instances.iter().map(|i| &i.path))?;
        check_sorted_keys("topics", e.topics.iter().map(|t| &t.name))?;
        check_sorted_keys("subjects", e.subjects.iter().map(|s| &s.pattern))?;
        check_sorted_keys(
            "payloads",
            e.payloads.iter().map(|p| (&p.shape, p.hash, p.opaque)),
        )?;
        check_sorted_keys("phases", e.phases.iter().map(|p| &p.name))?;
        check_sorted_keys("seeds", e.seeds.iter().map(|s| &s.name))?;
        check_sorted_keys("thread_domains", e.thread_domains.iter().map(|d| &d.name))?;
        check_sorted_keys("groups", e.groups.iter().map(|g| &g.name))?;
        check_sorted_keys("types", e.types.iter().map(|t| &t.name))?;
        // GH #1417: surfaces by name, rows by surface then member, each
        // row's surface and handler resolving, and each surface's digest
        // the fold of its own rows.
        check_sorted_keys("surfaces", e.surfaces.iter().map(|s| &s.name))?;
        check_sorted_keys("surface_rows", e.surface_rows.iter().map(|r| (r.surface, &r.member)))?;
        for (i, r) in e.surface_rows.iter().enumerate() {
            if r.surface.index() >= e.surfaces.len() {
                return Err(ModelError::DanglingId { table: "surface_rows.surface", index: i });
            }
            if r.handler.is_some_and(|f| f.index() >= e.functions.len()) {
                return Err(ModelError::DanglingId { table: "surface_rows.handler", index: i });
            }
        }
        for (i, s) in e.surfaces.iter().enumerate() {
            let lines: Vec<crate::surface::DigestLine<'_>> = e
                .surface_rows
                .iter()
                .filter(|r| r.surface.index() == i)
                .map(crate::surface::DigestLine::from)
                .collect();
            if crate::surface::surface_digest(&lines) != s.digest {
                return Err(ModelError::NotCanonical { table: "surfaces.digest", index: i });
            }
        }
        check_sorted_keys(
            "effect_classes",
            e.effect_classes.iter().map(|c| &c.name),
        )?;
        check_sorted_keys("interfaces", e.interfaces.iter().map(|t| &t.name))?;
        check_sorted_keys(
            "declarations",
            e.declarations.iter().map(|d| (&d.name, d.kind)),
        )?;
        check_sorted_keys(
            "bindings",
            e.bindings
                .iter()
                .map(|b| (b.subject, b.transport.clone(), b.role)),
        )?;

        // --- ID ranges + provenance for entities.
        let fns = e.functions.len();
        let loci = e.loci.len();
        let insts = e.locus_instances.len();
        let topics = e.topics.len();
        let subjects = e.subjects.len();
        let payloads = e.payloads.len();
        let phases = e.phases.len();
        let seeds = e.seeds.len();
        let domains = e.thread_domains.len();
        let bindings = e.bindings.len();

        let prov = |table, index, p: ProvenanceId| {
            if p.index() >= prov_len {
                Err(ModelError::DanglingProvenance { table, index })
            } else {
                Ok(())
            }
        };
        for (i, c) in e.effect_classes.iter().enumerate() {
            // A composed definition is the NORMALIZED atomic
            // expansion: sorted, deduplicated, never
            // self-referential. Atomic and InvalidCycle carry no
            // atoms by construction.
            if let crate::entity::EffectClassDefinition::Composed {
                atoms,
            } = &c.definition
            {
                if atoms.windows(2).any(|w| w[0] >= w[1])
                    || atoms.iter().any(|m| *m == c.name)
                {
                    return Err(ModelError::NotCanonical {
                        table: "effect_classes.definition",
                        index: i,
                    });
                }
            }
            prov("effect_classes", i, c.provenance)?;
        }
        for (i, f) in e.functions.iter().enumerate() {
            prov("functions", i, f.provenance)?;
        }
        for (i, l) in e.loci.iter().enumerate() {
            prov("loci", i, l.provenance)?;
        }
        for (i, inst) in e.locus_instances.iter().enumerate() {
            if inst.decl.index() >= loci {
                return Err(ModelError::DanglingId {
                    table: "locus_instances",
                    index: i,
                });
            }
            prov("locus_instances", i, inst.provenance)?;
        }
        for (i, t) in e.topics.iter().enumerate() {
            if t.subject.index() >= subjects || t.payload.index() >= payloads {
                return Err(ModelError::DanglingId {
                    table: "topics",
                    index: i,
                });
            }
            if let Some(b) = &t.bound {
                if b.capacity == 0 {
                    return Err(ModelError::InvalidBound {
                        table: "topics",
                        index: i,
                    });
                }
            }
            prov("topics", i, t.provenance)?;
        }
        for (i, s) in e.subjects.iter().enumerate() {
            prov("subjects", i, s.provenance)?;
        }
        for (i, p) in e.payloads.iter().enumerate() {
            prov("payloads", i, p.provenance)?;
        }
        for (i, p) in e.phases.iter().enumerate() {
            prov("phases", i, p.provenance)?;
        }
        for (i, s) in e.seeds.iter().enumerate() {
            prov("seeds", i, s.provenance)?;
        }
        for (i, d) in e.thread_domains.iter().enumerate() {
            prov("thread_domains", i, d.provenance)?;
        }
        for (i, g) in e.groups.iter().enumerate() {
            prov("groups", i, g.provenance)?;
        }
        for (i, t) in e.types.iter().enumerate() {
            prov("types", i, t.provenance)?;
        }
        for (i, t) in e.interfaces.iter().enumerate() {
            prov("interfaces", i, t.provenance)?;
        }
        for (i, d) in e.declarations.iter().enumerate() {
            prov("declarations", i, d.provenance)?;
        }
        for (i, b) in e.bindings.iter().enumerate() {
            if b.subject.index() >= subjects {
                return Err(ModelError::DanglingId {
                    table: "bindings",
                    index: i,
                });
            }
            prov("bindings", i, b.provenance)?;
        }

        // --- entity-ref bound check, shared.
        let ref_ok = |r: &EntityRef| -> bool {
            match r {
                EntityRef::Function(id) => id.index() < fns,
                EntityRef::LocusDecl(id) => id.index() < loci,
                EntityRef::LocusInstance(id) => id.index() < insts,
                EntityRef::Topic(id) => id.index() < topics,
                EntityRef::Subject(id) => id.index() < subjects,
                EntityRef::Binding(id) => id.index() < bindings,
                EntityRef::ThreadDomain(id) => id.index() < domains,
                EntityRef::Phase(id) => id.index() < phases,
                EntityRef::Seed(id) => id.index() < seeds,
                EntityRef::Group(id) => id.index() < e.groups.len(),
                EntityRef::Type(id) => id.index() < e.types.len(),
                EntityRef::Interface(id) => id.index() < e.interfaces.len(),
                EntityRef::Declaration(id) => id.index() < e.declarations.len(),
            }
        };
        // Does a hole hiding `family` anchor at `at`?
        let hole_at = |at: EntityRef, family: crate::hole::RelationSet| {
            self.holes
                .iter()
                .any(|h| h.at == at && h.hides.intersects(family))
        };

        // --- relations: canonical order, ranges, provenance, and
        // the cross-authority agreement laws.
        let r = &self.relations;
        check_sorted_keys(
            "member_of",
            r.member_of.iter().map(|x| (x.function, x.locus)),
        )?;
        for (i, x) in r.member_of.iter().enumerate() {
            if x.function.index() >= fns || x.locus.index() >= loci {
                return Err(ModelError::DanglingId {
                    table: "member_of",
                    index: i,
                });
            }
            prov("member_of", i, x.provenance)?;
        }
        check_sorted_keys("phase_of", r.phase_of.iter().map(|x| (x.function, x.phase)))?;
        for (i, x) in r.phase_of.iter().enumerate() {
            if x.function.index() >= fns || x.phase.index() >= phases {
                return Err(ModelError::DanglingId {
                    table: "phase_of",
                    index: i,
                });
            }
            prov("phase_of", i, x.provenance)?;
        }
        check_sorted_keys(
            "declared_in",
            r.declared_in.iter().map(|x| (x.entity, x.seed)),
        )?;
        for (i, x) in r.declared_in.iter().enumerate() {
            if !ref_ok(&x.entity) || x.seed.index() >= seeds {
                return Err(ModelError::DanglingId {
                    table: "declared_in",
                    index: i,
                });
            }
            prov("declared_in", i, x.provenance)?;
        }
        check_sorted_keys("realizes", r.realizes.iter().map(|x| (x.instance, x.decl)))?;
        for (i, x) in r.realizes.iter().enumerate() {
            if x.instance.index() >= insts || x.decl.index() >= loci {
                return Err(ModelError::DanglingId {
                    table: "realizes",
                    index: i,
                });
            }
            prov("realizes", i, x.provenance)?;
        }
        // Realizes totality + uniqueness + agreement with the
        // instance's own `decl` field: one fact, two access paths,
        // provably identical.
        for (i, inst) in e.locus_instances.iter().enumerate() {
            let mut rows = r.realizes.iter().filter(|x| x.instance.index() == i);
            match (rows.next(), rows.next()) {
                (Some(row), None) => {
                    if row.decl != inst.decl {
                        return Err(ModelError::RealizesDisagrees { index: i });
                    }
                }
                _ => return Err(ModelError::RealizesIncomplete { instance: i }),
            }
        }
        // Replica index law (Change 8): the instances of one
        // `replicas = K` field are `base[0] … base[K-1]`, each
        // carrying its OWN index. The runtime pins replica `i` to
        // one core and a keyed subscriber on that field registers
        // under `key == i`, so a model that stored the COUNT in
        // every row (or skipped an index) would name a population
        // the process does not have. Grouped by the path base, so
        // two replicated fields cannot patch each other's gaps.
        {
            let mut by_base: std::collections::BTreeMap<
                &str,
                Vec<u32>,
            > = std::collections::BTreeMap::new();
            for inst in &e.locus_instances {
                // Replica-ness is a property of the LAST path
                // component only. A replica's own children keep
                // being ordinary children — `App.workers[0].leaf`
                // is a `leaf`, not replica 0 of anything — so an
                // ancestor's bracket must not make a descendant
                // answer for it.
                let last = inst.path.rfind('.').map_or(0, |d| d + 1);
                let open = inst.path[last..]
                    .strip_suffix(']')
                    .and_then(|c| c.rfind('['))
                    .map(|i| last + i);
                let Some(open) = open else {
                    // Not a replica path: it must not claim an index.
                    if inst.replica.is_some() {
                        return Err(
                            ModelError::ReplicaIndicesNotContiguous {
                                base: inst.path.clone(),
                            },
                        );
                    }
                    continue;
                };
                let Some(k) = inst.replica else {
                    return Err(ModelError::ReplicaIndicesNotContiguous {
                        base: inst.path[..open].to_string(),
                    });
                };
                // The path and the field are two spellings of ONE
                // fact; a row whose `base[2]` claims replica 0 is
                // two answers to "which replica is this".
                let in_path = inst.path[open + 1..]
                    .strip_suffix(']')
                    .and_then(|d| d.parse::<u32>().ok());
                if in_path != Some(k) {
                    return Err(ModelError::ReplicaIndicesNotContiguous {
                        base: inst.path[..open].to_string(),
                    });
                }
                by_base.entry(&inst.path[..open]).or_default().push(k);
            }
            for (base, mut ks) in by_base {
                ks.sort_unstable();
                let contiguous =
                    ks.iter().enumerate().all(|(i, k)| *k == i as u32);
                if !contiguous {
                    return Err(ModelError::ReplicaIndicesNotContiguous {
                        base: base.to_string(),
                    });
                }
            }
        }
        check_sorted_keys("owns", r.owns.iter().map(|x| (x.parent, x.child)))?;
        for (i, x) in r.owns.iter().enumerate() {
            if x.parent.index() >= insts || x.child.index() >= insts {
                return Err(ModelError::DanglingId {
                    table: "owns",
                    index: i,
                });
            }
            prov("owns", i, x.provenance)?;
        }
        check_sorted_keys(
            "calls",
            r.calls
                .iter()
                .map(|x| (x.from, x.to, x.dispatch.clone(), x.site)),
        )?;
        for (i, x) in r.calls.iter().enumerate() {
            if x.from.index() >= fns || x.to.index() >= fns {
                return Err(ModelError::DanglingId {
                    table: "calls",
                    index: i,
                });
            }
            prov("calls", i, x.provenance)?;
        }
        check_sorted_keys(
            "dead_interface_calls",
            r.dead_interface_calls.iter().map(|x| (x.from, x.site)),
        )?;
        for (i, x) in r.dead_interface_calls.iter().enumerate() {
            if x.from.index() >= fns {
                return Err(ModelError::DanglingId {
                    table: "dead_interface_calls",
                    index: i,
                });
            }
            prov("dead_interface_calls", i, x.provenance)?;
        }
        check_sorted_keys(
            "publishes",
            r.publishes.iter().map(|x| (x.function, x.subject, x.site)),
        )?;
        for (i, x) in r.publishes.iter().enumerate() {
            if x.function.index() >= fns
                || x.subject.index() >= subjects
                || x.declared_topic
                    .map(|t| t.index() >= topics)
                    .unwrap_or(false)
            {
                return Err(ModelError::DanglingId {
                    table: "publishes",
                    index: i,
                });
            }
            if x.payload.index() >= payloads {
                return Err(ModelError::DanglingId {
                    table: "publishes",
                    index: i,
                });
            }
            // A declared topic's subject AND payload must agree
            // with the row's.
            if let Some(t) = x.declared_topic {
                if e.topics[t.index()].subject != x.subject {
                    return Err(ModelError::DeclaredTopicDisagrees {
                        table: "publishes",
                        index: i,
                    });
                }
                if e.topics[t.index()].payload != x.payload {
                    return Err(ModelError::EndpointPayloadDisagrees {
                        table: "publishes",
                        index: i,
                    });
                }
            }
            // Keyed-ness must match the declared topic, both ways;
            // an undeclared (literal/wildcard) endpoint is unkeyed.
            let topic_keyed = x
                .declared_topic
                .map(|t| e.topics[t.index()].key.is_some())
                .unwrap_or(false);
            if topic_keyed != x.key_domain.is_some() {
                return Err(ModelError::KeyContract {
                    table: "publishes",
                    index: i,
                });
            }
            if let Some(crate::keys::KeyDomain::Exact(vals)) = &x.key_domain {
                check_sorted_keys("publishes.key_domain", vals.iter()).map_err(|_| {
                    ModelError::NotCanonical {
                        table: "publishes.key_domain",
                        index: i,
                    }
                })?;
            }
            if matches!(x.key_domain, Some(crate::keys::KeyDomain::Unknown))
                && !hole_at(
                    EntityRef::Function(x.function),
                    crate::hole::RelationSet::KEY_FILTERS,
                )
            {
                return Err(ModelError::UnrepresentedUnknown {
                    table: "publishes",
                    index: i,
                });
            }
            prov("publishes", i, x.provenance)?;
        }
        check_sorted_keys(
            "declares_publish",
            r.declares_publish
                .iter()
                .map(|x| (x.locus, x.subject, x.declared_topic)),
        )?;
        for (i, x) in r.declares_publish.iter().enumerate() {
            if x.locus.index() >= loci
                || x.subject.index() >= subjects
                || x.payload.index() >= payloads
                || x.declared_topic
                    .map(|t| t.index() >= topics)
                    .unwrap_or(false)
            {
                return Err(ModelError::DanglingId {
                    table: "declares_publish",
                    index: i,
                });
            }
            if let Some(t) = x.declared_topic {
                if e.topics[t.index()].subject != x.subject {
                    return Err(ModelError::DeclaredTopicDisagrees {
                        table: "declares_publish",
                        index: i,
                    });
                }
                if e.topics[t.index()].payload != x.payload {
                    return Err(ModelError::EndpointPayloadDisagrees {
                        table: "declares_publish",
                        index: i,
                    });
                }
            }
            prov("declares_publish", i, x.provenance)?;
        }
        check_sorted_keys(
            "subscribes",
            r.subscribes.iter().map(|x| (x.subject, x.handler, x.site)),
        )?;
        for (i, x) in r.subscribes.iter().enumerate() {
            if x.subject.index() >= subjects
                || x.handler.index() >= fns
                || x.declared_topic
                    .map(|t| t.index() >= topics)
                    .unwrap_or(false)
            {
                return Err(ModelError::DanglingId {
                    table: "subscribes",
                    index: i,
                });
            }
            if x.payload.index() >= payloads {
                return Err(ModelError::DanglingId {
                    table: "subscribes",
                    index: i,
                });
            }
            if let Some(t) = x.declared_topic {
                if e.topics[t.index()].subject != x.subject {
                    return Err(ModelError::DeclaredTopicDisagrees {
                        table: "subscribes",
                        index: i,
                    });
                }
                if e.topics[t.index()].payload != x.payload {
                    return Err(ModelError::EndpointPayloadDisagrees {
                        table: "subscribes",
                        index: i,
                    });
                }
            }
            if matches!(x.capacity, crate::keys::Capacity::Bounded(0)) {
                return Err(ModelError::InvalidBound {
                    table: "subscribes",
                    index: i,
                });
            }
            // A keyed predicate needs a keyed declared topic;
            // unkeyed and undeclared endpoints admit only the plain
            // full-delivery subscription.
            let sub_keyed = x
                .declared_topic
                .map(|t| e.topics[t.index()].key.is_some())
                .unwrap_or(false);
            if !sub_keyed && !matches!(x.key_predicate, crate::keys::KeyPredicate::Any) {
                return Err(ModelError::KeyContract {
                    table: "subscribes",
                    index: i,
                });
            }
            if matches!(x.key_predicate, crate::keys::KeyPredicate::Unknown)
                && !hole_at(
                    EntityRef::Function(x.handler),
                    crate::hole::RelationSet::KEY_FILTERS,
                )
            {
                return Err(ModelError::UnrepresentedUnknown {
                    table: "subscribes",
                    index: i,
                });
            }
            prov("subscribes", i, x.provenance)?;
        }
        // Fallback contract, both directions: `_` only on fallback
        // topics; fallback topics have their catch.
        for (i, x) in r.subscribes.iter().enumerate() {
            let is_fallback_pred = matches!(x.key_predicate, crate::keys::KeyPredicate::Fallback);
            let topic_policy = x
                .declared_topic
                .and_then(|t| e.topics[t.index()].key.as_ref().map(|k| k.on_unmatched));
            if is_fallback_pred && topic_policy != Some(crate::keys::KeyOnUnmatched::Fallback) {
                return Err(ModelError::IllegalFallback { index: i });
            }
        }
        for (ti, t) in e.topics.iter().enumerate() {
            let wants_fallback = t
                .key
                .as_ref()
                .map(|k| k.on_unmatched == crate::keys::KeyOnUnmatched::Fallback)
                .unwrap_or(false);
            if wants_fallback
                && !r.subscribes.iter().any(|x| {
                    x.declared_topic.map(|t| t.index()) == Some(ti)
                        && matches!(x.key_predicate, crate::keys::KeyPredicate::Fallback)
                })
            {
                return Err(ModelError::FallbackUncovered { topic: ti });
            }
        }
        check_sorted_keys("placed_in", r.placed_in.iter().map(|x| x.instance))?;
        for (i, x) in r.placed_in.iter().enumerate() {
            if x.instance.index() >= insts || x.domain.index() >= domains {
                return Err(ModelError::DanglingId {
                    table: "placed_in",
                    index: i,
                });
            }
            prov("placed_in", i, x.provenance)?;
        }
        check_sorted_keys("affined_to", r.affined_to.iter().map(|x| x.domain))?;
        for (i, x) in r.affined_to.iter().enumerate() {
            if x.domain.index() >= domains {
                return Err(ModelError::DanglingId {
                    table: "affined_to",
                    index: i,
                });
            }
            check_sorted_keys("affined_to.cores", x.cores.0.iter()).map_err(|_| {
                ModelError::NotCanonical {
                    table: "affined_to.cores",
                    index: i,
                }
            })?;
            prov("affined_to", i, x.provenance)?;
        }
        check_sorted_keys("binds", r.binds.iter().map(|x| (x.topic, x.binding)))?;
        for (i, x) in r.binds.iter().enumerate() {
            if x.topic.index() >= topics || x.binding.index() >= bindings {
                return Err(ModelError::DanglingId {
                    table: "binds",
                    index: i,
                });
            }
            // The topic's subject and the binding's subject repeat
            // one fact — they must agree.
            if e.topics[x.topic.index()].subject != e.bindings[x.binding.index()].subject {
                return Err(ModelError::BindingSubjectDisagrees { index: i });
            }
            prov("binds", i, x.provenance)?;
        }
        check_sorted_keys(
            "supervises",
            r.supervises.iter().map(|x| {
                (
                    x.parent,
                    x.child.clone(),
                    &x.error_type,
                    x.authored_ordinal,
                )
            }),
        )?;
        for (i, x) in r.supervises.iter().enumerate() {
            let child_ok = match &x.child {
                crate::relation::SupervisedRef::Locus(id) => {
                    id.index() < loci
                }
                crate::relation::SupervisedRef::External(_) => true,
            };
            if x.parent.index() >= loci || !child_ok {
                return Err(ModelError::DanglingId {
                    table: "supervises",
                    index: i,
                });
            }
            prov("supervises", i, x.provenance)?;
        }

        check_sorted_keys(
            "group_members",
            r.group_members.iter().map(|x| (x.group, x.member)),
        )?;
        let groups_len = e.groups.len();
        for (i, x) in r.group_members.iter().enumerate() {
            if x.group.index() >= groups_len || !ref_ok(&x.member) {
                return Err(ModelError::DanglingId {
                    table: "group_members",
                    index: i,
                });
            }
            prov("group_members", i, x.provenance)?;
        }
        check_sorted_keys(
            "group_selectors",
            r.group_selectors.iter().map(|x| (x.group, x.ordinal)),
        )?;
        check_sorted_keys(
            "listens",
            r.listens.iter().map(|x| (x.owner, x.provenance)),
        )?;
        for (i, x) in r.listens.iter().enumerate() {
            // A listener is owned by a function or a locus declaration
            // of this model, nothing else.
            let owner_ok = matches!(x.owner, EntityRef::Function(_) | EntityRef::LocusDecl(_)) && ref_ok(&x.owner);
            if !owner_ok {
                return Err(ModelError::DanglingId {
                    table: "listens",
                    index: i,
                });
            }
            prov("listens", i, x.provenance)?;
        }
        check_sorted_keys(
            "builds",
            r.builds.iter().map(|x| (x.owner, x.provenance, x.how, x.default_of.clone(), x.ty.clone())),
        )?;
        for (i, x) in r.builds.iter().enumerate() {
            // A construction site is owned by a function or a locus
            // declaration of this model, nothing else; its fields are a
            // sorted set.
            let owner_ok = matches!(x.owner, EntityRef::Function(_) | EntityRef::LocusDecl(_)) && ref_ok(&x.owner);
            let fields_ok = x.fields.windows(2).all(|w| w[0] < w[1]);
            if !owner_ok || !fields_ok {
                return Err(ModelError::DanglingId {
                    table: "builds",
                    index: i,
                });
            }
            prov("builds", i, x.provenance)?;
        }
        check_sorted_keys("flow_nodes", r.flow_nodes.iter().map(|x| (x.owner, x.node.clone())))?;
        for (i, x) in r.flow_nodes.iter().enumerate() {
            // A node belongs to a function or a locus declaration of this
            // model; a field read carries its detail, and only the return
            // and a store leave the type unread.
            let owner_ok = matches!(x.owner, EntityRef::Function(_) | EntityRef::LocusDecl(_)) && ref_ok(&x.owner);
            let read_ok = matches!(x.node, FlowNode::Read { .. }) == matches!(x.detail, FlowDetail::Read { .. });
            let ty_ok = matches!(x.node, FlowNode::Ret | FlowNode::Store { .. }) == x.ty.is_none();
            let mentions_ok = match &x.ty {
                Some(FlowType::Typed(ns)) => ns.windows(2).all(|w| w[0] < w[1]),
                _ => true,
            };
            if !owner_ok || !read_ok || !ty_ok || !mentions_ok {
                return Err(ModelError::DanglingId { table: "flow_nodes", index: i });
            }
            prov("flow_nodes", i, x.provenance)?;
        }
        let has_node = |owner: EntityRef, node: &FlowNode| {
            r.flow_nodes.binary_search_by(|x| (x.owner, &x.node).cmp(&(owner, node))).is_ok()
        };
        check_sorted_keys("flow_calls", r.flow_calls.iter().map(|x| (x.owner, x.call, x.callee.clone())))?;
        for (i, x) in r.flow_calls.iter().enumerate() {
            // A call's value is a node of its owner; a program callee is
            // a function of this model.
            let callee_ok = match &x.callee {
                FlowCallee::Function(f) => ref_ok(&EntityRef::Function(*f)),
                _ => true,
            };
            if !callee_ok || !has_node(x.owner, &FlowNode::Result { call: x.call }) {
                return Err(ModelError::DanglingId { table: "flow_calls", index: i });
            }
            prov("flow_calls", i, x.provenance)?;
        }
        check_sorted_keys("flow_edges", r.flow_edges.iter().map(|x| (x.owner, x.to.clone(), x.from.clone())))?;
        for (i, x) in r.flow_edges.iter().enumerate() {
            // Both ends are nodes of the owner, and nothing flows out of
            // the return or a store within it (the return leaves through
            // a call row; a store is where the walk stops).
            let ends_ok = has_node(x.owner, &x.from) && has_node(x.owner, &x.to);
            let from_ok = !matches!(x.from, FlowNode::Ret | FlowNode::Store { .. });
            if !ends_ok || !from_ok {
                return Err(ModelError::DanglingId { table: "flow_edges", index: i });
            }
        }
        // F.69 (LN4): the principals, one per name, exactly one the
        // program's own; each holds rows of the table, sorted.
        check_sorted_keys("principals", e.principals.iter().map(|p| p.name.clone()))?;
        if e.principals.iter().filter(|p| p.implicit).count() != usize::from(!e.principals.is_empty()) {
            return Err(ModelError::DanglingId { table: "principals", index: 0 });
        }
        for (i, p) in e.principals.iter().enumerate() {
            let holds_ok = p.holds.windows(2).all(|w| w[0] < w[1])
                && p.holds.iter().all(|h| h.index() < e.principals.len() && h.index() != i);
            if !holds_ok {
                return Err(ModelError::DanglingId { table: "principals", index: i });
            }
            prov("principals", i, p.provenance)?;
        }
        // Every exact instance runs under exactly one principal.
        check_sorted_keys("runs_under", r.runs_under.iter().map(|x| x.instance))?;
        if !e.principals.is_empty() && r.runs_under.len() != e.locus_instances.len() {
            return Err(ModelError::DanglingId { table: "runs_under", index: r.runs_under.len() });
        }
        for (i, x) in r.runs_under.iter().enumerate() {
            if x.instance.index() >= e.locus_instances.len() || x.principal.index() >= e.principals.len() {
                return Err(ModelError::DanglingId { table: "runs_under", index: i });
            }
            prov("runs_under", i, x.provenance)?;
        }
        // A transition's ids are rows of this model; a delivery names a
        // subscription the model states; its outputs and spawns are
        // sorted sets with `lo <= hi`.
        check_sorted_keys("transitions", r.transitions.iter().map(|x| (x.locus, x.trigger.clone())))?;
        for (i, x) in r.transitions.iter().enumerate() {
            let fn_ok = |f: &FunctionId| f.index() < e.functions.len();
            let locus_ok = x.locus.is_none_or(|l| l.index() < e.loci.len());
            let trigger_ok = match &x.trigger {
                crate::relation::Trigger::Deliver { subject, handler, site } => r
                    .subscribes
                    .iter()
                    .any(|s| s.subject == *subject && s.handler == *handler && s.site == *site),
                crate::relation::Trigger::Failure { handler } | crate::relation::Trigger::Serve { handler } => fn_ok(handler),
                crate::relation::Trigger::Ingress { subject } => subject.index() < e.subjects.len(),
                _ => true,
            };
            let outputs_ok = x.outputs.windows(2).all(|w| w[0].subject < w[1].subject)
                && x.outputs.iter().all(|o| o.subject.index() < e.subjects.len() && o.hi.is_none_or(|h| o.lo <= h));
            let spawns_ok = x.spawns.windows(2).all(|w| w[0] < w[1]) && x.spawns.iter().all(|sp| sp.index() < e.loci.len());
            let writes_ok = x.writes.windows(2).all(|w| w[0] < w[1]);
            if !locus_ok || !trigger_ok || !x.functions.iter().all(fn_ok) || !outputs_ok || !spawns_ok || !writes_ok {
                return Err(ModelError::DanglingId { table: "transitions", index: i });
            }
            prov("transitions", i, x.provenance)?;
            for o in &x.outputs {
                prov("transitions", i, o.site)?;
            }
        }
        check_sorted_keys(
            "group_exclusions",
            r.group_exclusions.iter().map(|x| (x.group, x.member)),
        )?;
        for (i, x) in r.group_exclusions.iter().enumerate() {
            // An exclusion belongs to a difference, and names an entity
            // the base has (so the member rows could leave it out).
            let is_difference = e.groups.get(x.group.index()).is_some_and(|g| g.base.is_some());
            if !is_difference || !ref_ok(&x.member) {
                return Err(ModelError::DanglingId {
                    table: "group_exclusions",
                    index: i,
                });
            }
            if r.group_members.iter().any(|m| m.group == x.group && m.member == x.member) {
                return Err(ModelError::DanglingId {
                    table: "group_exclusions",
                    index: i,
                });
            }
            prov("group_exclusions", i, x.provenance)?;
        }
        for (i, g) in e.groups.iter().enumerate() {
            // A base is a declared group of this model that is itself no
            // difference, and never the group itself.
            if let Some(b) = g.base {
                let ok = b.index() < groups_len
                    && b.index() != i
                    && e.groups[b.index()].base.is_none();
                if !ok {
                    return Err(ModelError::DanglingId {
                        table: "groups",
                        index: i,
                    });
                }
            }
        }
        for (i, x) in r.group_selectors.iter().enumerate() {
            let sel_ok = match &x.selector {
                SelectorForm::Named { member, .. } => ref_ok(member),
                SelectorForm::SeedGlob { seed, .. } => {
                    seed.index() < seeds
                }
                SelectorForm::Base { group, .. } => group.index() < groups_len,
                SelectorForm::Role { .. }
                | SelectorForm::StdModule { .. }
                | SelectorForm::Program
                | SelectorForm::Except { .. } => true,
            };
            if x.group.index() >= groups_len || !sel_ok {
                return Err(ModelError::DanglingId {
                    table: "group_selectors",
                    index: i,
                });
            }
            prov("group_selectors", i, x.provenance)?;
        }

        // --- labels / weights.
        // Labels are grouped by entity in canonical entity order,
        // but WITHIN one entity the label order is semantic — the
        // declared class order the artifact hashes (`zebra` declared
        // before `alpha` renders before it) — so rows are NOT fully
        // key-sorted (review round 11; mirrors `Function.effects`,
        // whose declaration order was already preserved).
        {
            let mut prev_at: Option<crate::ids::EntityRef> = None;
            let mut seen: std::collections::BTreeSet<(
                crate::ids::EntityRef,
                &String,
            )> = std::collections::BTreeSet::new();
            for (i, l) in self.labels.iter().enumerate() {
                if let Some(p) = prev_at {
                    if l.at < p {
                        return Err(ModelError::NotCanonical {
                            table: "labels",
                            index: i,
                        });
                    }
                }
                prev_at = Some(l.at);
                if !seen.insert((l.at, &l.label)) {
                    return Err(ModelError::NotCanonical {
                        table: "labels",
                        index: i,
                    });
                }
            }
        }
        for (i, l) in self.labels.iter().enumerate() {
            if !ref_ok(&l.at) {
                return Err(ModelError::DanglingId {
                    table: "labels",
                    index: i,
                });
            }
            prov("labels", i, l.provenance)?;
        }
        check_sorted_keys("weights", self.weights.iter().map(|w| (w.at, &w.metric)))?;
        for (i, w) in self.weights.iter().enumerate() {
            if !ref_ok(&w.at) {
                return Err(ModelError::DanglingId {
                    table: "weights",
                    index: i,
                });
            }
            prov("weights", i, w.provenance)?;
        }

        // --- holes: canonical, anchored, non-empty, provenanced.
        check_sorted_keys(
            "holes",
            self.holes.iter().map(|h| (h.at, h.kind.clone(), &h.reason)),
        )?;
        for (i, h) in self.holes.iter().enumerate() {
            if !ref_ok(&h.at) {
                return Err(ModelError::DanglingId {
                    table: "holes",
                    index: i,
                });
            }
            if h.hides.is_empty() {
                return Err(ModelError::EmptyHole { index: i });
            }
            // The closed shape matrix (round 7): only KNOWN family
            // bits, only defined (anchor, kind, family)
            // combinations, and authored positions only at fn
            // grain — a hole every judgment silently ignores would
            // let the model claim its unknowns are accounted for.
            if !crate::hole::RelationSet::ALL_KNOWN
                .contains(h.hides)
            {
                return Err(ModelError::EmptyHole { index: i });
            }
            match crate::hole::allowed_hole_families(&h.at, &h.kind)
            {
                Some((required, allowed))
                    if allowed.contains(h.hides)
                        && h.hides.contains(required) => {}
                _ => {
                    return Err(ModelError::NotCanonical {
                        table: "holes.shape",
                        index: i,
                    });
                }
            }
            if !matches!(h.at, EntityRef::Function(_))
                && h.authored_site.is_some()
            {
                return Err(ModelError::NotCanonical {
                    table: "holes.shape",
                    index: i,
                });
            }
            // Site identity is EXCLUSIVE, not optional (round 8):
            // a site-shaped hole stands for one authored
            // expression and requires its ordinal; a whole-body
            // hole has no single position and must not carry one.
            if matches!(h.at, EntityRef::Function(_))
                && crate::hole::hole_site_shaped(&h.kind)
                    != h.authored_site.is_some()
            {
                return Err(ModelError::NotCanonical {
                    table: "holes.shape",
                    index: i,
                });
            }
            prov("holes", i, h.provenance)?;
        }

        // --- analyses: sorted ids, all in range.
        // NON-strict ordering: one dispatch site can fan out to
        // SEVERAL stdlib conformers — multiple entries legitimately
        // share (from, site).
        for (i, w) in
            self.analyses.stdlib_absorption.windows(2).enumerate()
        {
            if (w[0].from, w[0].site) > (w[1].from, w[1].site) {
                return Err(ModelError::NotCanonical {
                    table: "legacy.stdlib_absorption",
                    index: i + 1,
                });
            }
        }
        // One authored call site = ONE dispatch (review round 6).
        // `bound` folds a (from, site) class with MAX because the
        // schema's contract says multiple rows at one site are the
        // conformer ALTERNATIVES of one interface dispatch; two
        // direct calls are two authored sites and must SUM. Enforce
        // the shape: a class with more than one member — counting
        // non-ViaStdlib call rows and absorption entries together —
        // must be all interface alternatives (call rows of ONE
        // interface; absorption entries with a dispatch rendering).
        // ViaStdlib rows are the legacy contraction of the same
        // authored call an absorption entry represents, so they are
        // excluded from the count.
        {
            use crate::relation::DispatchKind;
            // (member count, still-lawful, the ONE dispatch pair —
            // interface DISPLAY + method — every member must share)
            struct SiteClass {
                n: usize,
                ok: bool,
                pair: Option<(String, String)>,
            }
            let iface_display = |raw: &str| -> String {
                e.interfaces
                    .iter()
                    .find(|x| x.name == raw)
                    .map(|x| x.display.clone())
                    .unwrap_or_else(|| raw.to_string())
            };
            let mut class: std::collections::BTreeMap<
                (u32, u32),
                SiteClass,
            > = std::collections::BTreeMap::new();
            let mut join = |key: (u32, u32),
                            pair: Option<(String, String)>| {
                let entry =
                    class.entry(key).or_insert(SiteClass {
                        n: 0,
                        ok: true,
                        pair: None,
                    });
                entry.n += 1;
                match (pair, &entry.pair) {
                    (None, _) => entry.ok = false,
                    (Some(p), None) => entry.pair = Some(p),
                    (Some(p), Some(prev)) => {
                        if p != *prev {
                            entry.ok = false;
                        }
                    }
                }
            };
            for c in &self.relations.calls {
                if matches!(c.dispatch, DispatchKind::ViaStdlib) {
                    continue;
                }
                let pair = match &c.dispatch {
                    DispatchKind::Interface { interface } => {
                        let method = e.functions[c.to.index()]
                            .name
                            .rsplit("::")
                            .next()
                            .unwrap_or_default()
                            .to_string();
                        Some((iface_display(interface), method))
                    }
                    _ => None,
                };
                join((c.from.0, c.site), pair);
            }
            // A delivery entry sits at a publish site, which is no
            // call site: it joins no dispatch class.
            for a in self.analyses.stdlib_absorption.iter().filter(|a| a.entry_bus.is_none()) {
                join(
                    (a.from.0, a.site),
                    a.entry_dispatch.clone(),
                );
            }
            for (i, (_, cl)) in class.iter().enumerate() {
                // >1 member ⇒ the alternatives of ONE dispatch:
                // interface rows with ONE (interface, method)
                // identity, absorption entries carrying the SAME
                // rendering (round 7: entry compatibility is
                // identity agreement, never mere presence).
                if cl.n > 1 && !cl.ok {
                    return Err(ModelError::NotCanonical {
                        table: "calls.dispatch_site",
                        index: i,
                    });
                }
            }
        }

        for (i, a) in self.analyses.stdlib_absorption.iter().enumerate()
        {
            if a.from.index() >= fns || a.nodes.is_empty() {
                return Err(ModelError::DanglingId {
                    table: "legacy.stdlib_absorption",
                    index: i,
                });
            }
            // The entry's dispatch label binds to the entry
            // NODE's method identity (round 8) — textual agreement
            // with user alternatives is not enough when node zero
            // is an unrelated method.
            if let Some((_, m)) = &a.entry_dispatch {
                let tail = a.nodes[0]
                    .display
                    .rsplit("::")
                    .next()
                    .unwrap_or_default();
                if tail != m {
                    return Err(ModelError::NotCanonical {
                        table:
                            "legacy.stdlib_absorption.dispatch",
                        index: i,
                    });
                }
            }
            // The reachability judgment renders entry_provenance as
            // the authored crossing span — a dangling id would
            // silently render 0..0 (review round 5).
            if a.entry_provenance.index()
                >= self.provenance.records.len()
            {
                return Err(ModelError::DanglingId {
                    table: "legacy.stdlib_absorption",
                    index: i,
                });
            }
            for n in &a.nodes {
                // Interior dispatch identity (round 7): one group
                // id inside a node is ONE dispatch — `bound` folds
                // same-group alternatives with MAX, so an
                // arbitrary bucket would absorb what must sum.
                let mut node_groups: std::collections::BTreeMap<
                    u32,
                    &(String, String),
                > = std::collections::BTreeMap::new();
                for ev in &n.events {
                    match ev {
                        crate::AbsorbedEvent::Call {
                            target,
                            dispatch,
                            group,
                            ..
                        } => {
                            let ok = match target {
                                crate::AbsorbedTarget::Interior(
                                    k,
                                ) => (*k as usize) < a.nodes.len(),
                                crate::AbsorbedTarget::User(f) => {
                                    f.index() < fns
                                }
                            };
                            if !ok {
                                return Err(ModelError::DanglingId {
                                    table:
                                        "legacy.stdlib_absorption",
                                    index: i,
                                });
                            }
                            // A dispatch label binds to its
                            // TARGET (round 8): the rendered
                            // method must be the target's own
                            // method identity, so a group can
                            // never collect calls to unrelated
                            // functions under one label.
                            if let Some((_, m)) = dispatch {
                                let tail = match target {
                                    crate::AbsorbedTarget::User(
                                        f,
                                    ) => e.functions[f.index()]
                                        .name
                                        .rsplit("::")
                                        .next()
                                        .unwrap_or_default(),
                                    crate::AbsorbedTarget::Interior(
                                        k,
                                    ) => a.nodes[*k as usize]
                                        .display
                                        .rsplit("::")
                                        .next()
                                        .unwrap_or_default(),
                                };
                                if tail != m {
                                    return Err(
                                        ModelError::NotCanonical {
                                            table:
                                                "legacy.stdlib_absorption.dispatch",
                                            index: i,
                                        },
                                    );
                                }
                            }
                            // group ⇔ dispatch, and same group ⇒
                            // identical (interface, method)
                            // (round 7).
                            let lawful = match (group, dispatch) {
                                (None, None) => true,
                                (Some(g), Some(d)) => {
                                    match node_groups.entry(*g) {
                                        std::collections::btree_map::Entry::Vacant(v) => {
                                            v.insert(d);
                                            true
                                        }
                                        std::collections::btree_map::Entry::Occupied(o) => {
                                            *o.get() == d
                                        }
                                    }
                                }
                                _ => false,
                            };
                            if !lawful {
                                return Err(
                                    ModelError::NotCanonical {
                                        table:
                                            "legacy.stdlib_absorption.dispatch",
                                        index: i,
                                    },
                                );
                            }
                        }
                        // A delivery names an interior vertex of
                        // this entry.
                        crate::AbsorbedEvent::Deliver { target, .. } => {
                            if (*target as usize) >= a.nodes.len() {
                                return Err(ModelError::DanglingId {
                                    table: "legacy.stdlib_absorption",
                                    index: i,
                                });
                            }
                        }
                        // The TYPED publish identity judgments
                        // trust (round 7): a present TopicId must
                        // be in range, and the delivery spelling
                        // must be exactly that topic's name — a
                        // disagreement would route hole coverage
                        // as one topic while known delivery looks
                        // up another.
                        crate::AbsorbedEvent::Publish {
                            subject,
                            declared_topic,
                            ..
                        } => {
                            if let Some(t) = declared_topic {
                                let ok = t.index()
                                    < e.topics.len()
                                    && e.topics[t.index()].name
                                        == *subject;
                                if !ok {
                                    return Err(
                                        ModelError::DanglingId {
                                            table:
                                                "legacy.stdlib_absorption",
                                            index: i,
                                        },
                                    );
                                }
                            }
                        }
                        _ => {}
                    }
                }
            }
        }

        // --- capability/hole contradiction: exactness may not be
        // claimed for a family any hole hides. Every capability is
        // mapped (an unmapped flag would be unfalsifiable).
        // The authored-site event partition (round 8): one
        // (function, site) in CALL space is occupied by resolved
        // alternatives (call rows and/or absorption entries — the
        // dispatch-identity laws bind those), OR dead interface
        // rows, OR one typed call hole — never a mixture; in
        // PUBLISH space, a known publish row and a
        // computed-subject hole are likewise exclusive. One
        // authored expression cannot be two events, and a judgment
        // must never have to invent which comes first.
        {
            use crate::relation::DispatchKind;
            #[derive(Default)]
            struct Occ {
                resolved: bool,
                dead: bool,
                holes: u8,
            }
            let mut call_sites: std::collections::BTreeMap<
                (u32, u32),
                Occ,
            > = std::collections::BTreeMap::new();
            for c in &self.relations.calls {
                if matches!(c.dispatch, DispatchKind::ViaStdlib) {
                    continue;
                }
                call_sites
                    .entry((c.from.0, c.site))
                    .or_default()
                    .resolved = true;
            }
            for a in &self.analyses.stdlib_absorption {
                call_sites
                    .entry((a.from.0, a.site))
                    .or_default()
                    .resolved = true;
            }
            for d in &self.relations.dead_interface_calls {
                call_sites
                    .entry((d.from.0, d.site))
                    .or_default()
                    .dead = true;
            }
            let mut pub_holes: std::collections::BTreeSet<(
                u32,
                u32,
            )> = std::collections::BTreeSet::new();
            for (i, h) in self.holes.iter().enumerate() {
                let EntityRef::Function(f) = h.at else {
                    continue;
                };
                let Some(site) = h.authored_site else {
                    continue;
                };
                if matches!(
                    h.kind,
                    crate::hole::HoleKind::ComputedSubject
                ) {
                    // Exactly ONE event per publish site (round
                    // 9): a second computed-subject hole in the
                    // same site is rejected, not collapsed.
                    if !pub_holes.insert((f.0, site)) {
                        return Err(ModelError::NotCanonical {
                            table: "publishes.site_partition",
                            index: i,
                        });
                    }
                } else if crate::hole::hole_site_shaped(&h.kind) {
                    let occ = call_sites
                        .entry((f.0, site))
                        .or_default();
                    occ.holes = occ.holes.saturating_add(1);
                }
            }
            for (i, (_, occ)) in call_sites.iter().enumerate() {
                // Exactly ONE event, not one event category
                // (round 9): two typed holes in one call site
                // would leave the judgment picking a diagnostic by
                // canonical kind order rather than by an authored
                // event.
                let cats = usize::from(occ.resolved)
                    + usize::from(occ.dead)
                    + usize::from(occ.holes > 0);
                if cats > 1 || occ.holes > 1 {
                    return Err(ModelError::NotCanonical {
                        table: "calls.site_partition",
                        index: i,
                    });
                }
            }
            for (i, p) in self.relations.publishes.iter().enumerate()
            {
                if pub_holes.contains(&(p.function.0, p.site)) {
                    return Err(ModelError::NotCanonical {
                        table: "publishes.site_partition",
                        index: i,
                    });
                }
            }
        }
        // The contracted relation and the absorption sidecar are
        // DUAL ACCOUNTS of the same through-stdlib paths (round 9)
        // and may not disagree: every `ViaStdlib` call row must be
        // realized by a re-emergent User target inside one of its
        // fn's absorption entries, and every re-emergence must
        // have its contracted row. The judgments walk the
        // absorption and skip the contracted rows — a row without
        // an interior would be an edge every judgment discards,
        // and an interior re-emergence without its row would be an
        // edge the legacy projection denies.
        {
            use crate::relation::DispatchKind;
            let mut contracted: std::collections::BTreeMap<
                u32,
                std::collections::BTreeSet<u32>,
            > = std::collections::BTreeMap::new();
            for c in &self.relations.calls {
                if matches!(c.dispatch, DispatchKind::ViaStdlib) {
                    contracted
                        .entry(c.from.0)
                        .or_default()
                        .insert(c.to.0);
                }
            }
            let mut absorbed: std::collections::BTreeMap<
                u32,
                std::collections::BTreeSet<u32>,
            > = std::collections::BTreeMap::new();
            for a in &self.analyses.stdlib_absorption {
                let set =
                    absorbed.entry(a.from.0).or_default();
                for n in &a.nodes {
                    for ev in &n.events {
                        if let crate::AbsorbedEvent::Call {
                            target:
                                crate::AbsorbedTarget::User(f2),
                            ..
                        } = ev
                        {
                            set.insert(f2.0);
                        }
                    }
                }
            }
            absorbed.retain(|_, v| !v.is_empty());
            contracted.retain(|_, v| !v.is_empty());
            if contracted != absorbed {
                return Err(ModelError::NotCanonical {
                    table: "calls.via_stdlib_agreement",
                    index: 0,
                });
            }
        }
        for (name, claimed, family) in self.capabilities.vouched_families() {
            if !claimed {
                continue;
            }
            if self.unresolved_relation_mask().intersects(family) {
                return Err(ModelError::CapabilityContradiction { capability: name });
            }
        }
        // --- ownership + coverage laws (rounds 10–15): one
        // shared validator, also called by the sidecar API. Runs
        // LAST so purely structural defects (non-canonical
        // ordering, dangling ids) report as themselves.
        self.validate_coverage()?;

        Ok(())
    }
}

/// Strictly-increasing check over a table's canonical keys —
/// enforces sorted AND deduplicated in one pass.
fn check_sorted_keys<K: Ord, I>(table: &'static str, keys: I) -> Result<(), ModelError>
where
    I: Iterator<Item = K>,
{
    let mut prev: Option<K> = None;
    for (i, k) in keys.enumerate() {
        if let Some(p) = &prev {
            if *p >= k {
                return Err(ModelError::NotCanonical { table, index: i });
            }
        }
        prev = Some(k);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The row's verdict is the most severe certificate result, and
    /// static invalidity dominates even a row that would hold.
    #[test]
    fn a_certificate_row_takes_its_most_severe_result() {
        use VerdictIr::*;
        assert_eq!(certificate_row_verdict([], false), Holds);
        assert_eq!(certificate_row_verdict([Holds, Holds], false), Holds);
        assert_eq!(
            certificate_row_verdict([Holds, Uncertified], false),
            Uncertified
        );
        assert_eq!(
            certificate_row_verdict([Violated, Uncertified, Holds], false),
            Violated
        );
        assert_eq!(
            certificate_row_verdict([Violated, Invalid], false),
            Invalid
        );
        assert_eq!(certificate_row_verdict([Holds], true), Invalid);
        assert_eq!(certificate_row_verdict([], true), Invalid);
    }

    /// Only an all-`holds` document with no selection issue is clean.
    #[test]
    fn the_document_is_clean_only_when_everything_holds() {
        use VerdictIr::*;
        assert_eq!(document_verdict([], 0), DocumentVerdict::Clean);
        assert_eq!(
            document_verdict([Holds, Holds], 0),
            DocumentVerdict::Clean
        );
        assert_eq!(document_verdict([Holds], 1), DocumentVerdict::LawFailed);
        assert_eq!(
            document_verdict([Holds, Uncertified], 0),
            DocumentVerdict::LawFailed
        );
        for v in [Holds, Violated, Uncertified, Invalid] {
            assert_eq!(VerdictIr::from_word(v.as_str()), Some(v));
        }
        assert_eq!(VerdictIr::from_word("clean"), None);
    }
}
