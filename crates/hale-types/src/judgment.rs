//! GH #476 Changes 5a–5e — the judgment engine over
//! `ClaimIr` × `ApplicationModel`.
//!
//! Family-by-family migration of the claim evaluators onto the
//! canonical model. Each family landed with DIAGNOSTICS PARITY —
//! the same public spelling, spans, and related notes the old
//! evaluator emitted, held byte-equal by a permanent corpus
//! differential — plus negative controls proving the engine reads
//! the model relations it claims to (dropping a family's rows must
//! change its verdicts).
//!
//! Change 9 finished it: these engines ARE the authority now, for
//! `hale check` (via [`claim_law_diags_over`]) as well as for the
//! artifact. `claims.rs` keeps law SELECTION — which laws exist at
//! all — and nothing else: Change 10 deleted the evaluator that
//! used to sit beside it.
//!
//! 5a: reachability (`forbid reaches`) + holes. The walk reuses
//! `model_graph::search` with a two-kind vertex: user functions
//! (model rows — `calls` at site grain, publish × subscribe
//! composition, `member_of` ∩ the summary universe for groups,
//! `phase_of` for `during`, typed holes for the fail-closed edges)
//! and INTERIOR stdlib vertices from the legacy absorption sidecar
//! (`Analyses::stdlib_absorption`), which preserves the
//! evaluator's BFS layering through stdlib bodies — hole-vs-hit
//! timing and interior witness spellings included.

use std::collections::{BTreeMap, BTreeSet};

use hale_model::{
    AbsorbedEvent, AbsorbedHoleKind, AbsorbedTarget, ApplicationModel,
    ClaimIr, ClaimIrTable, DispatchKind, EntityRef, FlowCallee, FlowDetail, FlowNode, FlowType, FunctionId,
    GroupId, HoleKind, Provenance, ProvenanceId, SetIr,
};
use hale_syntax::{Diag, Span};

use crate::model_graph::{self, HolePolicy, Visit};
use crate::verdict::Verdict;

/// One judged law row: the ClaimIr ordinal, the verdict, and the
/// row's diagnostics (validation + evaluation, in the evaluator's
/// per-claim order). Table-level pre-pass diagnostics (duplicate
/// claim names) are returned separately, before every row's.
#[derive(Debug)]
pub struct Judged {
    pub ordinal: u32,
    pub verdict: Verdict,
    pub diags: Vec<Diag>,
    /// Per-diag SOURCE-SPACE discriminator (round 5): `true` when
    /// the diag's span lives in the FOREIGN (stdlib) offset space,
    /// whose numbers can overlap a bundle file — a consumer must
    /// never re-resolve such a span against bundle sources. Empty
    /// = every diag is bundle-space (the 5a–5d judgments only
    /// speak claim/model spans); only `judge_certificates` fills
    /// it, from the evidence records' own variants.
    pub foreign: Vec<bool>,
}

/// A walk vertex: a user function, or an interior stdlib vertex of
/// one absorption entry.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
enum V {
    User(FunctionId),
    /// (absorption entry index, node index within it)
    Interior(u32, u32),
}

/// One walk step — enough to render the witness and the related
/// spans identically to the evaluator.
#[derive(Clone, Debug)]
enum StepIr {
    Call {
        /// (interface display, method) when the edge is a dispatch
        /// alternative.
        dispatch: Option<(String, String)>,
        /// The call row's provenance — absent for interior edges,
        /// whose spans the evaluator suppresses anyway
        /// (`is_bundle_fn` gate).
        provenance: Option<ProvenanceId>,
        /// The edge leaves a stdlib body.
        from_stdlib: bool,
    },
    Bus {
        subject: String,
        publish_provenance: Option<ProvenanceId>,
        /// `None` for a stdlib subscription, whose declaration has
        /// no position in the program.
        subscribe_provenance: Option<ProvenanceId>,
        from_stdlib: bool,
    },
}

/// Bus-composition hole index (GH #476 rounds 4–6): ONE shared
/// lookup for every judgment that composes publishes with
/// subscribers, over the model's TYPED identities. Topic-grain
/// holes match only a publish's `declared_topic: Option<TopicId>`;
/// subject-grain holes cover only the publish's WIRE pattern (the
/// same exact-or-wildcard predicate known delivery applies: a hole
/// at `audit.**` covers a wire subject `audit.event`). Strings
/// never cross the divide — a literal wire address whose text
/// collides with a topic name is not that topic, and a topic's
/// NAME is not a wire spelling (round 6).
struct BusHoles {
    subject_pats: Vec<(String, hale_model::RelationSet)>,
    topic_holes: BTreeMap<u32, hale_model::RelationSet>,
    /// First set-level spelling whose holes hide PUBLISHES
    /// (round 8): an unknown PUBLISHER can create a bus edge no
    /// walk can see, so every judgment whose projection requires
    /// publish completeness poisons on it — a known
    /// counterexample still wins (the monotonic rule).
    publishers_incomplete: Option<String>,
}

impl BusHoles {
    fn build(model: &ApplicationModel) -> Self {
        let e = &model.entities;
        let mut subject_pats: Vec<(
            String,
            hale_model::RelationSet,
        )> = Vec::new();
        let mut topic_holes: BTreeMap<
            u32,
            hale_model::RelationSet,
        > = BTreeMap::new();
        let mut publishers_incomplete: Option<String> = None;
        for h in &model.holes {
            match h.at {
                EntityRef::Subject(sid) => {
                    let pat =
                        e.subjects[sid.index()].pattern.clone();
                    if h.hides.intersects(
                        hale_model::RelationSet::PUBLISHES,
                    ) && publishers_incomplete.is_none()
                    {
                        publishers_incomplete = Some(pat.clone());
                    }
                    subject_pats.push((pat, h.hides));
                }
                EntityRef::Topic(t) => {
                    if h.hides.intersects(
                        hale_model::RelationSet::PUBLISHES,
                    ) && publishers_incomplete.is_none()
                    {
                        publishers_incomplete = Some(
                            e.topics[t.index()].name.clone(),
                        );
                    }
                    let e2 = topic_holes
                        .entry(t.0)
                        .or_insert(hale_model::RelationSet(0));
                    *e2 = e2.union(h.hides);
                }
                _ => {}
            }
        }
        BusHoles {
            subject_pats,
            topic_holes,
            publishers_incomplete,
        }
    }

    fn blocks(
        &self,
        mask: hale_model::RelationSet,
        declared_topic: Option<u32>,
        wire: Option<&str>,
    ) -> bool {
        declared_topic.is_some_and(|t| {
            self.topic_holes
                .get(&t)
                .is_some_and(|m| m.intersects(mask))
        }) || wire.is_some_and(|w| {
            self.subject_pats.iter().any(|(pat, m)| {
                m.intersects(mask)
                    && (pat == w
                        || (pat.contains("**")
                            && crate::wildcard_match(pat, w)))
            })
        })
    }

    /// Does a subject-grain hole share any subject with `wire`, which
    /// may itself be a pattern? ([`Self::blocks`] asks whether a hole
    /// covers one concrete wire.)
    fn overlaps(&self, mask: hale_model::RelationSet, wire: &str) -> bool {
        self.subject_pats.iter().any(|(pat, m)| {
            m.intersects(mask) && hale_model::subjects_can_overlap(pat, wire)
        })
    }
}

pub(crate) fn span_of(
    prov: &hale_model::ProvenanceTable,
    bases: &[u32],
    pid: ProvenanceId,
) -> Span {
    match prov.records.get(pid.index()) {
        Some(Provenance::Source { source, span }) => {
            let base = bases.get(source.index()).copied().unwrap_or(0);
            Span::new(
                (base + span.0) as usize,
                (base + span.1) as usize,
            )
        }
        Some(Provenance::ForeignSpan { span }) => {
            Span::new(span.0 as usize, span.1 as usize)
        }
        _ => Span::new(0, 0),
    }
}

/// Judge every `forbid reaches` row of one lowered law table
/// against its model (GH #476 Change 5a). Returns the table-level
/// pre-pass diagnostics (duplicate claim names — the evaluator
/// emits them before any validation or evaluation) and the judged
/// rows.
/// May a law quantifying over this group be judged at all?
///
/// The answer is CARRIED from law selection
/// ([`hale_model::GroupSelection`]), never re-derived here. The
/// first version of this guard asked the model "does the group have
/// members, and did it declare `may_be_empty`?", and that is a
/// different question with three wrong answers: a group whose only
/// member is misspelled resolves to nothing, so `{ Missing }
/// may_be_empty` read as intentionally empty; `{ Worker, Missing }`
/// read as resolved because one member survived, and the law was
/// judged over a subset of the domain the author wrote; and a name
/// declared twice read as fine, while the model keeps the LAST
/// declaration and selection keeps the first — so the law was
/// judged against a definition selection had discarded.
///
/// No diagnostic is emitted at the refusal: selection owns the
/// message. What this decides is only whether a VERDICT may be
/// recorded, and over a refused domain the honest answer is
/// `Invalid` — there is no witness and no program it describes.
pub(crate) fn domain_is_judgable(
    table: &ClaimIrTable,
    gref: &hale_model::GroupRef,
) -> bool {
    match table.group_selection.get(&gref.name.raw) {
        Some(status) => status.is_judgable(),
        // A group selection never saw at all: the reference is
        // unresolved, which the per-family validation already
        // reports and refuses.
        None => true,
    }
}

/// No functions: the set a group the expansion never saw has.
static EMPTY_FNS: BTreeSet<FunctionId> = BTreeSet::new();

/// A group's function-grain membership and the stdlib declarations its
/// `std::…::*` members name, as the reachability judgment reads them.
pub(crate) struct GroupFnSets {
    pub(crate) fns: BTreeMap<GroupId, BTreeSet<FunctionId>>,
    pub(crate) std: BTreeMap<GroupId, BTreeSet<&'static str>>,
}

/// Every group's function set, the one expansion the reachability
/// judgment walks from and to and the topology artifact states
/// (`law.groups[*].fns`): a locus member's summarized functions, every
/// function member, less a set difference's excluded functions (F.69),
/// plus the declarations of a stdlib module appended on demand that a
/// `std::…::*` member names (GH #2218).
pub(crate) fn group_fn_sets(model: &ApplicationModel) -> GroupFnSets {
    let e = &model.entities;
    let r = &model.relations;
    let v1: BTreeSet<FunctionId> = model.summarized_fns().collect();
    // Group → fn-grain projection (the evaluator's `fn_set`):
    // member loci project through the SUMMARY universe (v1), but a
    // member FREE fn enters unconditionally — an empty free fn with
    // no summary row still exists as a source/sink decl (the
    // evaluator inserts every named free fn after the summary
    // loop; review: declaration-only free functions).
    let mut group_fns: BTreeMap<GroupId, BTreeSet<FunctionId>> =
        BTreeMap::new();
    {
        let mut by_locus: BTreeMap<u32, Vec<FunctionId>> =
            BTreeMap::new();
        for mo in &r.member_of {
            by_locus.entry(mo.locus.0).or_default().push(mo.function);
        }
        for gm in &r.group_members {
            let set = group_fns.entry(gm.group).or_default();
            match gm.member {
                EntityRef::LocusDecl(l) => {
                    for f in by_locus.get(&l.0).into_iter().flatten() {
                        if v1.contains(f) {
                            set.insert(*f);
                        }
                    }
                }
                EntityRef::Function(f) => {
                    set.insert(f);
                }
                _ => {}
            }
        }
        for (gi, _) in e.groups.iter().enumerate() {
            let gid = GroupId(gi as u32);
            let set = group_fns.entry(gid).or_default();
            // F.69: a difference's excluded functions stay out, though a
            // kept locus member would expand to them.
            for f in model.group_excluded_fns(gid) {
                set.remove(&f);
            }
        }
    }
    // Group → the stdlib declarations its `std::…::*` members name:
    // absorbed interiors, which a walk masks or stops at by
    // `AbsorbedNode::decl`.
    let mut group_std: BTreeMap<GroupId, BTreeSet<&'static str>> = BTreeMap::new();
    for gs in &r.group_selectors {
        if let hale_model::SelectorForm::StdModule { module, .. } = &gs.selector {
            if let Some(decls) = crate::stdlib_modules::module_decls(module) {
                let held = group_std.entry(gs.group).or_default();
                held.extend(decls.iter().map(String::as_str));
                // The module's own path, for the path calls into it
                // (`crate::stdlib_modules::holds`, GH #2219).
                held.extend(crate::stdlib_modules::module_path(module));
            }
        }
    }
    // A stdlib file appended on demand (`io_tcp_listener.hl`) is merged
    // into the program, so its declarations are walk vertices, not
    // absorbed interiors: a module naming them holds them as functions
    // too, or a walk entering `std::io::tcp::Listener::accept_direct`
    // never hits `std::io::tcp::*`, and a gate naming it never masks it
    // (GH #2218).
    for (gid, decls) in &group_std {
        let set = group_fns.entry(*gid).or_default();
        for f in &v1 {
            let raw = &e.functions[f.index()].name;
            let decl = raw.split_once("::").map_or(raw.as_str(), |(l, _)| l);
            if decls.contains(decl) && crate::stdlib_modules::appended_decl(decl) {
                set.insert(*f);
            }
        }
    }
    GroupFnSets { fns: group_fns, std: group_std }
}

mod expanded;
pub use expanded::{expanded_reaches, ExpandedReach};

pub fn judge_forbid_reaches(
    table: &ClaimIrTable,
    model: &ApplicationModel,
    source_bases: &[u32],
) -> (Vec<Diag>, Vec<Judged>) {
    walk_reaches(table, model, source_bases, None)
}

fn walk_reaches(
    table: &ClaimIrTable,
    model: &ApplicationModel,
    source_bases: &[u32],
    mut slices: Option<&mut BTreeMap<u32, ExpandedReach>>,
) -> (Vec<Diag>, Vec<Judged>) {
    let e = &model.entities;
    let r = &model.relations;
    let claim_span = |pid: ProvenanceId| -> Span {
        span_of(&table.provenance, source_bases, pid)
    };
    let model_span = |pid: ProvenanceId| -> Span {
        span_of(&model.provenance, source_bases, pid)
    };
    // The interiors a walk enters: the stdlib absorption, then the
    // program's locus literals (GH #2220), each a step to what building
    // the locus runs.
    let absorption_with_builds: Vec<hale_model::StdlibAbsorption> = model
        .analyses
        .stdlib_absorption
        .iter()
        .chain(&model.analyses.constructions)
        .cloned()
        .collect();
    let absorption = &absorption_with_builds;
    let display = |v: V| -> String {
        match v {
            V::User(f) => e.functions[f.index()].display.clone(),
            V::Interior(a, n) => absorption[a as usize].nodes
                [n as usize]
                .display
                .clone(),
        }
    };

    // Group → fn-grain projection and the stdlib declarations each
    // group's `std::…::*` members name: one expansion, shared with the
    // topology artifact's `law.groups[*].fns` ([`group_fn_sets`]).
    let GroupFnSets { fns: group_fns, std: group_std } = group_fn_sets(model);
    let no_std: BTreeSet<&'static str> = BTreeSet::new();
    let std_of = |g: GroupId| group_std.get(&g).unwrap_or(&no_std);
    // The evaluator iterates fn sets in FnKey order — free fns
    // (locus: None) BEFORE methods — and search halts at the first
    // hole, so seeding order is verdict-relevant.
    let fnkey_sorted = |set: &BTreeSet<FunctionId>| -> Vec<FunctionId> {
        let mut v: Vec<FunctionId> = set.iter().copied().collect();
        v.sort_by_key(|f| {
            let raw = &e.functions[f.index()].name;
            match raw.rsplit_once("::") {
                Some((l, m)) => (1u8, l.to_string(), m.to_string()),
                None => (0u8, String::new(), raw.clone()),
            }
        });
        v
    };

    // Per-fn direct call rows by authored site (ViaStdlib rows are
    // the legacy contraction — the absorption replaces them here).
    let mut calls_of: BTreeMap<
        FunctionId,
        Vec<(u32, FunctionId, StepIr)>,
    > = BTreeMap::new();
    for c in &r.calls {
        let step = match &c.dispatch {
            DispatchKind::Direct => StepIr::Call {
                dispatch: None,
                provenance: Some(c.provenance),
                from_stdlib: false,
            },
            DispatchKind::Interface { interface } => {
                let iface_disp = e
                    .interfaces
                    .iter()
                    .find(|i| i.name == *interface)
                    .map(|i| i.display.clone())
                    .unwrap_or_else(|| interface.clone());
                let method = e.functions[c.to.index()]
                    .name
                    .rsplit("::")
                    .next()
                    .unwrap_or_default()
                    .to_string();
                StepIr::Call {
                    dispatch: Some((iface_disp, method)),
                    provenance: Some(c.provenance),
                    from_stdlib: false,
                }
            }
            DispatchKind::ViaStdlib => continue,
        };
        calls_of.entry(c.from).or_default().push((c.site, c.to, step));
    }
    for v in calls_of.values_mut() {
        v.sort_by_key(|(site, to, _)| (*site, *to));
    }
    // (from fn) → absorption entries (site, index).
    let mut absorb_of: BTreeMap<FunctionId, Vec<(u32, u32)>> =
        BTreeMap::new();
    // (from fn, publish site) → delivery entries: the program's publish
    // reaching a stdlib subscriber it builds.
    let mut deliveries_of: BTreeMap<(FunctionId, u32), Vec<u32>> =
        BTreeMap::new();
    for (ai, a) in absorption.iter().enumerate() {
        if a.entry_bus.is_some() {
            deliveries_of.entry((a.from, a.site)).or_default().push(ai as u32);
            continue;
        }
        absorb_of
            .entry(a.from)
            .or_default()
            .push((a.site, ai as u32));
    }
    // Subscription rows grouped by their subject PATTERN, sorted —
    // the evaluator's subscribers_of iterates the graph's subject
    // map in key order and matches exact-or-wildcard.
    // Keyed by the subscription's CANONICAL spelling — the topic
    // NAME for declared subscriptions, the authored pattern for
    // literal/wildcard ones — exactly the graph keying the
    // evaluator's subscribers_of iterates.
    let mut subs_by_pattern: BTreeMap<
        &str,
        Vec<(FunctionId, ProvenanceId)>,
    > = BTreeMap::new();
    for su in &r.subscribes {
        let key = match su.declared_topic {
            Some(t) => e.topics[t.index()].name.as_str(),
            None => e.subjects[su.subject.index()].pattern.as_str(),
        };
        subs_by_pattern
            .entry(key)
            .or_default()
            .push((su.handler, su.provenance));
    }
    let subs_for = |written: &str| -> Vec<(FunctionId, ProvenanceId)> {
        let mut out = Vec::new();
        for (pattern, subs) in &subs_by_pattern {
            let covers = *pattern == written
                || (pattern.contains("**")
                    && crate::wildcard_match(pattern, written));
            if covers {
                out.extend(subs.iter().cloned());
            }
        }
        out
    };
    // fn → publish rows (site, subject id, written text, prov).
    let mut pubs_of: BTreeMap<
        FunctionId,
        Vec<(u32, u32, Option<u32>, String, ProvenanceId)>,
    > = BTreeMap::new();
    for p in &r.publishes {
        let written = match p.declared_topic {
            Some(t) => e.topics[t.index()].name.clone(),
            None => e.subjects[p.subject.index()].pattern.clone(),
        };
        pubs_of.entry(p.function).or_default().push((
            p.site,
            p.subject.0,
            p.declared_topic.map(|t| t.0),
            written,
            p.provenance,
        ));
    }
    for v in pubs_of.values_mut() {
        v.sort_by_key(|(site, ..)| *site);
    }
    // fn → fail-closed holes. Each retains its ORIGINAL `hides`
    // mask: relevance is decided per consultation site against the
    // relation family that site walks (via_calls → CALLS, via_bus →
    // PUBLISHES, an effects(C) destination → EFFECTS); the KIND
    // only selects the diagnostic wording — a new hole species
    // cannot be silently ignored, and a family the walk does not
    // need cannot poison it (review round 2).
    #[derive(Clone)]
    enum FnHole {
        Indirect,
        Untyped { callee: String },
        Computed,
        /// Any other species (e.g. an unanalyzed body) — fails
        /// closed with its recorded reason.
        Other { reason: String },
    }
    let mut holes_of: BTreeMap<
        FunctionId,
        Vec<(hale_model::RelationSet, Option<u32>, FnHole)>,
    > = BTreeMap::new();
    // Holes anchored at NON-function entities participate too —
    // subject grain (covering patterns, round 4) AND topic grain
    // (round 5) — through the ONE shared BusHoles index.
    let bus_holes = BusHoles::build(model);
    for h in &model.holes {
        match h.at {
            EntityRef::Function(f) => {
                let walk_families = hale_model::RelationSet::CALLS
                    .union(hale_model::RelationSet::PUBLISHES)
                    .union(hale_model::RelationSet::EFFECTS);
                if !h.hides.intersects(walk_families) {
                    continue;
                }
                let hole = match &h.kind {
                    HoleKind::IndirectCall => FnHole::Indirect,
                    HoleKind::UntypedReceiver { callee } => {
                        FnHole::Untyped {
                            callee: callee.clone(),
                        }
                    }
                    HoleKind::ComputedSubject => FnHole::Computed,
                    _ => FnHole::Other {
                        reason: h.reason.clone(),
                    },
                };
                holes_of.entry(f).or_default().push((
                    h.hides,
                    h.authored_site,
                    hole,
                ));
            }
            _ => {}
        }
    }
    // The evaluator refuses at the FIRST unresolved site in source
    // order — hole selection within a space is by authored site,
    // never by the model's canonical (kind, reason) sort (review
    // round 3).
    let earliest_hole = |f: &FunctionId,
                         mask: hale_model::RelationSet|
     -> Option<&FnHole> {
        holes_of
            .get(f)
            .into_iter()
            .flatten()
            .filter(|(hides, _, _)| hides.intersects(mask))
            .min_by_key(|(_, site, _)| site.unwrap_or(u32::MAX))
            .map(|(_, _, h)| h)
    };
    // fn → phase name (during filter).
    let mut phase_of: BTreeMap<FunctionId, &str> = BTreeMap::new();
    for po in &r.phase_of {
        phase_of.insert(
            po.function,
            e.phases[po.phase.index()].name.as_str(),
        );
    }
    let direct_of = |f: FunctionId| -> &[String] {
        &e.functions[f.index()].direct_effects
    };
    let class_atoms = |name: &str| -> BTreeSet<String> {
        match e.effect_classes.iter().find(|c| c.name == name) {
            Some(c) => match &c.definition {
                hale_model::EffectClassDefinition::Composed {
                    atoms,
                } => atoms.iter().cloned().collect(),
                hale_model::EffectClassDefinition::Atomic => {
                    [name.to_string()].into_iter().collect()
                }
                hale_model::EffectClassDefinition::InvalidCycle => {
                    BTreeSet::new()
                }
            },
            None => [name.to_string()].into_iter().collect(),
        }
    };

    // ---- claim names are the contract-of-record (pre-pass over
    // every claims-block row, ALL families — the evaluator checks
    // before any validation or evaluation). Dup rows still
    // evaluate. ----
    let mut pre: Vec<Diag> = Vec::new();
    {
        let mut seen: BTreeSet<&str> = BTreeSet::new();
        for row in &table.rows {
            if !matches!(
                row.origin,
                hale_model::ClaimOrigin::Main
                    | hale_model::ClaimOrigin::Constitution { .. }
                    | hale_model::ClaimOrigin::Library { .. }
            ) {
                continue;
            }
            if !seen.insert(row.name.as_str()) {
                pre.push(Diag::ty(
                    claim_span(row.provenance),
                    format!(
                        "claim `{}` is declared more than once — the name \
                         is the contract-of-record and must be unique",
                        row.name
                    ),
                ));
            }
        }
    }

    let mut out = Vec::new();
    for row in &table.rows {
        let ClaimIr::ForbidReaches {
            src,
            dst,
            via_calls,
            via_bus,
            during,
            avoiding,
        } = &row.law
        else {
            continue;
        };
        // GH #2255: an imported main's law dispatches over its own world.
        let outside = outside_world(model, row);
        let foreign = |to: FunctionId, dispatch: bool| dispatch && outside.contains(&to);
        let main = clause_main(row);
        let mut diags: Vec<Diag> = Vec::new();
        // ---- the evaluator's validation pass ----
        let mut ok = true;
        let group_decl_names: Vec<&str> =
            e.groups.iter().map(|g| g.display.as_str()).collect();
        let check_group = |gref: &hale_model::GroupRef,
                               diags: &mut Vec<Diag>|
         -> bool {
            if gref.group.is_some() {
                return true;
            }
            let mut near: Vec<&&str> = group_decl_names
                .iter()
                .filter(|g| {
                    crate::effects::close(g, &gref.name.display)
                })
                .collect();
            near.sort();
            let hint = match near.first() {
                Some(n) => format!(" Did you mean `{}`?", n),
                None => String::new(),
            };
            diags.push(Diag::ty(
                claim_span(gref.provenance),
                format!(
                    "claim `{}` names group `{}`, which is never declared. \
                     Add `group {} = {{ … }};` at the top level.{}",
                    row.name,
                    gref.name.display,
                    gref.name.display,
                    hint
                ),
            ));
            false
        };
        let SetIr::Group(src_ref) = src else {
            if let SetIr::EffectCarriers(c) = src {
                diags.push(Diag::ty(
                    claim_span(c.provenance),
                    format!(
                        "claim `{}`: `effects(...)` is only valid \
                         in target position — sources must be \
                         declared groups",
                        row.name
                    ),
                ));
            }
            out.push(Judged {
                ordinal: row.ordinal,
                verdict: Verdict::Invalid,
                diags,
                foreign: Vec::new(),
            });
            continue;
        };
        ok &= check_group(src_ref, &mut diags);
        match dst {
            SetIr::Group(g) => {
                ok &= check_group(g, &mut diags);
            }
            SetIr::EffectCarriers(c) => {
                // A cyclic definition resolves to no effect — a
                // prohibition over it would hold vacuously. Invalid
                // BEFORE evaluation (review: invalid cycles).
                if let Some(id) = c.class {
                    if matches!(
                        e.effect_classes[id.index()].definition,
                        hale_model::EffectClassDefinition::InvalidCycle
                    ) {
                        diags.push(Diag::ty(
                            claim_span(c.provenance),
                            format!(
                                "claim `{}`: effect class `{}` is defined in \
                                 terms of itself. A cyclic definition resolves \
                                 to no effect at all, so every contract naming \
                                 it would hold vacuously.",
                                row.name, c.name
                            ),
                        ));
                        ok = false;
                    }
                }
                if !c.builtin
                    && c.class.map_or(true, |id| {
                        !e.effect_classes[id.index()].declared
                    })
                {
                    let mut near: Vec<&String> = e
                        .effect_classes
                        .iter()
                        .filter(|ec| ec.declared)
                        .map(|ec| &ec.name)
                        .filter(|n| crate::effects::close(n, &c.name))
                        .collect();
                    near.sort();
                    let hint = match near.first() {
                        Some(n) => format!(" Did you mean `{}`?", n),
                        None => String::new(),
                    };
                    diags.push(Diag::ty(
                        claim_span(c.provenance),
                        format!(
                            "claim `{}` names effect class `{}`, which is never \
                             declared. Add `effect {};` at the top level.{}",
                            row.name, c.name, c.name, hint
                        ),
                    ));
                    ok = false;
                }
            }
        }
        if let Some(a) = avoiding {
            ok &= check_group(a, &mut diags);
            if let Some(av_gid) = a.group {
                // Overlap is judged on the executable function
                // projections the walk uses, so a handler (a role
                // group's `Function` member) and its enclosing locus
                // (a named group's `LocusDecl`) are seen to share it.
                let av_fns = &group_fns[&av_gid];
                let av_std = std_of(av_gid);
                for set in [src, dst] {
                    let SetIr::Group(n) = set else { continue };
                    let Some(gid) = n.group else { continue };
                    // a stdlib module's bodies are endpoints too: a
                    // gate over the target's module masks its target
                    // `program` holds the bodies of the stdlib files
                    // appended to it (`std::http::BodyReader`'s) as roots,
                    // which no author named: a gate over their module
                    // masks those roots, as it masks every path through
                    // the module, and that is no overlap (GH #2218).
                    let is_program = r.group_selectors.iter().any(|gs| {
                        gs.group == gid && matches!(gs.selector, hale_model::SelectorForm::Program)
                    });
                    let mut shared: Vec<String> = av_fns
                        .intersection(&group_fns[&gid])
                        .filter(|f| {
                            let raw = &e.functions[f.index()].name;
                            let decl = raw.split_once("::").map_or(raw.as_str(), |(l, _)| l);
                            !(is_program && crate::stdlib_modules::appended_decl(decl))
                        })
                        .map(|f| e.functions[f.index()].name.clone())
                        .collect();
                    shared.extend(
                        av_std
                            .intersection(std_of(gid))
                            .map(|d| crate::stdlib_bodies::demangle_str(d, &[])),
                    );
                    if !shared.is_empty() {
                        diags.push(Diag::ty(
                            claim_span(a.provenance),
                            format!(
                                "claim `{}`: `avoiding {}` overlaps \
                                 `{}` (shared: {}) — masking an \
                                 endpoint makes the claim weaker than \
                                 it reads (a masked target holds \
                                 vacuously; a masked source drops \
                                 roots). Make the gate disjoint from \
                                 the endpoints",
                                row.name,
                                a.name.display,
                                n.name.display,
                                shared
                                    .iter()
                                    .map(|n| format!("`{}`", n))
                                    .collect::<Vec<_>>()
                                    .join(", ")
                            ),
                        ));
                        ok = false;
                    }
                }
            }
        }
        if !ok {
            out.push(Judged {
                ordinal: row.ordinal,
                verdict: Verdict::Invalid,
                diags,
                foreign: Vec::new(),
            });
            continue;
        }
        let Some(src_gid) = src_ref.group else {
            unreachable!("refused by the validation pass above")
        };
        // ---- projection vacuity ----
        let decl_count = |g: GroupId| {
            r.group_members.iter().filter(|gm| gm.group == g).count()
        };
        let vacuous = |gid: GroupId,
                           gref: &hale_model::GroupRef,
                           which: &str,
                           diags: &mut Vec<Diag>|
         -> bool {
            if decl_count(gid) == 0 || !group_fns[&gid].is_empty() {
                return false;
            }
            diags.push(Diag::ty(
                claim_span(gref.provenance),
                format!(
                    "claim `{}`: group `{}` projects to no executable {} \
                     vertices — its declarations have no fns, so the claim \
                     proves nothing about them. The fn-grained walk cannot \
                     see pure-data access; name the loci that HOLD the \
                     behavior, or drop the claim",
                    row.name, gref.name.display, which
                ),
            ));
            true
        };
        // EVERY group operand, not just the endpoints. `avoiding`
        // is a domain too: its members become the mask that removes
        // paths from the walk, so a partially-resolved gate masks
        // with the members that happened to survive and the claim
        // can be proved by a subset of the gate the author wrote.
        // Checked here — after validation, so the shape diagnostics
        // still fire — and before roots, mask, or any verdict is
        // derived from a refused group (review round 3).
        if !domain_is_judgable(table, src_ref)
            || matches!(dst, SetIr::Group(g)
                if !domain_is_judgable(table, g))
            || avoiding
                .as_ref()
                .is_some_and(|a| !domain_is_judgable(table, a))
        {
            out.push(Judged {
                ordinal: row.ordinal,
                verdict: Verdict::Invalid,
                diags,
                foreign: Vec::new(),
            });
            continue;
        }
        if vacuous(src_gid, src_ref, "source", &mut diags) {
            out.push(Judged {
                ordinal: row.ordinal,
                verdict: Verdict::Invalid,
                diags,
                foreign: Vec::new(),
            });
            continue;
        }
        if let SetIr::Group(dst_ref) = dst {
            if let Some(dst_gid) = dst_ref.group {
                if vacuous(dst_gid, dst_ref, "target", &mut diags) {
                    out.push(Judged {
                        ordinal: row.ordinal,
                        verdict: Verdict::Invalid,
                        diags,
                        foreign: Vec::new(),
                    });
                    continue;
                }
            }
        }
        // ---- roots, during, mask, dst ----
        let mut roots: BTreeSet<FunctionId> =
            group_fns[&src_gid].clone();
        if let Some(p) = during {
            roots.retain(|f| {
                phase_of.get(f).is_some_and(|ph| *ph == p.name)
            });
            if roots.is_empty() && !group_fns[&src_gid].is_empty() {
                diags.push(Diag::ty(
                    claim_span(p.provenance),
                    format!(
                        "claim `{}`: phase `{}` names nothing in group \
                         `{}` — no member locus declares it. A claim over \
                         an empty phase holds vacuously",
                        row.name, p.name, src_ref.name.display
                    ),
                ));
                out.push(Judged {
                    ordinal: row.ordinal,
                    verdict: Verdict::Invalid,
                    diags,
                    foreign: Vec::new(),
                });
                continue;
            }
        }
        let mask: Option<&BTreeSet<FunctionId>> = avoiding
            .as_ref()
            .and_then(|a| a.group.map(|g| &group_fns[&g]));
        let mask_std: &BTreeSet<&'static str> = avoiding
            .as_ref()
            .and_then(|a| a.group)
            .map_or(&no_std, std_of);
        enum DstIr<'x> {
            Group(&'x BTreeSet<FunctionId>, &'x BTreeSet<&'static str>),
            Effects(BTreeSet<String>),
        }
        let dst_test = match dst {
            SetIr::Group(g) => {
                let gid = g.group.expect("validated above");
                DstIr::Group(&group_fns[&gid], std_of(gid))
            }
            SetIr::EffectCarriers(c) => {
                DstIr::Effects(class_atoms(&c.name))
            }
        };
        if let DstIr::Group(g, std) = &dst_test {
            if g.is_empty() && std.is_empty() {
                out.push(Judged {
                    ordinal: row.ordinal,
                    verdict: Verdict::Holds,
                    diags,
                    foreign: Vec::new(),
                });
                continue;
            }
        }
        let row_span = claim_span(row.provenance);
        // ---- the walk ----
        // Absorption truncation is SATURATION, not an ordinary
        // hole: the evaluator maps step-ceiling exhaustion to
        // Violated, so the distinct signal must survive the search
        // (review round 2: byte-identical message, wrong verdict).
        let mut truncated = false;
        // A SET-LEVEL subscriber hole has no authored position
        // relative to the known subscriber rows, so it cannot
        // preempt them (round 6): known edges still compose — a
        // known counterexample stays Violated — and the flag only
        // downgrades a would-be Holds to Uncertified after the
        // search.
        let mut bus_unknown: Option<(String, String)> = None;
        let mut trace = slices.as_ref().map(|_| expanded::Trace::default());
        let ordered_roots = fnkey_sorted(&roots);
        let search = model_graph::search(
            ordered_roots.iter().map(|f| V::User(*f)),
            |v: &V| {
                let mut edges: Vec<(V, StepIr)> = Vec::new();
                match v {
                    V::User(f) => {
                        if *via_calls {
                            if let Some(h) = earliest_hole(
                                f,
                                hale_model::RelationSet::CALLS,
                            ) {
                                match h {
                                    FnHole::Indirect => {
                                        diags.push(Diag::ty(
                                            row_span,
                                            format!(
                                                "claim `{}` cannot be certified: \
                                                 `{}` (reachable from `{}`) calls \
                                                 through a function value, \
                                                 whose target is not \
                                                 knowable statically. An \
                                                 unresolvable edge fails closed",
                                                row.name,
                                                display(*v),
                                                src_ref.name.display
                                            ),
                                        ));
                                        return Visit::hole(());
                                    }
                                    FnHole::Untyped { callee } => {
                                        diags.push(Diag::ty(
                                            row_span,
                                            format!(
                                                "claim `{}` cannot be certified: \
                                                 `{}` (reachable from `{}`) calls \
                                                 `{}` on a receiver the compiler \
                                                 cannot type, so the walk cannot \
                                                 follow the edge. An unresolvable \
                                                 edge fails closed — bind the \
                                                 receiver to a typed field or \
                                                 local so the call resolves",
                                                row.name,
                                                display(*v),
                                                src_ref.name.display,
                                                callee
                                            ),
                                        ));
                                        return Visit::hole(());
                                    }
                                    FnHole::Computed => {
                                        diags.push(Diag::ty(
                                            row_span,
                                            format!(
                                                "claim `{}` cannot be certified: `{}` \
                                                 (reachable from `{}`) publishes to a \
                                                 computed subject, which could route to \
                                                 any subscriber. An unresolvable edge \
                                                 fails closed",
                                                row.name,
                                                display(*v),
                                                src_ref.name.display
                                            ),
                                        ));
                                        return Visit::hole(());
                                    }
                                    FnHole::Other { reason } => {
                                        diags.push(Diag::ty(
                                            row_span,
                                            format!(
                                                "claim `{}` cannot be certified: \
                                                 `{}` (reachable from `{}`) — {}. \
                                                 An unresolvable edge fails closed",
                                                row.name,
                                                display(*v),
                                                src_ref.name.display,
                                                reason
                                            ),
                                        ));
                                        return Visit::hole(());
                                    }
                                }
                            }
                            let direct = calls_of
                                .get(f)
                                .map(|x| x.as_slice())
                                .unwrap_or(&[]);
                            let absorbed = absorb_of
                                .get(f)
                                .map(|x| x.as_slice())
                                .unwrap_or(&[]);
                            let mut items: Vec<(u32, u8, usize)> =
                                Vec::new();
                            for (i, (site, _, _)) in
                                direct.iter().enumerate()
                            {
                                items.push((*site, 0, i));
                            }
                            for (i, (site, _)) in
                                absorbed.iter().enumerate()
                            {
                                items.push((*site, 1, i));
                            }
                            items.sort();
                            for (_, kind, i) in items {
                                if kind == 0 {
                                    let (_, to, step) = &direct[i];
                                    if foreign(*to, matches!(step, StepIr::Call { dispatch: Some(_), .. })) {
                                        continue;
                                    }
                                    edges.push((
                                        V::User(*to),
                                        step.clone(),
                                    ));
                                } else {
                                    let (_, ai) = absorbed[i];
                                    let a = &absorption[ai as usize];
                                    edges.push((
                                        V::Interior(ai, 0),
                                        StepIr::Call {
                                            dispatch: a
                                                .entry_dispatch
                                                .clone(),
                                            // The AUTHORED entry
                                            // call — a hit at an
                                            // interior node crosses
                                            // here, and the
                                            // evaluator points at
                                            // it.
                                            provenance: Some(
                                                a.entry_provenance,
                                            ),
                                            from_stdlib: false,
                                        },
                                    ));
                                }
                            }
                        }
                        if *via_bus {
                            if let Some(h) = earliest_hole(
                                f,
                                hale_model::RelationSet::PUBLISHES,
                            ) {
                                let msg = match h {
                                    FnHole::Computed => format!(
                                        "claim `{}` cannot be certified: `{}` \
                                         (reachable from `{}`) publishes to a \
                                         computed subject, which could route to \
                                         any subscriber. An unresolvable edge \
                                         fails closed",
                                        row.name,
                                        display(*v),
                                        src_ref.name.display
                                    ),
                                    FnHole::Untyped { callee } => format!(
                                        "claim `{}` cannot be certified: \
                                         `{}` (reachable from `{}`) calls \
                                         `{}` on a receiver the compiler \
                                         cannot type, so the walk cannot \
                                         follow the edge. An unresolvable \
                                         edge fails closed — bind the \
                                         receiver to a typed field or \
                                         local so the call resolves",
                                        row.name,
                                        display(*v),
                                        src_ref.name.display,
                                        callee
                                    ),
                                    FnHole::Indirect => format!(
                                        "claim `{}` cannot be certified: \
                                         `{}` (reachable from `{}`) calls \
                                         through a function value, \
                                         whose target is not \
                                         knowable statically. An \
                                         unresolvable edge fails closed",
                                        row.name,
                                        display(*v),
                                        src_ref.name.display
                                    ),
                                    FnHole::Other { reason } => format!(
                                        "claim `{}` cannot be certified: \
                                         `{}` (reachable from `{}`) — {}. \
                                         An unresolvable edge fails closed",
                                        row.name,
                                        display(*v),
                                        src_ref.name.display,
                                        reason
                                    ),
                                };
                                diags.push(Diag::ty(row_span, msg));
                                return Visit::hole(());
                            }
                            for (psite, sid, topic, written, ppid) in
                                pubs_of.get(f).into_iter().flatten()
                            {
                                // A stdlib subscriber the program
                                // builds takes it too.
                                for ai in deliveries_of
                                    .get(&(*f, *psite))
                                    .into_iter()
                                    .flatten()
                                {
                                    edges.push((
                                        V::Interior(*ai, 0),
                                        StepIr::Bus {
                                            subject: written.clone(),
                                            publish_provenance: Some(*ppid),
                                            subscribe_provenance: None,
                                            from_stdlib: false,
                                        },
                                    ));
                                }
                                // The adapter its wire is bound to takes
                                // it too, at its `send` (GH #2256).
                                for send in model.analyses.bound_sends_for(
                                    e.subjects[*sid as usize].pattern.as_str(),
                                    main,
                                ) {
                                    edges.push((
                                        V::User(send),
                                        StepIr::Bus {
                                            subject: written.clone(),
                                            publish_provenance: Some(*ppid),
                                            subscribe_provenance: None,
                                            from_stdlib: false,
                                        },
                                    ));
                                }
                                // A hole covering this publish's
                                // TYPED identity — its declared
                                // topic or its wire subject — means
                                // the known subscriber rows are a
                                // lower bound. Set-level holes have
                                // no authored position, so they
                                // defer rather than halt
                                // (rounds 3–6).
                                if bus_holes.blocks(
                                    hale_model::RelationSet::SUBSCRIBES,
                                    *topic,
                                    Some(
                                        e.subjects[*sid as usize]
                                            .pattern
                                            .as_str(),
                                    ),
                                ) && bus_unknown.is_none()
                                {
                                    bus_unknown = Some((
                                        display(*v),
                                        written.clone(),
                                    ));
                                }
                                for (handler, spid) in
                                    subs_for(written)
                                {
                                    edges.push((
                                        V::User(handler),
                                        StepIr::Bus {
                                            subject: written.clone(),
                                            publish_provenance: Some(
                                                *ppid,
                                            ),
                                            subscribe_provenance:
                                                Some(spid),
                                            from_stdlib: false,
                                        },
                                    ));
                                }
                            }
                        }
                        // An effects(C) destination NEEDS this
                        // vertex's EFFECTS rows — a hole hiding
                        // them means the known rows are not the
                        // whole story, so exhausting them must not
                        // conclude Holds (review round 2).
                        if matches!(dst_test, DstIr::Effects(_)) {
                            if let Some(h) = earliest_hole(
                                f,
                                hale_model::RelationSet::EFFECTS,
                            ) {
                                let why = match h {
                                    FnHole::Other { reason } => {
                                        reason.clone()
                                    }
                                    FnHole::Untyped { callee } => {
                                        format!(
                                            "calls `{}` on a receiver \
                                             the compiler cannot type",
                                            callee
                                        )
                                    }
                                    FnHole::Indirect => {
                                        "calls through a \
                                         function value"
                                            .to_string()
                                    }
                                    FnHole::Computed => {
                                        "publishes to a computed \
                                         subject"
                                            .to_string()
                                    }
                                };
                                diags.push(Diag::ty(
                                    row_span,
                                    format!(
                                        "claim `{}` cannot be certified: \
                                         the effects of `{}` (reachable \
                                         from `{}`) are not fully \
                                         analyzable — {}. Unknown effects \
                                         fail closed",
                                        row.name,
                                        display(*v),
                                        src_ref.name.display,
                                        why
                                    ),
                                ));
                                return Visit::hole(());
                            }
                        }
                        if let Some(t) = &mut trace {
                            t.record(*v, &edges);
                        }
                        Visit::edges(edges)
                    }
                    V::Interior(ai, ni) => {
                        let node = &absorption[*ai as usize].nodes
                            [*ni as usize];
                        for ev in &node.events {
                            match ev {
                                AbsorbedEvent::Call {
                                    target,
                                    dispatch,
                                    ..
                                } => {
                                    if !*via_calls {
                                        continue;
                                    }
                                    let tv = match target {
                                        AbsorbedTarget::Interior(
                                            n2,
                                        ) => V::Interior(*ai, *n2),
                                        AbsorbedTarget::User(f2) => {
                                            // A build's step to another
                                            // seed's `accept` (an owner
                                            // the main's own code cannot
                                            // name) is an alternative like
                                            // a dispatch's.
                                            let build = (*ai as usize) >= model.analyses.stdlib_absorption.len();
                                            if foreign(*f2, dispatch.is_some() || build) {
                                                continue;
                                            }
                                            V::User(*f2)
                                        }
                                    };
                                    edges.push((
                                        tv,
                                        StepIr::Call {
                                            dispatch: dispatch
                                                .clone(),
                                            provenance: None,
                                            from_stdlib: true,
                                        },
                                    ));
                                }
                                AbsorbedEvent::CallHole(k) => {
                                    if !*via_calls {
                                        continue;
                                    }
                                    match k {
                                        AbsorbedHoleKind::IndirectCall => {
                                            diags.push(Diag::ty(
                                                row_span,
                                                format!(
                                                    "claim `{}` cannot be certified: \
                                                     `{}` (reachable from `{}`) calls \
                                                     through a function value, \
                                                     whose target is not \
                                                     knowable statically. An \
                                                     unresolvable edge fails closed",
                                                    row.name,
                                                    display(*v),
                                                    src_ref
                                                        .name
                                                        .display
                                                ),
                                            ));
                                        }
                                        AbsorbedHoleKind::OpaqueCall { callee } => {
                                            diags.push(Diag::ty(
                                                row_span,
                                                format!(
                                                    "claim `{}` cannot be certified: \
                                                     `{}` (reachable from `{}`) calls \
                                                     `{}` on a receiver the compiler \
                                                     cannot type, so the walk cannot \
                                                     follow the edge. An unresolvable \
                                                     edge fails closed — bind the \
                                                     receiver to a typed field or \
                                                     local so the call resolves",
                                                    row.name,
                                                    display(*v),
                                                    src_ref
                                                        .name
                                                        .display,
                                                    callee
                                                ),
                                            ));
                                        }
                                    }
                                    return Visit::hole(());
                                }
                                AbsorbedEvent::Publish {
                                    subject,
                                    declared_topic,
                                    ..
                                } => {
                                    if !*via_bus {
                                        continue;
                                    }
                                    {
                                        // Typed identity: a
                                        // declared topic's wire is
                                        // its subject's pattern; a
                                        // literal's wire is its own
                                        // text (round 6).
                                        let wire = match declared_topic {
                                            Some(t) => e.subjects
                                                [e.topics
                                                    [t.index()]
                                                .subject
                                                .index()]
                                            .pattern
                                            .as_str(),
                                            None => subject.as_str(),
                                        };
                                        if bus_holes.blocks(
                                            hale_model::RelationSet::SUBSCRIBES,
                                            declared_topic
                                                .map(|t| t.0),
                                            Some(wire),
                                        ) && bus_unknown.is_none()
                                        {
                                            bus_unknown = Some((
                                                display(*v),
                                                subject.clone(),
                                            ));
                                        }
                                        for (handler, spid) in
                                            subs_for(subject)
                                        {
                                            edges.push((
                                                V::User(handler),
                                                StepIr::Bus {
                                                    subject: subject
                                                        .clone(),
                                                    publish_provenance:
                                                        None,
                                                    subscribe_provenance:
                                                        Some(spid),
                                                    from_stdlib: true,
                                                },
                                            ));
                                        }
                                        // The adapter the wire is bound
                                        // to (GH #2256).
                                        for send in model.analyses.bound_sends_for(wire, main) {
                                            edges.push((
                                                V::User(send),
                                                StepIr::Bus {
                                                    subject: wire.to_string(),
                                                    publish_provenance: None,
                                                    subscribe_provenance: None,
                                                    from_stdlib: true,
                                                },
                                            ));
                                        }
                                    }
                                }
                                AbsorbedEvent::Deliver {
                                    target,
                                    subject,
                                    ..
                                } => {
                                    if !*via_bus {
                                        continue;
                                    }
                                    edges.push((
                                        V::Interior(*ai, *target),
                                        StepIr::Bus {
                                            subject: subject.clone(),
                                            publish_provenance: None,
                                            subscribe_provenance: None,
                                            from_stdlib: true,
                                        },
                                    ));
                                }
                                AbsorbedEvent::PublishHole { patterns }
                                    if !patterns.is_empty() =>
                                {
                                    // Bounded: the subject is one a
                                    // declared pattern admits, so the
                                    // program's subscribers it can
                                    // reach are those whose
                                    // subscription overlaps one (the
                                    // stdlib's follow as `Deliver`).
                                    if !*via_bus {
                                        continue;
                                    }
                                    for p in patterns {
                                        if bus_holes.blocks(
                                            hale_model::RelationSet::SUBSCRIBES,
                                            None,
                                            Some(p.as_str()),
                                        ) && bus_unknown.is_none()
                                        {
                                            bus_unknown = Some((display(*v), p.clone()));
                                        }
                                        for (pattern, subs) in &subs_by_pattern {
                                            if !hale_model::subjects_can_overlap(pattern, p) {
                                                continue;
                                            }
                                            for (handler, spid) in subs {
                                                edges.push((
                                                    V::User(*handler),
                                                    StepIr::Bus {
                                                        subject: p.clone(),
                                                        publish_provenance: None,
                                                        subscribe_provenance: Some(*spid),
                                                        from_stdlib: true,
                                                    },
                                                ));
                                            }
                                        }
                                        // An adapter bound to a subject
                                        // the pattern admits (GH #2256).
                                        for send in model.analyses.bound_sends_for(p, main) {
                                            edges.push((
                                                V::User(send),
                                                StepIr::Bus {
                                                    subject: p.clone(),
                                                    publish_provenance: None,
                                                    subscribe_provenance: None,
                                                    from_stdlib: true,
                                                },
                                            ));
                                        }
                                    }
                                }
                                AbsorbedEvent::PublishHole { .. } => {
                                    if !*via_bus {
                                        continue;
                                    }
                                    diags.push(Diag::ty(
                                        row_span,
                                        format!(
                                            "claim `{}` cannot be certified: `{}` \
                                             (reachable from `{}`) publishes to a \
                                             computed subject, which could route to \
                                             any subscriber. An unresolvable edge \
                                             fails closed",
                                            row.name,
                                            display(*v),
                                            src_ref.name.display
                                        ),
                                    ));
                                    return Visit::hole(());
                                }
                                AbsorbedEvent::Truncated => {
                                    // Saturation at the unexpanded
                                    // frontier — do NOT halt: the
                                    // known prefix may still hold a
                                    // concrete witness, and the
                                    // evaluator's BFS finds it
                                    // before the ceiling verdict
                                    // (review round 3). Surfaced
                                    // after the search when nothing
                                    // known was found.
                                    truncated = true;
                                }
                            }
                        }
                        if let Some(t) = &mut trace {
                            t.record(*v, &edges);
                        }
                        Visit::edges(edges)
                    }
                }
            },
            |v: &V| match v {
                V::User(f) => match &dst_test {
                    DstIr::Group(g, _) => g.contains(f),
                    DstIr::Effects(atoms) => direct_of(*f)
                        .iter()
                        .any(|c| atoms.contains(c)),
                },
                // The evaluator applies direct_effects to EVERY
                // visited FnKey, stdlib included — an effects(C)
                // destination can be satisfied inside a stdlib body
                // (review: stdlib effect sinks).
                V::Interior(a, n) => match &dst_test {
                    DstIr::Group(_, std) => crate::stdlib_modules::holds(
                        std,
                        absorption[*a as usize].nodes[*n as usize].decl.as_str(),
                    ),
                    DstIr::Effects(atoms) => absorption[*a as usize]
                        .nodes[*n as usize]
                        .direct_effects
                        .iter()
                        .any(|c| atoms.contains(c)),
                },
            },
            |v: &V| match v {
                V::User(f) => mask.is_some_and(|m| m.contains(f)),
                V::Interior(a, n) => crate::stdlib_modules::holds(
                    mask_std,
                    absorption[*a as usize].nodes[*n as usize].decl.as_str(),
                ),
            },
            // GH #2407: no step cap. The walk visits each vertex once (the
            // engine's `seen` set), so its steps are the graph's vertices
            // and a cap only bounded the size of program a claim could be
            // certified over; `callgraph::MAX_STEPS` stays with the per-path
            // counting walks it was made for.
            None,
            HolePolicy::Halt,
        );
        let verdict = match search {
            model_graph::Search::Found { hit, parent } => {
                render_violation_ir(
                    row,
                    &src_ref.name.display,
                    &dst_display(dst),
                    hit,
                    &parent,
                    &display,
                    row_span,
                    &mut diags,
                    &model_span,
                    e,
                );
                Verdict::Violated
            }
            model_graph::Search::Uncertified { .. } => {
                Verdict::Uncertified
            }
            model_graph::Search::Saturated { .. } => {
                diags.push(Diag::ty(
                    row_span,
                    format!(
                        "claim `{}`: reachability walk exceeded {} steps \
                         — cannot certify",
                        row.name,
                        crate::callgraph::MAX_STEPS
                    ),
                ));
                Verdict::Violated
            }
            model_graph::Search::NotFound => {
                if truncated {
                    // The known prefix held no witness and the
                    // interior was cut at the ceiling — the
                    // evaluator's saturation verdict.
                    diags.push(Diag::ty(
                        row_span,
                        format!(
                            "claim `{}`: reachability walk exceeded {} steps \
                             — cannot certify",
                            row.name,
                            crate::callgraph::MAX_STEPS
                        ),
                    ));
                    Verdict::Violated
                } else if let Some((vd, subj)) = &bus_unknown {
                    // No known counterexample, but a subscriber set
                    // in the composition is incomplete.
                    diags.push(Diag::ty(
                        row_span,
                        format!(
                            "claim `{}` cannot be certified: `{}` \
                             (reachable from `{}`) publishes to \
                             \"{}\", whose subscribers are not \
                             fully modeled. An unresolvable edge \
                             fails closed",
                            row.name,
                            vd,
                            src_ref.name.display,
                            subj
                        ),
                    ));
                    Verdict::Uncertified
                } else if *via_bus
                    && bus_holes.publishers_incomplete.is_some()
                {
                    // The PUBLISHER set of some subject is
                    // incomplete (round 8): an unknown publisher —
                    // possibly a fn this walk visited — may create
                    // a bus edge the composition cannot see.
                    let subj = bus_holes
                        .publishers_incomplete
                        .as_deref()
                        .unwrap_or_default();
                    diags.push(Diag::ty(
                        row_span,
                        format!(
                            "claim `{}` cannot be certified: the \
                             publisher set of \"{}\" is not fully \
                             modeled — an unknown publisher may \
                             create a bus edge the walk cannot \
                             see. An unresolvable edge fails \
                             closed",
                            row.name, subj
                        ),
                    ));
                    Verdict::Uncertified
                } else {
                    Verdict::Holds
                }
            }
        };
        if let (Some(graphs), Some(trace), Verdict::Holds) = (&mut slices, trace, &verdict) {
            graphs.insert(row.ordinal, trace.finish(model, &row.law, &roots, absorption, &group_fns, &group_std));
        }
        out.push(Judged {
            ordinal: row.ordinal,
            verdict,
            diags,
            foreign: Vec::new(),
        });
    }
    (pre, out)
}

/// GH #2255: the functions outside the world `row` is judged in. An
/// imported `main locus`'s clause (inline or adopted, reported as
/// `alias::claim`) is judged in its own world, so an interface call it
/// reaches dispatches only over the implementations its seed and the
/// seeds it imports declare; every other row's world is the program's.
fn outside_world(model: &ApplicationModel, row: &hale_model::ClaimRow) -> BTreeSet<FunctionId> {
    if !matches!(row.origin, hale_model::ClaimOrigin::Main | hale_model::ClaimOrigin::Constitution { .. }) {
        return BTreeSet::new();
    }
    let Some((alias, _)) = row.name.split_once("::") else { return BTreeSet::new() };
    model
        .analyses
        .imported_worlds
        .iter()
        .find(|w| w.alias == alias)
        .map(|w| w.outside.iter().copied().collect())
        .unwrap_or_default()
}

/// F.69 (GH #2226): the locus declarations outside the world `row` is
/// judged in, as [`outside_world`] reads the functions.
fn outside_world_loci(model: &ApplicationModel, row: &hale_model::ClaimRow) -> BTreeSet<hale_model::LocusDeclId> {
    if !matches!(row.origin, hale_model::ClaimOrigin::Main | hale_model::ClaimOrigin::Constitution { .. }) {
        return BTreeSet::new();
    }
    let Some((alias, _)) = row.name.split_once("::") else { return BTreeSet::new() };
    model
        .analyses
        .imported_worlds
        .iter()
        .find(|w| w.alias == alias)
        .map(|w| w.outside_loci.iter().copied().collect())
        .unwrap_or_default()
}

/// GH #2256: whose main's bindings a clause is judged with. An imported
/// `main locus`'s clause (inline or adopted, reported as `alias::claim`)
/// is judged in its own world (GH #2217), where its own `bindings`
/// bind; every other row in the closing program's.
fn clause_main(row: &hale_model::ClaimRow) -> Option<&str> {
    if !matches!(row.origin, hale_model::ClaimOrigin::Main | hale_model::ClaimOrigin::Constitution { .. }) {
        return None;
    }
    row.name.split_once("::").map(|(alias, _)| alias)
}

fn dst_display(dst: &SetIr) -> String {
    match dst {
        SetIr::Group(g) => g.name.display.clone(),
        SetIr::EffectCarriers(c) => format!("effects({})", c.name),
    }
}

#[allow(clippy::too_many_arguments)]
fn render_violation_ir(
    row: &hale_model::ClaimRow,
    src_disp: &str,
    dst_disp: &str,
    hit: V,
    parent: &BTreeMap<V, (V, StepIr)>,
    display: &dyn Fn(V) -> String,
    row_span: Span,
    diags: &mut Vec<Diag>,
    model_span: &dyn Fn(ProvenanceId) -> Span,
    e: &hale_model::Entities,
) {
    let mut rev: Vec<(V, Option<&StepIr>)> = Vec::new();
    let mut cur = hit;
    loop {
        match parent.get(&cur) {
            Some((prev, step)) => {
                rev.push((cur, Some(step)));
                cur = *prev;
            }
            None => {
                rev.push((cur, None));
                break;
            }
        }
    }
    rev.reverse();
    let mut path = String::new();
    for (node, incoming) in &rev {
        match incoming {
            None => path.push_str(&format!("`{}`", display(*node))),
            Some(StepIr::Call {
                dispatch: Some((iface, method)),
                ..
            }) => {
                path.push_str(&format!(
                    " -(dispatches {}.{})-> `{}`",
                    iface,
                    method,
                    display(*node)
                ));
            }
            Some(StepIr::Call { .. }) => {
                path.push_str(&format!(" -> `{}`", display(*node)));
            }
            Some(StepIr::Bus { subject, .. }) => {
                path.push_str(&format!(
                    " -(publishes \"{}\")-> `{}`",
                    subject,
                    display(*node)
                ));
            }
        }
    }
    diags.push(Diag::ty(
        row_span,
        format!(
            "claim `{}` violated: `{}` reaches `{}` — witness: {}",
            row.name, src_disp, dst_disp, path,
        ),
    ));
    // Related spans: the crossing edge, gated exactly like the
    // evaluator's `is_bundle_fn` (a crossing out of a stdlib body
    // has no bundle span).
    if let Some((_, Some(step))) = rev.last() {
        match step {
            StepIr::Call {
                provenance,
                dispatch,
                from_stdlib,
            } => {
                if !from_stdlib {
                    if let Some(pid) = provenance {
                        let msg = match dispatch {
                            Some((iface, _)) => format!(
                                "claim `{}`: the boundary into `{}` is \
                                 crossed by this dispatch through `{}`. \
                                 A call on an interface reaches EVERY \
                                 conforming locus, whatever this \
                                 expression happens to construct — so the \
                                 witness names one the claim forbids. \
                                 Narrow the receiver's type, or exclude \
                                 the conformer from the group",
                                row.name, dst_disp, iface
                            ),
                            None => format!(
                                "claim `{}`: the boundary into `{}` is \
                                 crossed by this call",
                                row.name, dst_disp
                            ),
                        };
                        diags.push(Diag::ty(model_span(*pid), msg));
                    }
                }
            }
            StepIr::Bus {
                publish_provenance,
                subscribe_provenance,
                from_stdlib,
                ..
            } => {
                if !from_stdlib {
                    if let Some(pid) = publish_provenance {
                        diags.push(Diag::ty(
                            model_span(*pid),
                            format!(
                                "claim `{}`: the crossing publish \
                                 happens here",
                                row.name
                            ),
                        ));
                    }
                }
                if let Some(spid) = subscribe_provenance {
                    diags.push(Diag::ty(
                        model_span(*spid),
                        format!(
                            "claim `{}`: delivered at this \
                             subscription",
                            row.name
                        ),
                    ));
                }
            }
        }
    }
    // The destination's declaration.
    let V::User(hit_fn_id) = hit else { return };
    let hit_fn = &e.functions[hit_fn_id.index()];
    let (decl_disp, decl_prov) = match hit_fn.name.rsplit_once("::") {
        Some((locus_raw, _)) => {
            match e.loci.iter().find(|l| l.name == locus_raw) {
                Some(l) => (l.display.clone(), Some(l.provenance)),
                None => (hit_fn.display.clone(), None),
            }
        }
        None => (hit_fn.display.clone(), Some(hit_fn.provenance)),
    };
    if let Some(p) = decl_prov {
        let sp = model_span(p);
        if sp != Span::new(0, 0) {
            diags.push(Diag::ty(
                sp,
                format!(
                    "claim `{}`: the forbidden destination `{}` is \
                     declared here",
                    row.name, decl_disp
                ),
            ));
        }
    }
}

/// Judge every `only edges` row of one lowered law table against
/// its model (GH #476 Change 5b). Boundary grants are DIRECT-edge
/// law — no walk: every direct call or bus edge from the source
/// group into the destination group must match a granted line
/// (call edges are never grantable).
pub fn judge_only_edges(
    table: &ClaimIrTable,
    model: &ApplicationModel,
    source_bases: &[u32],
) -> Vec<Judged> {
    let e = &model.entities;
    let r = &model.relations;
    let claim_span = |pid: ProvenanceId| -> Span {
        span_of(&table.provenance, source_bases, pid)
    };
    let model_span = |pid: ProvenanceId| -> Span {
        span_of(&model.provenance, source_bases, pid)
    };
    let fn_disp = |f: FunctionId| e.functions[f.index()].display.clone();
    let v1: BTreeSet<FunctionId> =
        model.summarized_fns().collect();

    // Group projections (fn grain + locus decl grain), evaluator
    // iteration order: FnKey Ord = (locus: None < Some, name) —
    // free fns first, then methods grouped by locus.
    let fnkey_order = |raw: &str| -> (u8, String, String) {
        match raw.rsplit_once("::") {
            Some((l, m)) => (1, l.to_string(), m.to_string()),
            None => (0, String::new(), raw.to_string()),
        }
    };
    let mut by_locus: BTreeMap<u32, Vec<FunctionId>> = BTreeMap::new();
    for mo in &r.member_of {
        by_locus.entry(mo.locus.0).or_default().push(mo.function);
    }
    let group_fns = |g: GroupId| -> Vec<FunctionId> {
        let mut set: BTreeSet<FunctionId> = BTreeSet::new();
        for gm in r.group_members.iter().filter(|gm| gm.group == g) {
            match gm.member {
                EntityRef::LocusDecl(l) => {
                    for f in by_locus.get(&l.0).into_iter().flatten() {
                        if v1.contains(f) {
                            set.insert(*f);
                        }
                    }
                }
                EntityRef::Function(f) => {
                    // Declaration-only free fns are still decls.
                    set.insert(f);
                }
                _ => {}
            }
        }
        // F.69: a difference's excluded functions stay out.
        for f in model.group_excluded_fns(g) {
            set.remove(&f);
        }
        let mut v: Vec<FunctionId> = set.into_iter().collect();
        v.sort_by_key(|f| fnkey_order(&e.functions[f.index()].name));
        v
    };
    let group_loci = |g: GroupId| -> BTreeSet<u32> {
        r.group_members
            .iter()
            .filter(|gm| gm.group == g)
            .filter_map(|gm| match gm.member {
                EntityRef::LocusDecl(l) => Some(l.0),
                _ => None,
            })
            .collect()
    };
    // fn → its locus id.
    let locus_of: BTreeMap<FunctionId, u32> = r
        .member_of
        .iter()
        .map(|mo| (mo.function, mo.locus.0))
        .collect();
    // Per-fn call rows / publish rows by site; holes.
    let mut calls_of: BTreeMap<
        FunctionId,
        Vec<(u32, FunctionId, ProvenanceId)>,
    > = BTreeMap::new();
    for c in &r.calls {
        if matches!(c.dispatch, DispatchKind::ViaStdlib) {
            continue;
        }
        calls_of
            .entry(c.from)
            .or_default()
            .push((c.site, c.to, c.provenance));
    }
    for v in calls_of.values_mut() {
        v.sort_by_key(|(site, to, _)| (*site, *to));
    }
    let mut pubs_of: BTreeMap<
        FunctionId,
        Vec<(u32, u32, Option<u32>, String, ProvenanceId)>,
    > = BTreeMap::new();
    for p in &r.publishes {
        let written = match p.declared_topic {
            Some(t) => e.topics[t.index()].name.clone(),
            None => e.subjects[p.subject.index()].pattern.clone(),
        };
        pubs_of.entry(p.function).or_default().push((
            p.site,
            p.subject.0,
            p.declared_topic.map(|t| t.0),
            written,
            p.provenance,
        ));
    }
    for v in pubs_of.values_mut() {
        v.sort_by_key(|(site, ..)| *site);
    }
    // Keyed by the subscription's CANONICAL spelling — the topic
    // NAME for declared subscriptions, the authored pattern for
    // literal/wildcard ones — exactly the graph keying the
    // evaluator's subscribers_of iterates.
    let mut subs_by_pattern: BTreeMap<
        &str,
        Vec<(FunctionId, ProvenanceId)>,
    > = BTreeMap::new();
    for su in &r.subscribes {
        let key = match su.declared_topic {
            Some(t) => e.topics[t.index()].name.as_str(),
            None => e.subjects[su.subject.index()].pattern.as_str(),
        };
        subs_by_pattern
            .entry(key)
            .or_default()
            .push((su.handler, su.provenance));
    }
    let subs_for = |written: &str| -> Vec<(FunctionId, ProvenanceId)> {
        let mut out = Vec::new();
        for (pattern, subs) in &subs_by_pattern {
            let covers = *pattern == written
                || (pattern.contains("**")
                    && crate::wildcard_match(pattern, written));
            if covers {
                out.extend(subs.iter().cloned());
            }
        }
        out
    };
    // Holes retain their hides-mask; each event space consults the
    // family IT walks (call space → CALLS, publish space →
    // PUBLISHES) and the kind picks wording only. `authored_site`
    // (first occurrence) lets the boundary check interleave holes
    // with known edges as authored — the evaluator walks bodies in
    // source order and refuses at the hole's authored position,
    // BEFORE any later crossing is reported.
    #[derive(Clone)]
    enum FnHole {
        Indirect,
        Untyped { callee: String },
        Computed,
        Other { reason: String },
    }
    let mut holes_of: BTreeMap<
        FunctionId,
        Vec<(hale_model::RelationSet, Option<u32>, FnHole)>,
    > = BTreeMap::new();
    // Non-function holes participate through the shared two-grain
    // BusHoles index (subject patterns + topic names, rounds 4–5).
    let bus_holes = BusHoles::build(model);
    for h in &model.holes {
        match h.at {
            EntityRef::Function(f) => {
                let families = hale_model::RelationSet::CALLS
                    .union(hale_model::RelationSet::PUBLISHES);
                if !h.hides.intersects(families) {
                    continue;
                }
                let hole = match &h.kind {
                    HoleKind::IndirectCall => FnHole::Indirect,
                    HoleKind::UntypedReceiver { callee } => {
                        FnHole::Untyped {
                            callee: callee.clone(),
                        }
                    }
                    HoleKind::ComputedSubject => FnHole::Computed,
                    _ => FnHole::Other {
                        reason: h.reason.clone(),
                    },
                };
                holes_of
                    .entry(f)
                    .or_default()
                    .push((h.hides, h.authored_site, hole));
            }
            _ => {}
        }
    }

    let mut out = Vec::new();
    for row in &table.rows {
        let ClaimIr::OnlyEdges { src, dst, grants } = &row.law else {
            continue;
        };
        let main = clause_main(row);
        let mut diags: Vec<Diag> = Vec::new();
        let row_span = claim_span(row.provenance);
        // Validation (unknown groups) — Invalid without evaluation.
        let group_decl_names: Vec<&str> =
            e.groups.iter().map(|g| g.display.as_str()).collect();
        let mut ok = true;
        for gref in [src, dst] {
            if gref.group.is_none() {
                let mut near: Vec<&&str> = group_decl_names
                    .iter()
                    .filter(|g| {
                        crate::effects::close(g, &gref.name.display)
                    })
                    .collect();
                near.sort();
                let hint = match near.first() {
                    Some(n) => format!(" Did you mean `{}`?", n),
                    None => String::new(),
                };
                diags.push(Diag::ty(
                    claim_span(gref.provenance),
                    format!(
                        "claim `{}` names group `{}`, which is never declared. \
                         Add `group {} = {{ … }};` at the top level.{}",
                        row.name,
                        gref.name.display,
                        gref.name.display,
                        hint
                    ),
                ));
                ok = false;
            }
        }
        // …and unknown GRANT topics. A grant names the reviewable
        // declaration that admits an edge, so a grant naming
        // nothing is an invalid law, not a law with one fewer
        // grant — silently dropping it would evaluate a WEAKER
        // claim than the one written and report its violations as
        // if the author had chosen them. (GH #476 Change 9: the
        // evaluator validated this and the engine did not; the
        // corpus differential could not see it, because the
        // fixture that covers it is a `format!` template the
        // corpus provider skips.)
        let topic_names: Vec<&str> =
            e.topics.iter().map(|t| t.display.as_str()).collect();
        for g in grants {
            if g.topic.topic.is_some() {
                continue;
            }
            let mut near: Vec<&&str> = topic_names
                .iter()
                .filter(|n| {
                    crate::effects::close(n, &g.topic.name.raw)
                })
                .collect();
            near.sort();
            let hint = match near.first() {
                Some(n) => format!(" Did you mean `{}`?", n),
                None => String::new(),
            };
            diags.push(Diag::ty(
                claim_span(g.topic.provenance),
                format!(
                    "claim `{}` names topic `{}`, which is never \
                     declared.{}",
                    row.name, g.topic.name.raw, hint
                ),
            ));
            ok = false;
        }
        if !ok {
            out.push(Judged {
                ordinal: row.ordinal,
                verdict: Verdict::Invalid,
                diags,
                foreign: Vec::new(),
            });
            continue;
        }
        let (src_gid, dst_gid) =
            (src.group.unwrap(), dst.group.unwrap());
        if !domain_is_judgable(table, src)
            || !domain_is_judgable(table, dst)
        {
            out.push(Judged {
                ordinal: row.ordinal,
                verdict: Verdict::Invalid,
                diags,
                foreign: Vec::new(),
            });
            continue;
        }
        // Projection vacuity, source then target.
        let decl_count = |g: GroupId| {
            r.group_members.iter().filter(|gm| gm.group == g).count()
        };
        let src_fns = group_fns(src_gid);
        let dst_fns_v = group_fns(dst_gid);
        let vacuous = |gref: &hale_model::GroupRef,
                           fns: &[FunctionId],
                           which: &str,
                           diags: &mut Vec<Diag>|
         -> bool {
            let gid = gref.group.unwrap();
            if decl_count(gid) == 0 || !fns.is_empty() {
                return false;
            }
            diags.push(Diag::ty(
                claim_span(gref.provenance),
                format!(
                    "claim `{}`: group `{}` projects to no executable {} \
                     vertices — its declarations have no fns, so the claim \
                     proves nothing about them. The fn-grained walk cannot \
                     see pure-data access; name the loci that HOLD the \
                     behavior, or drop the claim",
                    row.name, gref.name.display, which
                ),
            ));
            true
        };
        if vacuous(src, &src_fns, "source", &mut diags)
            || vacuous(dst, &dst_fns_v, "target", &mut diags)
        {
            out.push(Judged {
                ordinal: row.ordinal,
                verdict: Verdict::Invalid,
                diags,
                foreign: Vec::new(),
            });
            continue;
        }
        let dst_fn_set: BTreeSet<FunctionId> =
            dst_fns_v.iter().copied().collect();
        let dst_loci = group_loci(dst_gid);
        // F.69: a difference's excluded functions are out of the
        // destination though their locus stays a member (the locus
        // grain still reads it).
        let dst_excluded = model.group_excluded_fns(dst_gid);
        // The grant set: first-segment topic spellings as written.
        let granted: BTreeSet<&str> = grants
            .iter()
            .map(|g| g.topic.name.raw.as_str())
            .collect();
        let granted_disp = if granted.is_empty() {
            "none".to_string()
        } else {
            granted
                .iter()
                .map(|s| format!("`{}`", s))
                .collect::<Vec<_>>()
                .join(", ")
        };
        let mut verdict = Verdict::Holds;
        let mut bus_unknown: Option<(String, String)> = None;
        let mut reported: BTreeSet<String> = BTreeSet::new();
        'fns: for f in &src_fns {
            // The evaluator walks fs.calls in SOURCE order and
            // refuses at an unfollowable edge's authored position —
            // a crossing AFTER the hole is never reported.
            // Interleave known call rows and call-space holes by
            // authored site (review: ordered event streams).
            enum CallEv<'x> {
                Edge(FunctionId, ProvenanceId),
                Hole(&'x FnHole),
            }
            let mut evs: Vec<(u32, u8, CallEv)> = Vec::new();
            for (site, to, cprov) in
                calls_of.get(f).into_iter().flatten()
            {
                evs.push((*site, 0, CallEv::Edge(*to, *cprov)));
            }
            for (hides, site, h) in
                holes_of.get(f).into_iter().flatten()
            {
                if !hides.intersects(hale_model::RelationSet::CALLS) {
                    continue;
                }
                evs.push((site.unwrap_or(u32::MAX), 1, CallEv::Hole(h)));
            }
            evs.sort_by_key(|(site, tie, _)| (*site, *tie));
            for (_, _, ev) in evs {
                let (to, cprov) = match ev {
                    CallEv::Hole(FnHole::Indirect) => {
                        diags.push(Diag::ty(
                            row_span,
                            format!(
                                "claim `{}` cannot be certified: `{}` \
                                 calls through a function value, \
                                 whose target is not \
                                 knowable statically. An unresolvable \
                                 edge fails closed",
                                row.name,
                                fn_disp(*f)
                            ),
                        ));
                        verdict = Verdict::Uncertified;
                        break 'fns;
                    }
                    CallEv::Hole(FnHole::Untyped { callee }) => {
                        diags.push(Diag::ty(
                            row_span,
                            format!(
                                "claim `{}` cannot be certified: `{}` \
                                 calls `{}` on a receiver the \
                                 compiler cannot type, so the walk \
                                 cannot follow the edge. An \
                                 unresolvable edge fails closed — \
                                 bind the receiver to a typed field \
                                 or local so the call resolves",
                                row.name,
                                fn_disp(*f),
                                callee
                            ),
                        ));
                        verdict = Verdict::Uncertified;
                        break 'fns;
                    }
                    CallEv::Hole(FnHole::Other { reason }) => {
                        diags.push(Diag::ty(
                            row_span,
                            format!(
                                "claim `{}` cannot be certified: `{}` \
                                 — {}. An unresolvable edge fails \
                                 closed",
                                row.name,
                                fn_disp(*f),
                                reason
                            ),
                        ));
                        verdict = Verdict::Uncertified;
                        break 'fns;
                    }
                    CallEv::Hole(FnHole::Computed) => {
                        diags.push(Diag::ty(
                            row_span,
                            format!(
                                "claim `{}` cannot be certified: `{}` \
                                 publishes to a computed subject, which could \
                                 route to any subscriber. An unresolvable \
                                 edge fails closed",
                                row.name,
                                fn_disp(*f)
                            ),
                        ));
                        verdict = Verdict::Uncertified;
                        break 'fns;
                    }
                    CallEv::Edge(to, cprov) => (to, cprov),
                };
                {
                if dst_fn_set.contains(&to) {
                    let key =
                        format!("{}->{}", fn_disp(*f), fn_disp(to));
                    if reported.insert(key) {
                        diags.push(Diag::ty(
                            row_span,
                            format!(
                                "claim `{}` violated: un-granted \
                                 edge `{}` -> `{}` — call edges \
                                 are not grantable; the boundary \
                                 between `{}` and `{}` must be a \
                                 bus edge named in the grant list",
                                row.name,
                                fn_disp(*f),
                                fn_disp(to),
                                src.name.display,
                                dst.name.display
                            ),
                        ));
                        diags.push(Diag::ty(
                            model_span(cprov),
                            format!(
                                "claim `{}`: this call \
                                 crosses the boundary. A \
                                 call cannot be granted — \
                                 route it through a topic \
                                 named in the grant list, or \
                                 move the callee out of `{}`",
                                row.name, dst.name.display
                            ),
                        ));
                        verdict = Verdict::Violated;
                    }
                }
                }
            }
            enum PubEv<'x> {
                Row(u32, Option<u32>, &'x str, ProvenanceId),
                Hole(&'x FnHole),
            }
            let mut pevs: Vec<(u32, u8, PubEv)> = Vec::new();
            for (site, sid, topic, written, pprov) in
                pubs_of.get(f).into_iter().flatten()
            {
                pevs.push((
                    *site,
                    0,
                    PubEv::Row(
                        *sid,
                        *topic,
                        written.as_str(),
                        *pprov,
                    ),
                ));
            }
            for (hides, site, h) in
                holes_of.get(f).into_iter().flatten()
            {
                if !hides
                    .intersects(hale_model::RelationSet::PUBLISHES)
                {
                    continue;
                }
                pevs.push((
                    site.unwrap_or(u32::MAX),
                    1,
                    PubEv::Hole(h),
                ));
            }
            pevs.sort_by_key(|(site, tie, _)| (*site, *tie));
            for (_, _, pev) in pevs {
                let (written, pprov, pwire) = match pev {
                    PubEv::Hole(h) => {
                        let msg = match h {
                            FnHole::Computed => format!(
                                "claim `{}` cannot be certified: `{}` \
                                 publishes to a computed subject, which could \
                                 route to any subscriber. An unresolvable \
                                 edge fails closed",
                                row.name,
                                fn_disp(*f)
                            ),
                            FnHole::Indirect => format!(
                                "claim `{}` cannot be certified: `{}` \
                                 calls through a function value, \
                                 whose target is not \
                                 knowable statically. An unresolvable \
                                 edge fails closed",
                                row.name,
                                fn_disp(*f)
                            ),
                            FnHole::Untyped { callee } => format!(
                                "claim `{}` cannot be certified: `{}` \
                                 calls `{}` on a receiver the \
                                 compiler cannot type, so the walk \
                                 cannot follow the edge. An \
                                 unresolvable edge fails closed — \
                                 bind the receiver to a typed field \
                                 or local so the call resolves",
                                row.name,
                                fn_disp(*f),
                                callee
                            ),
                            FnHole::Other { reason } => format!(
                                "claim `{}` cannot be certified: `{}` \
                                 — {}. An unresolvable edge fails \
                                 closed",
                                row.name,
                                fn_disp(*f),
                                reason
                            ),
                        };
                        diags.push(Diag::ty(row_span, msg));
                        verdict = Verdict::Uncertified;
                        break 'fns;
                    }
                    PubEv::Row(sid, topic, w, p) => {
                        // A set-level subscriber hole has no
                        // authored position relative to the known
                        // rows, so it DEFERS: the known rows below
                        // are still checked — a known ungranted
                        // crossing stays Violated — and the flag
                        // downgrades only a would-be Holds
                        // (round 6). TYPED identities: the topic
                        // id and the wire pattern, never text
                        // collisions.
                        if bus_holes.blocks(
                            hale_model::RelationSet::SUBSCRIBES,
                            topic,
                            Some(
                                e.subjects[sid as usize]
                                    .pattern
                                    .as_str(),
                            ),
                        ) && bus_unknown.is_none()
                        {
                            bus_unknown = Some((
                                fn_disp(*f),
                                w.to_string(),
                            ));
                        }
                        (w, p, e.subjects[sid as usize].pattern.as_str())
                    }
                };
                let pprov = &pprov;
                let written = &written.to_string();
                {
                for (handler, sprov) in subs_for(written) {
                    let Some(hl) = locus_of.get(&handler) else {
                        continue;
                    };
                    if (!dst_loci.contains(hl)
                        && !dst_fn_set.contains(&handler))
                        || dst_excluded.contains(&handler)
                    {
                        continue;
                    }
                    if granted.contains(written.as_str()) {
                        continue;
                    }
                    let handler_fn = &e.functions[handler.index()];
                    let sprov = &sprov;
                    let (sub_locus_disp, sub_handler) =
                        match handler_fn.display.rsplit_once("::") {
                            Some((l, m)) => {
                                (l.to_string(), m.to_string())
                            }
                            None => (
                                String::new(),
                                handler_fn.display.clone(),
                            ),
                        };
                    let key = format!(
                        "{}-({})->{}::{}",
                        fn_disp(*f),
                        written,
                        sub_locus_disp,
                        sub_handler
                    );
                    if reported.insert(key) {
                        diags.push(Diag::ty(
                            row_span,
                            format!(
                                "claim `{}` violated: un-granted edge \
                                 `{}` -(publishes \"{}\")-> `{}::{}`. \
                                 Granted: {}. If this edge is intended, \
                                 name it in the grant list — a grant is \
                                 a reviewable line",
                                row.name,
                                fn_disp(*f),
                                written,
                                sub_locus_disp,
                                sub_handler,
                                granted_disp
                            ),
                        ));
                        diags.push(Diag::ty(
                            model_span(*pprov),
                            format!(
                                "claim `{}`: the un-granted publish \
                                 happens here",
                                row.name
                            ),
                        ));
                        diags.push(Diag::ty(
                            model_span(*sprov),
                            format!(
                                "claim `{}`: received here. Grant this \
                                 edge with `publish {};` if it is \
                                 intended",
                                row.name, written
                            ),
                        ));
                        verdict = Verdict::Violated;
                    }
                }
                // The adapter the wire is bound to takes the publish too,
                // at its `send` (GH #2256): an edge into the destination
                // when the adapter is one of its loci.
                for send in model.analyses.bound_sends_for(pwire, main) {
                    let in_dst = (locus_of.get(&send).is_some_and(|l| dst_loci.contains(l))
                        || dst_fn_set.contains(&send))
                        && !dst_excluded.contains(&send);
                    if !in_dst || granted.contains(written.as_str()) {
                        continue;
                    }
                    let send_disp = fn_disp(send);
                    let key = format!("{}-({})->{}", fn_disp(*f), written, send_disp);
                    if reported.insert(key) {
                        diags.push(Diag::ty(
                            row_span,
                            format!(
                                "claim `{}` violated: un-granted edge \
                                 `{}` -(publishes \"{}\")-> `{}`, the \
                                 adapter the subject is bound to. \
                                 Granted: {}. If this edge is intended, \
                                 name it in the grant list — a grant is \
                                 a reviewable line",
                                row.name,
                                fn_disp(*f),
                                written,
                                send_disp,
                                granted_disp
                            ),
                        ));
                        diags.push(Diag::ty(
                            model_span(*pprov),
                            format!(
                                "claim `{}`: the un-granted publish \
                                 happens here",
                                row.name
                            ),
                        ));
                        diags.push(Diag::ty(
                            model_span(e.functions[send.index()].provenance),
                            format!(
                                "claim `{}`: handed to this `send`. Grant \
                                 this edge with `publish {};` if it is \
                                 intended",
                                row.name, written
                            ),
                        ));
                        verdict = Verdict::Violated;
                    }
                }
                }
            }
        }
        if verdict == Verdict::Holds {
            if let Some((fd, w)) = &bus_unknown {
                diags.push(Diag::ty(
                    row_span,
                    format!(
                        "claim `{}` cannot be certified: `{}` \
                         publishes to \"{}\", whose subscribers \
                         are not fully modeled. An unresolvable \
                         edge fails closed",
                        row.name, fd, w
                    ),
                ));
                verdict = Verdict::Uncertified;
            } else if let Some(subj) =
                &bus_holes.publishers_incomplete
            {
                // Round 8: an unknown PUBLISHER — possibly a src
                // fn — may create an ungranted crossing the known
                // rows cannot show. A known counterexample above
                // still wins.
                diags.push(Diag::ty(
                    row_span,
                    format!(
                        "claim `{}` cannot be certified: the \
                         publisher set of \"{}\" is not fully \
                         modeled — an unknown publisher may create \
                         an ungranted edge. An unresolvable edge \
                         fails closed",
                        row.name, subj
                    ),
                ));
                verdict = Verdict::Uncertified;
            }
        }
        out.push(Judged {
            ordinal: row.ordinal,
            verdict,
            diags,
            foreign: Vec::new(),
        });
    }
    out
}

/// Judge the endpoint/coverage/count family (GH #476 Change 5c):
/// `require publishes/subscribes`, `require sealed`,
/// `require attributed`, `cover`, and `count` rows.
pub fn judge_endpoints(
    table: &ClaimIrTable,
    model: &ApplicationModel,
    source_bases: &[u32],
) -> Vec<Judged> {
    let mut refused_ordinals: BTreeSet<u32> = BTreeSet::new();
    let e = &model.entities;
    let r = &model.relations;
    let claim_span = |pid: ProvenanceId| -> Span {
        span_of(&table.provenance, source_bases, pid)
    };
    let model_span = |pid: ProvenanceId| -> Span {
        span_of(&model.provenance, source_bases, pid)
    };
    // F.69 (GH #2227): the function-grain membership `require listens`
    // charges a listener in a method or a hook against — the one
    // expansion the reachability judgment reads.
    let fn_sets = group_fn_sets(model).fns;
    // Group decl-grain projections.
    let group_loci = |g: GroupId| -> BTreeSet<u32> {
        r.group_members
            .iter()
            .filter(|gm| gm.group == g)
            .filter_map(|gm| match gm.member {
                EntityRef::LocusDecl(l) => Some(l.0),
                _ => None,
            })
            .collect()
    };
    let locus_of: BTreeMap<FunctionId, u32> = r
        .member_of
        .iter()
        .map(|mo| (mo.function, mo.locus.0))
        .collect();
    // Canonical-spelling endpoint maps: publisher loci come from
    // DECLARED ends (`bus { publish T; }` — the graph's publisher
    // rows), subscriber loci from subscription rows.
    let mut publishers_at: BTreeMap<&str, BTreeSet<u32>> =
        BTreeMap::new();
    for dp in &r.declares_publish {
        let key = match dp.declared_topic {
            Some(t) => e.topics[t.index()].name.as_str(),
            None => e.subjects[dp.subject.index()].pattern.as_str(),
        };
        publishers_at.entry(key).or_default().insert(dp.locus.0);
    }
    let mut subscribers_at: BTreeMap<&str, BTreeSet<u32>> =
        BTreeMap::new();
    for su in &r.subscribes {
        let key = match su.declared_topic {
            Some(t) => e.topics[t.index()].name.as_str(),
            None => e.subjects[su.subject.index()].pattern.as_str(),
        };
        if let Some(l) = locus_of.get(&su.handler) {
            subscribers_at.entry(key).or_default().insert(*l);
        }
    }
    // The declared-topic name universe (validation) + seed topics.
    let topic_names: BTreeSet<&str> =
        e.topics.iter().map(|t| t.name.as_str()).collect();
    let mut seed_topics: BTreeMap<&str, Vec<u32>> = BTreeMap::new();
    for di in &r.declared_in {
        if let EntityRef::Topic(t) = di.entity {
            seed_topics
                .entry(e.seeds[di.seed.index()].name.as_str())
                .or_default()
                .push(t.0);
        }
    }
    // AUTHORED user-class carriage — the labels table holds the
    // EXPANDED class set (a composed `effect io = {syscall, block}`
    // labels its atoms), but `require attributed` asks whether the
    // author wrote a user class, composed or atomic
    // (Function.carries_user_class, computed by the evaluator's own
    // fns_carrying_a_user_class).
    let carries_user: BTreeSet<FunctionId> = e
        .functions
        .iter()
        .enumerate()
        .filter(|(_, f)| f.carries_user_class)
        .map(|(i, _)| FunctionId(i as u32))
        .collect();
    let fn_raw = |f: FunctionId| e.functions[f.index()].name.clone();
    let fn_disp =
        |f: FunctionId| e.functions[f.index()].display.clone();
    let fnkey_order = |raw: &str| -> (u8, String, String) {
        match raw.rsplit_once("::") {
            Some((l, m)) => (1, l.to_string(), m.to_string()),
            None => (0, String::new(), raw.to_string()),
        }
    };
    // Relation-aware endpoint holes (review round 4): PUBLISHES,
    // SUBSCRIBES, and CARDINALITY are independently hideable at
    // subject and topic grain, and a relevant hole means the known
    // endpoint rows are a LOWER BOUND, never a proved absence.
    // Monotone cases stay decidable: a known witness still proves
    // an existential, and enough known rows still prove `>=`.
    let bus_holes = BusHoles::build(model);
    let topic_by_name: BTreeMap<&str, u32> = e
        .topics
        .iter()
        .enumerate()
        .map(|(i, t)| (t.name.as_str(), i as u32))
        .collect();
    let endpoint_unknown = |topic_raw: &str, publishers: bool| {
        let fam = if publishers {
            hale_model::RelationSet::PUBLISHES
        } else {
            hale_model::RelationSet::SUBSCRIBES
        };
        let mask = fam.union(hale_model::RelationSet::CARDINALITY);
        // TYPED projection (round 6): the claim names a declared
        // topic — its TopicId matches topic-grain holes, and its
        // WIRE pattern (never its name) is what subject-grain
        // holes cover. A subject hole whose pattern merely equals
        // the topic's NAME is a different wire identity.
        let topic = topic_by_name.get(topic_raw).copied();
        let wire = topic.map(|t| {
            e.subjects[e.topics[t as usize].subject.index()]
                .pattern
                .as_str()
        });
        bus_holes.blocks(mask, topic, wire)
    };

    let mut out = Vec::new();
    for row in &table.rows {
        let mut diags: Vec<Diag> = Vec::new();
        let row_span = claim_span(row.provenance);
        // A domain law selection already refused holds nothing —
        // see `empty_refused_domain`.
        let refused_domain = match &row.law {
            ClaimIr::RequireEndpoint { group, .. }
            | ClaimIr::RequireSealed { group }
            | ClaimIr::RequireListens { group, .. }
            | ClaimIr::RouteCoverage { group, .. }
            | ClaimIr::RequireNoSilentLossGroup { group }
            | ClaimIr::Cover { group, .. } => {
                !domain_is_judgable(table, group)
            }
            _ => false,
        };
        // NB: the refusal does not short-circuit the arm. Its
        // validation diagnostics are the evaluator's and must still
        // be emitted — what a refused domain forbids is a VERDICT,
        // so the arm runs and every verdict it produced is forced
        // after the loop (arms `continue` from several points, so
        // the rewrite cannot live at the bottom of the body).
        if refused_domain {
            refused_ordinals.insert(row.ordinal);
        }
        // Shared validation helpers over ClaimIr refs.
        let group_decl_names: Vec<&str> =
            e.groups.iter().map(|g| g.display.as_str()).collect();
        let check_group = |gref: &hale_model::GroupRef,
                           diags: &mut Vec<Diag>|
         -> bool {
            if gref.group.is_some() {
                return true;
            }
            let mut near: Vec<&&str> = group_decl_names
                .iter()
                .filter(|g| {
                    crate::effects::close(g, &gref.name.display)
                })
                .collect();
            near.sort();
            let hint = match near.first() {
                Some(n) => format!(" Did you mean `{}`?", n),
                None => String::new(),
            };
            diags.push(Diag::ty(
                claim_span(gref.provenance),
                format!(
                    "claim `{}` names group `{}`, which is never declared. \
                     Add `group {} = {{ … }};` at the top level.{}",
                    row.name,
                    gref.name.display,
                    gref.name.display,
                    hint
                ),
            ));
            false
        };
        let check_topic = |t: &hale_model::TopicIrRef,
                           diags: &mut Vec<Diag>|
         -> bool {
            if !t.name.raw.contains("::")
                && topic_names.contains(t.name.raw.as_str())
            {
                return true;
            }
            if t.name.raw.contains("::") {
                diags.push(Diag::ty(
                    claim_span(t.provenance),
                    format!(
                        "claim `{}`: topic reference `{}` does not \
                         resolve — no imported topic matches this \
                         path. Unknown names are errors, never empty \
                         sets",
                        row.name, t.name.display
                    ),
                ));
                return false;
            }
            let mut near: Vec<&&str> = topic_names
                .iter()
                .filter(|n| crate::effects::close(n, &t.name.raw))
                .collect();
            near.sort();
            let hint = match near.first() {
                Some(n) => format!(" Did you mean `{}`?", n),
                None => String::new(),
            };
            diags.push(Diag::ty(
                claim_span(t.provenance),
                format!(
                    "claim `{}` names topic `{}`, which is never \
                     declared.{}",
                    row.name, t.name.raw, hint
                ),
            ));
            false
        };
        match &row.law {
            ClaimIr::RequireEndpoint {
                publishers,
                group,
                topic,
            } => {
                let mut ok = check_group(group, &mut diags);
                ok &= check_topic(topic, &mut diags);
                if !ok {
                    out.push(Judged {
                        ordinal: row.ordinal,
                        verdict: Verdict::Invalid,
                        diags,
                        foreign: Vec::new(),
                    });
                    continue;
                }
                let g_loci = group_loci(group.group.unwrap());
                let ends = if *publishers {
                    publishers_at.get(topic.name.raw.as_str())
                } else {
                    subscribers_at.get(topic.name.raw.as_str())
                };
                let hit = ends.is_some_and(|loci| {
                    loci.iter().any(|l| g_loci.contains(l))
                });
                if hit {
                    // A known witness proves the existential even
                    // when the endpoint set is incomplete.
                    out.push(Judged {
                        ordinal: row.ordinal,
                        verdict: Verdict::Holds,
                        diags,
                        foreign: Vec::new(),
                    });
                    continue;
                }
                if endpoint_unknown(&topic.name.raw, *publishers) {
                    diags.push(Diag::ty(
                        row_span,
                        format!(
                            "claim `{}` cannot be certified: the {} \
                             set of `{}` is not fully modeled — a \
                             member of `{}` may {} it",
                            row.name,
                            if *publishers {
                                "publisher"
                            } else {
                                "subscriber"
                            },
                            topic.name.display,
                            group.name.display,
                            if *publishers {
                                "publish"
                            } else {
                                "subscribe to"
                            }
                        ),
                    ));
                    out.push(Judged {
                        ordinal: row.ordinal,
                        verdict: Verdict::Uncertified,
                        diags,
                        foreign: Vec::new(),
                    });
                    continue;
                }
                diags.push(Diag::ty(
                    row_span,
                    format!(
                        "claim `{}` violated: no member of `{}` {} `{}`",
                        row.name,
                        group.name.display,
                        if *publishers {
                            "publishes"
                        } else {
                            "subscribes"
                        },
                        topic.name.display
                    ),
                ));
                out.push(Judged {
                    ordinal: row.ordinal,
                    verdict: Verdict::Violated,
                    diags,
                    foreign: Vec::new(),
                });
            }
            ClaimIr::RequireSealed { group } => {
                if !check_group(group, &mut diags) {
                    out.push(Judged {
                        ordinal: row.ordinal,
                        verdict: Verdict::Invalid,
                        diags,
                        foreign: Vec::new(),
                    });
                    continue;
                }
                let g_loci = group_loci(group.group.unwrap());
                if g_loci.is_empty() {
                    diags.push(Diag::ty(
                        row_span,
                        format!(
                            "claim `{}`: group `{}` contains no loci, so \
                             `require sealed` would quantify over an empty set and \
                             hold while confining nothing. Sealing is a property of \
                             loci — name a group of them.",
                            row.name, group.name.display
                        ),
                    ));
                    out.push(Judged {
                        ordinal: row.ordinal,
                        verdict: Verdict::Invalid,
                        diags,
                        foreign: Vec::new(),
                    });
                    continue;
                }
                // Raw-sorted, display-rendered — the evaluator lists
                // raw names and demangles the whole message after.
                let mut unsealed: Vec<(String, String)> = g_loci
                    .iter()
                    .map(|l| &e.loci[*l as usize])
                    .filter(|l| !l.sealed)
                    .map(|l| (l.name.clone(), l.display.clone()))
                    .collect();
                unsealed.sort();
                if unsealed.is_empty() {
                    out.push(Judged {
                        ordinal: row.ordinal,
                        verdict: Verdict::Holds,
                        diags,
                        foreign: Vec::new(),
                    });
                    continue;
                }
                let one = unsealed.len() == 1;
                diags.push(Diag::ty(
                    row_span,
                    format!(
                        "claim `{}` violated: {} in `{}` {} not `@sealed`, so {} \
                         state is readable by anything holding {} — {}",
                        row.name,
                        if one { "a locus" } else { "loci" },
                        group.name.display,
                        if one { "is" } else { "are" },
                        if one { "its" } else { "their" },
                        if one { "it" } else { "them" },
                        unsealed
                            .iter()
                            .map(|(_, d)| d.as_str())
                            .collect::<Vec<_>>()
                            .join(", ")
                    ),
                ));
                out.push(Judged {
                    ordinal: row.ordinal,
                    verdict: Verdict::Violated,
                    diags,
                    foreign: Vec::new(),
                });
            }
            // F.69 (GH #2227): every listener a member of the group builds
            // binds a constant address of the class. A known address
            // outside the class is a violation naming the site and the
            // value; an address the checker could not read leaves the
            // claim uncertified, naming the site and why; a known
            // violation outranks an unproven address. A member that
            // listens nowhere satisfies it.
            ClaimIr::RequireListens { group, class } => {
                if !check_group(group, &mut diags) {
                    out.push(Judged {
                        ordinal: row.ordinal,
                        verdict: Verdict::Invalid,
                        diags,
                        foreign: Vec::new(),
                    });
                    continue;
                }
                let gid = group.group.unwrap();
                let g_loci = group_loci(gid);
                let g_fns: &BTreeSet<FunctionId> = fn_sets.get(&gid).unwrap_or(&EMPTY_FNS);
                let owned = |owner: &EntityRef| match owner {
                    EntityRef::Function(f) => g_fns.contains(f),
                    EntityRef::LocusDecl(l) => g_loci.contains(&l.0),
                    _ => false,
                };
                let owner_display = |owner: &EntityRef| match owner {
                    EntityRef::Function(f) => e.functions[f.index()].display.clone(),
                    EntityRef::LocusDecl(l) => e.loci[l.index()].display.clone(),
                    _ => String::new(),
                };
                let class_text = match class {
                    hale_model::ListenClass::Loopback => {
                        "loopback (127.0.0.0/8, ::1, localhost, or a Unix socket path)"
                    }
                };
                let mut outside: Vec<(String, Span)> = Vec::new();
                let mut unknown: Vec<(String, Span)> = Vec::new();
                for site in r.listens.iter().filter(|x| owned(&x.owner)) {
                    let who = owner_display(&site.owner);
                    match &site.address {
                        hale_model::ListenAddress::Unknown(why) => unknown.push((
                            format!(
                                "`{}` builds `{}` with an address that is not constant here: {}",
                                who, site.transport, why
                            ),
                            model_span(site.provenance),
                        )),
                        a if !class.admits(a) => {
                            let shown = match a {
                                hale_model::ListenAddress::Host(h) => h.clone(),
                                hale_model::ListenAddress::Unix(p) => p.clone(),
                                hale_model::ListenAddress::Unknown(_) => unreachable!(),
                            };
                            outside.push((
                                format!("`{}` builds `{}` bound to `{}`", who, site.transport, shown),
                                model_span(site.provenance),
                            ));
                        }
                        _ => {}
                    }
                }
                if !outside.is_empty() {
                    let mut d = Diag::ty(
                        row_span,
                        format!(
                            "claim `{}` violated: {} — not {}",
                            row.name,
                            outside.iter().map(|(m, _)| m.as_str()).collect::<Vec<_>>().join("; "),
                            class_text
                        ),
                    );
                    d.related.extend(outside.iter().map(|(_, sp)| hale_syntax::Related {
                        span: *sp,
                        label: "the listener".to_string(),
                        origin: hale_syntax::SpanOrigin::Seed,
                    }));
                    diags.push(d);
                    out.push(Judged {
                        ordinal: row.ordinal,
                        verdict: Verdict::Violated,
                        diags,
                        foreign: Vec::new(),
                    });
                    continue;
                }
                if !unknown.is_empty() {
                    let mut d = Diag::ty(
                        row_span,
                        format!(
                            "claim `{}` cannot be certified: {}. Write the address as a string \
                             literal or a `const`, or state the configurable address in the law",
                            row.name,
                            unknown.iter().map(|(m, _)| m.as_str()).collect::<Vec<_>>().join("; ")
                        ),
                    );
                    d.related.extend(unknown.iter().map(|(_, sp)| hale_syntax::Related {
                        span: *sp,
                        label: "the listener".to_string(),
                        origin: hale_syntax::SpanOrigin::Seed,
                    }));
                    diags.push(d);
                    out.push(Judged {
                        ordinal: row.ordinal,
                        verdict: Verdict::Uncertified,
                        diags,
                        foreign: Vec::new(),
                    });
                    continue;
                }
                out.push(Judged {
                    ordinal: row.ordinal,
                    verdict: Verdict::Holds,
                    diags,
                    foreign: Vec::new(),
                });
            }
            ClaimIr::RequireAttributed { class } => {
                if crate::claims::attributed_mask(&class.name)
                    .is_none()
                {
                    diags.push(Diag::ty(
                        claim_span(class.provenance),
                        format!(
                            "claim `{}`: `require attributed` takes a \
                             built-in class with countable DIRECT sites — \
                             `syscall`, `block`, `publish`, `time`, \
                             `entropy`, `env`, `alloc`, `secret_use`, `stdio`. `{}` \
                             is not one of those: a user class would be \
                             trivially true, and `ffi` / `spawn` / \
                             `recursion` are structural properties with no \
                             site to attribute.",
                            row.name, class.name
                        ),
                    ));
                    out.push(Judged {
                        ordinal: row.ordinal,
                        verdict: Verdict::Invalid,
                        diags,
                        foreign: Vec::new(),
                    });
                    continue;
                }
                let mut unattributed: Vec<String> = e
                    .functions
                    .iter()
                    .enumerate()
                    .filter(|(_, f)| {
                        f.attribution
                            .iter()
                            .any(|c| *c == class.name)
                    })
                    .filter(|(i, _)| {
                        !carries_user
                            .contains(&FunctionId(*i as u32))
                    })
                    .map(|(_, f)| f.display.clone())
                    .collect();
                if unattributed.is_empty() {
                    // A fn whose EFFECTS the model declares hidden
                    // (an unanalyzed body) may perform the class
                    // without an authored purpose — same unknown as
                    // an opaque call, same fallback (review round
                    // 2: `require attributed` must consult holes,
                    // not only Function.opaque_call).
                    let effects_holed: BTreeSet<FunctionId> = model
                        .holes
                        .iter()
                        .filter(|h| {
                            h.hides.intersects(
                                hale_model::RelationSet::EFFECTS,
                            )
                        })
                        .filter_map(|h| match h.at {
                            EntityRef::Function(f) => Some(f),
                            _ => None,
                        })
                        .collect();
                    let mut opaque: Vec<String> = e
                        .functions
                        .iter()
                        .enumerate()
                        .filter(|(i, f)| {
                            (f.opaque_call
                                || effects_holed.contains(
                                    &FunctionId(*i as u32),
                                ))
                                && !carries_user.contains(
                                    &FunctionId(*i as u32),
                                )
                        })
                        .map(|(_, f)| f.display.clone())
                        .collect();
                    if !opaque.is_empty() {
                        opaque.sort();
                        diags.push(Diag::ty(
                            row_span,
                            format!(
                                "claim `{}` uncertified: {} an indirect or opaque \
                                 call whose target this check cannot resolve, and \
                                 names no purpose of its own — so whether a `{}` \
                                 boundary is crossed there is unknown. Classify \
                                 the caller (`@effects(is: {{...}})`) or bind the \
                                 callee so it resolves: {}",
                                row.name,
                                if opaque.len() == 1 {
                                    "a fn makes"
                                } else {
                                    "fns make"
                                },
                                class.name,
                                opaque.join(", ")
                            ),
                        ));
                        out.push(Judged {
                            ordinal: row.ordinal,
                            verdict: Verdict::Uncertified,
                            diags,
                            foreign: Vec::new(),
                        });
                        continue;
                    }
                    out.push(Judged {
                        ordinal: row.ordinal,
                        verdict: Verdict::Holds,
                        diags,
                        foreign: Vec::new(),
                    });
                    continue;
                }
                unattributed.sort();
                diags.push(Diag::ty(
                    row_span,
                    format!(
                        "claim `{}` violated: {} `{}` with no declared purpose — \
                         classify {} (`@effects(is: {{...}})`) with a user effect \
                         class so the operation is attributable: {}",
                        row.name,
                        if unattributed.len() == 1 {
                            "a fn performs"
                        } else {
                            "fns perform"
                        },
                        class.name,
                        if unattributed.len() == 1 {
                            "it"
                        } else {
                            "them"
                        },
                        unattributed.join(", ")
                    ),
                ));
                out.push(Judged {
                    ordinal: row.ordinal,
                    verdict: Verdict::Violated,
                    diags,
                    foreign: Vec::new(),
                });
            }
            ClaimIr::Cover { seed, group } => {
                let mut ok = check_group(group, &mut diags);
                if !seed_topics.contains_key(seed.name.as_str()) {
                    diags.push(Diag::ty(
                        claim_span(seed.provenance),
                        format!(
                            "claim `{}`: `seed({})` names no import alias \
                             with declared topics — the coverage domain \
                             would be empty, and a universal over an \
                             empty domain holds vacuously",
                            row.name, seed.name
                        ),
                    ));
                    ok = false;
                }
                if !ok {
                    out.push(Judged {
                        ordinal: row.ordinal,
                        verdict: Verdict::Invalid,
                        diags,
                        foreign: Vec::new(),
                    });
                    continue;
                }
                let g_loci = group_loci(group.group.unwrap());
                let mut uncovered: Vec<(String, String)> =
                    Vec::new();
                let mut unknown: Vec<String> = Vec::new();
                let mut tids: Vec<u32> =
                    seed_topics[seed.name.as_str()].clone();
                tids.sort_by_key(|t| {
                    e.topics[*t as usize].name.clone()
                });
                for t in tids {
                    let topic = &e.topics[t as usize];
                    let covered = subscribers_at
                        .get(topic.name.as_str())
                        .is_some_and(|loci| {
                            loci.iter().any(|l| g_loci.contains(l))
                        });
                    if !covered {
                        // An apparently-uncovered topic whose
                        // subscriber set is incomplete cannot prove
                        // the violation (round 4) — but neither can
                        // it prove coverage.
                        if endpoint_unknown(&topic.name, false) {
                            unknown.push(topic.display.clone());
                        } else {
                            uncovered.push((
                                topic.name.clone(),
                                topic.display.clone(),
                            ));
                        }
                    }
                }
                if uncovered.is_empty() && !unknown.is_empty() {
                    diags.push(Diag::ty(
                        row_span,
                        format!(
                            "claim `{}` cannot be certified: the \
                             subscriber set of {} is not fully \
                             modeled, so coverage cannot be decided \
                             from the known rows",
                            row.name,
                            unknown
                                .iter()
                                .map(|d| format!("`{}`", d))
                                .collect::<Vec<_>>()
                                .join(", ")
                        ),
                    ));
                    out.push(Judged {
                        ordinal: row.ordinal,
                        verdict: Verdict::Uncertified,
                        diags,
                        foreign: Vec::new(),
                    });
                    continue;
                }
                if uncovered.is_empty() {
                    out.push(Judged {
                        ordinal: row.ordinal,
                        verdict: Verdict::Holds,
                        diags,
                        foreign: Vec::new(),
                    });
                    continue;
                }
                let list = uncovered
                    .iter()
                    .map(|(_, d)| format!("`{}`", d))
                    .collect::<Vec<_>>()
                    .join(", ");
                diags.push(Diag::ty(
                    row_span,
                    format!(
                        "claim `{}` violated: {} topic(s) declared in seed `{}` \
                         have no subscriber in `{}`: {}",
                        row.name,
                        uncovered.len(),
                        seed.name,
                        group.name.display,
                        list
                    ),
                ));
                out.push(Judged {
                    ordinal: row.ordinal,
                    verdict: Verdict::Violated,
                    diags,
                    foreign: Vec::new(),
                });
            }
            ClaimIr::RouteCoverage {
                topic,
                range,
                group,
            } => {
                let mut ok = check_group(group, &mut diags);
                ok &= check_topic(topic, &mut diags);
                if !ok {
                    out.push(Judged {
                        ordinal: row.ordinal,
                        verdict: Verdict::Invalid,
                        diags,
                        foreign: Vec::new(),
                    });
                    continue;
                }
                let g_loci = group_loci(group.group.unwrap());
                let tix = topic_by_name[topic.name.raw.as_str()];
                let wire = e.subjects[e.topics[tix as usize].subject.index()]
                    .pattern
                    .as_str();
                // Who receives a key is decided by the SUBSCRIBES
                // rows, their instance counts and their key filters:
                // a hole hiding any of them on this topic withdraws
                // the answer.
                let incomplete = bus_holes.blocks(
                    hale_model::RelationSet::SUBSCRIBES
                        .union(hale_model::RelationSet::CARDINALITY)
                        .union(hale_model::RelationSet::KEY_FILTERS),
                    Some(tix),
                    Some(wire),
                );
                let verdict = match crate::route_coverage::judge(
                    model,
                    tix as usize,
                    *range,
                    &g_loci,
                    &group.name.display,
                    incomplete,
                ) {
                    crate::route_coverage::Outcome::Holds => Verdict::Holds,
                    crate::route_coverage::Outcome::Invalid(reason) => {
                        diags.push(Diag::ty(
                            row_span,
                            format!(
                                "claim `{}` is malformed: {}",
                                row.name, reason
                            ),
                        ));
                        Verdict::Invalid
                    }
                    crate::route_coverage::Outcome::Uncertified(reason) => {
                        diags.push(Diag::ty(
                            row_span,
                            format!(
                                "claim `{}` cannot be certified: {}",
                                row.name, reason
                            ),
                        ));
                        Verdict::Uncertified
                    }
                    crate::route_coverage::Outcome::Violated {
                        gaps,
                        overlaps,
                    } => {
                        const SHOWN: usize = 8;
                        let mut lines: Vec<String> = Vec::new();
                        for (kind, items) in
                            [("uncovered", &gaps), ("overlapping", &overlaps)]
                        {
                            for it in items.iter().take(SHOWN) {
                                lines.push(format!("{}: {}", kind, it));
                            }
                            if items.len() > SHOWN {
                                lines.push(format!(
                                    "{}: … and {} more",
                                    kind,
                                    items.len() - SHOWN
                                ));
                            }
                        }
                        diags.push(Diag::ty(
                            row_span,
                            format!(
                                "claim `{}` violated: not every key of `{}` \
                                 reaches exactly one registration of `{}` \
                                 — {}",
                                row.name,
                                topic.name.display,
                                group.name.display,
                                lines.join("; ")
                            ),
                        ));
                        Verdict::Violated
                    }
                };
                out.push(Judged {
                    ordinal: row.ordinal,
                    verdict,
                    diags,
                    foreign: Vec::new(),
                });
            }
            ClaimIr::Count {
                publishers,
                topic,
                cmp,
                n,
            } => {
                if !check_topic(topic, &mut diags) {
                    out.push(Judged {
                        ordinal: row.ordinal,
                        verdict: Verdict::Invalid,
                        diags,
                        foreign: Vec::new(),
                    });
                    continue;
                }
                let ends = if *publishers {
                    publishers_at.get(topic.name.raw.as_str())
                } else {
                    subscribers_at.get(topic.name.raw.as_str())
                };
                let loci: Vec<(String, String)> = ends
                    .map(|set| {
                        let mut v: Vec<(String, String)> = set
                            .iter()
                            .map(|l| {
                                let ld = &e.loci[*l as usize];
                                (ld.name.clone(), ld.display.clone())
                            })
                            .collect();
                        v.sort();
                        v
                    })
                    .unwrap_or_default();
                let actual = loci.len() as u64;
                let unknown =
                    endpoint_unknown(&topic.name.raw, *publishers);
                let holds = match cmp {
                    hale_model::CountCmpIr::Eq => actual == *n,
                    hale_model::CountCmpIr::Le => actual <= *n,
                    hale_model::CountCmpIr::Ge => actual >= *n,
                };
                if unknown {
                    // The known rows are a LOWER BOUND (round 4):
                    // `>=` can still hold from enough known rows,
                    // and a lower bound already over an upper
                    // bound still violates — everything else is
                    // undecidable from an incomplete set.
                    let lower_bound_decides = match cmp {
                        hale_model::CountCmpIr::Ge => actual >= *n,
                        hale_model::CountCmpIr::Le
                        | hale_model::CountCmpIr::Eq => {
                            actual > *n
                        }
                    };
                    if !lower_bound_decides {
                        diags.push(Diag::ty(
                            row_span,
                            format!(
                                "claim `{}` cannot be certified: \
                                 the {} set of `{}` is not fully \
                                 modeled — {} known {} a lower \
                                 bound, not a count",
                                row.name,
                                if *publishers {
                                    "publisher"
                                } else {
                                    "subscriber"
                                },
                                topic.name.display,
                                actual,
                                if actual == 1 { "is" } else { "are" }
                            ),
                        ));
                        out.push(Judged {
                            ordinal: row.ordinal,
                            verdict: Verdict::Uncertified,
                            diags,
                            foreign: Vec::new(),
                        });
                        continue;
                    }
                }
                if holds {
                    out.push(Judged {
                        ordinal: row.ordinal,
                        verdict: Verdict::Holds,
                        diags,
                        foreign: Vec::new(),
                    });
                    continue;
                }
                let who = if loci.is_empty() {
                    String::new()
                } else {
                    format!(
                        " ({})",
                        loci.iter()
                            .map(|(_, d)| format!("`{}`", d))
                            .collect::<Vec<_>>()
                            .join(", ")
                    )
                };
                let cmp_str = match cmp {
                    hale_model::CountCmpIr::Eq => "==",
                    hale_model::CountCmpIr::Le => "<=",
                    hale_model::CountCmpIr::Ge => ">=",
                };
                diags.push(Diag::ty(
                    row_span,
                    format!(
                        "claim `{}` violated: counted {} {}{} of `{}`, claim \
                         requires {} {}",
                        row.name,
                        actual,
                        if *publishers {
                            "publisher(s)"
                        } else {
                            "subscriber(s)"
                        },
                        who,
                        topic.name.display,
                        cmp_str,
                        n
                    ),
                ));
                out.push(Judged {
                    ordinal: row.ordinal,
                    verdict: Verdict::Violated,
                    diags,
                    foreign: Vec::new(),
                });
            }
            ClaimIr::RequireNoSilentLossTopic { .. }
            | ClaimIr::RequireNoSilentLossGroup { .. } => {
                // One predicate over a set of routes: the named
                // topic's, or every route the group's members
                // publish or subscribe.
                let mut ok = true;
                let (routes, scope): (
                    BTreeSet<hale_model::SubjectId>,
                    String,
                ) = match &row.law {
                    ClaimIr::RequireNoSilentLossTopic { topic } => {
                        if !check_topic(topic, &mut diags) {
                            ok = false;
                        }
                        let routes = if ok {
                            let tix = topic_by_name[topic.name.raw.as_str()];
                            [e.topics[tix as usize].subject]
                                .into_iter()
                                .collect()
                        } else {
                            BTreeSet::new()
                        };
                        (routes, format!("route `{}`", topic.name.display))
                    }
                    ClaimIr::RequireNoSilentLossGroup { group } => {
                        if !check_group(group, &mut diags) {
                            ok = false;
                        }
                        let routes = if ok {
                            let gid = group.group.unwrap();
                            let fns: BTreeSet<FunctionId> = r
                                .group_members
                                .iter()
                                .filter(|gm| gm.group == gid)
                                .filter_map(|gm| match gm.member {
                                    EntityRef::Function(f) => Some(f),
                                    _ => None,
                                })
                                .collect();
                            crate::route_loss::group_routes(
                                model,
                                &group_loci(gid),
                                &fns,
                            )
                        } else {
                            BTreeSet::new()
                        };
                        (routes, format!("the routes of `{}`", group.name.display))
                    }
                    _ => unreachable!("matched above"),
                };
                if ok && routes.is_empty() {
                    diags.push(Diag::ty(
                        row_span,
                        format!(
                            "claim `{}`: {} names no route — no member \
                             publishes or subscribes anything, so \
                             `require no_silent_loss` would quantify over \
                             an empty set and hold while checking \
                             nothing. Name a topic, or a group whose \
                             members use the bus.",
                            row.name, scope
                        ),
                    ));
                    ok = false;
                }
                if !ok {
                    out.push(Judged {
                        ordinal: row.ordinal,
                        verdict: Verdict::Invalid,
                        diags,
                        foreign: Vec::new(),
                    });
                    continue;
                }
                let mask = hale_model::RelationSet::SUBSCRIBES
                    .union(hale_model::RelationSet::PUBLISHES)
                    .union(hale_model::RelationSet::DELIVERY);
                let incomplete = |s: hale_model::SubjectId| -> bool {
                    let wire = e.subjects[s.index()].pattern.as_str();
                    let topics: Vec<u32> = e
                        .topics
                        .iter()
                        .enumerate()
                        .filter(|(_, t)| t.subject == s)
                        .map(|(i, _)| i as u32)
                        .collect();
                    // A route may itself be a pattern (a wildcard
                    // endpoint's remainder): a subject hole is
                    // relevant when the two subject SETS meet, which
                    // for a concrete wire is the hole covering it.
                    bus_holes.overlaps(mask, wire)
                        || topics.iter().any(|t| {
                            bus_holes.blocks(mask, Some(*t), None)
                        })
                };
                let verdict = match crate::route_loss::judge(
                    model, &routes, &incomplete,
                ) {
                    crate::route_loss::Outcome::Holds => Verdict::Holds,
                    crate::route_loss::Outcome::Violated(found) => {
                        diags.push(Diag::ty(
                            row_span,
                            format!(
                                "claim `{}` violated: {} configured to \
                                 discard silently — {}",
                                row.name,
                                match scope.strip_prefix("the routes of ") {
                                    Some(g) => format!("a route of {} is", g),
                                    None => format!("{} is", scope),
                                },
                                found
                                    .iter()
                                    .map(|f| f.to_string())
                                    .collect::<Vec<_>>()
                                    .join("; ")
                            ),
                        ));
                        Verdict::Violated
                    }
                    crate::route_loss::Outcome::Uncertified(why) => {
                        diags.push(Diag::ty(
                            row_span,
                            format!(
                                "claim `{}` uncertified: no boundary of \
                                 {} is configured to discard silently, but \
                                 {}",
                                row.name,
                                scope,
                                why.join("; and ")
                            ),
                        ));
                        Verdict::Uncertified
                    }
                };
                out.push(Judged {
                    ordinal: row.ordinal,
                    verdict,
                    diags,
                    foreign: Vec::new(),
                });
            }
            _ => continue,
        }
        let _ = (&fn_raw, &fn_disp, &fnkey_order);
    }
    for j in out.iter_mut() {
        if refused_ordinals.contains(&j.ordinal) {
            j.verdict = Verdict::Invalid;
        }
    }
    out
}

/// Judge the quantitative-bound family (GH #476 Change 5d):
/// `bound C <= N on paths from G` — call-tree SUM of carrier
/// sites, MAX over dispatch alternatives, unbounded on recursion,
/// loop-nested carriers, unfollowable calls, and computed
/// subjects, exactly the evaluator's `site_count`.
pub fn judge_bound(
    table: &ClaimIrTable,
    model: &ApplicationModel,
    source_bases: &[u32],
) -> Vec<Judged> {
    let mut refused_ordinals: BTreeSet<u32> = BTreeSet::new();
    let e = &model.entities;
    let r = &model.relations;
    let claim_span = |pid: ProvenanceId| -> Span {
        span_of(&table.provenance, source_bases, pid)
    };
    let model_span = |pid: ProvenanceId| -> Span {
        span_of(&model.provenance, source_bases, pid)
    };
    // The interiors a count enters: the stdlib absorption, then the
    // program's locus literals (GH #2238, as `forbid reaches` walks them,
    // GH #2220), each a step to what building the locus runs. A literal
    // is no dispatch, so its entry is summed, never joined with a call
    // at its site.
    let builds_from = model.analyses.stdlib_absorption.len();
    let absorption_with_builds: Vec<hale_model::StdlibAbsorption> = model
        .analyses
        .stdlib_absorption
        .iter()
        .chain(&model.analyses.constructions)
        .cloned()
        .collect();
    let absorption = &absorption_with_builds;
    let display = |v: V| -> String {
        match v {
            V::User(f) => e.functions[f.index()].display.clone(),
            V::Interior(a, n) => absorption[a as usize].nodes
                [n as usize]
                .display
                .clone(),
        }
    };
    let v1: BTreeSet<FunctionId> =
        model.summarized_fns().collect();
    let mut by_locus: BTreeMap<u32, Vec<FunctionId>> = BTreeMap::new();
    for mo in &r.member_of {
        by_locus.entry(mo.locus.0).or_default().push(mo.function);
    }
    // The 5a projection: member loci project through the summary
    // universe (v1), but a member FREE fn enters unconditionally —
    // the evaluator's fn_set inserts every named free fn, including
    // declaration-only ones with no summary row (review round 2:
    // bound did not inherit this and rejected such groups as
    // projection-vacuous where the evaluator counts them as zero).
    let group_fns = |g: GroupId| -> BTreeSet<FunctionId> {
        let mut set: BTreeSet<FunctionId> = BTreeSet::new();
        for gm in r.group_members.iter().filter(|gm| gm.group == g) {
            match gm.member {
                EntityRef::LocusDecl(l) => {
                    for f in by_locus.get(&l.0).into_iter().flatten() {
                        if v1.contains(f) {
                            set.insert(*f);
                        }
                    }
                }
                EntityRef::Function(f) => {
                    set.insert(f);
                }
                _ => {}
            }
        }
        // F.69: a difference's excluded functions stay out.
        for f in model.group_excluded_fns(g) {
            set.remove(&f);
        }
        set
    };
    // The evaluator iterates fn sets in FnKey order — free fns
    // (locus: None) BEFORE methods — and stops at the first
    // unbounded root, so seeding order selects the reported reason.
    let fnkey_sorted = |set: &BTreeSet<FunctionId>| -> Vec<FunctionId> {
        let mut vv: Vec<FunctionId> = set.iter().copied().collect();
        vv.sort_by_key(|f| {
            let raw = &e.functions[f.index()].name;
            match raw.rsplit_once("::") {
                Some((l, m)) => (1u8, l.to_string(), m.to_string()),
                None => (0u8, String::new(), raw.clone()),
            }
        });
        vv
    };
    // Adjacency (calls with loop/group, publishes, subscriptions by
    // canonical spelling), and per-fn labels for the carrier test.
    struct CallRow {
        site: u32,
        to: FunctionId,
        in_loop: bool,
        provenance: ProvenanceId,
        /// An alternative of an interface dispatch (GH #2255).
        dispatch: bool,
    }
    let mut calls_of: BTreeMap<FunctionId, Vec<CallRow>> =
        BTreeMap::new();
    for c in &r.calls {
        if matches!(c.dispatch, DispatchKind::ViaStdlib) {
            continue;
        }
        calls_of.entry(c.from).or_default().push(CallRow {
            site: c.site,
            to: c.to,
            in_loop: c.in_loop,
            provenance: c.provenance,
            dispatch: matches!(c.dispatch, DispatchKind::Interface { .. }),
        });
    }
    for v in calls_of.values_mut() {
        v.sort_by_key(|cr| (cr.site, cr.to));
    }
    let mut absorb_of: BTreeMap<FunctionId, Vec<(u32, u32)>> =
        BTreeMap::new();
    // (from fn, publish site) → delivery entries: the program's publish
    // reaching a stdlib subscriber it builds.
    let mut deliveries_of: BTreeMap<(FunctionId, u32), Vec<u32>> =
        BTreeMap::new();
    for (ai, a) in absorption.iter().enumerate() {
        if a.entry_bus.is_some() {
            deliveries_of.entry((a.from, a.site)).or_default().push(ai as u32);
            continue;
        }
        absorb_of
            .entry(a.from)
            .or_default()
            .push((a.site, ai as u32));
    }
    let mut pubs_of: BTreeMap<
        FunctionId,
        Vec<(u32, String, bool, ProvenanceId, Option<u32>, u32)>,
    > = BTreeMap::new();
    for p in &r.publishes {
        let written = match p.declared_topic {
            Some(t) => e.topics[t.index()].name.clone(),
            None => e.subjects[p.subject.index()].pattern.clone(),
        };
        pubs_of.entry(p.function).or_default().push((
            p.site,
            written,
            p.in_loop,
            p.provenance,
            p.declared_topic.map(|t| t.0),
            p.subject.0,
        ));
    }
    for v in pubs_of.values_mut() {
        v.sort_by_key(|(site, ..)| *site);
    }
    let mut subs_by_pattern: BTreeMap<&str, Vec<FunctionId>> =
        BTreeMap::new();
    for su in &r.subscribes {
        let key = match su.declared_topic {
            Some(t) => e.topics[t.index()].name.as_str(),
            None => e.subjects[su.subject.index()].pattern.as_str(),
        };
        subs_by_pattern.entry(key).or_default().push(su.handler);
    }
    let subs_for = |written: &str| -> Vec<FunctionId> {
        let mut out = Vec::new();
        for (pattern, subs) in &subs_by_pattern {
            let covers = *pattern == written
                || (pattern.contains("**")
                    && crate::wildcard_match(pattern, written));
            if covers {
                out.extend(subs.iter().copied());
            }
        }
        out
    };
    let mut labels_of: BTreeMap<FunctionId, Vec<&str>> =
        BTreeMap::new();
    for l in &model.labels {
        if let EntityRef::Function(f) = l.at {
            labels_of.entry(f).or_default().push(l.label.as_str());
        }
    }
    // Holes trigger by relation family and carry their authored
    // site, so the count walk consumes them at the evaluator's
    // source position (an unfollowable edge AFTER a recursive call
    // classifies as the cycle, not the hole).
    #[derive(Clone)]
    enum FnHole {
        Unfollowable(Option<u32>, ProvenanceId),
        Computed(Option<u32>, ProvenanceId),
    }
    let mut holes_of: BTreeMap<FunctionId, Vec<FnHole>> =
        BTreeMap::new();
    // Carrier counting needs EFFECTS beside the traversal families
    // (review round 3): a fn whose EFFECTS rows are hidden has an
    // UNKNOWN own-count — counting zero and certifying the bound
    // would fail open. Bus traversal likewise needs subject-grain
    // SUBSCRIBES: a hole at Subject(S) means fan-out through S is
    // not fully modeled.
    let mut effects_holed: BTreeSet<FunctionId> = BTreeSet::new();
    let bus_holes = BusHoles::build(model);
    for h in &model.holes {
        match h.at {
            EntityRef::Function(f) => {
                if h.hides
                    .intersects(hale_model::RelationSet::EFFECTS)
                {
                    effects_holed.insert(f);
                }
                let families = hale_model::RelationSet::CALLS
                    .union(hale_model::RelationSet::PUBLISHES);
                if !h.hides.intersects(families) {
                    continue;
                }
                let hole = match &h.kind {
                    HoleKind::ComputedSubject => FnHole::Computed(
                        h.authored_site,
                        h.provenance,
                    ),
                    _ => FnHole::Unfollowable(
                        h.authored_site,
                        h.provenance,
                    ),
                };
                holes_of.entry(f).or_default().push(hole);
            }
            _ => {}
        }
    }
    let class_atoms = |name: &str| -> BTreeSet<String> {
        match e.effect_classes.iter().find(|c| c.name == name) {
            Some(c) => match &c.definition {
                hale_model::EffectClassDefinition::Composed {
                    atoms,
                } => atoms.iter().cloned().collect(),
                hale_model::EffectClassDefinition::Atomic => {
                    [name.to_string()].into_iter().collect()
                }
                hale_model::EffectClassDefinition::InvalidCycle => {
                    BTreeSet::new()
                }
            },
            None => [name.to_string()].into_iter().collect(),
        }
    };

    #[derive(Clone)]
    enum UnboundedIr {
        Cycle(V),
        LoopCarrier { at: V, prov: Option<ProvenanceId> },
        Unfollowable { at: V, prov: Option<ProvenanceId> },
        ComputedSubject { at: V, prov: Option<ProvenanceId> },
        StepCeiling,
    }

    /// Why a count is a LOWER BOUND rather than exact (review
    /// round 5): unknowns no longer abort the walk — the known
    /// contribution is still counted (a known count already over
    /// the limit proves the violation regardless of what is
    /// hidden), and the flag downgrades a would-be Holds to
    /// Uncertified.
    #[derive(Clone)]
    enum UnknownCause {
        Effects { at: V },
        Subscribers { at: V, subject: String },
        Publishers { subject: String },
    }

    let mut out = Vec::new();
    for row in &table.rows {
        let ClaimIr::Bound { class, limit, from } = &row.law else {
            continue;
        };
        let mut diags: Vec<Diag> = Vec::new();
        let row_span = claim_span(row.provenance);
        // As in the endpoint family: the arm still runs and still
        // reports, and only the verdict is refused.
        if !domain_is_judgable(table, from) {
            refused_ordinals.insert(row.ordinal);
        }
        // ---- validation: group + class rules ----
        let group_decl_names: Vec<&str> =
            e.groups.iter().map(|g| g.display.as_str()).collect();
        let mut ok = true;
        if from.group.is_none() {
            let mut near: Vec<&&str> = group_decl_names
                .iter()
                .filter(|g| {
                    crate::effects::close(g, &from.name.display)
                })
                .collect();
            near.sort();
            let hint = match near.first() {
                Some(n) => format!(" Did you mean `{}`?", n),
                None => String::new(),
            };
            diags.push(Diag::ty(
                claim_span(from.provenance),
                format!(
                    "claim `{}` names group `{}`, which is never declared. \
                     Add `group {} = {{ … }};` at the top level.{}",
                    row.name,
                    from.name.display,
                    from.name.display,
                    hint
                ),
            ));
            ok = false;
        }
        if class.builtin && class.name != "secret_use" {
            diags.push(Diag::ty(
                claim_span(class.provenance),
                format!(
                    "claim `{}`: `bound` takes a user-declared \
                     effect class (or `secret_use`) — the counted \
                     built-ins keep their `@budget` spellings \
                     (`publish`, `block_points`, `alloc_per_call`), \
                     and a second way to write one contract is \
                     what this rejects",
                    row.name
                ),
            ));
            ok = false;
        } else if class.class.is_some_and(|id| {
            matches!(
                e.effect_classes[id.index()].definition,
                hale_model::EffectClassDefinition::InvalidCycle
            )
        }) {
            // A cyclic definition resolves to no effect — a bound
            // over it would hold by counting zero. Invalid BEFORE
            // evaluation, same rule as 5a (review round 2).
            diags.push(Diag::ty(
                claim_span(class.provenance),
                format!(
                    "claim `{}`: effect class `{}` is defined in \
                     terms of itself. A cyclic definition resolves \
                     to no effect at all, so every contract naming \
                     it would hold vacuously.",
                    row.name, class.name
                ),
            ));
            ok = false;
        } else if !class.builtin
            && class.class.map_or(true, |id| {
                !e.effect_classes[id.index()].declared
            })
        {
            let mut near: Vec<&String> = e
                .effect_classes
                .iter()
                .filter(|ec| ec.declared)
                .map(|ec| &ec.name)
                .filter(|n| crate::effects::close(n, &class.name))
                .collect();
            near.sort();
            let hint = match near.first() {
                Some(n) => format!(" Did you mean `{}`?", n),
                None => String::new(),
            };
            diags.push(Diag::ty(
                claim_span(class.provenance),
                format!(
                    "claim `{}` names effect class `{}`, which is never \
                     declared. Add `effect {};` at the top level.{}",
                    row.name, class.name, class.name, hint
                ),
            ));
            ok = false;
        }
        if !ok {
            out.push(Judged {
                ordinal: row.ordinal,
                verdict: Verdict::Invalid,
                diags,
                foreign: Vec::new(),
            });
            continue;
        }
        let gid = from.group.unwrap();
        let fns = group_fns(gid);
        let decl_count = r
            .group_members
            .iter()
            .filter(|gm| gm.group == gid)
            .count();
        if decl_count > 0 && fns.is_empty() {
            diags.push(Diag::ty(
                claim_span(from.provenance),
                format!(
                    "claim `{}`: group `{}` projects to no executable {} \
                     vertices — its declarations have no fns, so the claim \
                     proves nothing about them. The fn-grained walk cannot \
                     see pure-data access; name the loci that HOLD the \
                     behavior, or drop the claim",
                    row.name, from.name.display, "source"
                ),
            ));
            out.push(Judged {
                ordinal: row.ordinal,
                verdict: Verdict::Invalid,
                diags,
                foreign: Vec::new(),
            });
            continue;
        }
        let atoms = class_atoms(&class.name);
        let own_count = |v: V| -> u64 {
            let carried = match v {
                V::User(f) => labels_of
                    .get(&f)
                    .is_some_and(|ls| {
                        ls.iter().any(|l| atoms.contains(*l))
                    }),
                V::Interior(a, n) => absorption[a as usize].nodes
                    [n as usize]
                    .carries
                    .iter()
                    .any(|l| atoms.contains(l)),
            };
            if carried {
                1
            } else {
                0
            }
        };
        // ---- the DFS (the evaluator's site_count, over V) ----
        struct Ctx<'x> {
            /// The vertices a back edge reached during the walk below
            /// them: each is decided when its own walk ends.
            recursed: std::cell::RefCell<BTreeSet<V>>,
            calls_of: &'x BTreeMap<FunctionId, Vec<CallRow>>,
            absorb_of: &'x BTreeMap<FunctionId, Vec<(u32, u32)>>,
            deliveries_of: &'x BTreeMap<(FunctionId, u32), Vec<u32>>,
            pubs_of: &'x BTreeMap<
                FunctionId,
                Vec<(
                    u32,
                    String,
                    bool,
                    ProvenanceId,
                    Option<u32>,
                    u32,
                )>,
            >,
            holes_of: &'x BTreeMap<FunctionId, Vec<FnHole>>,
            absorption: &'x [hale_model::StdlibAbsorption],
            /// The first construction entry's index in `absorption`.
            builds_from: u32,
            effects_holed: &'x BTreeSet<FunctionId>,
            bus_holes: &'x BusHoles,
            subjects: &'x [hale_model::Subject],
            topics: &'x [hale_model::Topic],
            /// GH #2255: the functions outside the row's world, which a
            /// dispatch it counts through never reaches.
            outside: &'x BTreeSet<FunctionId>,
            /// GH #2256: the bound adapters' `send`s, in the clause's world.
            bound_sends: &'x [&'x hale_model::BoundSend],
        }
        impl<'x> Ctx<'x> {
            fn wire_of(&self, sid: u32) -> String {
                self.subjects[sid as usize].pattern.clone()
            }
            fn wire_of_topic_or(
                &self,
                t: Option<hale_model::TopicId>,
                text: &str,
            ) -> String {
                match t {
                    Some(t) => self.subjects[self.topics
                        [t.index()]
                    .subject
                    .index()]
                    .pattern
                    .clone(),
                    None => text.to_string(),
                }
            }
        }
        fn site_count_ir(
            v: V,
            cx: &Ctx,
            own: &dyn Fn(V) -> u64,
            subs_for: &dyn Fn(&str) -> Vec<FunctionId>,
            stack: &mut Vec<V>,
            memo: &mut BTreeMap<V, (u64, Vec<V>)>,
            steps: &mut u32,
            unknown: &mut Option<UnknownCause>,
        ) -> Result<(u64, Vec<V>), UnboundedIr> {
            if let Some(hit) = memo.get(&v) {
                return Ok(hit.clone());
            }
            // A recursion repeats what its head's subtree carries: the
            // back edge counts nothing for now, and the head is refused
            // when its walk ends carrying a site. One that carries none
            // repeats zero, a sum that stays zero (L5: the api runtime's
            // `Router::handle` recursion under a bound on a class it
            // never reaches).
            if stack.contains(&v) {
                cx.recursed.borrow_mut().insert(v);
                return Ok((0, Vec::new()));
            }
            *steps += 1;
            if *steps > crate::callgraph::MAX_STEPS {
                return Err(UnboundedIr::StepCeiling);
            }
            if let V::User(f) = v {
                if cx.effects_holed.contains(&f) {
                    // Hidden carrier facts: the KNOWN labels still
                    // count (a lower bound already over the limit
                    // proves the violation), and the flag keeps a
                    // would-be Holds honest (review round 5).
                    if unknown.is_none() {
                        *unknown =
                            Some(UnknownCause::Effects { at: v });
                    }
                }
            }
            let own_n = own(v);
            stack.push(v);
            let mut total: u64 = 0;
            let mut best_child: (u64, Vec<V>) = (0, Vec::new());
            let mut group_best: BTreeMap<u32, (u64, Vec<V>)> =
                BTreeMap::new();
            let mut unbounded: Option<UnboundedIr> = None;
            // Successor events for either vertex kind, in the
            // evaluator's order: calls (with holes as unfollowable),
            // then publishes.
            enum Ev {
                Call {
                    to: V,
                    in_loop: bool,
                    group: Option<u32>,
                    prov: Option<ProvenanceId>,
                },
                Unfollowable(Option<ProvenanceId>),
                Publish {
                    subject: String,
                    in_loop: bool,
                    prov: Option<ProvenanceId>,
                    /// TYPED identity for hole coverage (round 6):
                    /// the declared topic id and the wire pattern.
                    topic: Option<u32>,
                    wire: String,
                },
                Computed(Option<ProvenanceId>),
                Truncated,
            }
            let mut evs: Vec<Ev> = Vec::new();
            match v {
                V::User(f) => {
                    let direct = cx
                        .calls_of
                        .get(&f)
                        .map(|x| x.as_slice())
                        .unwrap_or(&[]);
                    let absorbed = cx
                        .absorb_of
                        .get(&f)
                        .map(|x| x.as_slice())
                        .unwrap_or(&[]);
                    let holes = cx
                        .holes_of
                        .get(&f)
                        .map(|x| x.as_slice())
                        .unwrap_or(&[]);
                    let mut items: Vec<(u32, u8, usize)> = Vec::new();
                    for (i, cr) in direct.iter().enumerate() {
                        items.push((cr.site, 0, i));
                    }
                    for (i, (site, _)) in
                        absorbed.iter().enumerate()
                    {
                        items.push((*site, 1, i));
                    }
                    // Call-space holes interleave at their authored
                    // sites (kind 2).
                    for (i, h) in holes.iter().enumerate() {
                        if let FnHole::Unfollowable(site, _) = h {
                            items.push((
                                site.unwrap_or(u32::MAX),
                                2,
                                i,
                            ));
                        }
                    }
                    items.sort();
                    for (site, kind, i) in items {
                        if kind == 2 {
                            if let FnHole::Unfollowable(_, p) =
                                &holes[i]
                            {
                                evs.push(Ev::Unfollowable(Some(
                                    *p,
                                )));
                            }
                        } else if kind == 0 {
                            let cr = &direct[i];
                            if cr.dispatch && cx.outside.contains(&cr.to) {
                                continue;
                            }
                            evs.push(Ev::Call {
                                to: V::User(cr.to),
                                in_loop: cr.in_loop,
                                group: Some(site),
                                prov: Some(cr.provenance),
                            });
                        } else {
                            let (_, ai) = absorbed[i];
                            let a = &cx.absorption[ai as usize];
                            // The REAL entry edge: its loop nesting
                            // and span come from the authored call
                            // (review: looped stdlib entries).
                            // The alternatives of ONE authored
                            // dispatch share the LOCAL site as
                            // their group, whether the target is a
                            // user fn or an absorption entry —
                            // entry_group is summary-global and
                            // would split the dispatch in two,
                            // summing what must max (review
                            // round 2).
                            evs.push(Ev::Call {
                                to: V::Interior(ai, 0),
                                in_loop: a.entry_in_loop,
                                group: (ai < cx.builds_from).then_some(site),
                                prov: Some(a.entry_provenance),
                            });
                        }
                    }
                    let pubs = cx
                        .pubs_of
                        .get(&f)
                        .map(|x| x.as_slice())
                        .unwrap_or(&[]);
                    let mut pitems: Vec<(u32, u8, usize)> =
                        Vec::new();
                    for (i, (site, ..)) in pubs.iter().enumerate() {
                        pitems.push((*site, 0, i));
                    }
                    for (i, h) in holes.iter().enumerate() {
                        if let FnHole::Computed(site, _) = h {
                            pitems.push((
                                site.unwrap_or(u32::MAX),
                                1,
                                i,
                            ));
                        }
                    }
                    pitems.sort();
                    for (_, kind, i) in pitems {
                        if kind == 1 {
                            if let FnHole::Computed(_, p) = &holes[i]
                            {
                                evs.push(Ev::Computed(Some(*p)));
                            }
                        } else {
                            let (
                                _,
                                written,
                                in_loop,
                                pprov,
                                topic,
                                sid,
                            ) = &pubs[i];
                            evs.push(Ev::Publish {
                                subject: written.clone(),
                                in_loop: *in_loop,
                                prov: Some(*pprov),
                                topic: *topic,
                                wire: cx.wire_of(*sid),
                            });
                            // Each stdlib subscriber the program builds
                            // takes the publish: its handler's sites
                            // count like a callee's.
                            let psite = pubs[i].0;
                            for ai in cx
                                .deliveries_of
                                .get(&(f, psite))
                                .into_iter()
                                .flatten()
                            {
                                evs.push(Ev::Call {
                                    to: V::Interior(*ai, 0),
                                    in_loop: *in_loop,
                                    group: None,
                                    prov: Some(*pprov),
                                });
                            }
                        }
                    }
                }
                V::Interior(ai, ni) => {
                    let node = &cx.absorption[ai as usize].nodes
                        [ni as usize];
                    for ev in &node.events {
                        match ev {
                            AbsorbedEvent::Call {
                                target,
                                in_loop,
                                group,
                                ..
                            } => {
                                let to = match target {
                                    AbsorbedTarget::Interior(n2) => {
                                        V::Interior(ai, *n2)
                                    }
                                    AbsorbedTarget::User(f2) => {
                                        // A build's step to another
                                        // seed's `accept` (GH #2255).
                                        if ai >= cx.builds_from && cx.outside.contains(f2) {
                                            continue;
                                        }
                                        V::User(*f2)
                                    }
                                };
                                evs.push(Ev::Call {
                                    to,
                                    in_loop: *in_loop,
                                    group: *group,
                                    prov: None,
                                });
                            }
                            AbsorbedEvent::CallHole(_) => {
                                evs.push(Ev::Unfollowable(None))
                            }
                            AbsorbedEvent::Publish {
                                subject,
                                in_loop,
                                declared_topic,
                            } => evs.push(Ev::Publish {
                                subject: subject.clone(),
                                in_loop: *in_loop,
                                prov: None,
                                topic: declared_topic.map(|t| t.0),
                                wire: cx.wire_of_topic_or(
                                    *declared_topic,
                                    subject,
                                ),
                            }),
                            AbsorbedEvent::PublishHole { .. } => {
                                evs.push(Ev::Computed(None))
                            }
                            // A delivery to a stdlib subscriber: its
                            // handler's sites count like a callee's.
                            AbsorbedEvent::Deliver {
                                target, in_loop, ..
                            } => evs.push(Ev::Call {
                                to: V::Interior(ai, *target),
                                in_loop: *in_loop,
                                group: None,
                                prov: None,
                            }),
                            AbsorbedEvent::Truncated => {
                                evs.push(Ev::Truncated)
                            }
                        }
                    }
                }
            }
            for ev in evs {
                match ev {
                    Ev::Unfollowable(p) => {
                        unbounded = Some(UnboundedIr::Unfollowable {
                            at: v,
                            prov: p,
                        });
                        break;
                    }
                    Ev::Computed(p) => {
                        unbounded =
                            Some(UnboundedIr::ComputedSubject {
                                at: v,
                                prov: p,
                            });
                        break;
                    }
                    Ev::Truncated => {
                        unbounded = Some(UnboundedIr::StepCeiling);
                        break;
                    }
                    Ev::Call {
                        to,
                        in_loop,
                        group,
                        prov,
                    } => {
                        match site_count_ir(
                            to, cx, own, subs_for, stack, memo,
                            steps, unknown,
                        ) {
                            Err(u) => {
                                unbounded = Some(u);
                                break;
                            }
                            Ok((w, p)) => {
                                if in_loop && w > 0 {
                                    unbounded = Some(
                                        UnboundedIr::LoopCarrier {
                                            at: v,
                                            prov,
                                        },
                                    );
                                    break;
                                }
                                match group {
                                    Some(g) => {
                                        let eb = group_best
                                            .entry(g)
                                            .or_insert((
                                                0,
                                                Vec::new(),
                                            ));
                                        if w > eb.0 {
                                            *eb = (w, p);
                                        }
                                    }
                                    None => {
                                        total = total
                                            .saturating_add(w);
                                        if w > best_child.0 {
                                            best_child = (w, p);
                                        }
                                    }
                                }
                            }
                        }
                    }
                    Ev::Publish {
                        subject,
                        in_loop,
                        prov,
                        topic,
                        wire,
                    } => {
                        if cx.bus_holes.blocks(
                            hale_model::RelationSet::SUBSCRIBES,
                            topic,
                            Some(wire.as_str()),
                        ) && unknown.is_none()
                        {
                            // Known handlers still count below —
                            // the incomplete set only forbids
                            // certifying a Holds (round 5).
                            *unknown =
                                Some(UnknownCause::Subscribers {
                                    at: v,
                                    subject: subject.clone(),
                                });
                        }
                        let _ = &prov;
                        // The adapter the wire is bound to takes the
                        // publish too, at its `send` (GH #2256).
                        let bound = cx
                            .bound_sends
                            .iter()
                            .filter(|b| b.takes(&wire))
                            .map(|b| b.send);
                        let takers: Vec<FunctionId> = subs_for(&subject).into_iter().chain(bound).collect();
                        for handler in takers {
                            match site_count_ir(
                                V::User(handler),
                                cx,
                                own,
                                subs_for,
                                stack,
                                memo,
                                steps,
                                unknown,
                            ) {
                                Err(u) => {
                                    unbounded = Some(u);
                                    break;
                                }
                                Ok((w, p)) => {
                                    if in_loop && w > 0 {
                                        unbounded = Some(
                                            UnboundedIr::LoopCarrier {
                                                at: v,
                                                prov,
                                            },
                                        );
                                        break;
                                    }
                                    total =
                                        total.saturating_add(w);
                                    if w > best_child.0 {
                                        best_child = (w, p);
                                    }
                                }
                            }
                        }
                        if unbounded.is_some() {
                            break;
                        }
                    }
                }
            }
            if unbounded.is_none() {
                for (w, p) in group_best.into_values() {
                    total = total.saturating_add(w);
                    if w > best_child.0 {
                        best_child = (w, p);
                    }
                }
            }
            stack.pop();
            let recursed = cx.recursed.borrow_mut().remove(&v);
            if let Some(u) = unbounded {
                return Err(u);
            }
            if recursed && own_n.saturating_add(total) > 0 {
                return Err(UnboundedIr::Cycle(v));
            }
            let mut path = vec![v];
            path.extend(best_child.1);
            let res = (own_n + total, path);
            memo.insert(v, res.clone());
            Ok(res)
        }
        let outside = outside_world(model, row);
        let main = clause_main(row);
        let bound_here: Vec<&hale_model::BoundSend> =
            model.analyses.bound_sends.iter().filter(|b| b.main.as_deref() == main).collect();
        let cx = Ctx {
            recursed: std::cell::RefCell::new(BTreeSet::new()),
            outside: &outside,
            calls_of: &calls_of,
            absorb_of: &absorb_of,
            deliveries_of: &deliveries_of,
            pubs_of: &pubs_of,
            holes_of: &holes_of,
            absorption,
            builds_from: builds_from as u32,
            effects_holed: &effects_holed,
            bus_holes: &bus_holes,
            subjects: &e.subjects,
            topics: &e.topics,
            bound_sends: &bound_here,
        };
        let mut worst: (u64, Vec<V>) = (0, Vec::new());
        let mut why: Option<UnboundedIr> = None;
        // Round 8: an incomplete PUBLISHER set anywhere on the bus
        // means the count's fan-out may be missing edges — the
        // known lower bound still decides a violation; a would-be
        // Holds downgrades.
        let mut unknown_cause: Option<UnknownCause> = bus_holes
            .publishers_incomplete
            .as_ref()
            .map(|s| UnknownCause::Publishers {
                subject: s.clone(),
            });
        for root in &fnkey_sorted(&fns) {
            let mut stack = Vec::new();
            let mut memo: BTreeMap<V, (u64, Vec<V>)> = BTreeMap::new();
            let mut steps = 0u32;
            match site_count_ir(
                V::User(*root),
                &cx,
                &own_count,
                &subs_for,
                &mut stack,
                &mut memo,
                &mut steps,
                &mut unknown_cause,
            ) {
                Err(u) => {
                    why = Some(u);
                    break;
                }
                Ok((w, p)) => {
                    if w > worst.0 {
                        worst = (w, p);
                    }
                }
            }
        }
        if let Some(u) = why {
            let why_str = match &u {
                UnboundedIr::Cycle(k) => format!(
                    "`{}` is reachable from itself, so the count repeats \
                     per recursion",
                    display(*k)
                ),
                UnboundedIr::LoopCarrier { at, .. } => format!(
                    "a carrier is reached from inside a loop in `{}`, so \
                     it repeats per iteration",
                    display(*at)
                ),
                UnboundedIr::Unfollowable { at, .. } => format!(
                    "`{}` makes a call the walk cannot follow, so the \
                     contribution beyond it is unknown",
                    display(*at)
                ),
                UnboundedIr::ComputedSubject { at, .. } => format!(
                    "`{}` publishes to a computed subject, which could \
                     route to any subscriber",
                    display(*at)
                ),
                UnboundedIr::StepCeiling => {
                    "the walk hit its step ceiling before settling"
                        .into()
                }
            };
            diags.push(Diag::ty(
                row_span,
                format!(
                    "claim `{}` violated: paths from `{}` carry an \
                     unbounded number of `{}` sites (limit {}) — {}",
                    row.name,
                    from.name.display,
                    class.name,
                    limit,
                    why_str
                ),
            ));
            let site = match &u {
                UnboundedIr::LoopCarrier { at, prov } => prov
                    .map(|p| {
                        (*at, p, "this is the loop-nested carrier")
                    }),
                UnboundedIr::Unfollowable { at, prov } => {
                    prov.map(|p| {
                        (
                            *at,
                            p,
                            "this is the call the walk cannot follow",
                        )
                    })
                }
                UnboundedIr::ComputedSubject { at, prov } => prov
                    .map(|p| {
                        (
                            *at,
                            p,
                            "this is the computed publish subject",
                        )
                    }),
                _ => None,
            };
            if let Some((at, p, label)) = site {
                if matches!(at, V::User(_)) {
                    diags.push(Diag::ty(
                        model_span(p),
                        format!("claim `{}`: {}", row.name, label),
                    ));
                }
            }
            out.push(Judged {
                ordinal: row.ordinal,
                verdict: Verdict::Violated,
                diags,
                foreign: Vec::new(),
            });
            continue;
        }
        let (w, path) = worst;
        if w <= *limit {
            // The KNOWN lower bound is within the limit — but an
            // incomplete model cannot certify Holds (round 5: the
            // monotonic rule endpoint counts already follow).
            if let Some(cause) = &unknown_cause {
                let msg = match cause {
                    UnknownCause::Effects { at } => format!(
                        "claim `{}` cannot be certified: the `{}` \
                         carrier facts of `{}` are not fully \
                         analyzable, so its contribution to the \
                         count is unknown",
                        row.name,
                        class.name,
                        display(*at)
                    ),
                    UnknownCause::Subscribers { at, subject } => {
                        format!(
                            "claim `{}` cannot be certified: `{}` \
                             publishes to \"{}\", whose \
                             subscribers are not fully modeled — \
                             the fan-out's contribution to the \
                             count is unknown",
                            row.name,
                            display(*at),
                            subject
                        )
                    }
                    UnknownCause::Publishers { subject } => {
                        format!(
                            "claim `{}` cannot be certified: the \
                             publisher set of \"{}\" is not \
                             fully modeled — an unknown publisher \
                             may add fan-out the count cannot see",
                            row.name, subject
                        )
                    }
                };
                diags.push(Diag::ty(row_span, msg));
                out.push(Judged {
                    ordinal: row.ordinal,
                    verdict: Verdict::Uncertified,
                    diags,
                    foreign: Vec::new(),
                });
                continue;
            }
            out.push(Judged {
                ordinal: row.ordinal,
                verdict: Verdict::Holds,
                diags,
                foreign: Vec::new(),
            });
            continue;
        }
        let chain = path
            .iter()
            .map(|k| format!("`{}`", display(*k)))
            .collect::<Vec<_>>()
            .join(" -> ");
        diags.push(Diag::ty(
            row_span,
            format!(
                "claim `{}` violated: heaviest path from `{}` carries {} \
                 `{}` sites, limit {} — path: {}",
                row.name, from.name.display, w, class.name, limit, chain
            ),
        ));
        out.push(Judged {
            ordinal: row.ordinal,
            verdict: Verdict::Violated,
            diags,
            foreign: Vec::new(),
        });
    }
    for j in out.iter_mut() {
        if refused_ordinals.contains(&j.ordinal) {
            j.verdict = Verdict::Invalid;
        }
    }
    out
}

/// Judge the pointwise-certificate family (GH #476 Change 5e):
/// `@effects(...)`, `@no_panic`, `@budget(...)` on fns, and
/// `@phase_effects` / `@effects(depends:)` on loci. The certificate
/// ENGINES stay the one analysis authority — the producer
/// ([`crate::evidence::derive_certificate_evidence`]) runs them and
/// keys each certificate's outcome + diagnostics by the ClaimIr
/// ordinal in an [`hale_model::EvidenceTable`] SIDECAR (outside the
/// model: a model must not carry a cached prior judgment of
/// itself). This judgment:
///
/// - refuses stale evidence structurally (`model_shape` must equal
///   the judged model's `TopologyShapeV1`) — every certificate row
///   goes `Invalid` rather than replaying another model's outcomes;
/// - consumes evidence rows by ORDINAL and typed subject — no
///   string matching here; a missing / short / subject-disagreeing
///   row is `Invalid`;
/// - emits exactly ONE `Judged` row per certificate-family ClaimIr
///   row, including the families whose engines run elsewhere
///   (`causes:` in the bus-graph pass, `depends:` / `@budget` in
///   their own passes) — those judge to at-minimum `Uncertified`
///   until their engines are migrated, so no lowered law can
///   silently drop out of the verdict stream;
/// - forces `Invalid` (never a vacuous `Holds`) when a row asserts
///   about an effect class that is never declared. The DIAGNOSTIC
///   for that (with the evaluator's per-annotated-root dedup across
///   `none:`/`causes:`/`is:` lists) is the LOWERING's — it lands in
///   `ClaimIrTable::issues`, because `is:` produces no row at all
///   and one authority must own the dedup.
pub fn judge_certificates(
    table: &ClaimIrTable,
    model: &ApplicationModel,
    evidence: &hale_model::EvidenceTable,
    source_bases: &[u32],
) -> Vec<Judged> {
    let e = &model.entities;
    let claim_span = |pid: ProvenanceId| -> Span {
        span_of(&table.provenance, source_bases, pid)
    };
    let ev_span = |pid: ProvenanceId| -> Span {
        span_of(&evidence.provenance, source_bases, pid)
    };
    // MANDATORY validation, performed by the judgment itself
    // (review round 2): the sidecar must tie to BOTH the model
    // (TopologyShapeV1) and the LAW TABLE it answers (semantic
    // digest — topology does not hash annotation laws), and must be
    // structurally well-formed (unique in-range ordinals, resolvable
    // diagnostic provenance). A malformed or mis-tied sidecar
    // invalidates every certificate row rather than being
    // replayed, partially consumed, or silently collapsed.
    let stale = evidence
        .validate(
            model,
            crate::topology_projection::project_shape_hash(model),
            table,
            crate::evidence::analysis_inputs_digest(),
        )
        .is_err();
    let ev_rows: BTreeMap<u32, &hale_model::EvidenceRow> =
        evidence.rows.iter().map(|r| (r.ordinal, r)).collect();
    let verdict_of = |v: hale_model::VerdictIr| match v {
        hale_model::VerdictIr::Holds => Verdict::Holds,
        hale_model::VerdictIr::Violated => Verdict::Violated,
        hale_model::VerdictIr::Uncertified => Verdict::Uncertified,
        hale_model::VerdictIr::Invalid => Verdict::Invalid,
    };
    let undeclared = |c: &hale_model::EffectClassRef| -> bool {
        !c.builtin
            && c.class.map_or(true, |id| {
                !e.effect_classes[id.index()].declared
            })
    };
    // A row asserting about a class that is never declared is not
    // a checkable law. The diagnostic (per-root dedup across the
    // root's class lists) is emitted by the LOWERING as a table
    // issue; here the consequence is the verdict.
    let any_undeclared = |classes: &[hale_model::EffectClassRef]| {
        classes.iter().any(undeclared)
    };
    // A cyclically-defined class resolves to no effect at all — a
    // certificate naming it would hold vacuously. The shared
    // class-validity rule reachability and bound already apply
    // (review round 5): Invalid, never Holds. The legacy pass
    // reports the cycle in its global pre-stratum; the machine
    // verdict must agree.
    let cyclic = |c: &hale_model::EffectClassRef| -> bool {
        c.class.is_some_and(|id| {
            matches!(
                e.effect_classes[id.index()].definition,
                hale_model::EffectClassDefinition::InvalidCycle
            )
        })
    };
    let mut out = Vec::new();
    for row in &table.rows {
        // Structural shape of the row: how many certificates the
        // engines produce for it, and the typed subject the
        // evidence row must agree with. `None` count = a family
        // whose engine has not migrated — judged Uncertified.
        let (expected, subject, classes): (
            Option<usize>,
            Option<FunctionId>,
            &[hale_model::EffectClassRef],
        ) = match &row.law {
            ClaimIr::EffectForbid { at, classes } => {
                (Some(classes.len()), at.0, classes.as_slice())
            }
            ClaimIr::EffectOnly { at, .. } => (Some(1), at.0, &[]),
            ClaimIr::EffectPublishSet { at, .. } => {
                (Some(1), at.0, &[])
            }
            ClaimIr::NoPanic { at } => (Some(1), at.0, &[]),
            ClaimIr::PhaseEffects { phases, .. } => {
                (Some(phases.len()), None, &[])
            }
            ClaimIr::EffectCauses { at, classes } => {
                (None, at.0, classes.as_slice())
            }
            ClaimIr::DependsSet { .. } => (None, None, &[]),
            // Change 5h: the budget engines produce exactly one
            // certificate per contract, carried by the evidence
            // sidecar. Counting is theirs; the verdict is here.
            ClaimIr::AllocBudget { at, .. } => (Some(1), at.0, &[]),
            ClaimIr::QuantBudget { at, dim, .. } => (
                Some(1),
                at.0,
                // A user-class budget dimension is a class
                // reference like any other (review round 6): an
                // undeclared class makes the row Invalid, never a
                // fall-through Uncertified — the quantitative
                // evaluator refuses it the same way.
                match dim {
                    hale_model::QuantDimIr::UserClass(c) => {
                        std::slice::from_ref(c)
                    }
                    _ => &[],
                },
            ),
            _ => continue,
        };
        let mut diags: Vec<Diag> = Vec::new();
        // Invalid, never a vacuous Holds (review) — the diagnostic
        // itself is a lowering issue, not a judgment diag.
        // The cycle rule covers EVERY class-bearing form (Only and
        // phase allow-lists included — a cyclic class is not a
        // valid denotation anywhere), while the undeclared rule
        // keeps the evaluator's pass-1 scope.
        let any_cyclic = match &row.law {
            ClaimIr::EffectForbid { classes, .. }
            | ClaimIr::EffectOnly { classes, .. }
            | ClaimIr::EffectCauses { classes, .. } => {
                classes.iter().any(&cyclic)
            }
            ClaimIr::PhaseEffects { phases, .. } => phases
                .iter()
                .flat_map(|(_, allowed)| allowed.iter())
                .any(&cyclic),
            ClaimIr::QuantBudget {
                dim: hale_model::QuantDimIr::UserClass(c),
                ..
            } => cyclic(c),
            _ => false,
        };
        let invalid_class = any_undeclared(classes) || any_cyclic;
        let Some(expected) = expected else {
            // Engine not migrated: still exactly one Judged row, at
            // minimum Uncertified. As of Change 5h nothing reaches
            // this arm from an application artifact — `causes:` and
            // `depends:` have their own judgments, and `@budget`
            // certifies through evidence above.
            out.push(Judged {
                ordinal: row.ordinal,
                verdict: if invalid_class {
                    Verdict::Invalid
                } else {
                    Verdict::Uncertified
                },
                diags,
                foreign: Vec::new(),
            });
            continue;
        };
        if stale {
            diags.push(Diag::ty(
                claim_span(row.provenance),
                format!(
                    "claim `{}`: certificate evidence does not \
                     tie to this model and law table (stale or \
                     malformed sidecar) — re-derive evidence",
                    row.name
                ),
            ));
            out.push(Judged {
                ordinal: row.ordinal,
                verdict: Verdict::Invalid,
                diags,
                foreign: Vec::new(),
            });
            continue;
        }
        let ev = ev_rows.get(&row.ordinal).copied();
        let usable = ev.filter(|r| {
            r.subject == subject && r.certs.len() == expected
        });
        let Some(ev) = usable else {
            // Round 8: an entirely REPORT-LESS row (no evidence
            // row, or one with zero certificates) is a subject the
            // engines never analyzed. That
            // is residue, not invalidity: `uncertified`, with the
            // reason on the row. A PARTIAL disagreement (subject
            // mismatch, or a count that differs with certificates
            // present) is still Invalid — evidence answering some
            // other law. A statically invalid class dominates
            // both.
            let report_missing =
                ev.is_none_or(|r| r.certs.is_empty());
            let verdict = if invalid_class {
                Verdict::Invalid
            } else if report_missing {
                diags.push(Diag::ty(
                    claim_span(row.provenance),
                    format!(
                        "claim `{}`: the certificate engines did not \
                         analyze this subject (it is outside the legacy \
                         analyzable universe) — uncertified",
                        row.name
                    ),
                ));
                Verdict::Uncertified
            } else {
                Verdict::Invalid
            };
            out.push(Judged {
                ordinal: row.ordinal,
                verdict,
                diags,
                foreign: Vec::new(),
            });
            continue;
        };
        // The row's verdict is the model's aggregation over its
        // certificates — the same function admission recomputes it
        // with from the artifact.
        let verdict = verdict_of(hale_model::certificate_row_verdict(
            ev.certs.iter().map(|c| c.result),
            invalid_class,
        ));
        // The source-space discriminator (round 5): every diag
        // accumulated BEFORE this loop is claim-space (bundle);
        // evidence diags carry their record's own variant — a
        // ForeignSpan lives in the stdlib offset space, and its
        // numbers must never be re-resolved against bundle files.
        let mut foreign: Vec<bool> = vec![false; diags.len()];
        for cert in ev.certs.iter() {
            for (msg, pid) in &cert.diags {
                let is_foreign = matches!(
                    evidence.provenance.records.get(pid.index()),
                    Some(hale_model::Provenance::ForeignSpan {
                        ..
                    })
                );
                diags.push(Diag::ty(ev_span(*pid), msg.clone()));
                foreign.push(is_foreign);
            }
        }
        out.push(Judged {
            ordinal: row.ordinal,
            verdict,
            diags,
            foreign,
        });
    }
    out
}

/// GH #476 Change 9 — the CHECK path's claim diagnostics, from the
/// same judgment the artifact projects.
///
/// `hale check` used to call a second evaluator (`claims.rs`) that
/// re-derived these four families from source, in parallel with the
/// engines here deriving them from the model. Two authorities for
/// one question is the defect this epic exists to remove: the
/// corpus differentials could only ever hold them equal, never make
/// them the same answer. This is the same answer.
///
/// Scope is the MIGRATED, self-judged families — reachability,
/// boundary, endpoint, bound. Certificates are deliberately absent:
/// `judge_certificates` judges rows against evidence the effects
/// engine produced, and that engine emits its own diagnostics in
/// check; re-emitting them here would duplicate, which is the thing
/// being deleted. `Unmigrated` rows keep their existing single
/// authority (`frontier`, `quantitative`, `budget_check`).
///
/// It judges over a model the caller already holds: the
/// frontend's snapshot derives the model once, as a family of its own,
/// and judges the laws over it. The caller has already asked
/// [`has_claim_surface`]; a bundle with no surface judges nothing here
/// either, but its model was paid for. `effects` is the effects
/// certificate report the caller's check produced, which the evidence
/// reads rather than running the engine again, `summary` the
/// allocation summary the check read, which the `@budget` engines
/// count over, and `laws` the law selection the check reported
/// (the snapshot's `law_selection`), which the lowering turns into
/// rows.
pub fn claim_law_diags_over(
    bundle: &crate::symbol::Bundle<'_>,
    model: &hale_model::ApplicationModel,
    effects: &crate::effects::EffectCertificates,
    summary: &crate::alloc_summary::AllocSummary,
    laws: &crate::claims::LawSelection,
) -> Vec<Diag> {
    let table = crate::claim_lowering::lower_claims_over(bundle, model, laws);
    // Law-SELECTION invalidity (unknown/cyclic constitution, illegal
    // adoption, collisions) produced no row to judge, so it must be
    // reported from the table itself or it disappears between
    // checking and the artifact.
    let source_bases: Vec<u32> =
        bundle.sources.iter().map(|f| f.base).collect();
    let mut out: Vec<Diag> = Vec::new();
    // Law-SELECTION issues are NOT emitted here: `laws.diags` is
    // their one authority (they are questions about which laws
    // exist, not about what a law says), and the check reports the
    // same selection's (`CheckInputs::laws`). The table still carries
    // them for the artifact, whose law account must show every
    // issue in one document.
    let evidence = crate::evidence::derive_certificate_evidence_over(
        bundle, &table, model, effects, summary,
    );
    let (pre, judged) = crate::topology_projection::judge_with_search(
        laws.derive_theorems,
        &table,
        model,
        &evidence,
        &source_bases,
    );
    // Lowering issues whose only reporter is this path (Change
    // 5h): a misspelt `@budget(<class>)` dimension. Certificate
    // issues stay silent here — the effects engine reports them,
    // and emitting both would duplicate.
    for issue in &table.issues {
        if issue.family != Some(hale_model::JudgmentFamily::Budget) {
            continue;
        }
        out.push(Diag::ty(
            span_of(&table.provenance, &source_bases, issue.provenance),
            issue.message.clone(),
        ));
    }
    // Table-level pre-pass first (duplicate claim names), then each
    // row in AUTHORED order — the evaluator's order, which the
    // diagnostics differential holds byte-equal.
    out.extend(pre);
    for row in &table.rows {
        if !matches!(
            row.family(),
            hale_model::JudgmentFamily::Reachability
                | hale_model::JudgmentFamily::Boundary
                | hale_model::JudgmentFamily::Endpoint
                | hale_model::JudgmentFamily::Placement
                | hale_model::JudgmentFamily::Bound
                | hale_model::JudgmentFamily::Causes
                | hale_model::JudgmentFamily::Depends
                | hale_model::JudgmentFamily::Budget
        ) {
            continue;
        }
        if let Some(j) = judged.get(&row.ordinal) {
            out.extend(j.diags.iter().cloned());
        }
    }
    crate::stdlib_bodies::demangle_imports(&mut out, &bundle.import_renames);
    // Law diagnostics are `Claim`-kinded at the source, exactly as
    // the evaluator emitted them. `check` re-kinds its whole law
    // block defensively; a consumer that reads this function
    // directly (the LSP, a test) gets the right kind without it.
    for d in &mut out {
        if d.kind == hale_syntax::error::DiagKind::Type {
            d.kind = hale_syntax::error::DiagKind::Claim;
        }
    }
    out
}

/// Does this bundle declare any claim the judgment engines would
/// judge — a `claims { }` block (world tier or library tier) or a
/// `constitution` to adopt one from?
///
/// …plus `@effects(causes: …)` on a function,
/// `@effects(depends: …)` on a locus, and `@budget(...)`, which are
/// annotation-carried but judged here since Changes 5f–5h. Other annotations are
/// deliberately NOT a claim surface: their rows are the certificate
/// family, whose diagnostics belong to the effects engine.
///
/// The demand rule's question: a check demands the model only when
/// this answers yes.
pub fn has_claim_surface(bundle: &crate::symbol::Bundle<'_>) -> bool {
    use hale_syntax::ast::{EffectAssert, FnDecl, LocusMember, TopDecl};
    fn judged_annotation(fd: &FnDecl) -> bool {
        fd.effects
            .iter()
            .any(|a| matches!(a, EffectAssert::Causes(_)))
            // Change 5h: `@budget` is judged here now too.
            || fd.budget.is_some()
            || !fd.quantities.is_empty()
    }
    // GH #2207: a block whose every clause is `count … >= 0` over a
    // declared topic (a topic that may go unsubscribed, as rule 9 reads
    // it) and that adopts nothing can only hold, and a holding clause
    // reports nothing: it asks no model of the check, so a library
    // stating one (the DNA core does) costs its importers' checks
    // nothing. A topic no declaration answers is the model path's to
    // report. The artifact's law rows still judge every clause.
    let topics: BTreeSet<&str> = bundle
        .programs
        .values()
        .flat_map(|p| p.items.iter())
        .filter_map(|d| match d {
            TopDecl::Topic(t) => Some(t.name.name.as_str()),
            _ => None,
        })
        .collect();
    let declared = |segs: &[hale_syntax::ast::Ident]| -> bool {
        let names: Vec<&str> = segs.iter().map(|s| s.name.as_str()).collect();
        match names.as_slice() {
            [one] => topics.contains(one),
            _ => bundle
                .import_renames
                .iter()
                .find(|(p, _)| p.iter().map(String::as_str).eq(names.iter().copied()))
                .is_some_and(|(_, m)| topics.contains(m.as_str())),
        }
    };
    let holds_trivially = |cb: &hale_syntax::ast::ClaimsBlock| -> bool {
        use hale_syntax::ast::{ClaimForm, CountCmp};
        cb.adopts.is_empty()
            && cb.entries.iter().all(|e| match &e.form {
                ClaimForm::Count { cmp: CountCmp::Ge, n: 0, topic, .. } => declared(&topic.segments),
                _ => false,
            })
    };
    let walk = |items: &[TopDecl]| -> bool {
        items.iter().any(|item| match item {
            TopDecl::Claims(cb) => !holds_trivially(cb),
            TopDecl::Constitution(_) => true,
            TopDecl::Fn(f) => judged_annotation(f),
            TopDecl::Locus(l) => {
                l.depends.is_some()
                    || l.members.iter().any(|m| match m {
                        LocusMember::Claims(_) => true,
                        LocusMember::Fn(f) => judged_annotation(f),
                        _ => false,
                    })
            }
            _ => false,
        })
    };
    bundle.programs.values().any(|p| walk(&p.items))
}


pub use crate::model_query::{
    effect_class_atoms, may_deliver, render_effect_classes,
};

/// GH #476 Change 5f — `@effects(causes: {…})` over the model.
///
/// "What can this fn cause ANYWHERE in the system": the effects of
/// every handler a publish it can reach may be delivered to,
/// following further hops when those handlers publish in turn.
///
/// Three rules the first draft of this engine got wrong, each of
/// which certified an absence it could not see:
///
///  * **The causal set is accumulated, never subtracted.** It holds
///    only what DOWNSTREAM handlers do. Seeding it with the root's
///    own effects and subtracting them back out cannot express
///    provenance: one `syscall` member subtracted once erases the
///    downstream occurrence along with the local one, and the
///    undeclared causal effect disappears. (The evaluator has this
///    bug; the model is the canonical authority and does not
///    inherit it.)
///  * **Incompleteness survives as `Uncertified`.** An unclassified
///    handler, a computed publish subject, an unfollowable call, a
///    truncated stdlib interior — each means the causal set is a
///    lower bound, not an answer. A known excess still wins as
///    `Violated`; otherwise relevant uncertainty refuses to certify.
///  * **Delivery is the typed wire identity**, via
///    [`possibly_delivers`], including wildcard coverage and
///    publishes that happen inside stdlib bodies (the absorption
///    interiors). Comparing rendered subject text missed ordinary
///    deliveries between a topic-name publish and a literal
///    subscribe on the same wire.
/// One claim row's own span, in bundle-global offsets — the anchor
/// both the evaluator and the judgment put a row's diagnostic on,
/// and therefore the key a differential joins one law to one law by.
pub fn claim_row_span(
    table: &ClaimIrTable,
    source_bases: &[u32],
    row: &hale_model::ClaimRow,
) -> Span {
    span_of(&table.provenance, source_bases, row.provenance)
}

/// What one `causes:` row's traversal actually reached.
///
/// The differential needs this to authorize a divergence against
/// THIS row rather than against facts anywhere in the program (a
/// hole on an unrelated topic must not excuse a wrong answer here).
/// Recomputing the closure inside the test would re-implement the
/// engine in its own test, which is how a test starts agreeing with
/// a bug — so the engine reports what it saw.
#[derive(Clone, Debug, Default)]
pub struct CausesWitness {
    /// Handlers a publish on this row's closure may deliver to.
    pub reached_handlers: Vec<FunctionId>,
    /// Handlers among those whose effect set is not fully known.
    pub unknown_handlers: Vec<FunctionId>,
    /// Endpoints whose downstream is incomplete (subscriber set,
    /// key filter, or an opaque external boundary).
    pub incomplete_endpoints: Vec<hale_model::SubjectId>,
    /// Functions on the closure whose outgoing calls or publish
    /// sites are not fully known — an unfollowable call or a
    /// computed subject means the publish set is a lower bound.
    pub incomplete_discovery: Vec<FunctionId>,
    /// The closure left user code through a stdlib interior.
    pub crossed_stdlib_interior: bool,
    /// A publish on the closure is routed off-process by a typed
    /// outbound binding — the peer's behaviour is outside this
    /// model even though the transport is understood.
    pub crosses_external_route: bool,
    /// The closure took more than one bus hop.
    pub multi_hop: bool,
}

pub fn judge_causes(
    table: &ClaimIrTable,
    model: &ApplicationModel,
    source_bases: &[u32],
) -> Vec<Judged> {
    judge_causes_witnessed(table, model, source_bases)
        .into_iter()
        .map(|(j, _)| j)
        .collect()
}

/// [`judge_causes`], with each row's traversal witness.
pub fn judge_causes_witnessed(
    table: &ClaimIrTable,
    model: &ApplicationModel,
    source_bases: &[u32],
) -> Vec<(Judged, CausesWitness)> {
    let e = &model.entities;
    let r = &model.relations;
    let claim_span = |pid: ProvenanceId| -> Span {
        span_of(&table.provenance, source_bases, pid)
    };
    // A function's DERIVED classes, and whether they are known at
    // all. `unclassified` is the analysis saying "this body reaches
    // something I cannot name" — it is not the empty set.
    let effects_of =
        |f: FunctionId| crate::model_query::effects_of(e, f);
    // Which relation families a hole at a function hides.
    let hole_hides = |f: FunctionId, mask: hale_model::RelationSet| {
        model.holes.iter().any(|h| {
            h.at == EntityRef::Function(f) && h.hides.intersects(mask)
        })
    };
    // Interior stdlib publishes, keyed by the user fn they are
    // reached from, plus whether that interior is fully explored.
    let mut interior_pubs: BTreeMap<u32, Vec<hale_model::SubjectId>> =
        BTreeMap::new();
    let mut interior_unknown: BTreeSet<u32> = BTreeSet::new();
    for a in &model.analyses.stdlib_absorption {
        for node in &a.nodes {
            for ev in &node.events {
                match ev {
                    hale_model::AbsorbedEvent::Publish {
                        subject,
                        declared_topic,
                        ..
                    } => {
                        // Interior publishes name a subject by wire
                        // text (or a declared topic); resolve to the
                        // typed id the delivery query joins on.
                        let sid = declared_topic
                            .map(|t| e.topics[t.index()].subject)
                            .or_else(|| {
                                e.subjects
                                    .iter()
                                    .position(|s| s.pattern == *subject)
                                    .map(|i| {
                                        hale_model::SubjectId(i as u32)
                                    })
                            });
                        match sid {
                            Some(sid) => interior_pubs
                                .entry(a.from.0)
                                .or_default()
                                .push(sid),
                            // A subject the model has no row for is
                            // an address it cannot reason about.
                            None => {
                                interior_unknown.insert(a.from.0);
                            }
                        }
                    }
                    hale_model::AbsorbedEvent::PublishHole { .. }
                    | hale_model::AbsorbedEvent::Truncated
                    | hale_model::AbsorbedEvent::CallHole(_) => {
                        interior_unknown.insert(a.from.0);
                    }
                    // The handler's own publishes are its node's events.
                    hale_model::AbsorbedEvent::Call { .. }
                    | hale_model::AbsorbedEvent::Deliver { .. } => {}
                }
            }
        }
    }
    let mut callees: BTreeMap<u32, Vec<FunctionId>> = BTreeMap::new();
    for c in &r.calls {
        callees.entry(c.from.0).or_default().push(c.to);
    }

    let mut out: Vec<(Judged, CausesWitness)> = Vec::new();
    for row in &table.rows {
        let ClaimIr::EffectCauses { at, classes } = &row.law else {
            continue;
        };
        let mut diags: Vec<Diag> = Vec::new();
        // An UNRESOLVED subject (round 3): a subject outside the
        // analyzable universe gives this walk nothing to start
        // from. Skipping the row left `judge_certificates`
        // to answer with a bare `uncertified` and no explanation —
        // silent on the check path, and evidence-less in the
        // artifact, which admission then refused.
        let Some(fid) = at.0 else {
            diags.push(Diag::ty(
                claim_span(row.provenance),
                format!(
                    "declared causal set cannot be certified: `{}` \
                     is outside the analyzable universe, so this \
                     walk has no starting point.",
                    at.1.display
                ),
            ));
            out.push((
                Judged {
                    ordinal: row.ordinal,
                    verdict: Verdict::Uncertified,
                    diags,
                    foreign: Vec::new(),
                },
                CausesWitness::default(),
            ));
            continue;
        };
        // A class that resolves to nothing makes the contract
        // vacuous: invalid before evaluation, as in the certificate
        // family. The declaration owns the diagnostic.
        if classes.iter().any(|c| {
            c.class.is_some_and(|id| {
                matches!(
                    e.effect_classes[id.index()].definition,
                    hale_model::EffectClassDefinition::InvalidCycle
                )
            })
        }) {
            out.push((
                Judged {
                    ordinal: row.ordinal,
                    verdict: Verdict::Invalid,
                    diags,
                    foreign: Vec::new(),
                },
                CausesWitness::default(),
            ));
            continue;
        }

        // ---- the causal closure ----
        // Publishes reachable from the root (through calls), the
        // handlers they may deliver to, and — because a handler may
        // publish in turn — onward until it settles.
        let mut uncertain = false;
        let mut witness = CausesWitness::default();
        let mut caused: BTreeSet<String> = BTreeSet::new();
        let mut via: Vec<String> = Vec::new();
        let mut fn_frontier: Vec<FunctionId> = vec![fid];
        let mut fn_seen: BTreeSet<u32> = BTreeSet::new();
        let mut handled: BTreeSet<u32> = BTreeSet::new();
        while let Some(f) = fn_frontier.pop() {
            if !fn_seen.insert(f.0) {
                continue;
            }
            // Discovery incompleteness: an unfollowable call or a
            // computed subject means the publish set is a lower
            // bound.
            if hole_hides(
                f,
                hale_model::RelationSet::CALLS
                    .union(hale_model::RelationSet::PUBLISHES),
            ) || interior_unknown.contains(&f.0)
            {
                uncertain = true;
                witness.incomplete_discovery.push(f);
            }
            if interior_pubs.contains_key(&f.0)
                || interior_unknown.contains(&f.0)
            {
                witness.crossed_stdlib_interior = true;
            }
            if f != fid {
                witness.multi_hop = true;
            }
            // (subject id, AUTHORED spelling). The join below is on
            // the id; the witness renders what the author wrote —
            // `Orders`, not `orders` — because a path a developer
            // reads must name the declaration they can go look at.
            let mut published: Vec<(
                hale_model::SubjectId,
                String,
                hale_model::Publish,
            )> = r
                .publishes
                .iter()
                .filter(|p| p.function == f)
                .map(|p| {
                    let written = match p.declared_topic {
                        Some(t) => e.topics[t.index()].display.clone(),
                        None => e.subjects[p.subject.index()]
                            .pattern
                            .clone(),
                    };
                    (p.subject, written, p.clone())
                })
                .collect();
            // An interior stdlib publish has no key domain the model
            // records, so it widens like any unknown one.
            published.extend(
                interior_pubs.get(&f.0).into_iter().flatten().map(|s| {
                    (
                        *s,
                        e.subjects[s.index()].pattern.clone(),
                        hale_model::Publish {
                            function: f,
                            subject: *s,
                            declared_topic: None,
                            payload: hale_model::PayloadContractId(0),
                            site: 0,
                            in_loop: false,
                            key_domain: None,
                            disposition:
                                hale_model::keys::PublishDisposition::Default,
                            provenance: hale_model::ProvenanceId(0),
                        },
                    )
                }),
            );
            // NOT deduplicated. Publishes are site-grained on
            // purpose: one function may publish one subject at
            // several sites with different key domains, and
            // collapsing them before the delivery query throws away
            // the site that actually delivers. Handler facts are
            // deduplicated AFTER every site has been evaluated
            // (review round 3).
            published.sort_by(|a, b| {
                (a.0, &a.1, a.2.site).cmp(&(b.0, &b.1, b.2.site))
            });
            for (subject, written, pubrow) in published {
                // Delivery incompleteness, SCOPED TO THIS ENDPOINT.
                // A hole somewhere else in the application says
                // nothing about this causal closure — the model's
                // hole law is reachability-scoped, and a global
                // check turns an unrelated adapter binding into
                // uncertainty about a purely local publish.
                //
                // The relation that matters is SUBSCRIBES (is the
                // set of possible handlers complete?) rather than
                // DELIVERY (the must-deliver guarantee), plus
                // KEY_FILTERS, since an unknown filter widens who
                // may receive.
                // ONE question, asked in one place: is what lies
                // beyond this endpoint fully modeled? Holes about
                // the handler set or its filters, an opaque
                // boundary, and a typed outbound route that leaves
                // the application are all the same answer, and
                // scoping them to this endpoint is what keeps an
                // unrelated binding from poisoning a local law.
                if crate::model_query::endpoint_incomplete(
                    model,
                    subject,
                    crate::model_query::Direction::Downstream,
                ) {
                    uncertain = true;
                    witness.incomplete_endpoints.push(subject);
                }
                for su in r
                    .subscribes
                    .iter()
                    .filter(|su| {
                        crate::model_query::may_deliver(e, &pubrow, su)
                    })
                {
                    let (eff, unknown) = effects_of(su.handler);
                    witness.reached_handlers.push(su.handler);
                    if unknown {
                        witness.unknown_handlers.push(su.handler);
                        // The handler reaches something unnameable:
                        // whatever it causes is not measurable here.
                        uncertain = true;
                    }
                    if handled.insert(su.handler.0) && !eff.is_empty() {
                        via.push(format!(
                            "`{}` -> subject `{}` -> `{}`",
                            e.functions[fid.index()].display,
                            written,
                            e.functions[su.handler.index()].display
                        ));
                    }
                    caused.extend(eff);
                    // Onward hops: what this handler publishes is
                    // also caused by the root.
                    fn_frontier.push(su.handler);
                }
            }
            for next in callees.get(&f.0).into_iter().flatten() {
                fn_frontier.push(*next);
            }
        }

        let mut allowed: BTreeSet<String> = BTreeSet::new();
        for c in classes {
            allowed.extend(effect_class_atoms(e, &c.name));
        }
        // A declared `syscall` admits its sub-class `stdio`.
        if allowed.contains("syscall") {
            allowed.insert("stdio".to_string());
        }
        let mut excess: BTreeSet<String> = caused
            .into_iter()
            .filter(|c| !allowed.contains(c))
            .collect();
        // `syscall` already says what `stdio` would.
        if excess.contains("syscall") {
            excess.remove("stdio");
        }
        let verdict = if !excess.is_empty() {
            // A KNOWN excess is an answer, whatever else is unknown.
            diags.push(Diag::ty(
                claim_span(row.provenance),
                format!(
                    "declared causal set violated: `{}` can transitively \
                     cause {} through the bus, which its \
                     `@effects(causes: …)` does not declare.{} Add the \
                     class to the declaration, or route the publish to a \
                     subject whose subscribers don't perform it.",
                    e.functions[fid.index()].display,
                    render_effect_classes(e, &excess).join(", "),
                    if via.is_empty() {
                        String::new()
                    } else {
                        format!(" Path: {}.", via.join("; "))
                    }
                ),
            ));
            Verdict::Violated
        } else if uncertain {
            // Round 3: an uncertified row without an explanation was
            // SILENT on the check path — `claim_law_diags_over` appends
            // diagnostics, never verdicts — so a law that could not
            // be certified compiled clean while the artifact marked
            // the document `law_failed`. That is exactly the
            // check/artifact disagreement this epic removes. It also
            // left the row with no evidence, which admission (which
            // requires a non-holds migrated row to retain its
            // judgment's evidence) then refused.
            //
            // The witness already knows WHY; say it.
            let mut why: Vec<String> = Vec::new();
            if !witness.unknown_handlers.is_empty() {
                let names: Vec<&str> = witness
                    .unknown_handlers
                    .iter()
                    .map(|h| e.functions[h.index()].display.as_str())
                    .collect();
                why.push(format!(
                    "the effects of {} are not fully classified",
                    names
                        .iter()
                        .map(|n| format!("`{}`", n))
                        .collect::<Vec<_>>()
                        .join(", ")
                ));
            }
            if !witness.incomplete_endpoints.is_empty() {
                let subs: Vec<String> = witness
                    .incomplete_endpoints
                    .iter()
                    .map(|s| {
                        format!(
                            "`{}`",
                            e.subjects[s.index()].pattern
                        )
                    })
                    .collect();
                why.push(format!(
                    "the set of subscribers to {} is not fully \
                     modelled (an unknown filter, an opaque \
                     boundary, or a route that leaves this \
                     application)",
                    subs.join(", ")
                ));
            }
            if !witness.incomplete_discovery.is_empty() {
                why.push(
                    "a call this walk could not follow may publish \
                     further"
                        .to_string(),
                );
            }
            if why.is_empty() {
                why.push(
                    "part of the causal closure is not modelled"
                        .to_string(),
                );
            }
            diags.push(Diag::ty(
                claim_span(row.provenance),
                format!(
                    "declared causal set cannot be certified: `{}` \
                     publishes into a closure this model does not \
                     fully know — {}. The law is neither kept nor \
                     broken here; classify the effects, close the \
                     endpoint, or narrow the publish.",
                    e.functions[fid.index()].display,
                    why.join("; ")
                ),
            ));
            Verdict::Uncertified
        } else {
            Verdict::Holds
        };
        witness.reached_handlers.sort();
        witness.reached_handlers.dedup();
        witness.unknown_handlers.sort();
        witness.unknown_handlers.dedup();
        witness.incomplete_endpoints.sort();
        witness.incomplete_endpoints.dedup();
        witness.incomplete_discovery.sort();
        witness.incomplete_discovery.dedup();
        out.push((
            Judged {
                ordinal: row.ordinal,
                verdict,
                diags,
                foreign: Vec::new(),
            },
            witness,
        ));
    }
    out
}

/// The traversal witness a `depends:` row leaves behind — what the
/// backward walk reached, and everywhere it could not see.
#[derive(Clone, Default, PartialEq, Eq, Debug)]
pub struct DependsWitness {
    /// Every subject that can reach this locus, in the order the
    /// walk settled them.
    pub reached_subjects: Vec<hale_model::SubjectId>,
    /// Reached subjects whose upstream is not fully modeled.
    pub incomplete_endpoints: Vec<hale_model::SubjectId>,
    /// Params typed as a `sync`-discipline form: input channels
    /// outside the message graph entirely.
    pub sync_form_params: Vec<String>,
    /// A publish whose SUBJECT the model could not name — it might
    /// name a wire this locus subscribes to.
    pub unknown_publishers: bool,
    /// A publishing function whose CALLERS the model could not
    /// enumerate: an indirect call, an untypeable receiver, or an
    /// absorbed stdlib interior. Their inputs are inputs of this
    /// locus, and the reverse graph has no edge to find them by.
    pub unknown_callers: bool,
}

/// GH #476 Change 5g — `@effects(depends: {A, B})` on a locus,
/// judged over the canonical model.
///
/// The backward dual of [`judge_causes`], and deliberately built
/// from the same shared queries: `causes:` asks what a publish can
/// REACH, `depends:` asks what can reach a subscription. Running
/// them on different joins is exactly the defect
/// [`crate::model_query`] exists to prevent — a dependence routed
/// through one republishing intermediary is invisible in the
/// depending locus's own `bus {}` block, so the walk has to be
/// transitive and it has to agree with delivery.
///
/// It is a COMPLETE declaration: every subject that can transitively
/// reach any handler this locus owns must be named. Reachability,
/// not dataflow — a locus subscribing to a laundered republish of S
/// depends on S whether or not it reads the field.
pub fn judge_depends(
    table: &ClaimIrTable,
    model: &ApplicationModel,
    source_bases: &[u32],
) -> Vec<Judged> {
    judge_depends_witnessed(table, model, source_bases)
        .into_iter()
        .map(|(j, _)| j)
        .collect()
}

/// [`judge_depends`], with each row's traversal witness.
pub fn judge_depends_witnessed(
    table: &ClaimIrTable,
    model: &ApplicationModel,
    source_bases: &[u32],
) -> Vec<(Judged, DependsWitness)> {
    let e = &model.entities;
    let r = &model.relations;
    let claim_span = |pid: ProvenanceId| -> Span {
        span_of(&table.provenance, source_bases, pid)
    };
    // locus -> the functions it owns. `depends:` is a claim about a
    // LOCUS, but subscription is a fact about a FUNCTION, and
    // `member_of` is the only bridge.
    let mut fns_of: BTreeMap<u32, Vec<FunctionId>> = BTreeMap::new();
    for m in &r.member_of {
        fns_of.entry(m.locus.0).or_default().push(m.function);
    }
    // Reverse CALLS. A publish inside a free helper belongs to
    // every locus that can reach that helper, so the backward walk
    // has to climb the call graph before it can ask "whose inputs
    // are these?".
    let mut callers_of: BTreeMap<u32, Vec<FunctionId>> =
        BTreeMap::new();
    for c in &r.calls {
        callers_of.entry(c.to.0).or_default().push(c.from);
    }
    // …and through the stdlib: a user fn that reaches a user fn
    // through a stdlib interior is still a caller.
    for a in &model.analyses.stdlib_absorption {
        for node in &a.nodes {
            for ev in &node.events {
                if let hale_model::AbsorbedEvent::Call {
                    target: hale_model::AbsorbedTarget::User(u),
                    ..
                } = ev
                {
                    callers_of.entry(u.0).or_default().push(a.from);
                }
            }
        }
    }
    let owner_of: BTreeMap<u32, hale_model::LocusDeclId> = r
        .member_of
        .iter()
        .map(|m| (m.function.0, m.locus))
        .collect();
    // Every locus that owns a function which can transitively reach
    // `f` — including `f`'s own owner.
    // ---- what is REACHABLE, and therefore relevant ----
    //
    // Round 4: residue used to be a program-global boolean. An
    // uncalled free function containing an indirect call, or a
    // computed publish in a fn nothing executes, made every
    // `depends:` row in the document uncertified. That inverts the
    // model's hole rule: REACHABLE relevant residue withdraws a
    // proof; residue anywhere in the document authorizes nothing.
    //
    // Executable roots are the locus members (a locus's methods and
    // lifecycle hooks) and `main`. A free function is relevant only
    // if something executable can reach it.
    let reachable_fns: BTreeSet<u32> = {
        let mut out: BTreeSet<u32> = BTreeSet::new();
        let mut frontier: Vec<FunctionId> = e
            .functions
            .iter()
            .enumerate()
            .filter(|(_, f)| {
                f.owner.is_some() || f.name == "main"
            })
            .map(|(i, _)| FunctionId(i as u32))
            .collect();
        let mut callees: BTreeMap<u32, Vec<FunctionId>> =
            BTreeMap::new();
        for c in &r.calls {
            callees.entry(c.from.0).or_default().push(c.to);
        }
        for a in &model.analyses.stdlib_absorption {
            for node in &a.nodes {
                for ev in &node.events {
                    if let hale_model::AbsorbedEvent::Call {
                        target: hale_model::AbsorbedTarget::User(u),
                        ..
                    } = ev
                    {
                        callees.entry(a.from.0).or_default().push(*u);
                    }
                }
            }
        }
        while let Some(cur) = frontier.pop() {
            if !out.insert(cur.0) {
                continue;
            }
            for next in callees.get(&cur.0).into_iter().flatten() {
                frontier.push(*next);
            }
        }
        out
    };

    // ---- the ABSORBED publisher account (round 4) ----
    //
    // A stdlib interior is a first-class part of the model, and it
    // can publish: `std::log::Logger.info` computes `log.<path>`
    // and sends from inside its own body. Reading only
    // `r.publishes` meant a subscriber to `log.**` saw no matching
    // publisher, no call hole and no function-level publish hole —
    // and could return `Holds` while a whole upstream sat behind
    // the absorption boundary.
    //
    // Attributed to the USER fn the interior is reached from
    // (`StdlibAbsorption::from`), which is where the reverse-caller
    // walk can pick it up.
    let mut interior_pubs: BTreeMap<u32, Vec<hale_model::SubjectId>> =
        BTreeMap::new();
    let mut interior_unknown: BTreeSet<u32> = BTreeSet::new();
    for a in &model.analyses.stdlib_absorption {
        for node in &a.nodes {
            for ev in &node.events {
                match ev {
                    hale_model::AbsorbedEvent::Publish {
                        subject,
                        declared_topic,
                        ..
                    } => {
                        let sid = declared_topic
                            .map(|t| e.topics[t.index()].subject)
                            .or_else(|| {
                                e.subjects
                                    .iter()
                                    .position(|s| s.pattern == *subject)
                                    .map(|i| {
                                        hale_model::SubjectId(i as u32)
                                    })
                            });
                        match sid {
                            Some(sid) => interior_pubs
                                .entry(a.from.0)
                                .or_default()
                                .push(sid),
                            // A subject the model has no row for is
                            // an address it cannot reason about.
                            None => {
                                interior_unknown.insert(a.from.0);
                            }
                        }
                    }
                    // A computed interior publish, an unexplored
                    // frontier, or an unfollowable interior call:
                    // the publisher set beyond it is incomplete.
                    hale_model::AbsorbedEvent::PublishHole { .. }
                    | hale_model::AbsorbedEvent::Truncated
                    | hale_model::AbsorbedEvent::CallHole(_) => {
                        interior_unknown.insert(a.from.0);
                    }
                    _ => {}
                }
            }
        }
    }

    // Functions whose publish set the model could not resolve —
    // function-grained PUBLISHES holes plus absorbed publisher
    // residue — RESTRICTED to the ones something can execute.
    let computed_publishers: BTreeSet<u32> = model
        .holes
        .iter()
        .filter(|h| h.hides.intersects(hale_model::RelationSet::PUBLISHES))
        .filter_map(|h| match h.at {
            EntityRef::Function(f) => Some(f.0),
            _ => None,
        })
        .chain(interior_unknown.iter().copied())
        .filter(|f| reachable_fns.contains(f))
        .collect();
    // Functions whose INBOUND call edges the model could not
    // enumerate: an indirect call or an untypeable receiver at some
    // call site means the reverse graph is missing edges, and a
    // truncated or hole-bearing stdlib interior means an absorbed
    // path could re-emerge anywhere.
    // Round 4: RESTRICTED to reachable functions. An unfollowable
    // call in a fn nothing executes cannot invoke anything, so it
    // cannot hide a caller of any publisher.
    let call_residue_relevant = model
        .holes
        .iter()
        .filter(|h| h.hides.intersects(hale_model::RelationSet::CALLS))
        .any(|h| match h.at {
            EntityRef::Function(f) => reachable_fns.contains(&f.0),
            _ => false,
        })
        || model.analyses.stdlib_absorption.iter().any(|a| {
            reachable_fns.contains(&a.from.0)
                && a.nodes.iter().any(|n| {
                    n.events.iter().any(|ev| {
                        matches!(
                            ev,
                            hale_model::AbsorbedEvent::CallHole(_)
                                | hale_model::AbsorbedEvent::Truncated
                        )
                    })
                })
        });
    // Every locus that owns a function which can transitively reach
    // `f` — including `f`'s own owner — and whether that search was
    // COMPLETE.
    let owning_loci = |f: FunctionId| -> (Vec<hale_model::LocusDeclId>, bool) {
        let mut seen_fn: BTreeSet<u32> = BTreeSet::new();
        let mut out: BTreeSet<u32> = BTreeSet::new();
        let mut frontier = vec![f];
        while let Some(cur) = frontier.pop() {
            if !seen_fn.insert(cur.0) {
                continue;
            }
            if let Some(l) = owner_of.get(&cur.0) {
                out.insert(l.0);
                // A method's own locus is an answer; its callers
                // still matter (another locus may call into it).
            }
            for up in callers_of.get(&cur.0).into_iter().flatten() {
                frontier.push(*up);
            }
        }
        (
            out.into_iter().map(hale_model::LocusDeclId).collect(),
            call_residue_relevant,
        )
    };

    let mut out = Vec::new();
    for row in table.rows.iter() {
        let ClaimIr::DependsSet { locus, entries } = &row.law else {
            continue;
        };
        let mut witness = DependsWitness::default();
        let mut diags: Vec<Diag> = Vec::new();

        // Static invalidity DOMINATES: an operand that names
        // nothing cannot be certified against, and a replayed
        // engine result is never an alternative.
        let Some(lid) = locus.0 else {
            out.push((
                Judged {
                    ordinal: row.ordinal,
                    verdict: Verdict::Invalid,
                    diags,
                    foreign: Vec::new(),
                },
                witness,
            ));
            continue;
        };
        let decl = &e.loci[lid.index()];

        // Obligation 1 (#340): a param typed as a form carrying a
        // `sync` discipline. Another pool writes it, this locus
        // reads it, and NO bus edge records the transfer — so the
        // message graph, which is all this walk can see, cannot
        // support a completeness claim at all.
        for prm in &decl.params {
            let holds_sync = prm
                .decl
                .is_some_and(|d| e.loci[d.index()].sync_form);
            if !holds_sync {
                continue;
            }
            witness.sync_form_params.push(prm.name.clone());
            diags.push(Diag::ty(
                claim_span(row.provenance),
                format!(
                    "declared dependency set is incomplete: `{}` holds \
                     `{}` as `{}`, a form carrying a `sync` discipline \
                     — shared state another pool can write. That is an \
                     input channel outside the bus graph, and \
                     `depends:` closes over the message graph only.",
                    decl.display, prm.type_name, prm.name
                ),
            ));
        }

        // Obligation 2: the backward closure, SUBSCRIPTION-grained
        // (round 3).
        //
        // A frontier of bare `SubjectId`s loses the wildcard and the
        // key predicate — the two things that decide delivery. The
        // walk then scanned every subscription in the application
        // whose ADDRESS covered the subject, so an unrelated `**`
        // subscriber, or one filtering `key == 2` while the target
        // filters `key == 1`, could manufacture an upstream edge for
        // a locus those publishes never reach. The frontier holds
        // the actual `Subscribe` rows, and a publisher must satisfy
        // `may_deliver` against THAT row.
        let mut uncertain = false;
        // subject -> (via locus display, into subject display)
        let mut seen: BTreeMap<u32, Option<(String, String)>> =
            BTreeMap::new();
        let mut seen_locus: BTreeSet<u32> = BTreeSet::new();
        seen_locus.insert(lid.0);
        // Author spelling for a wire subject: the topic that
        // declares it, when exactly one does. Identity stays the
        // `SubjectId` — this is only how it is SHOWN, the same
        // raw/display duality the topics section carries.
        let shown = |sid: u32| -> String {
            let subject = &e.subjects[sid as usize];
            let mut named = e
                .topics
                .iter()
                .filter(|t| t.subject.0 == sid)
                .map(|t| t.display.clone());
            match (named.next(), named.next()) {
                (Some(one), None) => one,
                _ => subject.pattern.clone(),
            }
        };
        // GH #2256: an adapter's `send` takes the publishes on the
        // subject the main locus binds it to, as a handler takes its
        // subscription's: its locus's upstream. Each is a frontier row of
        // its own (a site counting down from `BOUND_SITE`), matched as the
        // runtime matches it.
        const BOUND_SITE: u32 = u32::MAX;
        let bound_subs: Vec<(u32, hale_model::Subscribe, &hale_model::BoundSend)> = model
            .analyses
            .bound_sends
            .iter()
            .filter(|b| b.main.is_none())
            .enumerate()
            .filter_map(|(i, b)| {
                let owner = owner_of.get(&b.send.0)?;
                let sid = e.subjects.iter().position(|s| s.pattern == b.subject)?;
                Some((
                    owner.0,
                    hale_model::Subscribe {
                        subject: hale_model::SubjectId(sid as u32),
                        declared_topic: None,
                        payload: hale_model::PayloadContractId(0),
                        handler: b.send,
                        // One row per binding: an adapter bound to two
                        // subjects has two upstreams.
                        site: BOUND_SITE - i as u32,
                        key_predicate: hale_model::KeyPredicate::Any,
                        capacity: hale_model::Capacity::Unbounded,
                        shed: hale_model::ShedPolicy::None,
                        provenance: hale_model::ProvenanceId(0),
                    },
                    b,
                ))
            })
            .collect();
        let subs_of = |l: u32| -> Vec<hale_model::Subscribe> {
            let owned = fns_of.get(&l).cloned().unwrap_or_default();
            r.subscribes
                .iter()
                .filter(|su| owned.contains(&su.handler))
                .cloned()
                .chain(bound_subs.iter().filter(|(o, ..)| *o == l).map(|(_, su, _)| su.clone()))
                .collect()
        };
        let mut queue: Vec<(
            hale_model::Subscribe,
            Option<(String, String)>,
        )> = subs_of(lid.0)
            .into_iter()
            .map(|su| (su, None))
            .collect();
        // Deduplicate by SUBSCRIPTION identity (handler + site), not
        // by subject: one locus may hold two filters on one wire and
        // they have different upstreams.
        let mut seen_sub: BTreeSet<(u32, u32)> = BTreeSet::new();
        while let Some((sub, via)) = queue.pop() {
            if !seen_sub.insert((sub.handler.0, sub.site)) {
                continue;
            }
            let subject = sub.subject;
            // The subject-level dependency is recorded once a real
            // subscription is on the frontier — that is what the
            // declaration must name.
            if !seen.contains_key(&subject.0) {
                seen.insert(subject.0, via.clone());
                witness.reached_subjects.push(subject);
            }
            // Is this endpoint's UPSTREAM fully modelled? Holes over
            // who publishes it, an opaque delivery boundary, and a
            // `listen` binding that accepts from a peer are all the
            // same answer — and scoping the question to THIS subject
            // is what keeps an unrelated adapter from poisoning a
            // purely local claim.
            if crate::model_query::endpoint_incomplete(
                model,
                subject,
                crate::model_query::Direction::Upstream,
            ) {
                uncertain = true;
                witness.incomplete_endpoints.push(subject);
            }
            // Function-grained publisher residue (round 2). A
            // COMPUTED publish is a PUBLISHES hole at its function,
            // anchored to no subject — invisible to both the
            // endpoint query and the publish-row walk below. It
            // might name this wire.
            //
            // "Might" is now decided per subject rather than
            // program-globally. A computed publish is admitted only
            // under a wildcard declaration and enforced against it
            // at the publish site, so a hole declared `io.tcp.**`
            // cannot name an application wire. Asking globally meant
            // one stdlib call that publishes to a runtime-chosen
            // subject left every `depends:` declaration uncertified,
            // including on loci that never reach it (downstream
            // handoff). Unbounded residue
            // (an unfollowable interior call, a truncated frontier,
            // a fn-grain PUBLISHES hole) still answers yes for every
            // subject.
            if !computed_publishers.is_empty()
                && model.publish_hole_can_address(
                    &e.subjects[subject.index()].pattern,
                )
            {
                uncertain = true;
                witness.unknown_publishers = true;
            }
            // Who can publish into THIS subscription? Ordinary
            // publish rows, plus the ABSORBED publishes a stdlib
            // interior performs on behalf of the user fn that
            // reached it — both are first-class publishers and both
            // join the same delivery query.
            let absorbed: Vec<hale_model::Publish> = interior_pubs
                .iter()
                .flat_map(|(from, subjects)| {
                    subjects.iter().map(move |sid| {
                        hale_model::Publish {
                            function: FunctionId(*from),
                            subject: *sid,
                            // An interior publish carries no
                            // declared-topic link and no key domain
                            // the model records, so it widens like
                            // any unknown one.
                            declared_topic: None,
                            payload: hale_model::PayloadContractId(0),
                            site: 0,
                            in_loop: false,
                            key_domain: None,
                            disposition:
                                hale_model::keys::PublishDisposition::Default,
                            provenance: hale_model::ProvenanceId(0),
                        }
                    })
                })
                .collect();
            for p in r.publishes.iter().chain(absorbed.iter()) {
                let bound = bound_subs.iter().find(|(_, su, _)| su.handler == sub.handler && su.site == sub.site);
                let delivers = if let Some((.., b)) = bound {
                    b.takes(&e.subjects[p.subject.index()].pattern)
                } else {
                    crate::model_query::may_deliver(e, p, &sub)
                };
                if !delivers {
                    continue;
                }
                // Every LOCUS this publish can be reached FROM (a
                // free helper's publish belongs to its callers),
                // plus whether that caller search was COMPLETE.
                let (owners, caller_residue) = owning_loci(p.function);
                // Round 3: if the publishing function is reached
                // through an indirect call or an absorbed stdlib
                // hole, the known reverse graph has no edge and the
                // caller's inputs silently vanish. Monotone, like
                // the publisher residue: it can only turn a
                // would-be `holds` into `uncertified`, never a
                // proven omission into a pass.
                if caller_residue {
                    uncertain = true;
                    witness.unknown_callers = true;
                }
                for owner in owners {
                    let plocus = &e.loci[owner.index()];
                    if !seen_locus.insert(owner.0) {
                        continue;
                    }
                    for up in subs_of(owner.0) {
                        queue.push((
                            up,
                            Some((
                                plocus.display.clone(),
                                shown(subject.0),
                            )),
                        ));
                    }
                }
            }
        }

        // Which reached subjects the declaration does NOT name. A
        // selector resolves to typed ids at lowering, so this is an
        // id comparison — no name matching, and no second answer to
        // "what does this selector mean".
        let declared: BTreeSet<u32> = entries
            .iter()
            .flat_map(|sel| {
                sel.subjects
                    .iter()
                    .map(|s| s.0)
                    .chain(sel.topics.iter().map(|t| {
                        e.topics[t.index()].subject.0
                    }))
                    .collect::<Vec<_>>()
            })
            .collect();
        // An entry that resolved to nothing names no subject in
        // this application. Static invalidity DOMINATES: the old
        // engine matched declared entries by NAME, so an unresolved
        // one silently covered nothing and every reached subject
        // came back as an omission — a violation report about the
        // subjects, when the actual defect is the typo. A law whose
        // operands do not resolve cannot be certified against, and
        // it cannot be violated either.
        let unresolved: Vec<&hale_model::BusSelector> = entries
            .iter()
            .filter(|sel| sel.subjects.is_empty() && sel.topics.is_empty())
            .collect();
        if !unresolved.is_empty() {
            let names: Vec<String> =
                unresolved.iter().map(|s| s.name.clone()).collect();
            diags.push(Diag::ty(
                claim_span(row.provenance),
                format!(
                    "declared dependency set is invalid: `{}` names `{}`, which is not a topic or subject in this application — so the set constrains nothing and cannot be judged. Name a declared topic, or remove the entry.",
                    decl.display,
                    names.join("`, `")
                ),
            ));
            out.push((
                Judged {
                    ordinal: row.ordinal,
                    verdict: Verdict::Invalid,
                    diags,
                    foreign: Vec::new(),
                },
                witness,
            ));
            continue;
        }

        let mut undeclared: Vec<(u32, Option<(String, String)>)> = seen
            .iter()
            .filter(|(sid, _)| !declared.contains(sid))
            .map(|(sid, via)| (*sid, via.clone()))
            .collect();
        undeclared.sort_by_key(|(sid, _)| *sid);
        for (sid, via) in &undeclared {
            let path = match via {
                Some((locus, into)) => format!(
                    " Path: subject `{}` -> `{}` -> subject `{}` -> `{}`.",
                    shown(*sid),
                    locus,
                    into,
                    decl.display
                ),
                None => format!(
                    " It is subscribed directly by `{}`.",
                    decl.display
                ),
            };
            diags.push(Diag::ty(
                claim_span(row.provenance),
                format!(
                    "declared dependency set violated: `{}` can \
                     transitively depend on `{}` through the bus, which \
                     its `@effects(depends: …)` does not declare.{} Add \
                     the subject to the set, or route the input through \
                     a subject this locus doesn't reach.",
                    decl.display,
                    shown(*sid),
                    path
                ),
            ));
        }

        // A KNOWN excess is an answer, whatever else is unknown —
        // the same precedence `causes:` settled on in round 2.
        let verdict = if !diags.is_empty() {
            Verdict::Violated
        } else if uncertain {
            // Round 3: never silent. `claim_law_diags_over` appends
            // diagnostics, not verdicts, so an unexplained
            // `Uncertified` compiled clean while the artifact
            // marked the document `law_failed` — and left the row
            // with no evidence for admission to find.
            let mut why: Vec<String> = Vec::new();
            if !witness.incomplete_endpoints.is_empty() {
                let subs: Vec<String> = witness
                    .incomplete_endpoints
                    .iter()
                    .map(|s| format!("`{}`", shown(s.0)))
                    .collect();
                why.push(format!(
                    "{} can be published into from outside this \
                     application (an inbound route or an opaque \
                     boundary)",
                    subs.join(", ")
                ));
            }
            if witness.unknown_publishers {
                why.push(
                    "a publish whose subject the compiler could not \
                     name may address a wire this locus subscribes \
                     to"
                        .to_string(),
                );
            }
            if witness.unknown_callers {
                why.push(
                    "a publishing function is reachable through a \
                     call the compiler cannot follow, so its \
                     callers' own inputs cannot be enumerated"
                        .to_string(),
                );
            }
            if why.is_empty() {
                why.push(
                    "part of the backward closure is not modelled"
                        .to_string(),
                );
            }
            diags.push(Diag::ty(
                claim_span(row.provenance),
                format!(
                    "declared dependency set cannot be certified: \
                     `{}` is reached from a closure this model does \
                     not fully know — {}. The law is neither kept \
                     nor broken here; close the endpoint, resolve \
                     the call, or name the subject.",
                    decl.display,
                    why.join("; ")
                ),
            ));
            Verdict::Uncertified
        } else {
            Verdict::Holds
        };
        witness.incomplete_endpoints.sort();
        witness.incomplete_endpoints.dedup();
        out.push((
            Judged {
                ordinal: row.ordinal,
                verdict,
                diags,
                foreign: Vec::new(),
            },
            witness,
        ));
    }
    out
}

/// F.69 (GH #2224): `forbid builds(G, T { f, … })` — no construction site
/// a body of `G` reaches sets a named field of `T`. The walk starts at the
/// group's functions and its loci, follows every call row (direct and
/// interface dispatch; a `ViaStdlib` contraction is the absorption's, not a
/// step) and every program-locus literal a reached body holds into the
/// built locus's own rows and the hooks building it runs
/// (`builds::HOOKS_A_BUILD_RUNS`), and reads the `builds` rows of
/// everything reached. A row of `T` setting a named field is the
/// violation's witness, with the path the walk took; a row the walk
/// cannot see through — an unknown type, an opaque standard-library
/// locus setting a named field, an assignment through an untypable
/// receiver — or a call the walk cannot follow (an indirect call, an
/// untyped receiver) leaves the claim `uncertified`, naming the site and
/// why. A known violation outranks an unknown.
pub fn judge_forbid_builds(
    table: &ClaimIrTable,
    model: &ApplicationModel,
    source_bases: &[u32],
) -> Vec<Judged> {
    let e = &model.entities;
    let r = &model.relations;
    let claim_span = |pid: ProvenanceId| -> Span { span_of(&table.provenance, source_bases, pid) };
    let model_span = |pid: ProvenanceId| -> Span { span_of(&model.provenance, source_bases, pid) };
    let group_fns = group_fn_sets(model).fns;
    let locus_by_name: BTreeMap<&str, hale_model::LocusDeclId> =
        e.loci.iter().enumerate().map(|(i, l)| (l.name.as_str(), hale_model::LocusDeclId(i as u32))).collect();
    // The hooks building a locus runs, by locus.
    let mut hooks_of: BTreeMap<u32, Vec<FunctionId>> = BTreeMap::new();
    for mo in &r.member_of {
        if crate::builds::is_hook_a_build_runs(&e.functions[mo.function.index()].name) {
            hooks_of.entry(mo.locus.0).or_default().push(mo.function);
        }
    }
    // Per-fn call targets by authored site.
    let mut calls_of: BTreeMap<FunctionId, Vec<(u32, FunctionId, bool)>> = BTreeMap::new();
    for c in &r.calls {
        let dispatch = match &c.dispatch {
            DispatchKind::Direct => false,
            DispatchKind::Interface { .. } => true,
            DispatchKind::ViaStdlib => continue,
        };
        calls_of.entry(c.from).or_default().push((c.site, c.to, dispatch));
    }
    for v in calls_of.values_mut() {
        v.sort();
    }
    // The earliest call hole of a fn, by authored site: what the walk
    // cannot follow out of it.
    let mut hole_of: BTreeMap<FunctionId, (u32, String)> = BTreeMap::new();
    for h in &model.holes {
        let EntityRef::Function(f) = h.at else { continue };
        if !h.hides.intersects(hale_model::RelationSet::CALLS) {
            continue;
        }
        let what = match &h.kind {
            HoleKind::IndirectCall => "calls through a function value, whose target is not knowable statically".to_string(),
            HoleKind::UntypedReceiver { callee } => format!("calls `{callee}` on a receiver the compiler cannot type, so the walk cannot follow the edge"),
            _ => h.reason.clone(),
        };
        let site = h.authored_site.unwrap_or(u32::MAX);
        let slot = hole_of.entry(f).or_insert((site, what.clone()));
        if site < slot.0 {
            *slot = (site, what);
        }
    }
    let mut rows_of: BTreeMap<EntityRef, Vec<&hale_model::Builds>> = BTreeMap::new();
    for b in &r.builds {
        rows_of.entry(b.owner).or_default().push(b);
    }
    let fn_disp = |f: FunctionId| e.functions[f.index()].display.clone();
    let locus_disp = |l: u32| e.loci[l as usize].display.clone();
    let group_decl_names: Vec<&str> = e.groups.iter().map(|g| g.display.as_str()).collect();
    let fn_by_name: BTreeMap<&str, FunctionId> = e.functions.iter().enumerate().map(|(i, f)| (f.name.as_str(), FunctionId(i as u32))).collect();
    // The functions an evaluated default runs: the call rows among `rows`.
    let runs = |rows: &[&hale_model::Builds]| -> Vec<FunctionId> {
        rows.iter()
            .filter(|b| b.how == hale_model::BuildKind::Call)
            .filter_map(|b| b.ty.name().and_then(|n| fn_by_name.get(n).copied()))
            .collect()
    };

    let mut out = Vec::new();
    for row in &table.rows {
        let ClaimIr::ForbidBuilds { group, ty, fields } = &row.law else { continue };
        let mut diags: Vec<Diag> = Vec::new();
        let row_span = claim_span(row.provenance);
        let outside = outside_world(model, row);
        let judged = |verdict: Verdict, diags: Vec<Diag>| Judged { ordinal: row.ordinal, verdict, diags, foreign: Vec::new() };
        // ---- validation ----
        let mut ok = true;
        if group.group.is_none() {
            let mut near: Vec<&&str> = group_decl_names.iter().filter(|g| crate::effects::close(g, &group.name.display)).collect();
            near.sort();
            let hint = match near.first() {
                Some(n) => format!(" Did you mean `{}`?", n),
                None => String::new(),
            };
            diags.push(Diag::ty(
                claim_span(group.provenance),
                format!(
                    "claim `{}` names group `{}`, which is never declared. Add `group {} = {{ … }};` at the top level.{}",
                    row.name, group.name.display, group.name.display, hint
                ),
            ));
            ok = false;
        }
        if !ty.resolved {
            diags.push(Diag::ty(
                claim_span(ty.provenance),
                format!(
                    "claim `{}` names type `{}`, which is never declared: name a locus or struct type of the program, an imported seed's through its alias, or a standard-library path (`std::http::BodyReader`)",
                    row.name, ty.name.display
                ),
            ));
            ok = false;
        } else if let Some(l) = locus_by_name.get(ty.name.raw.as_str()) {
            // A locus the model declares: the named fields are its params.
            // A locus with no params has no field at all: every named field
            // is refused, as one the params lack is.
            let params = &e.loci[l.index()].params;
            for f in fields {
                if !params.iter().any(|p| &p.name == f) {
                    let has = if params.is_empty() {
                        "it has no params".to_string()
                    } else {
                        format!("its params are {}", params.iter().map(|p| format!("`{}`", p.name)).collect::<Vec<_>>().join(", "))
                    };
                    diags.push(Diag::ty(
                        claim_span(ty.provenance),
                        format!("claim `{}`: `{}` has no field `{}` — {}", row.name, ty.name.display, f, has),
                    ));
                    ok = false;
                }
            }
        }
        if !ok || !domain_is_judgable(table, group) {
            out.push(judged(Verdict::Invalid, diags));
            continue;
        }
        let gid = group.group.unwrap();
        let roots: &BTreeSet<FunctionId> = group_fns.get(&gid).unwrap_or(&EMPTY_FNS);
        let group_loci: BTreeSet<u32> = r
            .group_members
            .iter()
            .filter(|gm| gm.group == gid)
            .filter_map(|gm| match gm.member {
                EntityRef::LocusDecl(l) => Some(l.0),
                _ => None,
            })
            .collect();
        // ---- the walk: the shared engine, over fns by call and by build ----
        // A step is a call row, or a hook of a locus the body builds a
        // literal of (the step into what building the locus runs).
        #[derive(Clone, Debug)]
        enum BuildStep {
            Call,
            Build(u32),
        }
        // The rows of a locus a literal supplying `supplied` evaluates: every
        // row but those in the default of a param the literal sets.
        let evaluated = |l: u32, supplied: &[String]| -> Vec<&hale_model::Builds> {
            rows_of
                .get(&EntityRef::LocusDecl(hale_model::LocusDeclId(l)))
                .map(|v| v.as_slice())
                .unwrap_or(&[])
                .iter()
                .copied()
                .filter(|b| b.default_of.as_ref().is_none_or(|p| !supplied.contains(p)))
                .collect()
        };
        // A literal of a program locus the model declares (an interior is
        // opaque and not a step; a field assignment builds nothing).
        let built_locus = |b: &hale_model::Builds| -> Option<u32> {
            if b.how != hale_model::BuildKind::Literal {
                return None;
            }
            match &b.ty {
                hale_model::BuiltType::Known { name, opaque: false, .. } => locus_by_name.get(name.as_str()).map(|l| l.0),
                _ => None,
            }
        };
        // The rows an owner holds, whole.
        let whole = |o: EntityRef| -> Vec<&hale_model::Builds> { rows_of.get(&o).map(|v| v.to_vec()).unwrap_or_default() };
        // The loci evaluating `rows` builds: the loci of their literals, each
        // with the params the literal supplies, and transitively the loci the
        // defaults they evaluate build — with the chain of loci the walk took.
        let built_from = |rows: &[&hale_model::Builds]| -> Vec<(u32, Vec<String>, Vec<u32>)> {
            let mut out: Vec<(u32, Vec<String>, Vec<u32>)> = Vec::new();
            let mut queue: Vec<(u32, Vec<String>, Vec<u32>)> =
                rows.iter().filter_map(|b| built_locus(b).map(|l| (l, b.fields.clone(), vec![l]))).collect();
            while let Some((l, supplied, chain)) = queue.pop() {
                if out.iter().any(|(ol, os, _)| *ol == l && *os == supplied) {
                    continue;
                }
                for b in evaluated(l, &supplied) {
                    if let Some(m) = built_locus(b) {
                        let mut c = chain.clone();
                        c.push(m);
                        queue.push((m, b.fields.clone(), c));
                    }
                }
                out.push((l, supplied, chain));
            }
            out.sort();
            out
        };
        let built_by = |f: FunctionId| built_from(&whole(EntityRef::Function(f)));
        // What building each of `built` runs: its hooks, and the functions
        // the defaults it evaluates call.
        let runs_of_builds = |built: &[(u32, Vec<String>, Vec<u32>)]| -> Vec<(FunctionId, u32)> {
            let mut out: Vec<(FunctionId, u32)> = Vec::new();
            for (l, supplied, _) in built {
                for h in hooks_of.get(l).map(|v| v.as_slice()).unwrap_or(&[]) {
                    out.push((*h, *l));
                }
                for g in runs(&evaluated(*l, supplied)) {
                    out.push((g, *l));
                }
            }
            out
        };
        let named = |set: &[String]| -> Vec<String> { set.iter().filter(|f| fields.contains(f)).cloned().collect() };
        // An interior can build a standard-library type, never a program's
        // own: an opaque row matters to a law over the former alone.
        let std_ty = crate::builds::is_stdlib_type(&ty.name.raw);
        // What a row is to this law: the violation's witness, a site the
        // walk cannot see through, or nothing.
        #[derive(PartialEq, Eq, Clone, Copy)]
        enum Kind {
            Violation,
            Unknown,
        }
        let kind_of = |b: &hale_model::Builds| -> Option<Kind> {
            if named(&b.fields).is_empty() {
                // A literal the walk could not see into at all (its
                // defaults nest past the depth it follows) sets fields it
                // cannot name: unknown to every law.
                return match &b.ty {
                    hale_model::BuiltType::Unknown(_) if b.fields.is_empty() => Some(Kind::Unknown),
                    _ => None,
                };
            }
            match &b.ty {
                hale_model::BuiltType::Known { name, .. } if *name == ty.name.raw => Some(Kind::Violation),
                hale_model::BuiltType::Known { opaque: true, .. } if std_ty => Some(Kind::Unknown),
                hale_model::BuiltType::Known { .. } => None,
                hale_model::BuiltType::Unknown(_) => Some(Kind::Unknown),
            }
        };
        // Whether an owner's rows, or the rows of the loci a fn builds,
        // hold a row of the kind.
        let owner_has = |owner: &EntityRef, k: Kind| -> bool {
            rows_of.get(owner).map(|v| v.as_slice()).unwrap_or(&[]).iter().any(|b| kind_of(b) == Some(k))
        };
        let fn_has = |f: FunctionId, k: Kind| -> bool {
            owner_has(&EntityRef::Function(f), k)
                || built_by(f).iter().any(|(l, supplied, _)| evaluated(*l, supplied).iter().any(|b| kind_of(b) == Some(k)))
        };
        // The walk's roots: the group's functions, and what the group's own
        // loci run when built — the functions their defaults call, the hooks
        // and the calls of every locus those defaults build.
        let mut all_roots: BTreeSet<FunctionId> = roots.clone();
        for l in &group_loci {
            let own = whole(EntityRef::LocusDecl(hale_model::LocusDeclId(*l)));
            all_roots.extend(runs(&own));
            all_roots.extend(runs_of_builds(&built_from(&own)).into_iter().map(|(g, _)| g));
        }
        let ordered_roots: Vec<FunctionId> = {
            let mut v: Vec<FunctionId> = all_roots.iter().copied().collect();
            v.sort_by_key(|f| {
                let raw = &e.functions[f.index()].name;
                match raw.rsplit_once("::") {
                    Some((l, m)) => (1u8, l.to_string(), m.to_string()),
                    None => (0u8, String::new(), raw.clone()),
                }
            });
            v
        };
        let walk = |k: Kind| -> model_graph::Search<FunctionId, BuildStep, String> {
            model_graph::search(
                ordered_roots.iter().copied(),
                |f: &FunctionId| {
                    let mut edges: Vec<(FunctionId, BuildStep)> = Vec::new();
                    for (_, to, dispatch) in calls_of.get(f).map(|v| v.as_slice()).unwrap_or(&[]) {
                        if *dispatch && outside.contains(to) {
                            continue;
                        }
                        edges.push((*to, BuildStep::Call));
                    }
                    // The functions the defaults this body evaluates call.
                    for g in runs(&whole(EntityRef::Function(*f))) {
                        edges.push((g, BuildStep::Call));
                    }
                    for (g, l) in runs_of_builds(&built_by(*f)) {
                        edges.push((g, BuildStep::Build(l)));
                    }
                    match hole_of.get(f) {
                        Some((_, what)) => model_graph::Visit::partial(edges, what.clone()),
                        None => model_graph::Visit::edges(edges),
                    }
                },
                |f: &FunctionId| fn_has(*f, k),
                |_| false,
                None,
                // A known counterexample beats a refusal: the hole decides
                // only when no witness is found.
                HolePolicy::PathWins,
            )
        };
        // The path the walk took to a fn, from a root.
        let path_to = |parent: &BTreeMap<FunctionId, (FunctionId, BuildStep)>, f: FunctionId| -> String {
            let mut chain: Vec<String> = vec![fn_disp(f)];
            let mut cur = f;
            while let Some((p, step)) = parent.get(&cur) {
                match step {
                    BuildStep::Call => chain.push(fn_disp(*p)),
                    BuildStep::Build(l) => chain.push(format!("{} builds `{} {{ }}`", fn_disp(*p), locus_disp(*l))),
                }
                cur = *p;
            }
            chain.reverse();
            chain.join(" → ")
        };
        let list = |fs: &[String]| fs.iter().map(|f| format!("`{f}`")).collect::<Vec<_>>().join(", ");
        let owner_disp = |owner: &EntityRef| -> String {
            match owner {
                EntityRef::Function(f) => fn_disp(*f),
                EntityRef::LocusDecl(l) => locus_disp(l.0),
                _ => String::new(),
            }
        };
        // The rows of an owner that are of the kind, each rendered with how
        // it was reached.
        let describe = |owner: &EntityRef, rows: &[&hale_model::Builds], via: &str, k: Kind, out: &mut Vec<(String, Span)>| {
            for b in rows.iter().copied() {
                if kind_of(b) != Some(k) {
                    continue;
                }
                let hit = named(&b.fields);
                let who = owner_disp(owner);
                let sp = model_span(b.provenance);
                let text = match (&b.ty, b.how) {
                    (hale_model::BuiltType::Known { name, .. }, hale_model::BuildKind::Literal) if *name == ty.name.raw => {
                        format!("`{who}` builds `{}` setting {}{via}", ty.name.display, list(&hit))
                    }
                    (hale_model::BuiltType::Known { name, .. }, hale_model::BuildKind::Assign) if *name == ty.name.raw => {
                        format!("`{who}` assigns {} of a `{}`{via}", list(&hit), ty.name.display)
                    }
                    (hale_model::BuiltType::Known { display, .. }, how) => format!(
                        "`{who}` {} `{display}` setting {}{via}, a standard-library locus whose defaults and hooks the walk does not enter",
                        how.verb(),
                        list(&hit)
                    ),
                    (hale_model::BuiltType::Unknown(what), _) if hit.is_empty() => {
                        format!("`{who}` builds a literal the walk cannot see into{via}: {what}")
                    }
                    (hale_model::BuiltType::Unknown(what), how) => {
                        format!("`{who}` {} {} on a type the walk cannot resolve{via}: {what}", how.verb(), list(&hit))
                    }
                };
                out.push((text, sp));
            }
        };
        // A fn's own rows, and the rows of the loci it builds.
        let describe_fn = |parent: &BTreeMap<FunctionId, (FunctionId, BuildStep)>, f: FunctionId, k: Kind, out: &mut Vec<(String, Span)>| {
            let via = if all_roots.contains(&f) && !parent.contains_key(&f) { String::new() } else { format!(" (reached from `{}`: {})", group.name.display, path_to(parent, f)) };
            describe(&EntityRef::Function(f), &whole(EntityRef::Function(f)), &via, k, out);
            for (l, supplied, chain) in built_by(f) {
                let builds = chain.iter().map(|c| format!(" builds `{} {{ }}`", locus_disp(*c))).collect::<String>();
                let via = format!(" (reached from `{}`: {}{})", group.name.display, path_to(parent, f), builds);
                describe(&EntityRef::LocusDecl(hale_model::LocusDeclId(l)), &evaluated(l, &supplied), &via, k, out);
            }
        };
        let mut outside_rows: Vec<(String, Span)> = Vec::new();
        let mut unknown: Vec<(String, Span)> = Vec::new();
        // The group's own loci first: their rows need no walk.
        // A group locus's rows, whole, and the rows of every locus they
        // build, as building them evaluates them.
        let describe_locus = |l: u32, k: Kind, out: &mut Vec<(String, Span)>| {
            let own = whole(EntityRef::LocusDecl(hale_model::LocusDeclId(l)));
            describe(&EntityRef::LocusDecl(hale_model::LocusDeclId(l)), &own, "", k, out);
            for (m, supplied, chain) in built_from(&own) {
                let builds = chain.iter().map(|c| format!(" builds `{} {{ }}`", locus_disp(*c))).collect::<String>();
                let via = format!(" (reached from `{}`: {}{})", group.name.display, locus_disp(l), builds);
                describe(&EntityRef::LocusDecl(hale_model::LocusDeclId(m)), &evaluated(m, &supplied), &via, k, out);
            }
        };
        for l in &group_loci {
            describe_locus(*l, Kind::Violation, &mut outside_rows);
        }
        // Then the first function the walk finds a witness in, with the
        // path it took there.
        match walk(Kind::Violation) {
            model_graph::Search::Found { hit, parent } => describe_fn(&parent, hit, Kind::Violation, &mut outside_rows),
            model_graph::Search::Saturated { .. } => unknown.push((format!("the walk from `{}` was abandoned at its step ceiling", group.name.display), row_span)),
            model_graph::Search::NotFound | model_graph::Search::Uncertified { .. } => {}
        }
        if outside_rows.is_empty() {
            for l in &group_loci {
                describe_locus(*l, Kind::Unknown, &mut unknown);
            }
            match walk(Kind::Unknown) {
                model_graph::Search::Found { hit, parent } => describe_fn(&parent, hit, Kind::Unknown, &mut unknown),
                model_graph::Search::Uncertified { at, hole, parent } => {
                    let via = if roots.contains(&at) { String::new() } else { format!(" (reached from `{}`: {})", group.name.display, path_to(&parent, at)) };
                    unknown.push((format!("`{}`{via} {hole}", fn_disp(at)), row_span));
                }
                model_graph::Search::Saturated { .. } => unknown.push((format!("the walk from `{}` was abandoned at its step ceiling", group.name.display), row_span)),
                model_graph::Search::NotFound => {}
            }
        }
        if !outside_rows.is_empty() {
            let mut d = Diag::ty(
                row_span,
                format!(
                    "claim `{}` violated: {} — no literal of `{}` in a body of `{}` may set {}",
                    row.name,
                    outside_rows.iter().map(|(m, _)| m.as_str()).collect::<Vec<_>>().join("; "),
                    ty.name.display,
                    group.name.display,
                    list(fields)
                ),
            );
            d.related.extend(outside_rows.iter().map(|(_, sp)| hale_syntax::Related {
                span: *sp,
                label: "the construction".to_string(),
                origin: hale_syntax::SpanOrigin::Seed,
            }));
            diags.push(d);
            out.push(judged(Verdict::Violated, diags));
            continue;
        }
        if !unknown.is_empty() {
            let mut d = Diag::ty(
                row_span,
                format!(
                    "claim `{}` cannot be certified: {}. An unresolvable site fails closed — resolve the call, type the receiver, or name the type the literal builds",
                    row.name,
                    unknown.iter().map(|(m, _)| m.as_str()).collect::<Vec<_>>().join("; ")
                ),
            );
            d.related.extend(unknown.iter().filter(|(_, sp)| *sp != row_span).map(|(_, sp)| hale_syntax::Related {
                span: *sp,
                label: "the site".to_string(),
                origin: hale_syntax::SpanOrigin::Seed,
            }));
            diags.push(d);
            out.push(judged(Verdict::Uncertified, diags));
            continue;
        }
        out.push(judged(Verdict::Holds, diags));
    }
    out
}

/// F.69 (GH #2226): `forbid flows(T.f, args(G))` / `forbid flows(T,
/// args(G))` — explicit information flow of the mediation kind. The
/// sources are the values of the law's source: for a field, every read of
/// `T.f`, and every argument or receiver of a call outside the program (or
/// one the walk cannot follow) whose value holds a `T` — the call may read
/// the field out of it; for a whole type, every value whose type holds a
/// `T`. A sink is an argument or a receiver of a call to a member of `G` —
/// a function of the group, or a call into a standard-library module it
/// holds. The walk is the model's data dependences (`flow_edges`), crossed
/// at a call by the callee's summary (`dependence::FlowIndex`): a source
/// reaching a sink, or a sink handed a value that holds `T` itself, is
/// `violated`, with the path as the witness; a source reaching a place the
/// walk does not follow (a `Store`) or a call it cannot (an `Unknown`
/// callee), or a value the checker left untyped (which may hold the
/// source) reaching a sink, a store or an unknown call, is `uncertified`,
/// naming the site and why. A known violation outranks an unknown.
pub fn judge_forbid_flows(table: &ClaimIrTable, model: &ApplicationModel, source_bases: &[u32]) -> Vec<Judged> {
    let mut out = Vec::new();
    if !table.rows.iter().any(|r| matches!(r.law, ClaimIr::ForbidFlows { .. })) {
        return out;
    }
    let e = &model.entities;
    let r = &model.relations;
    let claim_span = |pid: ProvenanceId| -> Span { span_of(&table.provenance, source_bases, pid) };
    let model_span = |pid: ProvenanceId| -> Span { span_of(&model.provenance, source_bases, pid) };
    let group_fns = group_fn_sets(model).fns;
    let group_decl_names: Vec<&str> = e.groups.iter().map(|g| g.display.as_str()).collect();
    let ix = crate::dependence::FlowIndex::new(model);
    // Each world's summaries, once: a law an imported main owns reads its
    // world's (a host's implementation is no callee there), every other
    // law the program's.
    let mut sums_by_world: BTreeMap<BTreeSet<FunctionId>, BTreeMap<FunctionId, crate::dependence::Summary>> = BTreeMap::new();
    let fn_disp = |f: FunctionId| e.functions[f.index()].display.clone();
    let owner_disp = |o: &EntityRef| -> String {
        match o {
            EntityRef::Function(f) => fn_disp(*f),
            EntityRef::LocusDecl(l) => e.loci[l.index()].display.clone(),
            _ => String::new(),
        }
    };
    for row in &table.rows {
        let ClaimIr::ForbidFlows { source, field, sinks } = &row.law else { continue };
        let mut diags: Vec<Diag> = Vec::new();
        let row_span = claim_span(row.provenance);
        let judged = |verdict: Verdict, diags: Vec<Diag>| Judged { ordinal: row.ordinal, verdict, diags, foreign: Vec::new() };
        // ---- validation ----
        let mut ok = true;
        if sinks.group.is_none() {
            let mut near: Vec<&&str> = group_decl_names.iter().filter(|g| crate::effects::close(g, &sinks.name.display)).collect();
            near.sort();
            let hint = match near.first() {
                Some(n) => format!(" Did you mean `{}`?", n),
                None => String::new(),
            };
            diags.push(Diag::ty(
                claim_span(sinks.provenance),
                format!(
                    "claim `{}` names group `{}`, which is never declared. Add `group {} = {{ … }};` at the top level, or name a stdlib module inline (`args(std::log::*)`).{}",
                    row.name, sinks.name.display, sinks.name.display, hint
                ),
            ));
            ok = false;
        }
        if !source.resolved {
            diags.push(Diag::ty(
                claim_span(source.provenance),
                format!(
                    "claim `{}` names type `{}`, which is never declared: name a type or locus of the program, an imported seed's through its alias, or a standard-library path (`std::secret::Credential`)",
                    row.name, source.name.display
                ),
            ));
            ok = false;
        } else if let Some(f) = field.as_ref().filter(|f| !f.resolved) {
            diags.push(Diag::ty(
                claim_span(f.provenance),
                format!(
                    "claim `{}`: `{}` has no field `{}` — name a field of the record type or a param of the locus, or drop `.{}` to name the whole type",
                    row.name, source.name.display, f.name.display, f.name.display
                ),
            ));
            ok = false;
        }
        if !ok || !domain_is_judgable(table, sinks) {
            out.push(judged(Verdict::Invalid, diags));
            continue;
        }
        let gid = sinks.group.unwrap();
        let sink_fns: &BTreeSet<FunctionId> = group_fns.get(&gid).unwrap_or(&EMPTY_FNS);
        let sink_modules: Vec<&str> = r
            .group_selectors
            .iter()
            .filter(|gs| gs.group == gid)
            .filter_map(|gs| match &gs.selector {
                hale_model::SelectorForm::StdModule { module, .. } => Some(module.as_str()),
                _ => None,
            })
            .collect();
        let outside = outside_world(model, row);
        // The declarations outside the law's world: its functions, and its
        // loci, whose own roots (a param's default, a failure handler) are
        // no part of it either.
        let outside_owners: BTreeSet<EntityRef> = outside
            .iter()
            .map(|f| EntityRef::Function(*f))
            .chain(outside_world_loci(model, row).into_iter().map(EntityRef::LocusDecl))
            .collect();
        let in_world = |o: &EntityRef| !outside_owners.contains(o);
        let ty = source.name.raw.as_str();
        let fname: Option<&str> = field.as_ref().map(|f| f.name.raw.as_str());
        let source_disp = match field {
            Some(f) => format!("{}.{}", source.name.display, f.name.display),
            None => source.name.display.clone(),
        };
        // ---- what each call is to the law ----
        let is_sink_callee = |c: &FlowCallee| match c {
            FlowCallee::Function(f) => sink_fns.contains(f),
            FlowCallee::Outside(p) => sink_modules.iter().any(|m| p.strip_prefix(m).is_some_and(|rest| rest.starts_with("::"))),
            FlowCallee::Unknown(_) => false,
        };
        let call_of = |n: &FlowNode| -> Option<u32> {
            match n {
                FlowNode::Arg { call, .. } | FlowNode::Receiver { call } => Some(*call),
                _ => None,
            }
        };
        let sink_call = |o: EntityRef, n: &FlowNode| call_of(n).and_then(|c| ix.callees(o, c).iter().find(|x| is_sink_callee(x)).map(|x| (*x).clone()));
        let unknown_call = |o: EntityRef, n: &FlowNode| -> Option<String> {
            let c = call_of(n)?;
            ix.callees(o, c).iter().find_map(|x| match x {
                FlowCallee::Unknown(w) => Some(w.clone()),
                _ => None,
            })
        };
        let leaves_program = |o: EntityRef, n: &FlowNode| call_of(n).is_some_and(|c| ix.callees(o, c).iter().any(|x| !matches!(x, FlowCallee::Function(_))));
        let holds_ty = |t: &Option<FlowType>| matches!(t, Some(FlowType::Typed(ns)) if ns.iter().any(|x| x == ty));
        let untyped = |t: &Option<FlowType>| matches!(t, Some(FlowType::Untyped(_)));
        let value_kind = |n: &FlowNode| matches!(n, FlowNode::Param(_) | FlowNode::SelfValue | FlowNode::Result { .. } | FlowNode::Read { .. } | FlowNode::Value { .. });
        // ---- the sources: definite, and those an untyped value may be ----
        let mut definite: Vec<(EntityRef, FlowNode)> = Vec::new();
        let mut possible: Vec<(EntityRef, FlowNode)> = Vec::new();
        for n in r.flow_nodes.iter().filter(|n| in_world(&n.owner)) {
            let is_arg = call_of(&n.node).is_some();
            let at_sink = is_arg && sink_call(n.owner, &n.node).is_some();
            let read_of = match &n.detail {
                FlowDetail::Read { receiver, field: f } if Some(f.as_str()) == fname => Some(receiver.as_deref()),
                _ => None,
            };
            let def = match fname {
                // A read of the field, or a value holding the type handed
                // to a call outside the program or to a sink.
                Some(_) => read_of == Some(Some(ty)) || (is_arg && holds_ty(&n.ty) && (at_sink || leaves_program(n.owner, &n.node))),
                // A value holding the type.
                None => (value_kind(&n.node) && holds_ty(&n.ty)) || (at_sink && holds_ty(&n.ty)),
            };
            let poss = match fname {
                Some(_) => read_of == Some(None) || (is_arg && untyped(&n.ty) && (at_sink || leaves_program(n.owner, &n.node))),
                None => (value_kind(&n.node) || at_sink) && untyped(&n.ty),
            };
            if def {
                definite.push((n.owner, n.node.clone()));
            } else if poss {
                possible.push((n.owner, n.node.clone()));
            }
        }
        // ---- the walk ----
        let node_row = |o: EntityRef, n: &FlowNode| ix.node(o, n);
        let path_text = |reach: &crate::dependence::Reach, at: &(EntityRef, FlowNode)| -> String {
            let mut owners: Vec<String> = Vec::new();
            for (o, _) in reach.path(at) {
                let d = owner_disp(&o);
                if owners.last() != Some(&d) {
                    owners.push(d);
                }
            }
            owners.join(" → ")
        };
        let origin_text = |reach: &crate::dependence::Reach, at: &(EntityRef, FlowNode)| -> (String, Option<Span>) {
            let path = reach.path(at);
            let Some((o, n)) = path.first() else { return (String::new(), None) };
            let row = node_row(*o, n);
            let what = match (row.map(|x| &x.detail), n) {
                (Some(FlowDetail::Read { field: f, .. }), _) => format!("a read of `.{f}` in `{}`", owner_disp(o)),
                (_, FlowNode::Arg { index, .. }) => format!("argument {} of a call in `{}`, a value holding a `{}`", index + 1, owner_disp(o), source.name.display),
                (_, FlowNode::Receiver { .. }) => format!("the receiver of a call in `{}`, a value holding a `{}`", owner_disp(o), source.name.display),
                (_, FlowNode::Param(i)) => format!("parameter {} of `{}`", i + 1, owner_disp(o)),
                (_, FlowNode::SelfValue) => format!("`self` in `{}`", owner_disp(o)),
                (_, FlowNode::Result { .. }) => format!("a call's value in `{}`", owner_disp(o)),
                (Some(FlowDetail::Note(w)), _) => format!("{w} in `{}`", owner_disp(o)),
                _ => format!("a value in `{}`", owner_disp(o)),
            };
            (what, row.map(|x| model_span(x.provenance)))
        };
        let arg_text = |n: &FlowNode| match n {
            FlowNode::Arg { index, .. } => format!("as argument {}", index + 1),
            _ => "as its receiver".to_string(),
        };
        let callee_disp = |c: &FlowCallee| match c {
            FlowCallee::Function(f) => fn_disp(*f),
            FlowCallee::Outside(p) => p.clone(),
            FlowCallee::Unknown(w) => w.clone(),
        };
        let sums = sums_by_world.entry(outside.clone()).or_insert_with(|| ix.summaries_within(&outside));
        let sums: &BTreeMap<FunctionId, crate::dependence::Summary> = sums;
        let reach = ix.reach_within(sums, definite.iter().cloned(), &outside_owners);
        let mut violations: Vec<(String, Vec<(Span, &'static str)>)> = Vec::new();
        let mut unknown: Vec<(String, Vec<(Span, &'static str)>)> = Vec::new();
        for (at, _) in reach.reached.iter() {
            let (o, n) = at;
            if let Some(callee) = sink_call(*o, n) {
                let (from, from_sp) = origin_text(&reach, at);
                let mut spans: Vec<(Span, &'static str)> = Vec::new();
                if let Some(row) = node_row(*o, n) {
                    spans.push((model_span(row.provenance), "the argument"));
                }
                if let Some(sp) = from_sp {
                    spans.push((sp, "the source"));
                }
                let direct = reach.reached.get(at).is_some_and(|(_, s)| matches!(s, crate::dependence::Step::Origin));
                let text = if direct && read_of_none(node_row(*o, n)) {
                    format!("`{}` passes a value holding a `{}` to `{}` {}", owner_disp(o), source.name.display, callee_disp(&callee), arg_text(n))
                } else {
                    format!("`{}` passes a value of `{source_disp}` to `{}` {} (from {from}: {})", owner_disp(o), callee_disp(&callee), arg_text(n), path_text(&reach, at))
                };
                violations.push((text, spans));
            }
        }
        if violations.is_empty() {
            for (at, _) in reach.reached.iter() {
                let (o, n) = at;
                let (from, from_sp) = origin_text(&reach, at);
                let site = |why: String, label: &'static str| {
                    let mut spans: Vec<(Span, &'static str)> = Vec::new();
                    if let Some(row) = node_row(*o, n) {
                        spans.push((model_span(row.provenance), label));
                    }
                    if let Some(sp) = from_sp {
                        spans.push((sp, "the source"));
                    }
                    (why, spans)
                };
                if let FlowNode::Store { .. } = n {
                    let note = match node_row(*o, n).map(|x| &x.detail) {
                        Some(FlowDetail::Note(w)) => w.clone(),
                        _ => "a place the walk does not follow".to_string(),
                    };
                    unknown.push(site(format!("a value of `{source_disp}` reaches {note} in `{}` (from {from}: {})", owner_disp(o), path_text(&reach, at)), "the store"));
                } else if let Some(why) = unknown_call(*o, n) {
                    unknown.push(site(
                        format!("`{}` passes a value of `{source_disp}` to a call the walk cannot follow {}: {why} (from {from}: {})", owner_disp(o), arg_text(n), path_text(&reach, at)),
                        "the call",
                    ));
                }
            }
            if unknown.is_empty() {
                let maybe = ix.reach_within(sums, possible.iter().cloned(), &outside_owners);
                for (at, _) in maybe.reached.iter() {
                    let (o, n) = at;
                    let bad = matches!(n, FlowNode::Store { .. }) || sink_call(*o, n).is_some() || unknown_call(*o, n).is_some();
                    if !bad {
                        continue;
                    }
                    let (from, from_sp) = origin_text(&maybe, at);
                    let why = match maybe.path(at).first().and_then(|(po, pn)| node_row(*po, pn)).map(|x| (&x.ty, &x.detail)) {
                        Some((Some(FlowType::Untyped(w)), _)) => w.clone(),
                        Some((_, FlowDetail::Read { field: f, .. })) => format!("the read of `.{f}` on a receiver the checker did not type"),
                        _ => "a value the checker left untyped".to_string(),
                    };
                    let mut spans: Vec<(Span, &'static str)> = Vec::new();
                    if let Some(sp) = from_sp {
                        spans.push((sp, "the untyped value"));
                    }
                    let to = match (sink_call(*o, n), n) {
                        (Some(c), _) => format!("`{}` {}", callee_disp(&c), arg_text(n)),
                        (None, FlowNode::Store { .. }) => match node_row(*o, n).map(|x| &x.detail) {
                            Some(FlowDetail::Note(w)) => w.clone(),
                            _ => "a place the walk does not follow".to_string(),
                        },
                        _ => "a call the walk cannot follow".to_string(),
                    };
                    unknown.push((format!("{from} — {why}, which may hold `{}` — reaches {to} in `{}` ({})", source.name.display, owner_disp(o), path_text(&maybe, at)), spans));
                }
            }
        }
        let render = |items: &[(String, Vec<(Span, &'static str)>)]| -> (String, Vec<hale_syntax::Related>) {
            let shown: Vec<&str> = items.iter().take(3).map(|(t, _)| t.as_str()).collect();
            let more = if items.len() > 3 { format!("; and {} more", items.len() - 3) } else { String::new() };
            let related = items
                .iter()
                .take(3)
                .flat_map(|(_, sps)| sps.iter())
                .filter(|(sp, _)| *sp != row_span)
                .map(|(sp, label)| hale_syntax::Related { span: *sp, label: label.to_string(), origin: hale_syntax::SpanOrigin::Seed })
                .collect();
            (format!("{}{more}", shown.join("; ")), related)
        };
        if !violations.is_empty() {
            let (text, related) = render(&violations);
            let mut d = Diag::ty(
                row_span,
                format!("claim `{}` violated: {text} — no value of `{source_disp}` may be passed to a member of `{}`", row.name, sinks.name.display),
            );
            d.related.extend(related);
            diags.push(d);
            out.push(judged(Verdict::Violated, diags));
            continue;
        }
        if !unknown.is_empty() {
            let (text, related) = render(&unknown);
            let mut d = Diag::ty(
                row_span,
                format!(
                    "claim `{}` cannot be certified: {text}. A value the walk cannot follow fails closed — keep it out of locus state and bus payloads, resolve the call, or type the value",
                    row.name
                ),
            );
            d.related.extend(related);
            diags.push(d);
            out.push(judged(Verdict::Uncertified, diags));
            continue;
        }
        out.push(judged(Verdict::Holds, diags));
    }
    out
}

/// Whether a node is no field read: an argument the law names by its type,
/// not by a read it carries.
fn read_of_none(row: Option<&hale_model::FlowNodeRow>) -> bool {
    !matches!(row.map(|r| &r.detail), Some(FlowDetail::Read { .. }))
}
