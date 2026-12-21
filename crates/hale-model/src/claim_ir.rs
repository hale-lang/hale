//! `ClaimIr` — every law surface, lowered to one typed vocabulary
//! (GH #476 Change 4).
//!
//! The epic's law: `Source --check/derive--> Model --judge(ClaimIr)
//! --> Evidence`. A judgment engine (Changes 5a–5e) evaluates laws
//! against the [`ApplicationModel`]; this module is the laws' typed
//! form — **one variant per law form**, across every surface the
//! language has grown:
//!
//! * `claims { }` block forms (#382): reachability, boundary
//!   grants, endpoint existence, sealing, attribution, coverage,
//!   cardinality, path bounds;
//! * constitution clauses (#409) — the same forms, arriving through
//!   adoption, with their origin recorded;
//! * library-tier claims (#392 thread 2) — a seed swearing about
//!   itself, alias-attributed;
//! * fn/locus effect assertions (#265/#330/#345/#354):
//!   `@effects(none/publish/causes/only)`, `@no_panic`,
//!   `@effects(depends: …)`, `@phase_effects`, `@budget`;
//! * fleet plan rows (#408) — deployment claims over instances,
//!   name-level until `FleetModel` (Change 7) gives them typed
//!   targets.
//!
//! **Change 4 is lowering only.** The old evaluators stay active
//! and authoritative; nothing consumes these rows yet. What this
//! buys now: the clause universe is enumerated ONCE (the lowering
//! shares the evaluator's own collection walk), every law is
//! representable in model vocabulary, and the Change-5 migration
//! can proceed family-by-family against a stable target.
//!
//! ## Reference doctrine
//!
//! A lowered reference carries three things: the **raw** canonical
//! spelling (post-merge symbol — the model's identity space), the
//! **display** spelling (what the author wrote / what diagnostics
//! print), and — when the model resolves it — the typed **id**.
//! `id: None` is not an error at this layer: the lowering is total
//! over parseable programs, and an unresolvable name is exactly
//! what the judgment vocabulary's `invalid` verdict exists for
//! (Change 5). Fleet rows always carry `None` ids at Change 4 —
//! their targets live in a plan, not in this application's model.
//!
//! ## Ordering
//!
//! Rows keep AUTHORED order via `ordinal` — the evaluator reports
//! outcomes in authored order and Change 5's diagnostics-parity
//! differential needs to walk both lists in lockstep. `validate`
//! enforces ordinal contiguity from zero, which makes the table
//! canonically ordered without imposing a lexical sort that would
//! scramble evaluation order.

use crate::ids::{
    EffectClassId, FunctionId, GroupId, LocusDeclId, PhaseId,
    ProvenanceId, SeedId, SubjectId, TopicId,
};
use crate::provenance::ProvenanceTable;
use crate::ApplicationModel;

/// The CANONICAL bus-set matching rule (review round 19): exact
/// string equality first, trailing-name equality second — the same
/// `topic_ref_matches` the authoritative evaluator applies
/// (`hale-types::effects` delegates HERE, so there is exactly one
/// definition and the dependency-free schema can validate candidate
/// sets against it).
pub fn bus_ref_matches(declared: &str, resolved: &str) -> bool {
    if declared == resolved {
        return true;
    }
    bus_topic_tail(declared) == bus_topic_tail(resolved)
}

/// The bare topic name, whichever spelling reached us: the last
/// `::` segment; for a merged `__lib_…` symbol, the last `_` token.
pub fn bus_topic_tail(s: &str) -> &str {
    let s = s.rsplit("::").next().unwrap_or(s);
    match s.strip_prefix("__lib_") {
        Some(rest) => rest.rsplit('_').next().unwrap_or(rest),
        None => s,
    }
}

/// The language's built-in effect classes — the CANONICAL
/// vocabulary (review round 20), mirrored from the compiler's
/// `EffectClass` (a conformance test in `hale-types` pins the two
/// lists to each other, since this crate cannot depend on the
/// AST). `validate` holds every [`EffectClassRef::builtin`] flag to
/// exactly this list.
pub const BUILTIN_EFFECT_CLASSES: [&str; 12] = [
    "syscall",
    "block",
    "time",
    "entropy",
    "env",
    "ffi",
    "publish",
    "spawn",
    "recursion",
    "alloc",
    "secret_use",
    "stdio",
];

/// Is `name` a language built-in effect class?
pub fn is_builtin_effect_class(name: &str) -> bool {
    BUILTIN_EFFECT_CLASSES.contains(&name)
}

/// A name in claim position: raw canonical spelling + author
/// display. Two spellings, same doctrine as every entity table.
#[derive(Clone, PartialEq, Eq, Hash, Debug)]
pub struct NameRef {
    /// The canonical name — the machine join key.
    pub raw: String,
    /// The author's spelling, for witnesses.
    pub display: String,
}

/// A group reference, resolved against `entities.groups` when the
/// model knows it. Every source-bearing reference carries its OWN
/// provenance — the evaluator anchors "unknown group" at the
/// reference, not at the clause (review round 15), and Change 5
/// must preserve those primary spans without reopening the AST.
#[derive(Clone, PartialEq, Eq, Hash, Debug)]
pub struct GroupRef {
    /// `None` when the operand names nothing in this program. An
    /// unresolved operand makes its law `Invalid` — never vacuously
    /// true, which is the whole reason the reference is optional rather
    /// than dropped.
    pub group: Option<GroupId>,
    /// The group as written.
    pub name: NameRef,
    /// The operand's position in the claim, so a diagnostic points at
    /// the word the author wrote.
    pub provenance: ProvenanceId,
}

/// A type reference of `forbid builds(G, T { … })` (F.69, GH #2224):
/// the locus or struct type whose literals the law is about. `name.raw`
/// is the canonical post-merge symbol a construction row's `BuiltType`
/// carries (a program type's or locus's raw name, an imported seed's
/// mangled name, a stdlib locus's runtime name), `name.display` the
/// author's spelling.
#[derive(Clone, PartialEq, Eq, Hash, Debug)]
pub struct TypeIrRef {
    /// Whether the name resolves: a type or locus the model declares, or a
    /// standard-library path. An unresolved type makes its law `Invalid`.
    pub resolved: bool,
    /// The type as written and as the model keys it.
    pub name: NameRef,
    /// The type path's position in the claim.
    pub provenance: ProvenanceId,
}

/// A topic reference (`T` / `alias::T`, canonicalized at mangle).
#[derive(Clone, PartialEq, Eq, Hash, Debug)]
pub struct TopicIrRef {
    /// `None` when the operand names nothing in this program. An
    /// unresolved operand makes its law `Invalid` — never vacuously
    /// true, which is the whole reason the reference is optional rather
    /// than dropped.
    pub topic: Option<TopicId>,
    /// The topic as written.
    pub name: NameRef,
    /// The operand's position in the claim, so a diagnostic points at
    /// the word the author wrote.
    pub provenance: ProvenanceId,
}

/// A phase reference (`during P`).
#[derive(Clone, PartialEq, Eq, Hash, Debug)]
pub struct PhaseIrRef {
    /// `None` when the operand names nothing in this program. An
    /// unresolved operand makes its law `Invalid` — never vacuously
    /// true, which is the whole reason the reference is optional rather
    /// than dropped.
    pub phase: Option<PhaseId>,
    /// The phase as written.
    pub name: String,
    /// The operand's position in the claim, so a diagnostic points at
    /// the word the author wrote.
    pub provenance: ProvenanceId,
}

/// A seed reference (`in seed(a)`).
#[derive(Clone, PartialEq, Eq, Hash, Debug)]
pub struct SeedIrRef {
    /// `None` when the operand names nothing in this program. An
    /// unresolved operand makes its law `Invalid` — never vacuously
    /// true, which is the whole reason the reference is optional rather
    /// than dropped.
    pub seed: Option<SeedId>,
    /// The seed as written.
    pub name: String,
    /// The operand's position in the claim, so a diagnostic points at
    /// the word the author wrote.
    pub provenance: ProvenanceId,
}


/// A bus selector for annotation surfaces (`@effects(publish:)`,
/// `@effects(depends:)`) — review rounds 16/17/18. The entry list
/// admits identifiers AND string literals, and the parser collapses
/// both to a plain string — so a spelling containing `::` can be an
/// alias path OR a literal wire subject (`"audit::log"`), and the
/// syntax cannot be recovered from the AST. The authoritative
/// evaluator never needs to: `topic_ref_matches` tests exact string
/// equality first and trailing-name equality second for EVERY
/// spelling, qualified or not. The selector therefore has exactly
/// one shape — the candidate sets that rule produces over declared
/// TOPICS and wire SUBJECTS, sorted. A literal wire subject lands
/// in `subjects`; two same-tailed imports both land in `topics`
/// ("the permissiveness the author asked for"); both empty =
/// resolves to nothing (Change 5's residue).
#[derive(Clone, PartialEq, Eq, Hash, Debug)]
pub struct BusSelector {
    /// The selector as written.
    pub name: String,
    /// Declared topics it resolves to.
    pub topics: Vec<TopicId>,
    /// Wire subjects it resolves to. Kept apart from `topics` because
    /// delivery joins on subjects and declaredness is a separate
    /// question.
    pub subjects: Vec<SubjectId>,
    /// The operand's position in the claim, so a diagnostic points at
    /// the word the author wrote.
    pub provenance: ProvenanceId,
}

/// An effect class reference. The class universe is TYPED
/// (review round 15): a built-in is language-fixed and always
/// valid; a user class resolves into `entities.effect_classes`,
/// whose row records declaration status and the normalized
/// composition — so an IR consumer can distinguish a declared
/// class from an interned typo and expand `effect io = {…}`
/// without the AST.
#[derive(Clone, PartialEq, Eq, Hash, Debug)]
pub struct EffectClassRef {
    /// `Some` iff the name resolves to a user-class table row.
    pub class: Option<EffectClassId>,
    /// `true` iff the name is a language built-in (`syscall`, …).
    pub builtin: bool,
    /// The class as written. Resolution is deliberately deferred to the
    /// class catalog, which knows whether it was ever declared.
    pub name: String,
    /// The operand's position in the claim, so a diagnostic points at
    /// the word the author wrote.
    pub provenance: ProvenanceId,
}

/// A set expression in claim-argument position.
#[derive(Clone, PartialEq, Eq, Hash, Debug)]
pub enum SetIr {
    Group(GroupRef),
    /// `effects(money)` — declared carriers of the class.
    EffectCarriers(EffectClassRef),
}

/// One granted edge inside `only edges { … }`.
#[derive(Clone, PartialEq, Eq, Hash, Debug)]
pub struct GrantIr {
    /// `publish T` when true, `subscribe T` when false — both admit
    /// the same edge; the verb names the reviewable declaration.
    pub publish: bool,
    /// The topic the grant is about.
    pub topic: TopicIrRef,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum CountCmpIr {
    Eq,
    Le,
    Ge,
}

impl CountCmpIr {
    /// The comparison as written, and as the law payload carries it.
    pub fn as_str(self) -> &'static str {
        match self {
            CountCmpIr::Eq => "==",
            CountCmpIr::Le => "<=",
            CountCmpIr::Ge => ">=",
        }
    }

    /// The comparison a written word names; `None` outside the three.
    pub fn from_word(word: &str) -> Option<CountCmpIr> {
        [CountCmpIr::Eq, CountCmpIr::Le, CountCmpIr::Ge]
            .into_iter()
            .find(|c| c.as_str() == word)
    }
}

/// The address class a `require listens` law names (F.69, GH #2227).
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum ListenClass {
    /// `127.0.0.0/8`, `::1`, `localhost`, or a Unix socket path.
    Loopback,
}

impl ListenClass {
    /// The class as written, and as the law payload carries it.
    pub fn as_str(self) -> &'static str {
        match self {
            ListenClass::Loopback => "loopback",
        }
    }

    /// The class a written word names; `None` outside the vocabulary.
    pub fn from_word(word: &str) -> Option<ListenClass> {
        [ListenClass::Loopback].into_iter().find(|c| c.as_str() == word)
    }

    /// Whether an address the model read is in the class.
    pub fn admits(self, address: &crate::relation::ListenAddress) -> bool {
        match self {
            ListenClass::Loopback => address.is_loopback(),
        }
    }
}

/// A quantitative budget dimension (`@budget(<dim> = N)`).
#[derive(Clone, PartialEq, Eq, Hash, Debug)]
pub enum QuantDimIr {
    StackBytes,
    BlockPoints,
    Publish,
    Fanout,
    /// `@budget(<user class> = N)` — carrier-call bound.
    UserClass(EffectClassRef),
}

impl QuantDimIr {
    /// The built-in dimensions, by the name the law payload's
    /// `{"builtin": …}` tag and the budget form carry.
    pub const BUILTINS: [(&'static str, QuantDimIr); 4] = [
        ("stack_bytes", QuantDimIr::StackBytes),
        ("block_points", QuantDimIr::BlockPoints),
        ("publish", QuantDimIr::Publish),
        ("fanout", QuantDimIr::Fanout),
    ];

    /// A built-in dimension's name; `None` for a user class.
    pub fn builtin_name(&self) -> Option<&'static str> {
        Self::BUILTINS
            .iter()
            .find(|(_, d)| d == self)
            .map(|(name, _)| *name)
    }
}

/// Where a law came from. Origin is provenance at the law grain —
/// the same clause text means different lifetimes depending on
/// whether it was authored here, adopted, or shipped with a seed.
#[derive(Clone, PartialEq, Eq, Hash, Debug)]
pub enum ClaimOrigin {
    /// Authored in this main's `claims { }` block.
    Main,
    /// Adopted from a constitution (#409); carries its name as the
    /// evaluator reports it (`ClaimOutcome::source`).
    Constitution { name: String },
    /// A library-tier top-level block (#392 thread 2); the alias the
    /// evaluator attributes rows to, when one resolved.
    Library { alias: Option<String> },
    /// An `@effects` / `@budget` / `@phase_effects` annotation — the
    /// law rides on a declaration rather than a claims block.
    Annotation,
    /// A deployment-plan claim row (#408). Targets are plan-level
    /// names until Change 7's `FleetModel`.
    FleetPlan,
}

/// One law form. ONE variant per form, across every surface.
#[derive(Clone, PartialEq, Eq, Hash, Debug)]
pub enum ClaimIr {
    Proof(crate::proof::Goal),
    // ---------- claims-block forms (#382) ----------
    /// `forbid reaches(SRC, DST) [via { … }] [during P] [avoiding G]`.
    ForbidReaches {
        src: SetIr,
        dst: SetIr,
        via_calls: bool,
        via_bus: bool,
        during: Option<PhaseIrRef>,
        avoiding: Option<GroupRef>,
    },
    /// `only edges SRC -> DST { grants }`.
    OnlyEdges {
        src: GroupRef,
        dst: GroupRef,
        grants: Vec<GrantIr>,
    },
    /// `bound C <= N on paths from G`.
    Bound {
        class: EffectClassRef,
        limit: u64,
        from: GroupRef,
    },
    /// `require publishes/subscribes(some G, topic T)`.
    RequireEndpoint {
        publishers: bool,
        group: GroupRef,
        topic: TopicIrRef,
    },
    /// `require sealed(all G)` (GH #436).
    RequireSealed { group: GroupRef },
    /// `require listens(all G, <class>)` (F.69, GH #2227): every listener
    /// a member of `G` builds binds a constant address of the class.
    RequireListens { group: GroupRef, class: ListenClass },
    /// `forbid builds(G, T { f, … })` (F.69, GH #2224): no construction
    /// site a body of `G` reaches — its own, a callee's, a built locus's —
    /// sets a named field of `T`. `fields` is sorted and distinct.
    ForbidBuilds { group: GroupRef, ty: TypeIrRef, fields: Vec<String> },
    /// `forbid flows(T.f, args(G))` / `forbid flows(T, args(G))` (F.69,
    /// GH #2226): no value data-dependent on the source — a read of `T`'s
    /// field `f`, or a value holding a `T` — is passed as an argument or
    /// a receiver to a member of `G`, along any path the call walk
    /// follows. `G` may hold a standard-library module. The field is a
    /// name reference whose `resolved` says the type declares it (a
    /// record type's field, a locus's param); a misspelt field makes the
    /// law `Invalid`, never vacuously held.
    ForbidFlows { source: TypeIrRef, field: Option<TypeIrRef>, sinks: GroupRef },
    /// `require no_silent_loss(topic T)` — no boundary on the route
    /// is configured to discard silently.
    RequireNoSilentLossTopic { topic: TopicIrRef },
    /// `require no_silent_loss(all G)` — the same over every route a
    /// member of G publishes or subscribes.
    RequireNoSilentLossGroup { group: GroupRef },
    /// `require attributed(all <class>)` (GH #436).
    RequireAttributed { class: EffectClassRef },
    /// `cover topic in seed(a): subscribed_by(some G)`.
    Cover { seed: SeedIrRef, group: GroupRef },
    /// `cover keys(topic T [in LO..=HI]): delivered_to(exactly_one G)`
    /// — every permitted key of the keyed topic reaches exactly one
    /// registration of the group.
    RouteCoverage {
        topic: TopicIrRef,
        /// The stated permitted integer interval, inclusive.
        range: Option<(i64, i64)>,
        group: GroupRef,
    },
    /// `count publishers/subscribers(topic T) <cmp> N`.
    Count {
        publishers: bool,
        topic: TopicIrRef,
        cmp: CountCmpIr,
        n: u64,
    },
    /// F.69 (LN4): a temporal claim over the transition system — `require
    /// always(P)`, `require before(e₁, e₂)`, `forbid concurrent(e₁, e₂)`
    /// — with the `invariant` it is proved through, when one is written.
    Temporal { form: TemporalIr, invariant: Option<Vec<TAtomIr>> },

    // ---------- fn/locus effect assertions (#265) ----------
    /// `@effects(none: {…})` — forbidden classes.
    EffectForbid {
        at: (Option<FunctionId>, NameRef),
        classes: Vec<EffectClassRef>,
    },
    /// `@effects(publish: {…})` — the closed allowed publish set.
    /// TOPIC references, not wire subjects: the source names topics
    /// and the evaluator matches topic identity across local /
    /// alias-qualified / mangled spellings (review round 15) — a
    /// declared topic must never masquerade as its wire subject.
    EffectPublishSet {
        at: (Option<FunctionId>, NameRef),
        entries: Vec<BusSelector>,
    },
    /// `@effects(causes: {…})` — transitive through bus edges.
    EffectCauses {
        at: (Option<FunctionId>, NameRef),
        classes: Vec<EffectClassRef>,
    },
    /// `@effects(only: {…})` — the closed subset form (#354).
    EffectOnly {
        at: (Option<FunctionId>, NameRef),
        classes: Vec<EffectClassRef>,
    },
    /// `@no_panic`.
    NoPanic { at: (Option<FunctionId>, NameRef) },
    /// `@effects(depends: {…})` on a locus (RFC #330) — the
    /// COMPLETE backward-reachable subject set.
    DependsSet {
        locus: (Option<LocusDeclId>, NameRef),
        entries: Vec<BusSelector>,
    },
    /// `@phase_effects(birth: {alloc}, run: {})` on a locus.
    PhaseEffects {
        locus: (Option<LocusDeclId>, NameRef),
        /// (phase name, allowed classes); absent phase =
        /// unconstrained, present-empty = forbids all.
        phases: Vec<(String, Vec<EffectClassRef>)>,
    },
    /// `@budget(alloc_per_call = N)`.
    AllocBudget {
        at: (Option<FunctionId>, NameRef),
        per_call: u32,
    },
    /// `@budget(<dim> = N)` beyond `alloc_per_call`.
    QuantBudget {
        at: (Option<FunctionId>, NameRef),
        dim: QuantDimIr,
        limit: u64,
    },

    // ---------- fleet plan rows (#408) ----------
    /// Plan `forbid_reaches` — instance/group names are plan-level.
    FleetForbidReaches {
        from: String,
        to: String,
        avoiding: Option<String>,
    },
    /// Plan `require_subscribes` / `require_publishes`.
    FleetRequireEndpoint {
        publishers: bool,
        target: String,
        topic: String,
    },
    /// Plan `count_publisher_instances` / `count_subscriber_instances`
    /// — ONE law: the fleet evaluator judges the eq/max/min bounds
    /// conjunctively under one claim name and one verdict (review
    /// round 15), so the IR must not split them into separate laws.
    FleetCountInstances {
        publishers: bool,
        topic: String,
        eq: Option<u64>,
        max: Option<u64>,
        min: Option<u64>,
    },
    /// Plan `only_edges`.
    FleetOnlyEdges {
        src: String,
        dst: String,
        grants: Vec<String>,
    },
    /// `require separate_domains(all A, all B)` — disjoint execution
    /// domains over both groups' known, nonempty populations.
    /// Appended so existing variants retain their semantic hash tags.
    RequireSeparateDomains { left: GroupRef, right: GroupRef },
}

/// One lowered law row.
#[derive(Clone, PartialEq, Eq, Hash, Debug)]
pub struct ClaimRow {
    /// Authored position (see module docs) — the canonical order.
    pub ordinal: u32,
    /// The claim's name where the surface has one (claims-block
    /// forms; library rows arrive alias-prefixed exactly as the
    /// evaluator attributes them). Annotations and plan rows carry
    /// the annotated declaration's / plan row's name.
    pub name: String,
    /// Where the law came from — a claims block, a constitution, or an
    /// annotation. Decides which origins are admissible for the family.
    pub origin: ClaimOrigin,
    /// The lowered law itself, with every operand typed.
    pub law: ClaimIr,
    /// The claim's declaration site.
    pub provenance: ProvenanceId,
}

/// A structured lowering issue: law-SELECTION state that produced
/// no row — an unknown or cyclic constitution, an illegal
/// library-tier `adopt`, a duplicate declaration, a name collision,
/// a malformed plan claim. Preserved so an IR-only evaluator
/// (Change 5) observes the invalidity instead of "no law"
/// (review round 15) — the lowering never silently drops law-shaped
/// source.
#[derive(Clone, PartialEq, Eq, Hash, Debug)]
pub struct LoweringIssue {
    /// What could not be lowered, in the author's terms.
    pub message: String,
    /// The claim that could not be lowered.
    pub provenance: ProvenanceId,
    /// Which family's row this issue prevented, when one owns it —
    /// `None` for table-level LAW SELECTION (an unknown or cyclic
    /// constitution, a name declared twice, a group that resolves
    /// to nothing), which belongs to no single family.
    ///
    /// GH #476 Change 9: the two consumers of this table report
    /// different subsets, and they must not guess. The artifact
    /// carries every issue; the CHECK path reports only the ones no
    /// other engine already owns — law selection is its own
    /// authority, while an annotation-surface issue (an undeclared
    /// effect class, say) is reported by the effects engine, and
    /// emitting it here too would put the same message on screen
    /// twice.
    pub family: Option<JudgmentFamily>,
}

/// What LAW SELECTION concluded about one group declaration.
///
/// GH #476 Change 9, review round 2: this is carried, not inferred.
/// The judgment previously reconstructed "did selection accept this
/// group?" from the model's member count, and that predicate is not
/// the same question. A group whose member is misspelled resolves to
/// nothing, so `{ MissingWorker } may_be_empty` looked
/// intentionally empty; `{ Worker, MissingWorker }` looked resolved
/// because one member survived; and a name declared twice looked
/// fine because the model keeps the LAST declaration while selection
/// keeps the first. Each of those judges a law against a domain
/// selection refused — the same two-answers defect the change set
/// out to close, one layer down.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub enum GroupSelection {
    /// Every selector resolved and the group has members.
    Resolved,
    /// Every selector resolved, the group is empty, and it declared
    /// `may_be_empty` — the author's stated intent, and the ONLY
    /// case where a law over an empty domain may hold vacuously.
    IntentionallyEmpty,
    /// At least one selector named something that does not exist.
    /// `may_be_empty` does not rescue this: it authorizes an
    /// intentionally empty group, not a misspelled member.
    SelectorFailed,
    /// The declaration itself was refused — declared more than once,
    /// or empty without declaring it may be.
    Refused,
}

impl GroupSelection {
    /// May a law quantifying over this group be judged at all?
    pub fn is_judgable(self) -> bool {
        matches!(
            self,
            GroupSelection::Resolved
                | GroupSelection::IntentionallyEmpty
        )
    }

    pub fn as_str(self) -> &'static str {
        match self {
            GroupSelection::Resolved => "resolved",
            GroupSelection::IntentionallyEmpty => "intentionally_empty",
            GroupSelection::SelectorFailed => "selector_failed",
            GroupSelection::Refused => "refused",
        }
    }
}

/// The lowered law table for one application (or one plan).
#[derive(Clone, Debug, Default)]
pub struct ClaimIrTable {
    /// Every lowered law, in a stable order. A row's index is its
    /// ordinal, and evidence is keyed by it.
    pub rows: Vec<ClaimRow>,
    /// Law-selection invalidity (see [`LoweringIssue`]).
    pub issues: Vec<LoweringIssue>,
    /// What selection concluded about each declared group, by RAW
    /// group name — the identity selection itself keys on. A law
    /// referencing a group that is not judgable is `Invalid`; see
    /// [`GroupSelection`].
    pub group_selection:
        std::collections::BTreeMap<String, GroupSelection>,
    /// Row provenance — its OWN table (the laws are judged WITH the
    /// model, not stored in it; sharing the model's interner would
    /// force the lowering to mutate a finished model).
    pub provenance: ProvenanceTable,
}

/// F.69 (LN4): what a count of the transition system counts.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub enum TCountKindIr {
    Published,
    Pending,
    Delivered,
    Sending,
    Born,
    Ran,
    Ended,
    Tokens,
}

impl TCountKindIr {
    /// Whether the operand is a topic (else a group).
    pub fn takes_topic(self) -> bool {
        matches!(self, TCountKindIr::Published | TCountKindIr::Pending | TCountKindIr::Delivered | TCountKindIr::Sending | TCountKindIr::Tokens)
    }

    /// The count's word (`published`).
    pub fn word(self) -> &'static str {
        match self {
            TCountKindIr::Published => "published",
            TCountKindIr::Pending => "pending",
            TCountKindIr::Delivered => "delivered",
            TCountKindIr::Sending => "sending",
            TCountKindIr::Born => "born",
            TCountKindIr::Ran => "ran",
            TCountKindIr::Ended => "ended",
            TCountKindIr::Tokens => "tokens",
        }
    }

    /// The event's word, for a kind that counts an event (`publish`).
    pub fn event_word(self) -> Option<&'static str> {
        match self {
            TCountKindIr::Published => Some("publish"),
            TCountKindIr::Pending => None,
            TCountKindIr::Delivered => Some("deliver"),
            TCountKindIr::Sending => None,
            TCountKindIr::Born => Some("birth"),
            TCountKindIr::Ran => Some("run"),
            TCountKindIr::Ended => Some("teardown"),
            TCountKindIr::Tokens => None,
        }
    }

    /// The kind a count's word names.
    pub fn from_word(w: &str) -> Option<TCountKindIr> {
        [
            TCountKindIr::Published,
            TCountKindIr::Pending,
            TCountKindIr::Delivered,
            TCountKindIr::Sending,
            TCountKindIr::Born,
            TCountKindIr::Ran,
            TCountKindIr::Ended,
            TCountKindIr::Tokens,
        ]
        .into_iter()
        .find(|k| k.word() == w)
    }
}

/// F.69 (LN4): one count, its operands resolved: the topic a message
/// count counts on, and the group it is summed over (`at G`, or a locus
/// count's operand).
#[derive(Clone, PartialEq, Eq, Hash, Debug)]
pub struct TCountIr {
    /// What it counts.
    pub kind: TCountKindIr,
    /// Written as an event (`birth(G)`) rather than a count (`born(G)`).
    pub event: bool,
    /// The topic a message count counts on; `None` for a locus count.
    pub topic: Option<TopicIrRef>,
    /// The group it sums over: `at G`, or a locus count's operand.
    pub group: Option<GroupRef>,
}

impl TCountIr {
    /// The count's spelling (`delivered(topic Requests at server)`).
    pub fn display(&self) -> String {
        crate::claim_form::t_count(
            if self.event { self.kind.event_word().unwrap_or(self.kind.word()) } else { self.kind.word() },
            self.topic.as_ref().map(|t| t.name.display.as_str()),
            self.group.as_ref().map(|g| g.name.display.as_str()),
        )
    }
}

/// F.69 (LN4): `Σ cᵢ·countᵢ + k`.
#[derive(Clone, PartialEq, Eq, Hash, Debug)]
pub struct TLinIr {
    /// Each count with its coefficient, as written.
    pub terms: Vec<(i64, TCountIr)>,
    /// The constant.
    pub konst: i64,
}

impl TLinIr {
    pub fn display(&self) -> String {
        let terms: Vec<(i64, String)> = self.terms.iter().map(|(c, t)| (*c, t.display())).collect();
        crate::claim_form::t_lin(&terms, self.konst)
    }
}

/// F.69 (LN4): a comparison of an atom.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum TCmpIr {
    Le,
    Lt,
    Ge,
    Gt,
    Eq,
}

impl TCmpIr {
    pub fn as_str(self) -> &'static str {
        match self {
            TCmpIr::Le => "<=",
            TCmpIr::Lt => "<",
            TCmpIr::Ge => ">=",
            TCmpIr::Gt => ">",
            TCmpIr::Eq => "==",
        }
    }

    pub fn from_word(w: &str) -> Option<TCmpIr> {
        [TCmpIr::Le, TCmpIr::Lt, TCmpIr::Ge, TCmpIr::Gt, TCmpIr::Eq].into_iter().find(|c| c.as_str() == w)
    }
}

/// F.69 (LN4): `lhs ⋈ rhs`.
#[derive(Clone, PartialEq, Eq, Hash, Debug)]
pub struct TAtomIr {
    /// The left side.
    pub lhs: TLinIr,
    /// The comparison.
    pub cmp: TCmpIr,
    /// The right side.
    pub rhs: TLinIr,
}

/// F.69 (LN4): a predicate's spelling, its atoms joined by `and`.
pub fn t_pred_display(atoms: &[TAtomIr]) -> String {
    let a: Vec<(String, &str, String)> = atoms.iter().map(|x| (x.lhs.display(), x.cmp.as_str(), x.rhs.display())).collect();
    crate::claim_form::t_pred(&a)
}

/// F.69 (LN4): the temporal forms.
#[derive(Clone, PartialEq, Eq, Hash, Debug)]
pub enum TemporalIr {
    Always(Vec<TAtomIr>),
    Before(TCountIr, TCountIr),
    Concurrent(TCountIr, TCountIr),
    /// `require eventually(P) under fair(G) [decreases V]`.
    Eventually { pred: Vec<TAtomIr>, fair: GroupRef, decreases: Option<TLinIr> },
    /// `require conserves(C) across G`.
    Conserves { count: TLinIr, across: GroupRef },
}

impl TemporalIr {
    /// The form's word: `always`, `before`, `concurrent`.
    pub fn word(&self) -> &'static str {
        match self {
            TemporalIr::Always(_) => "always",
            TemporalIr::Before(..) => "before",
            TemporalIr::Concurrent(..) => "concurrent",
            TemporalIr::Eventually { .. } => "eventually",
            TemporalIr::Conserves { .. } => "conserves",
        }
    }

    /// What the form's parentheses hold, and what follows them, as
    /// written.
    pub fn spelled(&self) -> (String, String) {
        match self {
            TemporalIr::Always(p) => (t_pred_display(p), String::new()),
            TemporalIr::Before(a, b) | TemporalIr::Concurrent(a, b) => (format!("{}, {}", a.display(), b.display()), String::new()),
            TemporalIr::Eventually { pred, fair, decreases } => {
                let mut tail = format!(" under fair({})", fair.name.display);
                if let Some(v) = decreases {
                    tail.push_str(&format!(" decreases {}", v.display()));
                }
                (t_pred_display(pred), tail)
            }
            TemporalIr::Conserves { count, across } => (count.display(), format!(" across {}", across.name.display)),
        }
    }

    /// The groups the form names beside its counts'.
    pub fn groups(&self) -> Vec<&GroupRef> {
        match self {
            TemporalIr::Eventually { fair, .. } => vec![fair],
            TemporalIr::Conserves { across, .. } => vec![across],
            _ => Vec::new(),
        }
    }

    /// Every count of the form, in source order.
    pub fn counts(&self) -> Vec<&TCountIr> {
        match self {
            TemporalIr::Always(p) => p.iter().flat_map(|a| a.lhs.terms.iter().chain(a.rhs.terms.iter()).map(|(_, c)| c)).collect(),
            TemporalIr::Before(a, b) | TemporalIr::Concurrent(a, b) => vec![a, b],
            TemporalIr::Eventually { pred, decreases, .. } => {
                let mut v: Vec<&TCountIr> = pred.iter().flat_map(|a| a.lhs.terms.iter().chain(a.rhs.terms.iter()).map(|(_, c)| c)).collect();
                if let Some(d) = decreases {
                    v.extend(d.terms.iter().map(|(_, c)| c));
                }
                v
            }
            TemporalIr::Conserves { count, .. } => count.terms.iter().map(|(_, c)| c).collect(),
        }
    }
}

/// Every count a temporal law names, its invariant's included.
pub fn temporal_counts<'a>(form: &'a TemporalIr, invariant: &'a Option<Vec<TAtomIr>>) -> Vec<&'a TCountIr> {
    let mut v = form.counts();
    if let Some(i) = invariant {
        v.extend(i.iter().flat_map(|a| a.lhs.terms.iter().chain(a.rhs.terms.iter()).map(|(_, c)| c)));
    }
    v
}


/// The judgment family that owns a lowered row — the unit at which
/// Change-5 migration, artifact adequacy, and the corpus
/// differentials are organized (GH #476 Change 6).
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub enum JudgmentFamily {
    /// `forbid reaches` (Change 5a).
    Reachability,
    /// `only edges` (Change 5b).
    Boundary,
    /// `require` / `cover` / `count` / `sealed` / `attributed`
    /// (Change 5c).
    Endpoint,
    /// `bound` (Change 5d).
    Bound,
    /// The pointwise `@effects` / `@no_panic` / `@phase_effects`
    /// certificates (Change 5e).
    Certificate,
    /// `@effects(causes: …)` — the cross-actor causal surface
    /// (Change 5f).
    Causes,
    /// `@effects(depends: …)` — the backward dual of `causes:`
    /// (Change 5g).
    Depends,
    /// `@budget(...)` — the quantitative contracts, certified
    /// through the evidence sidecar (Change 5h).
    Budget,
    /// Lowered but its engine has not migrated. As of Change 5h
    /// NOTHING is: the variant stays as the typed name for that
    /// state so a future family has somewhere to land before its
    /// engine arrives, and so an artifact written by an older
    /// toolchain still decodes.
    Unmigrated,
    /// Fleet plan rows — Change 7's `FleetModel`.
    Fleet,
    /// Execution-domain separation over realized instance populations.
    Placement,
}

impl JudgmentFamily {
    pub fn as_str(self) -> &'static str {
        match self {
            JudgmentFamily::Reachability => "reachability",
            JudgmentFamily::Boundary => "boundary",
            JudgmentFamily::Endpoint => "endpoint",
            JudgmentFamily::Placement => "placement",
            JudgmentFamily::Bound => "bound",
            JudgmentFamily::Certificate => "certificate",
            JudgmentFamily::Causes => "causes",
            JudgmentFamily::Depends => "depends",
            JudgmentFamily::Budget => "budget",
            JudgmentFamily::Unmigrated => "unmigrated",
            JudgmentFamily::Fleet => "fleet",
        }
    }

    /// Every family, in declaration order.
    pub const ALL: [JudgmentFamily; 11] = [
        JudgmentFamily::Reachability,
        JudgmentFamily::Boundary,
        JudgmentFamily::Endpoint,
        JudgmentFamily::Bound,
        JudgmentFamily::Certificate,
        JudgmentFamily::Causes,
        JudgmentFamily::Depends,
        JudgmentFamily::Budget,
        JudgmentFamily::Unmigrated,
        JudgmentFamily::Fleet,
        JudgmentFamily::Placement,
    ];

    /// The family a stated word names (an artifact row's `family`);
    /// `None` outside the vocabulary.
    pub fn from_word(word: &str) -> Option<JudgmentFamily> {
        Self::ALL.into_iter().find(|f| f.as_str() == word)
    }

    /// The relation families this judgment's projection consumes —
    /// the adequacy question "can this model support family X
    /// exactly?" is `capabilities` vouching for every one of these
    /// (GH #476 Change 6). Mirrors what the Change-5 engines
    /// actually read; extending an engine's reads extends this row
    /// in the same change.
    pub fn required_relations(self) -> crate::hole::RelationSet {
        use crate::hole::RelationSet as R;
        match self {
            JudgmentFamily::Reachability
            | JudgmentFamily::Boundary
            | JudgmentFamily::Bound => R::CALLS
                .union(R::PUBLISHES)
                .union(R::SUBSCRIBES)
                .union(R::EFFECTS),
            JudgmentFamily::Endpoint => R::PUBLISHES
                .union(R::SUBSCRIBES)
                .union(R::CARDINALITY)
                .union(R::EFFECTS),
            JudgmentFamily::Placement => R::OWNS
                .union(R::PLACED)
                .union(R::CARDINALITY),
            // PUBLISHES joins CALLS + EFFECTS (round 1): the
            // `@effects(publish: {…})` certificate walks publish
            // sites, and a computed subject is exactly the
            // unresolved knowledge that makes the family inexact.
            JudgmentFamily::Certificate => R::CALLS
                .union(R::EFFECTS)
                .union(R::PUBLISHES),
            // `causes` walks CALLS for publish sites and PUBLISHES
            // for the sends themselves, then asks the shared
            // completeness query what lies downstream — which reads
            // SUBSCRIBES (is the handler set complete), KEY_FILTERS
            // (an unknown filter widens who receives), DELIVERY (an
            // opaque boundary hides it) and ROUTES (a typed outbound
            // binding leaves the application). EFFECTS says what the
            // handlers do.
            //
            // Round 2: the first version named only CALLS, PUBLISHES,
            // DELIVERY and EFFECTS, letting DELIVERY — the
            // must-deliver GUARANTEE account — stand in for complete
            // possible-delivery topology. The epic keeps those
            // distinct, and this list must name what the queries
            // actually read.
            JudgmentFamily::Causes => R::CALLS
                .union(R::PUBLISHES)
                .union(R::SUBSCRIBES)
                .union(R::KEY_FILTERS)
                .union(R::DELIVERY)
                .union(R::ROUTES)
                .union(R::EFFECTS),
            // `depends` walks the same graph BACKWARD, and owes
            // nothing to EFFECTS: the claim is reachability of a
            // subject, not what anything does with it. OWNS is how
            // a locus's handler set is found, and losing it means
            // the subscription set is not known to be complete.
            // Round 2: CALLS joins the list. The backward walk
            // climbs reverse call edges from a publish site to
            // every locus that can reach it — a publish inside a
            // free helper belongs to its callers — so an incomplete
            // call account is an incomplete dependency account.
            // ROUTES for the same reason it appears under `causes`:
            // an inbound binding is an upstream the model cannot
            // see past.
            JudgmentFamily::Depends => R::CALLS
                .union(R::PUBLISHES)
                .union(R::SUBSCRIBES)
                .union(R::DELIVERY)
                .union(R::ROUTES)
                .union(R::OWNS),
            // `@budget` counts over per-call COSTS along CALLS.
            // `publish` and `fanout` add the bus dimensions — and
            // fanout counts subscriber DELIVERIES, so it needs the
            // subscription set, the key filters and the instance
            // POPULATION (CARDINALITY/OWNS) to be exact. Round 2:
            // naming only PUBLISHES and DELIVERY let the
            // must-deliver guarantee stand in for all of that.
            JudgmentFamily::Budget => R::CALLS
                .union(R::COSTS)
                .union(R::PUBLISHES)
                .union(R::SUBSCRIBES)
                .union(R::KEY_FILTERS)
                .union(R::DELIVERY)
                .union(R::CARDINALITY)
                .union(R::OWNS),
            JudgmentFamily::Unmigrated | JudgmentFamily::Fleet => {
                crate::hole::RelationSet(0)
            }
        }
    }
}

/// Minimal JSON string escaping for the dep-free payload renderer.
fn json_str(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => {
                out.push_str(&format!("\\u{:04x}", c as u32))
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

impl ClaimIr {
    /// Every group operand of the law, in operand order: what law
    /// selection may have refused, so a row judged `invalid` over a
    /// refused group can name the refusal as its explanation.
    pub fn group_refs(&self) -> Vec<&GroupRef> {
        fn set(s: &SetIr) -> Option<&GroupRef> {
            match s {
                SetIr::Group(g) => Some(g),
                SetIr::EffectCarriers(_) => None,
            }
        }
        match self {
            ClaimIr::ForbidReaches { src, dst, avoiding, .. } => {
                set(src).into_iter().chain(set(dst)).chain(avoiding.iter()).collect()
            }
            ClaimIr::OnlyEdges { src, dst, .. } => vec![src, dst],
            ClaimIr::Bound { from, .. } => vec![from],
            ClaimIr::RequireEndpoint { group, .. }
            | ClaimIr::RequireSealed { group }
            | ClaimIr::RequireListens { group, .. }
            | ClaimIr::ForbidBuilds { group, .. }
            | ClaimIr::ForbidFlows { sinks: group, .. }
            | ClaimIr::RequireNoSilentLossGroup { group }
            | ClaimIr::Cover { group, .. }
            | ClaimIr::RouteCoverage { group, .. } => vec![group],
            ClaimIr::RequireSeparateDomains { left, right } => vec![left, right],
            ClaimIr::Proof(goal) => goal.groups.iter().collect(),
            ClaimIr::Temporal { form, invariant } => {
                let mut v: Vec<&GroupRef> = temporal_counts(form, invariant).into_iter().filter_map(|c| c.group.as_ref()).collect();
                v.extend(form.groups());
                v
            }
            _ => Vec::new(),
        }
    }
}

impl ClaimRow {
    /// The TYPED law payload (GH #476 Change 6): one tagged JSON
    /// object per `ClaimIr` variant carrying the law's operands —
    /// what a consumer reads instead of parsing the rendered form
    /// string. References render as `{"name": raw, "display",
    /// "resolved": bool}`; class references as `{"class",
    /// "builtin", "resolved"}`; bus SELECTORS render their
    /// resolved CANDIDATE sets — the canonical topic names and
    /// wire-subject patterns the selector matched (round 2: the
    /// candidate sets ARE the selector's meaning; a consumer must
    /// never re-derive the compiler's matching rule) — plus the
    /// selector's own source location. One authority beside
    /// [`ClaimRow::claims_form`] — the artifact serializes this
    /// verbatim, and Track A's claim view consumes it.
    pub fn law_payload_json(
        &self,
        e: &crate::application::Entities,
        prov: &crate::provenance::ProvenanceTable,
    ) -> String {
        let loc0 = |pid: ProvenanceId| -> String {
            match prov.records.get(pid.index()) {
                Some(crate::provenance::Provenance::Source {
                    source,
                    span,
                }) => match prov.sources.get(source.index()) {
                    Some(su) => format!(
                        ", \"file\": {}, \"span\": [{}, {}]",
                        json_str(&su.path),
                        span.0,
                        span.1
                    ),
                    None => String::new(),
                },
                _ => String::new(),
            }
        };
        // EVERY operand reference is lossless (round 4): canonical
        // identity, author spelling, resolution status, AND its own
        // provenance — a consumer can reconstruct the typed law the
        // semantic digest hashed.
        let name_ref = |n: &NameRef,
                        resolved: bool,
                        pid: ProvenanceId|
         -> String {
            format!(
                "{{\"name\": {}, \"display\": {}, \"resolved\": {}{}}}",
                json_str(&n.raw),
                json_str(&n.display),
                resolved,
                loc0(pid)
            )
        };
        let gref = |g: &GroupRef| -> String {
            name_ref(&g.name, g.group.is_some(), g.provenance)
        };
        let tref = |t: &TopicIrRef| -> String {
            name_ref(&t.name, t.topic.is_some(), t.provenance)
        };
        let phref = |p2: &PhaseIrRef| -> String {
            name_ref(
                &NameRef {
                    raw: p2.name.clone(),
                    display: p2.name.clone(),
                },
                p2.phase.is_some(),
                p2.provenance,
            )
        };
        let sref = |sd: &SeedIrRef| -> String {
            name_ref(
                &NameRef {
                    raw: sd.name.clone(),
                    display: sd.name.clone(),
                },
                sd.seed.is_some(),
                sd.provenance,
            )
        };
        let cref = |c: &EffectClassRef| -> String {
            format!(
                "{{\"class\": {}, \"builtin\": {}, \"resolved\": {}{}}}",
                json_str(&c.name),
                c.builtin,
                c.builtin || c.class.is_some(),
                loc0(c.provenance)
            )
        };
        let crefs = |cs: &[EffectClassRef]| -> String {
            let v: Vec<String> = cs.iter().map(&cref).collect();
            format!("[{}]", v.join(", "))
        };
        let fnref = |at: &(Option<FunctionId>, NameRef)| -> String {
            // Annotation subjects anchor at the row's own
            // provenance (the lowering interns the decl name span
            // on the row).
            format!(
                "{{\"name\": {}, \"display\": {}, \"resolved\": {}}}",
                json_str(&at.1.raw),
                json_str(&at.1.display),
                at.0.is_some()
            )
        };
        let locusref =
            |at: &(Option<LocusDeclId>, NameRef)| -> String {
                format!(
                    "{{\"name\": {}, \"display\": {}, \"resolved\": {}}}",
                    json_str(&at.1.raw),
                    json_str(&at.1.display),
                    at.0.is_some()
                )
            };
        let set = |s: &SetIr| -> String {
            match s {
                SetIr::Group(g) => {
                    format!("{{\"group\": {}}}", gref(g))
                }
                SetIr::EffectCarriers(c) => {
                    format!("{{\"effects\": {}}}", cref(c))
                }
            }
        };
        let loc = |pid: ProvenanceId| -> String {
            match prov.records.get(pid.index()) {
                Some(crate::provenance::Provenance::Source {
                    source,
                    span,
                }) => match prov.sources.get(source.index()) {
                    Some(su) => format!(
                        ", \"file\": {}, \"span\": [{}, {}]",
                        json_str(&su.path),
                        span.0,
                        span.1
                    ),
                    None => String::new(),
                },
                _ => String::new(),
            }
        };
        let selector = |b: &BusSelector| -> String {
            let topics: Vec<String> = b
                .topics
                .iter()
                .filter_map(|t| e.topics.get(t.index()))
                .map(|t| {
                    format!(
                        "{{\"name\": {}, \"display\": {}}}",
                        json_str(&t.name),
                        json_str(&t.display)
                    )
                })
                .collect();
            let subjects: Vec<String> = b
                .subjects
                .iter()
                .filter_map(|sid| e.subjects.get(sid.index()))
                .map(|su| json_str(&su.pattern))
                .collect();
            format!(
                "{{\"name\": {}, \"topics\": [{}], \
                 \"subjects\": [{}]{}}}",
                json_str(&b.name),
                topics.join(", "),
                subjects.join(", "),
                loc(b.provenance)
            )
        };
        match &self.law {
            ClaimIr::ForbidReaches {
                src,
                dst,
                via_calls,
                via_bus,
                during,
                avoiding,
            } => {
                let mut via: Vec<&str> = Vec::new();
                if *via_calls {
                    via.push("\"calls\"");
                }
                if *via_bus {
                    via.push("\"bus\"");
                }
                let mut out = format!(
                    "{{\"kind\": \"forbid_reaches\", \"src\": {}, \
                     \"dst\": {}, \"via\": [{}]",
                    set(src),
                    set(dst),
                    via.join(", ")
                );
                if let Some(p) = during {
                    out.push_str(&format!(
                        ", \"during\": {}",
                        phref(p)
                    ));
                }
                if let Some(a) = avoiding {
                    out.push_str(&format!(
                        ", \"avoiding\": {}",
                        gref(a)
                    ));
                }
                out.push('}');
                out
            }
            ClaimIr::OnlyEdges { src, dst, grants } => {
                let gs: Vec<String> = grants
                    .iter()
                    .map(|g| {
                        format!(
                            "{{\"verb\": {}, \"topic\": {}}}",
                            json_str(if g.publish {
                                "publish"
                            } else {
                                "subscribe"
                            }),
                            tref(&g.topic)
                        )
                    })
                    .collect();
                format!(
                    "{{\"kind\": \"only_edges\", \"src\": {}, \
                     \"dst\": {}, \"grants\": [{}]}}",
                    gref(src),
                    gref(dst),
                    gs.join(", ")
                )
            }
            ClaimIr::Bound { class, limit, from } => format!(
                "{{\"kind\": \"bound\", \"class\": {}, \
                 \"limit\": {}, \"from\": {}}}",
                cref(class),
                limit,
                gref(from)
            ),
            ClaimIr::RequireEndpoint {
                publishers,
                group,
                topic,
            } => format!(
                "{{\"kind\": \"require_endpoint\", \
                 \"publishers\": {}, \"group\": {}, \
                 \"topic\": {}}}",
                publishers,
                gref(group),
                tref(topic)
            ),
            ClaimIr::RequireSealed { group } => format!(
                "{{\"kind\": \"require_sealed\", \"group\": {}}}",
                gref(group)
            ),
            ClaimIr::RequireListens { group, class } => format!(
                "{{\"kind\": \"require_listens\", \"group\": {}, \"class\": \"{}\"}}",
                gref(group),
                class.as_str()
            ),
            ClaimIr::ForbidBuilds { group, ty, fields } => format!(
                "{{\"kind\": \"forbid_builds\", \"group\": {}, \"type\": {}, \"fields\": [{}]}}",
                gref(group),
                name_ref(&ty.name, ty.resolved, ty.provenance),
                fields.iter().map(|f| json_str(f)).collect::<Vec<_>>().join(", ")
            ),
            ClaimIr::ForbidFlows { source, field, sinks } => format!(
                "{{\"kind\": \"forbid_flows\", \"source\": {}, \"field\": {}, \"sinks\": {}}}",
                name_ref(&source.name, source.resolved, source.provenance),
                field.as_ref().map_or_else(|| "null".to_string(), |f| name_ref(&f.name, f.resolved, f.provenance)),
                gref(sinks)
            ),
            ClaimIr::RequireNoSilentLossTopic { topic } => format!(
                "{{\"kind\": \"require_no_silent_loss_topic\", \
                 \"topic\": {}}}",
                tref(topic)
            ),
            ClaimIr::RequireNoSilentLossGroup { group } => format!(
                "{{\"kind\": \"require_no_silent_loss_group\", \
                 \"group\": {}}}",
                gref(group)
            ),
            ClaimIr::RequireSeparateDomains { left, right } => format!(
                "{{\"kind\": \"require_separate_domains\", \
                 \"left\": {}, \"right\": {}}}",
                gref(left),
                gref(right)
            ),
            ClaimIr::RequireAttributed { class } => format!(
                "{{\"kind\": \"require_attributed\", \
                 \"class\": {}}}",
                cref(class)
            ),
            ClaimIr::Cover { seed, group } => format!(
                "{{\"kind\": \"cover\", \"seed\": {}, \
                 \"group\": {}}}",
                sref(seed),
                gref(group)
            ),
            ClaimIr::RouteCoverage {
                topic,
                range,
                group,
            } => {
                let mut out = format!(
                    "{{\"kind\": \"route_coverage\", \"topic\": {}, \
                     \"group\": {}",
                    tref(topic),
                    gref(group)
                );
                if let Some((lo, hi)) = range {
                    out.push_str(&format!(
                        ", \"range\": [{}, {}]",
                        lo, hi
                    ));
                }
                out.push('}');
                out
            }
            ClaimIr::Count {
                publishers,
                topic,
                cmp,
                n,
            } => format!(
                "{{\"kind\": \"count\", \"publishers\": {}, \
                 \"topic\": {}, \"cmp\": {}, \"n\": {}}}",
                publishers,
                tref(topic),
                json_str(cmp.as_str()),
                n
            ),
            ClaimIr::Proof(goal) => {
                let (word, operand, number) = goal.predicate.parts();
                let formula = goal.predicate.operand_expression();
                let operand = formula.as_deref().or(operand);
                format!("{{\"kind\": \"proof\", \"predicate\": {}, \"groups\": [{}], \"topics\": [{}], \"operand\": {}, \"number\": {}}}",
                    json_str(word), goal.groups.iter().map(&gref).collect::<Vec<_>>().join(", "),
                    goal.topics.iter().map(&tref).collect::<Vec<_>>().join(", "),
                    operand.map(json_str).unwrap_or_else(|| "null".into()),
                    number.map(|n| n.to_string()).unwrap_or_else(|| "null".into()))
            }
            ClaimIr::Temporal { form, invariant } => {
                let count = |c: &TCountIr| -> String {
                    format!(
                        "{{\"count\": {}, \"event\": {}, \"topic\": {}, \"group\": {}}}",
                        json_str(c.kind.word()),
                        c.event,
                        c.topic.as_ref().map_or_else(|| "null".to_string(), &tref),
                        c.group.as_ref().map_or_else(|| "null".to_string(), &gref)
                    )
                };
                let lin = |l: &TLinIr| -> String {
                    format!(
                        "{{\"terms\": [{}], \"const\": {}}}",
                        l.terms.iter().map(|(k, c)| format!("[{}, {}]", k, count(c))).collect::<Vec<_>>().join(", "),
                        l.konst
                    )
                };
                let pred = |p: &[TAtomIr]| -> String {
                    format!(
                        "[{}]",
                        p.iter()
                            .map(|a| format!("{{\"lhs\": {}, \"cmp\": {}, \"rhs\": {}}}", lin(&a.lhs), json_str(a.cmp.as_str()), lin(&a.rhs)))
                            .collect::<Vec<_>>()
                            .join(", ")
                    )
                };
                let body = match form {
                    TemporalIr::Always(p) => format!("\"pred\": {}", pred(p)),
                    TemporalIr::Before(a, b) | TemporalIr::Concurrent(a, b) => format!("\"events\": [{}, {}]", count(a), count(b)),
                    TemporalIr::Eventually { pred: p, fair, decreases } => format!(
                        "\"pred\": {}, \"fair\": {}, \"decreases\": {}",
                        pred(p),
                        gref(fair),
                        decreases.as_ref().map_or_else(|| "null".to_string(), &lin)
                    ),
                    TemporalIr::Conserves { count: c, across } => format!("\"count\": {}, \"across\": {}", lin(c), gref(across)),
                };
                format!(
                    "{{\"kind\": \"temporal\", \"form\": {}, {}, \"invariant\": {}}}",
                    json_str(form.word()),
                    body,
                    invariant.as_ref().map_or_else(|| "null".to_string(), |i| pred(i))
                )
            }
            ClaimIr::EffectForbid { at, classes } => format!(
                "{{\"kind\": \"effect_forbid\", \"at\": {}, \
                 \"classes\": {}}}",
                fnref(at),
                crefs(classes)
            ),
            ClaimIr::EffectOnly { at, classes } => format!(
                "{{\"kind\": \"effect_only\", \"at\": {}, \
                 \"classes\": {}}}",
                fnref(at),
                crefs(classes)
            ),
            ClaimIr::EffectPublishSet { at, entries } => {
                let es: Vec<String> =
                    entries.iter().map(&selector).collect();
                format!(
                    "{{\"kind\": \"effect_publish_set\", \
                     \"at\": {}, \"entries\": [{}]}}",
                    fnref(at),
                    es.join(", ")
                )
            }
            ClaimIr::EffectCauses { at, classes } => format!(
                "{{\"kind\": \"effect_causes\", \"at\": {}, \
                 \"classes\": {}}}",
                fnref(at),
                crefs(classes)
            ),
            ClaimIr::NoPanic { at } => format!(
                "{{\"kind\": \"no_panic\", \"at\": {}}}",
                fnref(at)
            ),
            ClaimIr::DependsSet { locus, entries } => {
                let es: Vec<String> =
                    entries.iter().map(&selector).collect();
                format!(
                    "{{\"kind\": \"depends_set\", \
                     \"locus\": {}, \"entries\": [{}]}}",
                    locusref(locus),
                    es.join(", ")
                )
            }
            ClaimIr::PhaseEffects { locus, phases } => {
                let ps: Vec<String> = phases
                    .iter()
                    .map(|(ph, allowed)| {
                        format!(
                            "{{\"phase\": {}, \"allowed\": {}}}",
                            json_str(ph),
                            crefs(allowed)
                        )
                    })
                    .collect();
                format!(
                    "{{\"kind\": \"phase_effects\", \
                     \"locus\": {}, \"phases\": [{}]}}",
                    locusref(locus),
                    ps.join(", ")
                )
            }
            ClaimIr::AllocBudget { at, per_call } => format!(
                "{{\"kind\": \"alloc_budget\", \"at\": {}, \
                 \"per_call\": {}}}",
                fnref(at),
                per_call
            ),
            ClaimIr::QuantBudget { at, dim, limit } => {
                // The dimension is TYPED (round 4): a builtin is a
                // closed tag; a user class is a full class
                // reference with its resolution state.
                let dim_json = match dim {
                    QuantDimIr::UserClass(c) => {
                        format!("{{\"user_class\": {}}}", cref(c))
                    }
                    builtin => format!(
                        "{{\"builtin\": {}}}",
                        json_str(
                            builtin
                                .builtin_name()
                                .expect("every builtin is named")
                        )
                    ),
                };
                format!(
                    "{{\"kind\": \"quant_budget\", \"at\": {}, \
                     \"dim\": {}, \"limit\": {}}}",
                    fnref(at),
                    dim_json,
                    limit
                )
            }
            ClaimIr::FleetForbidReaches { from, to, avoiding } => {
                let av = match avoiding {
                    Some(a) => format!(
                        ", \"avoiding\": {}",
                        json_str(a)
                    ),
                    None => String::new(),
                };
                format!(
                    "{{\"kind\": \"fleet_forbid_reaches\", \
                     \"from\": {}, \"to\": {}{}}}",
                    json_str(from),
                    json_str(to),
                    av
                )
            }
            ClaimIr::FleetOnlyEdges { src, dst, grants } => {
                let gs: Vec<String> =
                    grants.iter().map(|g| json_str(g)).collect();
                format!(
                    "{{\"kind\": \"fleet_only_edges\", \
                     \"src\": {}, \"dst\": {}, \
                     \"grants\": [{}]}}",
                    json_str(src),
                    json_str(dst),
                    gs.join(", ")
                )
            }
            ClaimIr::FleetRequireEndpoint {
                publishers,
                target,
                topic,
            } => format!(
                "{{\"kind\": \"fleet_require_endpoint\", \
                 \"publishers\": {}, \"target\": {}, \
                 \"topic\": {}}}",
                publishers,
                json_str(target),
                json_str(topic)
            ),
            ClaimIr::FleetCountInstances {
                publishers,
                topic,
                eq,
                max,
                min,
            } => {
                let mut out = format!(
                    "{{\"kind\": \"fleet_count_instances\", \
                     \"publishers\": {}, \"topic\": {}",
                    publishers,
                    json_str(topic)
                );
                if let Some(n) = eq {
                    out.push_str(&format!(", \"eq\": {}", n));
                }
                if let Some(n) = max {
                    out.push_str(&format!(", \"max\": {}", n));
                }
                if let Some(n) = min {
                    out.push_str(&format!(", \"min\": {}", n));
                }
                out.push('}');
                out
            }
        }
    }

    /// Which judgment family owns this row.
    pub fn family(&self) -> JudgmentFamily {
        match &self.law {
            ClaimIr::ForbidReaches { .. } => {
                JudgmentFamily::Reachability
            }
            ClaimIr::OnlyEdges { .. } => JudgmentFamily::Boundary,
            ClaimIr::RequireSeparateDomains { .. } => JudgmentFamily::Placement,
            ClaimIr::RequireEndpoint { .. }
            | ClaimIr::RequireSealed { .. }
            | ClaimIr::RequireListens { .. }
            | ClaimIr::ForbidBuilds { .. }
            | ClaimIr::ForbidFlows { .. }
            | ClaimIr::RequireAttributed { .. }
            | ClaimIr::RequireNoSilentLossTopic { .. }
            | ClaimIr::RequireNoSilentLossGroup { .. }
            | ClaimIr::Cover { .. }
            | ClaimIr::RouteCoverage { .. }
            | ClaimIr::Count { .. }
            | ClaimIr::Proof(_)
            // F.69 (LN4): judged over the transition system its
            // publish, subscribe and instance rows define.
            | ClaimIr::Temporal { .. } => JudgmentFamily::Endpoint,
            ClaimIr::Bound { .. } => JudgmentFamily::Bound,
            ClaimIr::EffectForbid { .. }
            | ClaimIr::EffectOnly { .. }
            | ClaimIr::EffectPublishSet { .. }
            | ClaimIr::NoPanic { .. }
            | ClaimIr::PhaseEffects { .. } => {
                JudgmentFamily::Certificate
            }
            ClaimIr::EffectCauses { .. } => JudgmentFamily::Causes,
            ClaimIr::DependsSet { .. } => JudgmentFamily::Depends,
            ClaimIr::AllocBudget { .. }
            | ClaimIr::QuantBudget { .. } => JudgmentFamily::Budget,
            ClaimIr::FleetForbidReaches { .. }
            | ClaimIr::FleetOnlyEdges { .. }
            | ClaimIr::FleetRequireEndpoint { .. }
            | ClaimIr::FleetCountInstances { .. } => JudgmentFamily::Fleet,
        }
    }

    /// The claims-block form rendering — display voice, matching
    /// the evaluator's `render_form` spelling byte-for-byte (the
    /// artifact projection differential is the gate). `None` for
    /// rows that are not claims-block forms (annotations render via
    /// [`ClaimRow::certificate_forms`]; fleet rows via Change 7).
    pub fn claims_form(&self) -> Option<String> {
        use crate::claim_form as form;
        let set = |s: &SetIr| -> String {
            match s {
                SetIr::Group(g) => g.name.display.clone(),
                SetIr::EffectCarriers(c) => form::effect_carriers(&c.name),
            }
        };
        Some(match &self.law {
            ClaimIr::RequireSealed { group } => {
                form::require_sealed(&group.name.display)
            }
            ClaimIr::RequireListens { group, class } => {
                form::require_listens(&group.name.display, class.as_str())
            }
            ClaimIr::ForbidBuilds { group, ty, fields } => {
                form::forbid_builds(&group.name.display, &ty.name.display, fields)
            }
            ClaimIr::ForbidFlows { source, field, sinks } => {
                form::forbid_flows(&source.name.display, field.as_ref().map(|f| f.name.display.as_str()), &sinks.name.display)
            }
            ClaimIr::RequireAttributed { class } => {
                form::require_attributed(&class.name)
            }
            ClaimIr::RequireNoSilentLossTopic { topic } => {
                form::require_no_silent_loss_topic(&topic.name.display)
            }
            ClaimIr::RequireNoSilentLossGroup { group } => {
                form::require_no_silent_loss_group(&group.name.display)
            }
            ClaimIr::RequireSeparateDomains { left, right } => {
                form::require_separate_domains(
                    &left.name.display,
                    &right.name.display,
                )
            }
            ClaimIr::ForbidReaches {
                src,
                dst,
                via_calls,
                via_bus,
                during,
                avoiding,
            } => form::forbid_reaches(
                &set(src),
                &set(dst),
                *via_calls,
                *via_bus,
                during.as_ref().map(|p| p.name.as_str()),
                avoiding.as_ref().map(|a| a.name.display.as_str()),
            ),
            ClaimIr::OnlyEdges { src, dst, grants } => form::only_edges(
                &src.name.display,
                &dst.name.display,
                grants
                    .iter()
                    .map(|g| (g.publish, g.topic.name.display.as_str())),
            ),
            ClaimIr::Bound { class, limit, from } => {
                form::bound(&class.name, *limit, &from.name.display)
            }
            ClaimIr::RequireEndpoint {
                publishers,
                group,
                topic,
            } => form::require_endpoint(
                *publishers,
                &group.name.display,
                &topic.name.display,
            ),
            ClaimIr::Cover { seed, group } => {
                form::cover(&seed.name, &group.name.display)
            }
            ClaimIr::RouteCoverage {
                topic,
                range,
                group,
            } => form::route_coverage(
                &topic.name.display,
                *range,
                &group.name.display,
            ),
            ClaimIr::Count {
                publishers,
                topic,
                cmp,
                n,
            } => form::count(*publishers, &topic.name.display, *cmp, *n),
            ClaimIr::Proof(goal) => goal.predicate.render(
                &goal.groups.iter().map(|g| g.name.display.as_str()).collect::<Vec<_>>(),
                &goal.topics.iter().map(|t| t.name.display.as_str()).collect::<Vec<_>>(),
            )?,
            ClaimIr::Temporal { form: f, invariant } => {
                let (operands, tail) = f.spelled();
                form::temporal(f.word(), &operands, &tail, invariant.as_ref().map(|i| t_pred_display(i)).as_deref())
            }
            _ => return None,
        })
    }

    /// The certificate forms this row's engines produce, in
    /// generation order — `(subject display, form display)` pairs.
    /// One authority for three consumers: the evidence PRODUCER
    /// matches engine rows against these strings, `EvidenceTable::
    /// validate` requires each evidence row's certificates to agree
    /// with them (binding the certificate payload to the exact law
    /// it answers — review round 3: a table-wide digest cannot see
    /// two same-subject rows exchanging their certs), and a
    /// renderer may display them.
    /// The compatibility `lowered` form a BUDGET row generates —
    /// the SAME spelling the legacy producers emit, so the emitter
    /// can key each legacy evidence row to its law ordinal
    /// (round 6) and admission can re-render it from the typed
    /// operands.
    pub fn budget_lowered_form(&self) -> Option<String> {
        use crate::claim_form as form;
        match &self.law {
            ClaimIr::AllocBudget { at, per_call } => Some(form::budget(
                "alloc",
                u64::from(*per_call),
                &at.1.display,
            )),
            ClaimIr::QuantBudget { at, dim, limit } => {
                let d = match dim {
                    QuantDimIr::UserClass(c) => c.name.as_str(),
                    builtin => builtin
                        .builtin_name()
                        .expect("every builtin is named"),
                };
                Some(form::budget(d, *limit, &at.1.display))
            }
            _ => None,
        }
    }

    /// Round 6: the typed LEGACY-report fingerprint for the
    /// unmigrated non-budget families (`causes:` / `depends:`) —
    /// rendered from the typed operands, so the `law.legacy` entry
    /// binds the imported old-engine verdict to the EXACT law in
    /// the row (an operand mutation changes the fingerprint and
    /// orphans the report entry).
    pub fn legacy_form(&self) -> Option<String> {
        use crate::claim_form as form;
        match &self.law {
            ClaimIr::EffectCauses { at, classes } => Some(form::causes(
                classes.iter().map(|c| c.name.as_str()),
                &at.1.display,
            )),
            ClaimIr::DependsSet { locus, entries } => Some(form::depends(
                entries.iter().map(|b| b.name.as_str()),
                &locus.1.display,
            )),
            _ => None,
        }
    }

    pub fn certificate_forms(&self) -> Vec<(String, String)> {
        use crate::claim_form as form;
        let subject_disp =
            |at: &(Option<FunctionId>, NameRef)| at.1.display.clone();
        match &self.law {
            ClaimIr::EffectForbid { at, classes } => classes
                .iter()
                .map(|c| {
                    (
                        subject_disp(at),
                        form::forbid_effect(&at.1.display, &c.name),
                    )
                })
                .collect(),
            ClaimIr::EffectOnly { at, classes } => vec![(
                subject_disp(at),
                form::only_effects(
                    classes.iter().map(|c| c.name.as_str()),
                    &at.1.display,
                ),
            )],
            ClaimIr::EffectPublishSet { at, entries } => vec![(
                subject_disp(at),
                form::only_publishes(
                    entries.iter().map(|s| s.name.as_str()),
                    &at.1.display,
                ),
            )],
            ClaimIr::NoPanic { at } => {
                vec![(subject_disp(at), form::no_panic(&at.1.display))]
            }
            ClaimIr::PhaseEffects { locus, phases } => phases
                .iter()
                .map(|(phase, allowed)| {
                    (
                        locus.1.display.clone(),
                        form::phase_effects(
                            allowed.iter().map(|c| c.name.as_str()),
                            &locus.1.display,
                            phase,
                        ),
                    )
                })
                .collect(),
            // Change 5h: the budget engines produce one certificate
            // per contract, and its `form` is the SAME string
            // `budget_lowered_form` renders — one spelling, so the
            // evidence join cannot drift from the artifact's row.
            ClaimIr::AllocBudget { .. }
            | ClaimIr::QuantBudget { .. } => {
                let at = match &self.law {
                    ClaimIr::AllocBudget { at, .. }
                    | ClaimIr::QuantBudget { at, .. } => at,
                    _ => unreachable!(),
                };
                match self.budget_lowered_form() {
                    Some(f) => vec![(subject_disp(at), f)],
                    None => Vec::new(),
                }
            }
            _ => Vec::new(),
        }
    }
}

impl ClaimIrTable {
    /// A canonical semantic digest of the complete law table —
    /// FNV-1a/64 over every row's `Hash` image (ordinal, name,
    /// origin, and the full typed law with its references). The
    /// evidence sidecar records it at derivation and a judgment
    /// refuses evidence whose digest disagrees with the table it is
    /// asked to judge: `TopologyShapeV1` hashes the topology model
    /// half, NOT annotation laws, so two programs with identical
    /// topology but different `@effects` classes would otherwise
    /// accept each other's evidence (review round 2).
    ///
    /// Stability: this uses the workspace's FNV-1a fold
    /// (`hale_graph::identity::Fnv64`), not `DefaultHasher` (whose
    /// algorithm is unspecified and may change between Rust
    /// releases).
    pub fn semantic_digest(&self) -> u64 {
        use core::hash::Hash;
        let mut h = hale_graph::identity::Fnv64::new();
        (self.rows.len() as u64).hash(&mut h);
        for row in &self.rows {
            row.ordinal.hash(&mut h);
            row.name.hash(&mut h);
            row.origin.hash(&mut h);
            row.law.hash(&mut h);
            row.provenance.hash(&mut h);
        }
        // The law's identity includes its provenance STORE (review
        // round 4): rows reference records by numeric id, so a
        // re-lowered table whose spans moved would otherwise share
        // a digest with the original and render stale offsets
        // against the new bases.
        (self.provenance.sources.len() as u64).hash(&mut h);
        for su in &self.provenance.sources {
            su.hash(&mut h);
        }
        (self.provenance.records.len() as u64).hash(&mut h);
        for rec in &self.provenance.records {
            rec.hash(&mut h);
        }
        h.finish()
    }
}

/// A violated `ClaimIr` law.
#[derive(Clone, PartialEq, Eq, Hash, Debug)]
pub enum ClaimIrError {
    /// `rows[i].ordinal != i` — authored order is the canonical
    /// order and must be contiguous from zero.
    NonContiguousOrdinal { index: usize },
    /// A resolved id points outside the model's table.
    DanglingId { index: usize, what: &'static str },
    /// A row's provenance id is out of range.
    DanglingProvenance { index: usize },
    /// An empty name — every row must be addressable in diagnostics.
    UnnamedRow { index: usize },
    /// A resolved id's entity disagrees with the reference's
    /// duplicated name/display fields — an evaluator using the id
    /// and a renderer using the name would describe different laws.
    NameDisagreement { index: usize, what: &'static str },
    /// A provenance record's contents are unresolvable: a dangling
    /// `SourceId` or an inverted span.
    InvalidProvenanceRecord { index: usize },
}

impl ClaimIrTable {
    /// Structural laws, checked against the model the rows were
    /// lowered from. Resolution is OPTIONAL (`None` ids are lawful
    /// residue for Change 5's `invalid` verdict); a PRESENT id must
    /// be in range AND agree with the reference's duplicated
    /// name/display fields — an evaluator using the id and a
    /// renderer using the name must describe the same law
    /// (review round 15).
    pub fn validate(
        &self,
        model: &ApplicationModel,
    ) -> Result<(), ClaimIrError> {
        let e = &model.entities;
        let prov_len = self.provenance.records.len();
        // The records themselves must resolve — the same boundary
        // ApplicationModel::validate draws (review round 19): a
        // dangling SourceId or inverted span is a primary
        // diagnostic location Change 5 could not resolve without
        // reopening the AST.
        let src_len = self.provenance.sources.len();
        for (i, r) in self.provenance.records.iter().enumerate() {
            match r {
                crate::provenance::Provenance::Source {
                    source,
                    span,
                } => {
                    if source.index() >= src_len
                        || span.0 > span.1
                    {
                        return Err(
                            ClaimIrError::InvalidProvenanceRecord {
                                index: i,
                            },
                        );
                    }
                }
                crate::provenance::Provenance::ForeignSpan {
                    span,
                } => {
                    if span.0 > span.1 {
                        return Err(
                            ClaimIrError::InvalidProvenanceRecord {
                                index: i,
                            },
                        );
                    }
                }
                crate::provenance::Provenance::Synthetic {
                    ..
                } => {}
            }
        }
        for (i, issue) in self.issues.iter().enumerate() {
            if issue.provenance.index() >= prov_len {
                return Err(ClaimIrError::DanglingProvenance {
                    index: i,
                });
            }
        }
        for (i, row) in self.rows.iter().enumerate() {
            if row.ordinal as usize != i {
                return Err(ClaimIrError::NonContiguousOrdinal {
                    index: i,
                });
            }
            if row.name.is_empty() {
                return Err(ClaimIrError::UnnamedRow { index: i });
            }
            let pr = |p: ProvenanceId| p.index() < prov_len;
            if !pr(row.provenance) {
                return Err(ClaimIrError::DanglingProvenance {
                    index: i,
                });
            }
            let bad = |what: &'static str| ClaimIrError::DanglingId {
                index: i,
                what,
            };
            let dis = |what: &'static str| {
                ClaimIrError::NameDisagreement { index: i, what }
            };
            let group_ok =
                |g: &GroupRef| -> Result<(), ClaimIrError> {
                    if !pr(g.provenance) {
                        return Err(ClaimIrError::DanglingProvenance {
                            index: i,
                        });
                    }
                    match g.group {
                        None => Ok(()),
                        Some(id) => {
                            let Some(row) = e.groups.get(id.index())
                            else {
                                return Err(bad("group"));
                            };
                            if row.name != g.name.raw
                                || row.display != g.name.display
                            {
                                return Err(dis("group"));
                            }
                            Ok(())
                        }
                    }
                };
            let topic_ok =
                |t: &TopicIrRef| -> Result<(), ClaimIrError> {
                    if !pr(t.provenance) {
                        return Err(ClaimIrError::DanglingProvenance {
                            index: i,
                        });
                    }
                    match t.topic {
                        None => Ok(()),
                        Some(id) => {
                            let Some(row) = e.topics.get(id.index())
                            else {
                                return Err(bad("topic"));
                            };
                            if row.name != t.name.raw
                                || row.display != t.name.display
                            {
                                return Err(dis("topic"));
                            }
                            Ok(())
                        }
                    }
                };
            let class_ok =
                |c: &EffectClassRef| -> Result<(), ClaimIrError> {
                    if !pr(c.provenance) {
                        return Err(ClaimIrError::DanglingProvenance {
                            index: i,
                        });
                    }
                    // The discriminator is DERIVED from the name:
                    // `builtin` must agree with the canonical
                    // vocabulary exactly (review round 20) — a
                    // judgment branching on the flag and a renderer
                    // reading the name must describe one law.
                    if c.builtin != is_builtin_effect_class(&c.name) {
                        return Err(dis("effect class builtin"));
                    }
                    match c.class {
                        None => Ok(()),
                        Some(id) => {
                            if c.builtin {
                                // A built-in never has a table row.
                                return Err(dis("effect class"));
                            }
                            let Some(row) =
                                e.effect_classes.get(id.index())
                            else {
                                return Err(bad("effect class"));
                            };
                            if row.name != c.name {
                                return Err(dis("effect class"));
                            }
                            Ok(())
                        }
                    }
                };
            let set_ok = |s: &SetIr| -> Result<(), ClaimIrError> {
                match s {
                    SetIr::Group(g) => group_ok(g),
                    SetIr::EffectCarriers(c) => class_ok(c),
                }
            };
            let fn_ok = |f: &(Option<FunctionId>, NameRef)| -> Result<(), ClaimIrError> {
                match f.0 {
                    None => Ok(()),
                    Some(id) => {
                        let Some(row) = e.functions.get(id.index())
                        else {
                            return Err(bad("function"));
                        };
                        if row.name != f.1.raw
                            || row.display != f.1.display
                        {
                            return Err(dis("function"));
                        }
                        Ok(())
                    }
                }
            };
            let locus_ok = |l: &(Option<LocusDeclId>, NameRef)| -> Result<(), ClaimIrError> {
                match l.0 {
                    None => Ok(()),
                    Some(id) => {
                        let Some(row) = e.loci.get(id.index()) else {
                            return Err(bad("locus"));
                        };
                        if row.name != l.1.raw
                            || row.display != l.1.display
                        {
                            return Err(dis("locus"));
                        }
                        Ok(())
                    }
                }
            };
            let sel_ok =
                |sel: &BusSelector| -> Result<(), ClaimIrError> {
                    if !pr(sel.provenance) {
                        return Err(ClaimIrError::DanglingProvenance {
                            index: i,
                        });
                    }
                    // The candidate sets are DERIVED data: exactly
                    // what `bus_ref_matches(name, …)` produces over
                    // the model's topic and subject tables — an
                    // unrelated candidate widens the law a renderer
                    // reads from `name`, an omitted same-tailed
                    // candidate silently narrows it (review
                    // round 19; the same machine/display-agreement
                    // doctrine as NameDisagreement).
                    let want_topics: Vec<TopicId> = e
                        .topics
                        .iter()
                        .enumerate()
                        .filter(|(_, t)| {
                            bus_ref_matches(&sel.name, &t.name)
                        })
                        .map(|(k, _)| TopicId(k as u32))
                        .collect();
                    let want_subjects: Vec<SubjectId> = e
                        .subjects
                        .iter()
                        .enumerate()
                        .filter(|(_, su)| {
                            bus_ref_matches(&sel.name, &su.pattern)
                        })
                        .map(|(k, _)| SubjectId(k as u32))
                        .collect();
                    if sel.topics != want_topics
                        || sel.subjects != want_subjects
                    {
                        return Err(dis("bus selector"));
                    }
                    Ok(())
                };
            match &row.law {
                ClaimIr::ForbidReaches {
                    src,
                    dst,
                    during,
                    avoiding,
                    ..
                } => {
                    set_ok(src)?;
                    set_ok(dst)?;
                    if let Some(d) = during {
                        if !pr(d.provenance) {
                            return Err(
                                ClaimIrError::DanglingProvenance {
                                    index: i,
                                },
                            );
                        }
                        if let Some(pid) = d.phase {
                            let Some(row) =
                                e.phases.get(pid.index())
                            else {
                                return Err(bad("phase"));
                            };
                            if row.name != d.name {
                                return Err(dis("phase"));
                            }
                        }
                    }
                    if let Some(a) = avoiding {
                        group_ok(a)?;
                    }
                }
                ClaimIr::OnlyEdges { src, dst, grants } => {
                    group_ok(src)?;
                    group_ok(dst)?;
                    for g in grants {
                        topic_ok(&g.topic)?;
                    }
                }
                ClaimIr::Bound { class, from, .. } => {
                    class_ok(class)?;
                    group_ok(from)?;
                }
                ClaimIr::RequireEndpoint { group, topic, .. } => {
                    group_ok(group)?;
                    topic_ok(topic)?;
                }
                ClaimIr::RequireSealed { group } => group_ok(group)?,
                ClaimIr::RequireListens { group, .. } => group_ok(group)?,
                ClaimIr::ForbidBuilds { group, ty, fields } => {
                    group_ok(group)?;
                    if !pr(ty.provenance) {
                        return Err(ClaimIrError::DanglingProvenance { index: i });
                    }
                    // The fields are a non-empty sorted set: the law's
                    // rendering and its judgment read one list.
                    if fields.is_empty() || !fields.windows(2).all(|w| w[0] < w[1]) {
                        return Err(dis("builds fields"));
                    }
                }
                ClaimIr::ForbidFlows { source, field, sinks } => {
                    group_ok(sinks)?;
                    if !pr(source.provenance) {
                        return Err(ClaimIrError::DanglingProvenance { index: i });
                    }
                    if let Some(f) = field {
                        if f.name.raw.is_empty() || !pr(f.provenance) {
                            return Err(dis("flows field"));
                        }
                    }
                }
                ClaimIr::RequireNoSilentLossTopic { topic } => {
                    topic_ok(topic)?
                }
                ClaimIr::RequireNoSilentLossGroup { group } => {
                    group_ok(group)?
                }
                ClaimIr::RequireSeparateDomains { left, right } => {
                    group_ok(left)?;
                    group_ok(right)?;
                }
                ClaimIr::RequireAttributed { class } => {
                    class_ok(class)?
                }
                ClaimIr::Cover { seed, group } => {
                    if !pr(seed.provenance) {
                        return Err(ClaimIrError::DanglingProvenance {
                            index: i,
                        });
                    }
                    if let Some(id) = seed.seed {
                        let Some(row) = e.seeds.get(id.index())
                        else {
                            return Err(bad("seed"));
                        };
                        if row.name != seed.name {
                            return Err(dis("seed"));
                        }
                    }
                    group_ok(group)?;
                }
                ClaimIr::RouteCoverage { topic, group, .. } => {
                    topic_ok(topic)?;
                    group_ok(group)?;
                }
                ClaimIr::Count { topic, .. } => topic_ok(topic)?,
                ClaimIr::Proof(goal) => {
                    if goal.predicate.arity() != (goal.groups.len(), goal.topics.len()) {
                        return Err(dis("proof operands"));
                    }
                    for g in &goal.groups { group_ok(g)?; }
                    for t in &goal.topics { topic_ok(t)?; }
                }
                ClaimIr::Temporal { form, invariant } => {
                    for c in temporal_counts(form, invariant) {
                        if c.kind.takes_topic() != c.topic.is_some() || (c.kind == TCountKindIr::Published && c.group.is_some()) {
                            return Err(dis("temporal count"));
                        }
                        if let Some(t) = &c.topic {
                            topic_ok(t)?;
                        }
                        if let Some(g) = &c.group {
                            group_ok(g)?;
                        }
                    }
                    match form {
                        TemporalIr::Always(p) | TemporalIr::Eventually { pred: p, .. } if p.is_empty() => {
                            return Err(dis("temporal predicate"));
                        }
                        _ => {}
                    }
                    for g in form.groups() {
                        group_ok(g)?;
                    }
                }
                ClaimIr::EffectForbid { at, classes }
                | ClaimIr::EffectCauses { at, classes }
                | ClaimIr::EffectOnly { at, classes } => {
                    fn_ok(at)?;
                    for c in classes {
                        class_ok(c)?;
                    }
                }
                ClaimIr::EffectPublishSet { at, entries } => {
                    fn_ok(at)?;
                    for t in entries {
                        sel_ok(t)?;
                    }
                }
                ClaimIr::NoPanic { at } => fn_ok(at)?,
                ClaimIr::AllocBudget { at, .. } => fn_ok(at)?,
                ClaimIr::QuantBudget { at, dim, .. } => {
                    fn_ok(at)?;
                    if let QuantDimIr::UserClass(c) = dim {
                        class_ok(c)?;
                        // The variant specifically means a USER
                        // class budget (built-ins have their own
                        // dimensions).
                        if c.builtin {
                            return Err(dis(
                                "quant budget user class",
                            ));
                        }
                    }
                }
                ClaimIr::DependsSet { locus, entries } => {
                    locus_ok(locus)?;
                    for t in entries {
                        sel_ok(t)?;
                    }
                }
                ClaimIr::PhaseEffects { locus, phases } => {
                    locus_ok(locus)?;
                    for (_, cs) in phases {
                        for c in cs {
                            class_ok(c)?;
                        }
                    }
                }
                ClaimIr::FleetForbidReaches { .. }
                | ClaimIr::FleetRequireEndpoint { .. }
                | ClaimIr::FleetCountInstances { .. }
                | ClaimIr::FleetOnlyEdges { .. } => {}
            }
        }
        Ok(())
    }
}
