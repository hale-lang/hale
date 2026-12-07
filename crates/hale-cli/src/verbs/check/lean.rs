//! `hale verify --lean <dir>`, `--lean-check <dir>` and `--check-lean <dir>`:
//! the generated Lean 4 package in which a program's model is a definition,
//! each certified claim a theorem, and each theorem's proof a certificate
//! the compiler emits here and HaleCore's verified checker re-checks
//! (spec/verification.md § Claims as theorems, decision F.69).
//!
//! The Hale source is the only input. Nothing here reads a `.lean` file
//! the author wrote: the package is regenerated from the model on every
//! emission, `--lean-check` refuses a directory that differs from a fresh
//! emission by one byte, and `--check-lean` refuses one whose files do not
//! carry the digests `MANIFEST.json` states. Lean never computes a
//! verdict the compiler did not: a theorem is emitted only for a law row
//! the judgment certified (`holds`), and a certificate Lean then refuses
//! is a soundness bug this verb fails the build over.
//!
//! The projection HaleCore's `Model` states carries the reachability
//! family (`forbid reaches` with `via`, `avoiding`, `during` and an
//! `effects(…)` destination over user functions, `only edges`), the
//! endpoint family (`require publishes|subscribes`, `count`), `cover
//! keys` and `cover topic in seed`, `no_silent_loss` over a topic or a
//! group, `require sealed`, `require attributed` and `require
//! separate_domains` (RFC #2332, LN1 and LN2). A certified row the
//! projection cannot carry (a stdlib-module group, a non-integer key, a
//! `cover keys` without an interval, an `effects(…)` destination whose
//! walk enters a stdlib interior, the `bound` and certificate families
//! LN2 has not reached) is not emitted and is named in the manifest with
//! its reason: it is never a theorem the kernel did not check.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::path::{Path, PathBuf};

use hale_frontend::snapshot::Snapshot;
use hale_model::keys::{
    KeyOnUnmatched, KeyPredicate, KeyValue, PublishDisposition, ShedPolicy,
};
use hale_model::{ApplicationModel, ClaimIr, CountCmpIr, EntityRef, SetIr};

/// HaleCore, the trusted base, as the compiler embeds it: the module
/// sources under `lean/HaleCore` at build time. A generated package
/// carries a copy, so it builds offline against exactly the checker whose
/// soundness this compiler's tree proved; `core_version` is their digest.
pub(crate) const HALECORE: &[(&str, &str)] = &[
    ("lean-toolchain", include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/../../lean/HaleCore/lean-toolchain"))),
    ("HaleCore.lean", include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/../../lean/HaleCore/HaleCore.lean"))),
    ("HaleCore/Version.lean", include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/../../lean/HaleCore/HaleCore/Version.lean"))),
    ("HaleCore/Model.lean", include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/../../lean/HaleCore/HaleCore/Model.lean"))),
    ("HaleCore/Claim.lean", include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/../../lean/HaleCore/HaleCore/Claim.lean"))),
    ("HaleCore/Check.lean", include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/../../lean/HaleCore/HaleCore/Check.lean"))),
];

/// `MANIFEST.json` `schema`: the layout and naming of the generated package.
/// Schema 2 (LN2): the model's sealed, phase, label, attribution,
/// placement, seed-topic and function-publish tables; `during`, the
/// `effects(…)` destination and the sealed, attributed, separate-domains,
/// seed-cover and group no-silent-loss claims; the `cover keys`
/// certificate is the stated rows; the manifest's `atoms` table.
pub(crate) const PACKAGE_SCHEMA: u32 = 2;

/// The digest of the embedded HaleCore: its file names and contents.
pub(crate) fn core_version() -> u64 {
    let mut bytes = Vec::new();
    for (path, text) in HALECORE {
        bytes.extend_from_slice(path.as_bytes());
        bytes.push(0);
        bytes.extend_from_slice(text.as_bytes());
        bytes.push(0);
    }
    // The one FNV fold (hale_graph::identity): a digest here is an identity
    // the package states, so it is the registry's fold, not a local one.
    hale_graph::identity::fnv64(&bytes)
}

/// The `ANALYSIS_SEMANTICS_VERSION` HaleCore's denotation was written
/// against (`HaleCore/Version.lean`).
pub(crate) fn core_semantics_version() -> Option<u32> {
    let text = HALECORE.iter().find(|(p, _)| *p == "HaleCore/Version.lean")?.1;
    let tail = text.split("def analysisSemanticsVersion : Nat :=").nth(1)?;
    tail.trim_start().split(|c: char| !c.is_ascii_digit()).next()?.parse().ok()
}

/// The pinned toolchain line (`leanprover/lean4:vX.Y.Z`).
pub(crate) fn toolchain() -> &'static str {
    HALECORE.iter().find(|(p, _)| *p == "lean-toolchain").map(|(_, t)| t.trim()).unwrap_or("")
}

// ---------------------------------------------------------------- projection

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum EdgeKind {
    Calls,
    Bus,
}

#[derive(Clone, PartialEq, Eq, PartialOrd, Ord)]
enum Filter {
    Any,
    Keys(Vec<u64>),
    Fallback,
}

/// A HaleCore `Model`: the relations the LN1 families read, every row a
/// row of the canonical model by index.
struct Projection {
    /// (kind, src fn, dst fn, topic)
    edges: Vec<(EdgeKind, usize, usize, Option<usize>)>,
    /// group index → (fns, loci)
    groups: Vec<(Vec<usize>, Vec<usize>)>,
    /// groups a stdlib-module selector widens past the function table
    std_groups: BTreeSet<usize>,
    publishers_at: Vec<(usize, usize)>,
    subscribers_at: Vec<(usize, usize)>,
    /// (topic, locus, instance, filter)
    registrations: Vec<(usize, usize, usize, Filter)>,
    /// topics whose subscriptions carry a filter the projection cannot
    /// state (an unknown predicate, a non-integer literal)
    opaque_topics: BTreeSet<usize>,
    /// topic → (swallow, shedding fns, discarding fns)
    routes: Vec<(usize, bool, Vec<usize>, Vec<usize>)>,
    /// loci declared `@sealed`
    sealed: Vec<usize>,
    /// (fn, phase)
    phase_of: Vec<(usize, usize)>,
    /// the package's atom table: every effect-class spelling the model
    /// labels a function with or a function directly performs
    atoms: Vec<String>,
    /// fn → expanded atoms it carries (the `labels` rows)
    labels: Vec<(usize, Vec<usize>)>,
    /// fn → built-in classes it directly performs (`Function.attribution`)
    attribution: Vec<(usize, Vec<usize>)>,
    /// fns carrying an author-written user class
    user_classed: Vec<usize>,
    /// (instance, locus, domain) for every placed instance
    placements: Vec<(usize, usize, usize)>,
    /// (seed, topic) for every topic an imported seed declares
    seed_topics: Vec<(usize, usize)>,
    /// (fn, topic) for every publish site with a resolvable topic
    fn_publishes: Vec<(usize, usize)>,
    /// fns whose body enters a stdlib interior or builds a locus: a walk
    /// through them has vertices this projection does not state
    enters_interior: BTreeSet<usize>,
    /// effect class name → the atoms it expands to, as atom ids (a name
    /// that is itself an atom maps to itself; an atom no function carries
    /// or performs is not in the table and is dropped)
    class_atoms: BTreeMap<String, Vec<usize>>,
    /// group → the wire subjects `route_loss::group_routes` collects for it,
    /// each as its declared topic, or `None` for a literal wire
    group_route_subjects: BTreeMap<usize, Vec<Option<usize>>>,
    fn_display: Vec<String>,
    locus_display: Vec<String>,
    topic_display: Vec<String>,
    group_display: Vec<String>,
    phase_display: Vec<String>,
    seed_display: Vec<String>,
    domain_display: Vec<String>,
    instance_display: Vec<String>,
}

impl Projection {
    /// `claim_classes`: every effect class a law row names (`require
    /// attributed(all C)`, `effects(C)`), so each has an atom id of its own
    /// whether or not a function carries or performs it; two claims over
    /// two classes are never one proposition.
    fn of(model: &ApplicationModel, claim_classes: &[String]) -> Projection {
        let e = &model.entities;
        let r = &model.relations;
        let summarized: BTreeSet<usize> = model.summarized_fns().map(|f| f.index()).collect();
        // Loci → member functions, the endpoint grain's `locus_of`.
        let mut by_locus: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
        let mut locus_of: BTreeMap<usize, usize> = BTreeMap::new();
        for mo in &r.member_of {
            by_locus.entry(mo.locus.index()).or_default().push(mo.function.index());
            locus_of.insert(mo.function.index(), mo.locus.index());
        }
        // Groups: `judge_forbid_reaches`'s function set (a locus member
        // expands to its summarized functions) and `judge_endpoints`'s
        // locus set.
        let mut groups: Vec<(Vec<usize>, Vec<usize>)> = vec![(Vec::new(), Vec::new()); e.groups.len()];
        for gm in &r.group_members {
            let g = gm.group.index();
            match gm.member {
                EntityRef::LocusDecl(l) => {
                    for f in by_locus.get(&l.index()).into_iter().flatten() {
                        if summarized.contains(f) {
                            groups[g].0.push(*f);
                        }
                    }
                    groups[g].1.push(l.index());
                }
                EntityRef::Function(f) => groups[g].0.push(f.index()),
                _ => {}
            }
        }
        for (fns, loci) in &mut groups {
            fns.sort_unstable();
            fns.dedup();
            loci.sort_unstable();
            loci.dedup();
        }
        let std_groups: BTreeSet<usize> = r
            .group_selectors
            .iter()
            .filter(|gs| matches!(gs.selector, hale_model::SelectorForm::StdModule { .. }))
            .map(|gs| gs.group.index())
            .collect();
        // A subject's declared topic, for rows that carry none.
        let mut topic_of_subject: BTreeMap<usize, usize> = BTreeMap::new();
        for (ti, t) in e.topics.iter().enumerate() {
            topic_of_subject.entry(t.subject.index()).or_insert(ti);
        }
        let topic_of = |declared: Option<hale_model::TopicId>, subject: hale_model::SubjectId| -> Option<usize> {
            declared.map(|t| t.index()).or_else(|| topic_of_subject.get(&subject.index()).copied())
        };
        let pattern = |s: hale_model::SubjectId| e.subjects[s.index()].pattern.as_str();
        // Edges: every call row at set grain, and a bus hop wherever a
        // publish's subject can overlap a subscription's.
        let mut edges: BTreeSet<(EdgeKind, usize, usize, Option<usize>)> = BTreeSet::new();
        for c in &r.calls {
            edges.insert((EdgeKind::Calls, c.from.index(), c.to.index(), None));
        }
        for p in &r.publishes {
            for s in &r.subscribes {
                if hale_model::subjects_can_overlap(pattern(p.subject), pattern(s.subject)) {
                    edges.insert((EdgeKind::Bus, p.function.index(), s.handler.index(), topic_of(p.declared_topic, p.subject)));
                }
            }
        }
        // A publish on a wire a main binds to an adapter is a step to the
        // adapter's `send` (GH #2256), as the reachability judgment walks
        // it; every main's bindings, which can only widen the edge set, the
        // conservative direction for a `forbid`. An interior publish of an
        // absorbed stdlib body steps from the function that entered it.
        for b in &model.analyses.bound_sends {
            for p in &r.publishes {
                if b.takes(pattern(p.subject)) {
                    edges.insert((EdgeKind::Bus, p.function.index(), b.send.index(), topic_of(p.declared_topic, p.subject)));
                }
            }
            for a in &model.analyses.stdlib_absorption {
                for node in &a.nodes {
                    for ev in &node.events {
                        if let hale_model::AbsorbedEvent::Publish { subject, declared_topic, .. } = ev {
                            let wire = match declared_topic {
                                Some(t) => e.subjects[e.topics[t.index()].subject.index()].pattern.clone(),
                                None => subject.clone(),
                            };
                            if b.takes(&wire) {
                                edges.insert((EdgeKind::Bus, a.from.index(), b.send.index(), declared_topic.map(|t| t.index())));
                            }
                        }
                    }
                }
            }
        }
        // A computed publish inside a stdlib body, bounded by the patterns
        // its locus declares (`std::log::Logger` on `log.**`), composes with
        // every subscription whose subject overlaps a pattern and with every
        // adapter bound to a subject a pattern admits, from the function that
        // entered the body — as the reachability walk fans it out. One with
        // no pattern is unbounded, and no claim over its reach is certified.
        for a in &model.analyses.stdlib_absorption {
            for node in &a.nodes {
                for ev in &node.events {
                    if let hale_model::AbsorbedEvent::PublishHole { patterns } = ev {
                        for pat in patterns {
                            for s in &r.subscribes {
                                if hale_model::subjects_can_overlap(pattern(s.subject), pat) {
                                    edges.insert((EdgeKind::Bus, a.from.index(), s.handler.index(), None));
                                }
                            }
                            for b in &model.analyses.bound_sends {
                                if b.takes(pat) {
                                    edges.insert((EdgeKind::Bus, a.from.index(), b.send.index(), None));
                                }
                            }
                        }
                    }
                }
            }
        }
        // Endpoints at locus grain.
        let mut publishers_at: BTreeSet<(usize, usize)> = BTreeSet::new();
        for dp in &r.declares_publish {
            if let Some(t) = topic_of(dp.declared_topic, dp.subject) {
                publishers_at.insert((t, dp.locus.index()));
            }
        }
        let mut subscribers_at: BTreeSet<(usize, usize)> = BTreeSet::new();
        for s in &r.subscribes {
            if let (Some(t), Some(l)) = (topic_of(s.declared_topic, s.subject), locus_of.get(&s.handler.index())) {
                subscribers_at.insert((t, *l));
            }
        }
        // Registrations of keyed topics, one per arranged instance of the
        // handler's locus, with the keys its filter takes.
        let mut registrations: Vec<(usize, usize, usize, Filter)> = Vec::new();
        let mut opaque_topics: BTreeSet<usize> = BTreeSet::new();
        for (ti, t) in e.topics.iter().enumerate() {
            if t.key.is_none() {
                continue;
            }
            for s in &r.subscribes {
                if !crate::verbs::check::lean::subscription_covers(model, s, t.subject) {
                    continue;
                }
                let Some(l) = locus_of.get(&s.handler.index()).copied() else {
                    opaque_topics.insert(ti);
                    continue;
                };
                for (ix, inst) in e.locus_instances.iter().enumerate().filter(|(_, i)| i.decl.index() == l) {
                    let filter = match &s.key_predicate {
                        KeyPredicate::Any => Filter::Any,
                        KeyPredicate::EqLiteral(KeyValue::Int(v)) if *v >= 0 => Filter::Keys(vec![*v as u64]),
                        KeyPredicate::EqReplica => Filter::Keys(vec![u64::from(inst.replica.unwrap_or(0))]),
                        KeyPredicate::Fallback => Filter::Fallback,
                        _ => {
                            opaque_topics.insert(ti);
                            Filter::Any
                        }
                    };
                    registrations.push((ti, l, ix, filter));
                }
            }
        }
        registrations.sort();
        registrations.dedup();
        // Routes: `route_loss::judge`'s three findings per topic subject.
        let mut routes: Vec<(usize, bool, Vec<usize>, Vec<usize>)> = Vec::new();
        for (ti, t) in e.topics.iter().enumerate() {
            let wire = pattern(t.subject);
            let swallow = t.key.as_ref().is_some_and(|k| k.on_unmatched == KeyOnUnmatched::Swallow);
            let mut shedding: Vec<usize> = r
                .subscribes
                .iter()
                .filter(|s| hale_model::subjects_can_overlap(pattern(s.subject), wire))
                .filter(|s| !matches!(s.shed, ShedPolicy::None))
                .map(|s| s.handler.index())
                .collect();
            shedding.sort_unstable();
            shedding.dedup();
            let mut discarding: Vec<usize> = r
                .publishes
                .iter()
                .filter(|p| pattern(p.subject) == wire)
                .filter(|p| p.disposition == PublishDisposition::Discard)
                .map(|p| p.function.index())
                .collect();
            discarding.sort_unstable();
            discarding.dedup();
            routes.push((ti, swallow, shedding, discarding));
        }
        // The loci declared `@sealed`.
        let sealed: Vec<usize> = e.loci.iter().enumerate().filter(|(_, l)| l.sealed).map(|(i, _)| i).collect();
        // fn → phase, the `during` filter's relation.
        let mut phase_of: Vec<(usize, usize)> = r.phase_of.iter().map(|po| (po.function.index(), po.phase.index())).collect();
        phase_of.sort_unstable();
        phase_of.dedup();
        // The atom table: every spelling a label or an attribution row
        // names, sorted, so an atom's index is its rank among them.
        let mut atom_names: BTreeSet<String> = BTreeSet::new();
        for l in &model.labels {
            if let EntityRef::Function(_) = l.at {
                atom_names.insert(l.label.clone());
            }
        }
        for f in &e.functions {
            for c in &f.attribution {
                atom_names.insert(c.clone());
            }
        }
        for c in claim_classes {
            atom_names.insert(c.clone());
            for a in hale_types::model_query::effect_class_atoms(e, c) {
                atom_names.insert(a);
            }
        }
        let atoms: Vec<String> = atom_names.into_iter().collect();
        let atom_id = |name: &str| atoms.binary_search_by(|a| a.as_str().cmp(name)).ok();
        let mut labels_by_fn: BTreeMap<usize, BTreeSet<usize>> = BTreeMap::new();
        for l in &model.labels {
            if let EntityRef::Function(f) = l.at {
                if let Some(a) = atom_id(&l.label) {
                    labels_by_fn.entry(f.index()).or_default().insert(a);
                }
            }
        }
        let labels: Vec<(usize, Vec<usize>)> = labels_by_fn.into_iter().map(|(f, s)| (f, s.into_iter().collect())).collect();
        let attribution: Vec<(usize, Vec<usize>)> = e
            .functions
            .iter()
            .enumerate()
            .filter(|(_, f)| !f.attribution.is_empty())
            .map(|(i, f)| {
                let mut cs: Vec<usize> = f.attribution.iter().filter_map(|c| atom_id(c)).collect();
                cs.sort_unstable();
                cs.dedup();
                (i, cs)
            })
            .collect();
        let user_classed: Vec<usize> = e.functions.iter().enumerate().filter(|(_, f)| f.carries_user_class).map(|(i, _)| i).collect();
        // Every placed instance, by `realizes` joined with `placed_in`.
        let mut placements: Vec<(usize, usize, usize)> = Vec::new();
        for rz in &r.realizes {
            if let Some(pl) = r.placed_in.iter().find(|p| p.instance == rz.instance) {
                placements.push((rz.instance.index(), rz.decl.index(), pl.domain.index()));
            }
        }
        placements.sort_unstable();
        placements.dedup();
        let mut seed_topics: Vec<(usize, usize)> = r
            .declared_in
            .iter()
            .filter_map(|di| match di.entity {
                EntityRef::Topic(t) => Some((di.seed.index(), t.index())),
                _ => None,
            })
            .collect();
        seed_topics.sort_unstable();
        seed_topics.dedup();
        let mut fn_publishes: Vec<(usize, usize)> = r
            .publishes
            .iter()
            .filter_map(|p| topic_of(p.declared_topic, p.subject).map(|t| (p.function.index(), t)))
            .collect();
        fn_publishes.sort_unstable();
        fn_publishes.dedup();
        let enters_interior: BTreeSet<usize> = model
            .analyses
            .stdlib_absorption
            .iter()
            .chain(&model.analyses.constructions)
            .map(|a| a.from.index())
            .collect();
        // `judge_forbid_reaches`'s `class_atoms`: a composed class is its
        // atoms, an atomic one itself, a cyclic one nothing.
        let mut class_atoms: BTreeMap<String, Vec<usize>> = BTreeMap::new();
        for c in &e.effect_classes {
            let names: Vec<String> = match &c.definition {
                hale_model::EffectClassDefinition::Composed { atoms } => atoms.clone(),
                hale_model::EffectClassDefinition::Atomic => vec![c.name.clone()],
                hale_model::EffectClassDefinition::InvalidCycle => Vec::new(),
            };
            let mut ids: Vec<usize> = names.iter().filter_map(|n| atom_id(n)).collect();
            ids.sort_unstable();
            ids.dedup();
            class_atoms.insert(c.name.clone(), ids);
        }
        for a in &atoms {
            if !class_atoms.contains_key(a) {
                if let Some(id) = atom_id(a) {
                    class_atoms.insert(a.clone(), vec![id]);
                }
            }
        }
        // The routes the judgment collects for each group, by wire subject.
        let mut group_route_subjects: BTreeMap<usize, Vec<Option<usize>>> = BTreeMap::new();
        for (g, (fns, loci)) in groups.iter().enumerate() {
            let loci_set: BTreeSet<u32> = loci.iter().map(|l| *l as u32).collect();
            let fns_set: BTreeSet<hale_model::FunctionId> = fns.iter().map(|f| hale_model::FunctionId(*f as u32)).collect();
            let subjects = hale_types::route_loss::group_routes(model, &loci_set, &fns_set);
            let mut rows: Vec<Option<usize>> = subjects.iter().map(|sid| topic_of_subject.get(&sid.index()).copied()).collect();
            rows.sort();
            rows.dedup();
            group_route_subjects.insert(g, rows);
        }
        Projection {
            edges: edges.into_iter().collect(),
            groups,
            std_groups,
            publishers_at: publishers_at.into_iter().collect(),
            subscribers_at: subscribers_at.into_iter().collect(),
            registrations,
            opaque_topics,
            routes,
            group_route_subjects,
            sealed,
            phase_of,
            atoms,
            labels,
            attribution,
            user_classed,
            placements,
            seed_topics,
            fn_publishes,
            enters_interior,
            class_atoms,
            fn_display: e.functions.iter().map(|f| f.display.clone()).collect(),
            locus_display: e.loci.iter().map(|l| l.display.clone()).collect(),
            topic_display: e.topics.iter().map(|t| t.display.clone()).collect(),
            group_display: e.groups.iter().map(|g| g.display.clone()).collect(),
            phase_display: e.phases.iter().map(|p| p.name.clone()).collect(),
            seed_display: e.seeds.iter().map(|s| s.name.clone()).collect(),
            domain_display: e.thread_domains.iter().map(|d| d.name.clone()).collect(),
            instance_display: e.locus_instances.iter().map(|i| i.path.clone()).collect(),
        }
    }

    /// `HaleCore.Model.roots`.
    fn roots(&self, g: usize, during: Option<usize>) -> Vec<usize> {
        match during {
            None => self.group_fns(g).to_vec(),
            Some(p) => self.group_fns(g).iter().copied().filter(|f| self.phase_of.contains(&(*f, p))).collect(),
        }
    }
    /// `HaleCore.Model.carriesAny`.
    fn carries_any(&self, f: usize, atoms: &[usize]) -> bool {
        self.labels.iter().any(|(ff, ls)| *ff == f && ls.iter().any(|a| atoms.contains(a)))
    }
    /// `route_loss::group_routes`'s wire subjects for a group, each as the
    /// topic the projection states it under, or `None` for a subject no
    /// declared topic names (a literal wire a subscription or send spells),
    /// which the projection's topic-grain route table cannot carry.
    fn judged_routes_of(&self, g: usize) -> Vec<Option<usize>> {
        self.group_route_subjects.get(&g).cloned().unwrap_or_default()
    }
    /// `HaleCore.Model.routesOf`, at topic grain.
    fn routes_of(&self, g: usize) -> Vec<usize> {
        let loci = self.group_loci(g);
        let fns = self.group_fns(g);
        let mut out: Vec<usize> = Vec::new();
        for (t, l) in self.publishers_at.iter().chain(&self.subscribers_at) {
            if loci.contains(l) && !out.contains(t) {
                out.push(*t);
            }
        }
        for (f, t) in &self.fn_publishes {
            if fns.contains(f) && !out.contains(t) {
                out.push(*t);
            }
        }
        out
    }
    /// The closure of one or more selected steps from the roots, or the
    /// first destination it reaches: `HaleCore.closedFrom`'s `S`.
    fn closure(&self, calls: bool, bus: bool, avoid: &[usize], roots: &[usize]) -> Vec<usize> {
        let mut closure: BTreeSet<usize> = BTreeSet::new();
        let mut queue: VecDeque<usize> = VecDeque::new();
        for a in roots {
            for b in self.step_targets(calls, bus, avoid, *a) {
                if closure.insert(b) {
                    queue.push_back(b);
                }
            }
        }
        while let Some(a) = queue.pop_front() {
            for b in self.step_targets(calls, bus, avoid, a) {
                if closure.insert(b) {
                    queue.push_back(b);
                }
            }
        }
        closure.into_iter().collect()
    }

    fn group_fns(&self, g: usize) -> &[usize] {
        self.groups.get(g).map(|(f, _)| f.as_slice()).unwrap_or(&[])
    }
    fn group_loci(&self, g: usize) -> &[usize] {
        self.groups.get(g).map(|(_, l)| l.as_slice()).unwrap_or(&[])
    }
    fn endpoint_loci(&self, publishers: bool, t: usize) -> Vec<usize> {
        let rows = if publishers { &self.publishers_at } else { &self.subscribers_at };
        let mut out: Vec<usize> = Vec::new();
        for (tt, l) in rows {
            if *tt == t && !out.contains(l) {
                out.push(*l);
            }
        }
        out
    }
    /// `HaleCore.Model.recipients`, so the certificate is checked here as
    /// Lean will check it.
    fn recipients(&self, t: usize, g: usize, k: u64) -> Vec<usize> {
        let in_group = |l: usize| self.group_loci(g).contains(&l);
        let all: Vec<&(usize, usize, usize, Filter)> = self.registrations.iter().filter(|r| r.0 == t).collect();
        let mut out: Vec<usize> = all.iter().filter(|r| r.3 == Filter::Any && in_group(r.1)).map(|r| r.2).collect();
        let keyed_all: Vec<&&(usize, usize, usize, Filter)> =
            all.iter().filter(|r| matches!(&r.3, Filter::Keys(ks) if ks.contains(&k))).collect();
        out.extend(keyed_all.iter().filter(|r| in_group(r.1)).map(|r| r.2));
        if keyed_all.is_empty() {
            out.extend(all.iter().filter(|r| r.3 == Filter::Fallback && in_group(r.1)).map(|r| r.2));
        }
        out
    }
    fn step_targets(&self, calls: bool, bus: bool, avoid: &[usize], a: usize) -> Vec<usize> {
        self.edges
            .iter()
            .filter(|(k, s, d, _)| *s == a && !avoid.contains(d) && match k { EdgeKind::Calls => calls, EdgeKind::Bus => bus })
            .map(|(_, _, d, _)| *d)
            .collect()
    }
}

/// `model_query::subscription_covers`, reached through hale-types.
fn subscription_covers(model: &ApplicationModel, s: &hale_model::Subscribe, subject: hale_model::SubjectId) -> bool {
    hale_types::model_query::subscription_covers(&model.entities, s, subject)
}

// ---------------------------------------------------------- claims and certs

/// A HaleCore `Claim` with its `Cert`, rendered.
struct Theorem {
    ordinal: u32,
    name: String,
    claim: String,
    cert: String,
    /// (source path, byte start, byte end) of the law row
    provenance: Option<(String, u32, u32)>,
}

/// A certified row the projection does not carry, named in the manifest.
struct NotEmitted {
    ordinal: u32,
    name: String,
    verdict: &'static str,
    reason: String,
}

fn lean_list<T: std::fmt::Display>(xs: &[T]) -> String {
    format!("[{}]", xs.iter().map(|x| x.to_string()).collect::<Vec<_>>().join(", "))
}

/// A lowered claim: the operands the package states, by index. `lean`
/// renders the `Claim` and `Cert` the package writes; `spelled` renders the
/// Hale law those same indices name, through the projection's display
/// tables, for the round-trip against the law row's stated form. An index
/// no table entry resolves is `None`, and the row is not emitted.
enum Lowered {
    ForbidReaches { s: usize, d: usize, via: (bool, bool), avoid: Vec<usize>, avoiding: Option<usize>, during: Option<usize>, closure: Vec<usize> },
    ForbidReachesEffects { s: usize, class: String, atoms: Vec<usize>, via: (bool, bool), avoid: Vec<usize>, avoiding: Option<usize>, during: Option<usize>, closure: Vec<usize> },
    OnlyEdges { s: usize, d: usize, grants: Vec<(bool, Option<usize>)> },
    RequireEndpoint { publishers: bool, g: usize, t: usize, witness: usize },
    Count { publishers: bool, t: usize, cmp: CountCmpIr, n: u64, rows: Vec<usize> },
    CoverKeys { t: usize, lo: i64, hi: i64, g: usize },
    NoSilentLoss { t: usize },
    NoSilentLossGroup { g: usize },
    RequireSealed { g: usize },
    RequireAttributed { class: String, atom: usize },
    SeparateDomains { a: usize, b: usize },
    CoverSeed { seed: usize, g: usize, witnesses: Vec<(usize, usize)> },
}

impl Lowered {
    /// The `Claim` and `Cert` the package states.
    fn lean(&self) -> (String, String) {
        let cmp_text = |c: &CountCmpIr| match c {
            CountCmpIr::Eq => ".eq",
            CountCmpIr::Le => ".le",
            CountCmpIr::Ge => ".ge",
        };
        match self {
            Lowered::ForbidReaches { s, d, via, avoid, during, closure, .. } => (
                format!(".forbidReaches {} {} ⟨{}, {}⟩ {} {}", s, d, via.0, via.1, lean_list(avoid), opt(*during)),
                format!(".closure {}", lean_list(closure)),
            ),
            Lowered::ForbidReachesEffects { s, atoms, via, avoid, during, closure, .. } => (
                format!(".forbidReachesEffects {} {} ⟨{}, {}⟩ {} {}", s, lean_list(atoms), via.0, via.1, lean_list(avoid), opt(*during)),
                format!(".closure {}", lean_list(closure)),
            ),
            Lowered::OnlyEdges { s, d, grants } => {
                let mut ts: Vec<Option<usize>> = grants.iter().map(|(_, t)| *t).collect();
                ts.sort_unstable();
                ts.dedup();
                let rendered: Vec<String> = ts.iter().map(|t| format!("⟨.bus, {}⟩", opt(*t))).collect();
                (format!(".onlyEdges {} {} {}", s, d, lean_list(&rendered)), ".none".to_string())
            }
            Lowered::RequireEndpoint { publishers, g, t, witness } => (format!(".requireEndpoint {} {} {}", publishers, g, t), format!(".witness {}", witness)),
            Lowered::Count { publishers, t, cmp, n, rows } => (format!(".count {} {} {} {}", publishers, t, cmp_text(cmp), n), format!(".rows {}", lean_list(rows))),
            Lowered::CoverKeys { t, lo, hi, g } => (format!(".coverKeys {} {} {} {}", t, lo, hi, g), ".none".to_string()),
            Lowered::NoSilentLoss { t } => (format!(".noSilentLoss {}", t), ".none".to_string()),
            Lowered::NoSilentLossGroup { g } => (format!(".noSilentLossGroup {}", g), ".none".to_string()),
            Lowered::RequireSealed { g } => (format!(".requireSealed {}", g), ".none".to_string()),
            Lowered::RequireAttributed { atom, .. } => (format!(".requireAttributed {}", atom), ".none".to_string()),
            Lowered::SeparateDomains { a, b } => (format!(".separateDomains {} {}", a, b), ".none".to_string()),
            Lowered::CoverSeed { seed, g, witnesses } => {
                let rendered: Vec<String> = witnesses.iter().map(|(t, l)| format!("({}, {})", t, l)).collect();
                (format!(".coverSeed {} {}", seed, g), format!(".coverWitness {}", lean_list(&rendered)))
            }
        }
    }

    /// The Hale law the stated indices spell, through the display tables.
    fn spelled(&self, p: &Projection) -> Option<String> {
        use hale_model::claim_form as form;
        let group = |g: usize| p.group_display.get(g).map(String::as_str);
        let topic = |t: usize| p.topic_display.get(t).map(String::as_str);
        let phase = |ph: Option<usize>| -> Option<Option<&str>> {
            match ph {
                None => Some(None),
                Some(i) => p.phase_display.get(i).map(|s| Some(s.as_str())),
            }
        };
        // `effects(C)`: the stated atoms must be exactly the class's expansion,
        // every one an entry of the atom table.
        let class_of = |class: &str, atoms: &[usize]| -> Option<String> {
            let expansion = p.class_atoms.get(class)?;
            if expansion != atoms || atoms.iter().any(|a| *a >= p.atoms.len()) {
                return None;
            }
            Some(form::effect_carriers(class))
        };
        Some(match self {
            Lowered::ForbidReaches { s, d, via, avoiding, during, .. } => {
                let av = match avoiding {
                    Some(g) => Some(group(*g)?),
                    None => None,
                };
                form::forbid_reaches(group(*s)?, group(*d)?, via.0, via.1, phase(*during)?, av)
            }
            Lowered::ForbidReachesEffects { s, class, atoms, via, avoiding, during, .. } => {
                let av = match avoiding {
                    Some(g) => Some(group(*g)?),
                    None => None,
                };
                form::forbid_reaches(group(*s)?, &class_of(class, atoms)?, via.0, via.1, phase(*during)?, av)
            }
            Lowered::OnlyEdges { s, d, grants } => {
                let mut gs: Vec<(bool, &str)> = Vec::new();
                for (publish, t) in grants {
                    gs.push((*publish, topic((*t)?)?));
                }
                form::only_edges(group(*s)?, group(*d)?, gs)
            }
            Lowered::RequireEndpoint { publishers, g, t, .. } => form::require_endpoint(*publishers, group(*g)?, topic(*t)?),
            Lowered::Count { publishers, t, cmp, n, .. } => form::count(*publishers, topic(*t)?, *cmp, *n),
            Lowered::CoverKeys { t, lo, hi, g } => form::route_coverage(topic(*t)?, Some((*lo, *hi)), group(*g)?),
            Lowered::NoSilentLoss { t } => form::require_no_silent_loss_topic(topic(*t)?),
            Lowered::NoSilentLossGroup { g } => form::require_no_silent_loss_group(group(*g)?),
            Lowered::RequireSealed { g } => form::require_sealed(group(*g)?),
            Lowered::RequireAttributed { class, atom } => {
                if p.atoms.get(*atom)? != class {
                    return None;
                }
                form::require_attributed(class)
            }
            Lowered::SeparateDomains { a, b } => form::require_separate_domains(group(*a)?, group(*b)?),
            Lowered::CoverSeed { seed, g, .. } => form::cover(p.seed_display.get(*seed)?, group(*g)?),
        })
    }
}

/// Lower one certified law row to the operands its theorem states and
/// build its certificate, checking the certificate here as HaleCore's
/// `check` will.
fn lower(p: &Projection, law: &ClaimIr) -> Result<Lowered, String> {
    let group = |g: &hale_model::GroupRef| -> Result<usize, String> {
        let id = g.group.ok_or_else(|| format!("group `{}` is unresolved", g.name.display))?.index();
        if p.std_groups.contains(&id) {
            return Err(format!("group `{}` selects a stdlib module, which the projection does not expand", g.name.display));
        }
        Ok(id)
    };
    let topic = |t: &hale_model::TopicIrRef| -> Result<usize, String> {
        Ok(t.topic.ok_or_else(|| format!("topic `{}` is unresolved", t.name.display))?.index())
    };
    let phase = |ph: &Option<hale_model::PhaseIrRef>| -> Result<Option<usize>, String> {
        match ph {
            None => Ok(None),
            Some(p) => Ok(Some(p.phase.ok_or_else(|| format!("phase `{}` is unresolved", p.name))?.index())),
        }
    };
    match law {
        ClaimIr::ForbidReaches { src, dst, via_calls, via_bus, during, avoiding } => {
            let SetIr::Group(s) = src else { return Err("the source is not a group".to_string()) };
            let s = group(s)?;
            let during = phase(during)?;
            let avoiding_g = match avoiding {
                Some(g) => Some(group(g)?),
                None => None,
            };
            let avoid: Vec<usize> = avoiding_g.map(|g| p.group_fns(g).to_vec()).unwrap_or_default();
            let roots = p.roots(s, during);
            let closure = p.closure(*via_calls, *via_bus, &avoid, &roots);
            match dst {
                SetIr::Group(d) => {
                    let d = group(d)?;
                    if let Some(hit) = p.group_fns(d).iter().find(|b| closure.contains(b)) {
                        return Err(format!(
                            "the projection reaches `{}` from `{}`, which the judgment did not: the projection's edge set is wider than the judgment's here",
                            p.fn_display[*hit], p.group_display[s]
                        ));
                    }
                    Ok(Lowered::ForbidReaches { s, d, via: (*via_calls, *via_bus), avoid, avoiding: avoiding_g, during, closure })
                }
                SetIr::EffectCarriers(c) => {
                    // The judgment walks into the stdlib bodies and locus
                    // builds a function enters and tests their interior
                    // vertices for the class; this projection states user
                    // functions only. A walk that never enters an interior
                    // is stated whole; one that does is not emitted.
                    if let Some(f) = roots.iter().chain(&closure).find(|f| p.enters_interior.contains(f)) {
                        return Err(format!(
                            "the walk from `{}` enters a stdlib interior or a locus build at `{}`, whose vertices the projection does not state; an `effects({})` destination is judged over them",
                            p.group_display[s], p.fn_display[*f], c.name
                        ));
                    }
                    let atoms: Vec<usize> = p.class_atoms.get(&c.name).cloned().unwrap_or_default();
                    if let Some(hit) = closure.iter().find(|b| p.carries_any(**b, &atoms)) {
                        return Err(format!(
                            "the projection reaches `{}`, which carries `{}`, from `{}`; the judgment did not",
                            p.fn_display[*hit], c.name, p.group_display[s]
                        ));
                    }
                    Ok(Lowered::ForbidReachesEffects { s, class: c.name.clone(), atoms, via: (*via_calls, *via_bus), avoid, avoiding: avoiding_g, during, closure })
                }
            }
        }
        ClaimIr::RequireSealed { group: g } => {
            let g = group(g)?;
            if let Some(l) = p.group_loci(g).iter().find(|l| !p.sealed.contains(l)) {
                return Err(format!("the projection finds `{}` unsealed in `{}`, which the judgment did not", p.locus_display[*l], p.group_display[g]));
            }
            Ok(Lowered::RequireSealed { g })
        }
        ClaimIr::RequireAttributed { class: c } => {
            let Some(atom) = p.atoms.iter().position(|a| a == &c.name) else {
                return Err(format!("class `{}` has no entry in the atom table", c.name));
            };
            if let Some((f, _)) = p.attribution.iter().find(|(f, cs)| cs.contains(&atom) && !p.user_classed.contains(f)) {
                return Err(format!("the projection finds `{}` performing `{}` with no user class, which the judgment did not", p.fn_display[*f], c.name));
            }
            Ok(Lowered::RequireAttributed { class: c.name.clone(), atom })
        }
        ClaimIr::RequireSeparateDomains { left, right } => {
            let a = group(left)?;
            let b = group(right)?;
            let placed = |g: usize| -> Vec<(usize, usize, usize)> {
                p.placements.iter().copied().filter(|(_, l, _)| p.group_loci(g).contains(l)).collect()
            };
            let (pa, pb) = (placed(a), placed(b));
            if pa.is_empty() || pb.is_empty() {
                return Err("a side of `separate_domains` has no placed instance in the projection; the judgment reads instances the projection does not state".to_string());
            }
            if let Some((x, y)) = pa.iter().find_map(|x| pb.iter().find(|y| x.2 == y.2).map(|y| (x, y))) {
                return Err(format!(
                    "the projection places `{}` and `{}` in one domain `{}`, which the judgment did not",
                    p.instance_display[x.0], p.instance_display[y.0], p.domain_display[x.2]
                ));
            }
            Ok(Lowered::SeparateDomains { a, b })
        }
        ClaimIr::Cover { seed, group: g } => {
            let g = group(g)?;
            let s = seed.seed.ok_or_else(|| format!("seed `{}` is unresolved", seed.name))?.index();
            let topics: Vec<usize> = p.seed_topics.iter().filter(|(ss, _)| *ss == s).map(|(_, t)| *t).collect();
            let mut witnesses: Vec<(usize, usize)> = Vec::new();
            for t in &topics {
                let ends = p.endpoint_loci(false, *t);
                let Some(l) = p.group_loci(g).iter().find(|l| ends.contains(l)) else {
                    return Err(format!("no locus of `{}` subscribes `{}` in the projection, which the judgment found", p.group_display[g], p.topic_display[*t]));
                };
                witnesses.push((*t, *l));
            }
            Ok(Lowered::CoverSeed { seed: s, g, witnesses })
        }
        ClaimIr::RequireNoSilentLossGroup { group: g } => {
            let g = group(g)?;
            // The routes the judgment judged, by wire subject: every one
            // must be a topic the projection's route table carries. A
            // literal wire a subscription or send spells, with no topic
            // declaring it, has no row here, and a theorem over the rows
            // that exist would be about fewer routes than the claim.
            let judged = p.judged_routes_of(g);
            if judged.is_empty() {
                return Err(format!("the judgment collected no route for `{}`", p.group_display[g]));
            }
            if judged.iter().any(|t| t.is_none()) {
                return Err(format!(
                    "a route of `{}` is a literal wire subject no declared topic names; the projection's route table is at topic grain and cannot state it",
                    p.group_display[g]
                ));
            }
            let stated = p.routes_of(g);
            for t in judged.iter().flatten() {
                if !stated.contains(t) {
                    return Err(format!("the judgment judges route `{}` of `{}`, which the projection's `routesOf` does not reach", p.topic_display[*t], p.group_display[g]));
                }
                match p.routes.iter().find(|r| r.0 == *t) {
                    Some((_, swallow, shedding, discarding)) => {
                        if *swallow || !shedding.is_empty() || !discarding.is_empty() {
                            return Err(format!("the projection finds a lossy boundary on `{}`, a route of `{}`, which the judgment did not", p.topic_display[*t], p.group_display[g]));
                        }
                    }
                    None => return Err(format!("route `{}` of `{}` has no row in the projection", p.topic_display[*t], p.group_display[g])),
                }
            }
            Ok(Lowered::NoSilentLossGroup { g })
        }
        ClaimIr::OnlyEdges { src, dst, grants } => {
            let s = group(src)?;
            let d = group(dst)?;
            let mut gs: Vec<(bool, Option<usize>)> = Vec::new();
            for g in grants {
                gs.push((g.publish, Some(topic(&g.topic)?)));
            }
            let granted: Vec<Option<usize>> = gs.iter().map(|(_, t)| *t).collect();
            // Every edge from `s` to `d` must be a granted bus hop.
            for (k, a, b, t) in &p.edges {
                if p.group_fns(s).contains(a) && p.group_fns(d).contains(b) && !(*k == EdgeKind::Bus && granted.contains(t)) {
                    return Err(format!(
                        "the projection has an ungranted edge `{}` → `{}`, which the judgment did not see",
                        p.fn_display[*a], p.fn_display[*b]
                    ));
                }
            }
            Ok(Lowered::OnlyEdges { s, d, grants: gs })
        }
        ClaimIr::RequireEndpoint { publishers, group: g, topic: t } => {
            let g = group(g)?;
            let t = topic(t)?;
            let ends = p.endpoint_loci(*publishers, t);
            let Some(l) = p.group_loci(g).iter().find(|l| ends.contains(l)) else {
                return Err(format!(
                    "no locus of `{}` {} `{}` in the projection, which the judgment found",
                    p.group_display[g],
                    if *publishers { "publishes" } else { "subscribes to" },
                    p.topic_display[t]
                ));
            };
            Ok(Lowered::RequireEndpoint { publishers: *publishers, g, t, witness: *l })
        }
        ClaimIr::Count { publishers, topic: t, cmp, n } => {
            let t = topic(t)?;
            let ends = p.endpoint_loci(*publishers, t);
            let actual = ends.len() as u64;
            let ok = match cmp {
                CountCmpIr::Eq => actual == *n,
                CountCmpIr::Le => actual <= *n,
                CountCmpIr::Ge => actual >= *n,
            };
            if !ok {
                return Err(format!("the projection counts {} {} of `{}`, which the judgment did not", actual, if *publishers { "publishers" } else { "subscribers" }, p.topic_display[t]));
            }
            Ok(Lowered::Count { publishers: *publishers, t, cmp: *cmp, n: *n, rows: ends })
        }
        ClaimIr::RouteCoverage { topic: t, range, group: g } => {
            let g = group(g)?;
            let t = topic(t)?;
            let Some((lo, hi)) = range else {
                return Err("a `cover keys` without `in LO..=HI` takes its keys from the publish sites, which the projection does not state".to_string());
            };
            if *lo < 0 || *hi < *lo {
                return Err(format!("the interval `{}..={}` is not a non-negative range the projection states", lo, hi));
            }
            if p.opaque_topics.contains(&t) {
                return Err(format!("a subscription to `{}` carries a key filter the projection cannot state", p.topic_display[t]));
            }
            // The stated rows are the certificate: the kernel computes each
            // key's recipients from the registrations. (A recipient list
            // per key made the check quadratic in the keys.)
            for k in (*lo as u64)..=(*hi as u64) {
                let rs = p.recipients(t, g, k);
                if rs.len() != 1 {
                    return Err(format!("the projection gives key {} {} recipients in `{}`, which the judgment did not", k, rs.len(), p.group_display[g]));
                }
            }
            Ok(Lowered::CoverKeys { t, lo: *lo, hi: *hi, g })
        }
        ClaimIr::RequireNoSilentLossTopic { topic: t } => {
            let t = topic(t)?;
            match p.routes.iter().find(|r| r.0 == t) {
                Some((_, swallow, shedding, discarding)) => {
                    if *swallow || !shedding.is_empty() || !discarding.is_empty() {
                        return Err(format!("the projection finds a lossy boundary on `{}`, which the judgment did not", p.topic_display[t]));
                    }
                }
                None => return Err(format!("route `{}` has no row in the projection", p.topic_display[t])),
            }
            Ok(Lowered::NoSilentLoss { t })
        }
        ClaimIr::Bound { .. } => Err("the `bound` family's site fold is not in the projection yet (RFC #2332 LN2, later PR)".to_string()),
        ClaimIr::EffectCauses { .. } | ClaimIr::DependsSet { .. } => Err("the `causes`/`depends` witness certificates are not in the projection yet (RFC #2332 LN2, later PR)".to_string()),
        _ => Err("this claim family is not in the certified vocabulary".to_string()),
    }
}

/// An `Option Nat` as a Lean argument: parenthesized, so it is one
/// argument in a constructor application as well as in a structure
/// literal.
fn opt(t: Option<usize>) -> String {
    match t {
        Some(t) => format!("(some {})", t),
        None => "none".to_string(),
    }
}

// ------------------------------------------------------------------ emission

/// The identities a package is bound to: the program's model, law and
/// analysis inputs at emission. `--check-lean` compares them with the
/// program it is given, so a package is never attributed to a program
/// it was not emitted from.
#[derive(Clone, PartialEq, Eq, Debug)]
pub(crate) struct Identities {
    pub shape_hash: String,
    pub law_digest: String,
    pub inputs_digest: String,
}

/// A generated package, as the files it consists of.
pub(crate) struct Emission {
    pub files: BTreeMap<String, String>,
    pub identities: Identities,
    /// How many certified rows became theorems.
    pub theorems: usize,
    /// How many law rows did not: not certified, or outside the projection.
    pub not_emitted: usize,
}

/// `(line, column)` of a byte offset in a source file, 1-based, from the
/// text the snapshot loaded. The artifact's `sources` table names each
/// file by its root-relative path AND the FNV-1a/64 digest of its bytes;
/// the file is the loaded text with that digest, which is the file's
/// identity. Neither a path opened against the working directory (which
/// located every claim at `0:0` from another directory) nor a path
/// suffix (which took a root `shop.hl` for an imported `lib/shop.hl`)
/// can name the wrong file. `(0, 0)` only when the artifact names no
/// such source or the snapshot holds no text with its digest.
fn locate(snap: &Snapshot, sources: &serde_json::Value, rel: &str, start: u32) -> (u32, u32) {
    let digest = sources
        .as_array()
        .into_iter()
        .flatten()
        .find(|s| s.get("path").and_then(|p| p.as_str()) == Some(rel))
        .and_then(|s| s.get("digest").and_then(|d| d.as_str()));
    let Some(digest) = digest else { return (0, 0) };
    let text = snap
        .sources()
        .values()
        .find(|text| format!("{:016x}", hale_graph::identity::fnv64(text.as_bytes())) == digest)
        .map(|t| t.as_bytes());
    let Some(text) = text else { return (0, 0) };
    let upto = &text[..(start as usize).min(text.len())];
    let line = upto.iter().filter(|b| **b == b'\n').count() as u32 + 1;
    let col = upto.iter().rposition(|b| *b == b'\n').map(|i| upto.len() - i).unwrap_or(upto.len() + 1) as u32;
    (line, col)
}

fn find_key<'a>(v: &'a serde_json::Value, key: &str) -> Option<&'a serde_json::Value> {
    match v {
        serde_json::Value::Object(m) => {
            if let Some(x) = m.get(key) {
                return Some(x);
            }
            m.values().find_map(|x| find_key(x, key))
        }
        serde_json::Value::Array(xs) => xs.iter().find_map(|x| find_key(x, key)),
        _ => None,
    }
}

fn json_str(s: &str) -> String {
    serde_json::to_string(s).unwrap_or_else(|_| "\"\"".to_string())
}

/// Emit the package for the checked program: the model, one theorem per
/// certified row the projection carries, and the manifest.
pub(crate) fn emit(snap: &Snapshot, target: &Path) -> Result<Emission, String> {
    let compiler_semantics = hale_types::evidence::ANALYSIS_SEMANTICS_VERSION;
    match core_semantics_version() {
        Some(v) if v == compiler_semantics => {}
        Some(v) => {
            return Err(format!(
                "refusing to emit a Lean package: HaleCore's denotation was written against ANALYSIS_SEMANTICS_VERSION {}, this compiler's is {}. Re-read lean/HaleCore against the moved results and bump `analysisSemanticsVersion` in the same change.",
                v, compiler_semantics
            ));
        }
        None => return Err("refusing to emit a Lean package: HaleCore/Version.lean names no analysisSemanticsVersion".to_string()),
    }
    let blocked = |what: &str, b: &hale_frontend::snapshot::Blocked| -> String {
        format!(
            "refusing to emit a Lean package: `{}` does not typecheck, so its model is not a truthful description of any program ({}). Fix the {} first.",
            target.display(),
            what,
            b.because.first().map_or("error", |d| d.kind_str())
        )
    };
    let model = snap.demand_model().map_err(|b| blocked("model", b))?;
    let effects = snap.demand_effect_certificates().map_err(|b| blocked("effect certificates", b))?;
    let summary = snap.demand_alloc_summary().map_err(|b| blocked("allocation summary", b))?;
    let laws = snap.demand_law_selection().map_err(|b| blocked("law selection", b))?;
    let bundle = snap.bundle();
    // The artifact's identities, read from the artifact the model stamps,
    // never recomputed here.
    let artifact = hale_types::topology::dump_topology_over(&bundle, model, effects, summary, laws);
    let doc: serde_json::Value = serde_json::from_str(&artifact).map_err(|e| format!("the topology artifact does not parse: {}", e))?;
    let identity = |key: &str| -> String {
        find_key(&doc, key).and_then(|v| v.as_str().map(str::to_string)).unwrap_or_default()
    };
    let shape_hash = format!("{:016x}", hale_types::topology_projection::project_shape_hash(model));
    let law_digest = identity("law_digest");
    let inputs_digest = identity("inputs_digest");
    // The source-file table: each file's root-relative path and the digest
    // of its bytes, which `locate` joins a law row's `file` to.
    let artifact_sources = doc.get("sources").cloned().unwrap_or(serde_json::Value::Null);
    // The judged law rows, as the artifact states them: `dump_topology_over`
    // lowered, judged and rendered them once, and this package states that
    // judgment, never a second one. The lowered table is read again only
    // for the typed operands the rows render as text.
    let table = hale_types::claim_lowering::lower_claims_over(&bundle, model, laws);
    struct LawRow {
        ordinal: u32,
        name: String,
        verdict: String,
        provenance: Option<(String, u32, u32)>,
    }
    let law_rows: Vec<LawRow> = doc
        .get("law")
        .and_then(|l| l.get("rows"))
        .and_then(|r| r.as_array())
        .map(|rows| {
            rows.iter()
                .map(|r| LawRow {
                    ordinal: r.get("ordinal").and_then(|v| v.as_u64()).unwrap_or(0) as u32,
                    name: r.get("name").and_then(|v| v.as_str()).unwrap_or("").to_string(),
                    verdict: r.get("verdict").and_then(|v| v.as_str()).unwrap_or("").to_string(),
                    provenance: match (r.get("file").and_then(|v| v.as_str()), r.get("span").and_then(|v| v.as_array())) {
                        (Some(f), Some(sp)) if sp.len() == 2 => Some((
                            f.to_string(),
                            sp[0].as_u64().unwrap_or(0) as u32,
                            sp[1].as_u64().unwrap_or(0) as u32,
                        )),
                        _ => None,
                    },
                })
                .collect()
        })
        .unwrap_or_default();
    let mut claim_classes: Vec<String> = Vec::new();
    for row in &table.rows {
        match &row.law {
            ClaimIr::RequireAttributed { class } => claim_classes.push(class.name.clone()),
            ClaimIr::ForbidReaches { dst: SetIr::EffectCarriers(c), .. } => claim_classes.push(c.name.clone()),
            ClaimIr::Bound { class, .. } => claim_classes.push(class.name.clone()),
            _ => {}
        }
    }
    let p = Projection::of(model, &claim_classes);
    let mut theorems: Vec<Theorem> = Vec::new();
    let mut not_emitted: Vec<NotEmitted> = Vec::new();
    for row in &law_rows {
        let verdict: &'static str = match row.verdict.as_str() {
            "holds" => "holds",
            "violated" => "violated",
            "uncertified" => "uncertified",
            _ => "invalid",
        };
        if verdict != "holds" {
            not_emitted.push(NotEmitted {
                ordinal: row.ordinal,
                name: row.name.clone(),
                verdict,
                reason: "the judgment did not certify this row; nothing is proved about it".to_string(),
            });
            continue;
        }
        let Some(ir) = table.rows.iter().find(|r| r.ordinal == row.ordinal) else {
            not_emitted.push(NotEmitted { ordinal: row.ordinal, name: row.name.clone(), verdict, reason: "the law row has no lowered claim".to_string() });
            continue;
        };
        match lower(&p, &ir.law) {
            Ok(lowered) => {
                // The lowering round-trip (RFC #2332 P6, step 2): the
                // operands the package states, spelled back as a Hale law
                // through the display tables they index, must be the law
                // row's own stated form. An index no table entry resolves,
                // or a spelling that differs, means the lowering picked an
                // operand the row does not name; the row is not emitted and
                // the manifest says so, so a run over the corpus surfaces it.
                let stated = ir.claims_form().or_else(|| ir.legacy_form()).unwrap_or_default();
                let Some(spelled) = lowered.spelled(&p) else {
                    not_emitted.push(NotEmitted {
                        ordinal: row.ordinal,
                        name: row.name.clone(),
                        verdict,
                        reason: "lowering round-trip: an operand the package would state has no entry in the table it indexes".to_string(),
                    });
                    continue;
                };
                if stated != spelled {
                    not_emitted.push(NotEmitted {
                        ordinal: row.ordinal,
                        name: row.name.clone(),
                        verdict,
                        reason: format!("lowering round-trip: the package would state `{}`, the law row states `{}`", spelled, stated),
                    });
                    continue;
                }
                let (claim, cert) = lowered.lean();
                theorems.push(Theorem {
                    ordinal: row.ordinal,
                    name: row.name.clone(),
                    claim,
                    cert,
                    provenance: row.provenance.clone(),
                });
            }
            Err(reason) => not_emitted.push(NotEmitted { ordinal: row.ordinal, name: row.name.clone(), verdict, reason }),
        }
    }

    let mut files: BTreeMap<String, String> = BTreeMap::new();
    for (path, text) in HALECORE {
        files.insert((*path).to_string(), (*text).to_string());
    }
    files.insert(
        "lakefile.toml".to_string(),
        "# Generated by `hale verify --lean`; regenerated every build. Do not edit:\n# `hale verify --lean-check` refuses a directory that differs from a fresh\n# emission, and `--check-lean` refuses files whose digests MANIFEST.json\n# does not state.\nname = \"hale_program\"\nversion = \"0.1.0\"\ndefaultTargets = [\"Hale\"]\n\n[[lean_lib]]\nname = \"HaleCore\"\n\n[[lean_lib]]\nname = \"Hale\"\nroots = [\"Model\", \"Claims\", \"Certs\", \"Proofs\", \"Main\"]\n".to_string(),
    );
    // Model.lean: the projection's rows, in the model's canonical order.
    // Each table is a chain of definitions of at most `CHUNK` rows: a list
    // literal elaborates recursively, and one of sixteen thousand rows (a
    // DNA tree's call edges) reached the elaborator's recursion limit
    // before the kernel saw anything.
    let mut tables: Vec<(&str, &str, Vec<String>)> = Vec::new();
    tables.push(("edges", "Edge", p.edges.iter().map(|(k, a, b, t)| {
        let kind = match k { EdgeKind::Calls => ".calls", EdgeKind::Bus => ".bus" };
        format!("⟨{}, {}, {}, {}⟩, -- L_fn_{} ({}) → L_fn_{} ({})", kind, a, b, opt(*t), a, p.fn_display[*a], b, p.fn_display[*b])
    }).collect()));
    tables.push(("groups", "GroupRow", p.groups.iter().enumerate().map(|(g, (fns, loci))| {
        format!("⟨{}, {}, {}⟩, -- L_group_{} ({})", g, lean_list(fns), lean_list(loci), g, p.group_display[g])
    }).collect()));
    tables.push(("publishersAt", "EndpointRow", p.publishers_at.iter().map(|(t, l)| {
        format!("⟨{}, {}⟩, -- L_topic_{} ({}) ← L_locus_{} ({})", t, l, t, p.topic_display[*t], l, p.locus_display[*l])
    }).collect()));
    tables.push(("subscribersAt", "EndpointRow", p.subscribers_at.iter().map(|(t, l)| {
        format!("⟨{}, {}⟩, -- L_topic_{} ({}) → L_locus_{} ({})", t, l, t, p.topic_display[*t], l, p.locus_display[*l])
    }).collect()));
    tables.push(("registrations", "Registration", p.registrations.iter().map(|(t, l, i, f)| {
        let filter = match f {
            Filter::Any => ".any".to_string(),
            Filter::Keys(ks) => format!(".keys {}", lean_list(ks)),
            Filter::Fallback => ".fallback".to_string(),
        };
        format!("⟨{}, {}, {}, {}⟩, -- L_topic_{} ({}) at L_instance_{} of L_locus_{} ({})", t, l, i, filter, t, p.topic_display[*t], i, l, p.locus_display[*l])
    }).collect()));
    tables.push(("routes", "Route", p.routes.iter().map(|(t, swallow, shedding, discarding)| {
        format!("⟨{}, {}, {}, {}⟩, -- L_topic_{} ({})", t, swallow, lean_list(shedding), lean_list(discarding), t, p.topic_display[*t])
    }).collect()));
    tables.push(("sealed", "Locus", p.sealed.iter().map(|l| format!("{}, -- L_locus_{} ({})", l, l, p.locus_display[*l])).collect()));
    tables.push(("phaseOf", "PhaseRow", p.phase_of.iter().map(|(f, ph)| {
        format!("⟨{}, {}⟩, -- L_fn_{} ({}) in L_phase_{} ({})", f, ph, f, p.fn_display[*f], ph, p.phase_display[*ph])
    }).collect()));
    tables.push(("labels", "LabelRow", p.labels.iter().map(|(f, atoms)| {
        let names: Vec<&str> = atoms.iter().map(|a| p.atoms[*a].as_str()).collect();
        format!("⟨{}, {}⟩, -- L_fn_{} ({}) carries {}", f, lean_list(atoms), f, p.fn_display[*f], names.join(", "))
    }).collect()));
    tables.push(("attribution", "AttributionRow", p.attribution.iter().map(|(f, classes)| {
        let names: Vec<&str> = classes.iter().map(|a| p.atoms[*a].as_str()).collect();
        format!("⟨{}, {}⟩, -- L_fn_{} ({}) performs {}", f, lean_list(classes), f, p.fn_display[*f], names.join(", "))
    }).collect()));
    tables.push(("userClassed", "Fn", p.user_classed.iter().map(|f| format!("{}, -- L_fn_{} ({})", f, f, p.fn_display[*f])).collect()));
    tables.push(("placements", "Placement", p.placements.iter().map(|(i, l, d)| {
        format!("⟨{}, {}, {}⟩, -- L_instance_{} ({}) of L_locus_{} ({}) in L_domain_{} ({})", i, l, d, i, p.instance_display[*i], l, p.locus_display[*l], d, p.domain_display[*d])
    }).collect()));
    tables.push(("seedTopics", "SeedTopic", p.seed_topics.iter().map(|(s, t)| {
        format!("⟨{}, {}⟩, -- L_seed_{} ({}) declares L_topic_{} ({})", s, t, s, p.seed_display[*s], t, p.topic_display[*t])
    }).collect()));
    tables.push(("fnPublishes", "FnPublish", p.fn_publishes.iter().map(|(f, t)| {
        format!("⟨{}, {}⟩, -- L_fn_{} ({}) publishes L_topic_{} ({})", f, t, f, p.fn_display[*f], t, p.topic_display[*t])
    }).collect()));
    const CHUNK: usize = 256;
    let mut m = String::new();
    m.push_str("-- Generated by `hale verify --lean`: the program's model, every row a row of\n-- the canonical model by index (spec/model.md). Display spellings are comments.\n-- A table is a chain of definitions of at most 256 rows each, which keeps a\n-- large list inside the elaborator's recursion limit.\nimport HaleCore\nopen HaleCore\n\n");
    let mut fields: Vec<String> = Vec::new();
    for (name, ty, rows) in &tables {
        if rows.is_empty() {
            fields.push(format!("  {} := []", name));
            continue;
        }
        let mut parts: Vec<String> = Vec::new();
        for (i, chunk) in rows.chunks(CHUNK).enumerate() {
            let def = format!("{}_{}", name, i);
            m.push_str(&format!("def {} : List {} := [\n", def, ty));
            for row in chunk {
                m.push_str("  ");
                m.push_str(row);
                m.push('\n');
            }
            m.push_str("]\n\n");
            parts.push(def);
        }
        fields.push(format!("  {} := {}", name, parts.join(" ++ ")));
    }
    m.push_str("def model : Model := {\n");
    m.push_str(&fields.join(",\n"));
    m.push_str("\n}\n");
    files.insert("Model.lean".to_string(), m);
    // Claims.lean, Certs.lean, Proofs.lean: one definition per certified row.
    let mut c = String::from("-- Generated by `hale verify --lean`: the certified law rows as claims, in law\n-- ordinal order. A row the judgment did not certify, or the projection does\n-- not carry, is named in MANIFEST.json and has no claim here.\nimport HaleCore\nopen HaleCore\n\n");
    let mut k = String::from("-- Generated by `hale verify --lean`: the compiler's certificate for each claim.\nimport HaleCore\nopen HaleCore\n\n");
    let mut pr = String::from("-- Generated by `hale verify --lean`: each claim, proved from its certificate by\n-- HaleCore.check_sound; the kernel evaluates `check` on the stated rows.\nimport HaleCore\nimport Model\nimport Claims\nimport Certs\nopen HaleCore\n\n");
    let proofs_header_lines = pr.lines().count();
    let mut manifest_theorems: Vec<String> = Vec::new();
    for (i, t) in theorems.iter().enumerate() {
        c.push_str(&format!("/-- `{}` (law ordinal {}) -/\ndef claim_{} : Claim := {}\n\n", t.name, t.ordinal, t.ordinal, t.claim));
        k.push_str(&format!("def cert_{} : Cert := {}\n", t.ordinal, t.cert));
        // `decide +kernel`: the kernel evaluates `check` on the stated rows
        // and the elaborator builds no `Decidable` term of its own, whose
        // depth grew with every key and edge and reached the elaborator's
        // recursion limit at a few hundred.
        pr.push_str(&format!("theorem c_{} : claim_{}.holds model := check_sound claim_{} model cert_{} (by decide +kernel)\n", t.ordinal, t.ordinal, t.ordinal, t.ordinal));
        let line = proofs_header_lines + 1 + i;
        let (src, start, end, l, col) = match &t.provenance {
            Some((path, s, e)) => {
                let (l, col) = locate(snap, &artifact_sources, path, *s);
                (json_str(path), *s, *e, l, col)
            }
            None => ("null".to_string(), 0, 0, 0, 0),
        };
        manifest_theorems.push(format!(
            "    {{\"ordinal\": {}, \"name\": {}, \"theorem\": \"c_{}\", \"line\": {}, \"source\": {}, \"start\": {}, \"end\": {}, \"source_line\": {}, \"source_column\": {}}}",
            t.ordinal, json_str(&t.name), t.ordinal, line, src, start, end, l, col
        ));
    }
    let names: Vec<String> = theorems.iter().map(|t| format!("claim_{}", t.ordinal)).collect();
    c.push_str(&format!("/-- Every claim this package proves, in law ordinal order. -/\ndef claims : List Claim := {}\n", lean_list(&names)));
    let cert_names: Vec<String> = theorems.iter().map(|t| format!("cert_{}", t.ordinal)).collect();
    k.push_str(&format!("\ndef certs : List Cert := {}\n", lean_list(&cert_names)));
    files.insert("Claims.lean".to_string(), c);
    files.insert("Certs.lean".to_string(), k);
    files.insert("Proofs.lean".to_string(), pr);
    files.insert(
        "Main.lean".to_string(),
        "-- Generated by `hale verify --lean`: the module `lake build` builds; every\n-- theorem of Proofs.lean is checked when it does.\nimport Proofs\n".to_string(),
    );
    let not: Vec<String> = not_emitted
        .iter()
        .map(|n| format!("    {{\"ordinal\": {}, \"name\": {}, \"verdict\": \"{}\", \"reason\": {}}}", n.ordinal, json_str(&n.name), n.verdict, json_str(&n.reason)))
        .collect();
    let mut digests: Vec<String> = Vec::new();
    for (path, text) in &files {
        let d = openssl::sha::sha256(text.as_bytes());
        let hex: String = d.iter().map(|b| format!("{:02x}", b)).collect();
        digests.push(format!("    {}: \"{}\"", json_str(path), hex));
    }
    let atoms: Vec<String> = p.atoms.iter().map(|a| json_str(a)).collect();
    let manifest = format!(
        "{{\n  \"schema\": {},\n  \"core_version\": \"{:016x}\",\n  \"analysis_semantics_version\": {},\n  \"shape_hash\": \"{}\",\n  \"law_digest\": \"{}\",\n  \"program\": {},\n  \"toolchain\": {{\"lean\": {}, \"compiler\": {}, \"inputs_digest\": \"{}\"}},\n  \"atoms\": [{}],\n  \"theorems\": [\n{}\n  ],\n  \"not_emitted\": [\n{}\n  ],\n  \"files\": {{\n{}\n  }}\n}}\n",
        PACKAGE_SCHEMA,
        core_version(),
        compiler_semantics,
        shape_hash,
        law_digest,
        json_str(&target.file_name().map(|f| f.to_string_lossy().to_string()).unwrap_or_default()),
        json_str(toolchain()),
        json_str(env!("CARGO_PKG_VERSION")),
        inputs_digest,
        atoms.join(", "),
        manifest_theorems.join(",\n"),
        not.join(",\n"),
        digests.join(",\n"),
    );
    files.insert("MANIFEST.json".to_string(), manifest);
    Ok(Emission {
        files,
        identities: Identities { shape_hash, law_digest, inputs_digest },
        theorems: theorems.len(),
        not_emitted: not_emitted.len(),
    })
}

/// Write an emission to `dir`, replacing the generated files; `.lake/` (the
/// build directory) is left alone.
pub(crate) fn write(em: &Emission, dir: &Path) -> Result<(), String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("could not create {}: {}", dir.display(), e))?;
    for (path, text) in &em.files {
        let full = dir.join(path);
        if let Some(parent) = full.parent() {
            std::fs::create_dir_all(parent).map_err(|e| format!("could not create {}: {}", parent.display(), e))?;
        }
        std::fs::write(&full, text).map_err(|e| format!("could not write {}: {}", full.display(), e))?;
    }
    Ok(())
}

/// The files under `dir` a package may consist of: everything but what
/// `lake build` leaves behind — its build directory `.lake/` and the
/// `lake-manifest.json` it writes for a package's (here, no) dependencies.
/// Neither is the author's nor the compiler's, and neither reaches a proof.
fn on_disk(dir: &Path) -> BTreeMap<String, Vec<u8>> {
    let mut out = BTreeMap::new();
    let mut stack: Vec<PathBuf> = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&d) else { continue };
        for entry in rd.flatten() {
            let path = entry.path();
            if path.file_name().is_some_and(|n| n == ".lake") {
                continue;
            }
            if d == dir && path.file_name().is_some_and(|n| n == "lake-manifest.json") {
                continue;
            }
            if path.is_dir() {
                stack.push(path);
            } else if let Ok(bytes) = std::fs::read(&path) {
                let rel = path.strip_prefix(dir).unwrap_or(&path).to_string_lossy().replace('\\', "/");
                out.insert(rel, bytes);
            }
        }
    }
    out
}

/// `MANIFEST.json` less its `toolchain` object: what a fresh-emission
/// comparison reads. The object names the compiler that wrote the package
/// and the digest of everything that compiler's analysis took in (the whole
/// bundled stdlib among it), which moves with every toolchain change
/// whether or not the program's model does; `--check-lean` binds a package
/// to its program through it, a fresh-emission gate does not.
pub(crate) fn manifest_sans_toolchain(text: &[u8]) -> Option<serde_json::Value> {
    let mut v: serde_json::Value = serde_json::from_slice(text).ok()?;
    v.as_object_mut()?.remove("toolchain");
    Some(v)
}

/// `--lean-check <dir>`: the directory equals a fresh emission, byte for byte
/// (`MANIFEST.json` less its `toolchain` object), with no file a fresh
/// emission does not write.
pub(crate) fn check_emission(em: &Emission, dir: &Path) -> Result<(), Vec<String>> {
    let disk = on_disk(dir);
    let mut problems: Vec<String> = Vec::new();
    for (path, text) in &em.files {
        match disk.get(path) {
            None => problems.push(format!("missing: {}", path)),
            Some(bytes) if path == "MANIFEST.json" => {
                if manifest_sans_toolchain(bytes) != manifest_sans_toolchain(text.as_bytes()) {
                    problems.push(format!("differs from a fresh emission: {}", path));
                }
            }
            Some(bytes) if bytes != text.as_bytes() => problems.push(format!("differs from a fresh emission: {}", path)),
            Some(_) => {}
        }
    }
    for path in disk.keys() {
        if !em.files.contains_key(path) {
            problems.push(format!("not a generated file: {}", path));
        }
    }
    if problems.is_empty() { Ok(()) } else { Err(problems) }
}

/// `lake`, from PATH or elan's bin.
fn lake() -> Option<PathBuf> {
    if let Ok(path) = std::env::var("PATH") {
        for dir in std::env::split_paths(&path) {
            let c = dir.join("lake");
            if c.is_file() {
                return Some(c);
            }
        }
    }
    let home = std::env::var_os("HOME")?;
    let c = Path::new(&home).join(".elan/bin/lake");
    c.is_file().then_some(c)
}

/// One Lean diagnostic of a `lake build`.
struct LeanMessage {
    file: String,
    line: u32,
    message: String,
}

/// Whether a Lean message reports the prover running out of a resource —
/// the elaborator's recursion depth, the kernel's deterministic timeout,
/// heartbeats — rather than a checker that evaluated to `false`. A
/// certificate the kernel never finished evaluating was not refused.
fn is_resource_limit(message: &str) -> bool {
    let m = message.to_ascii_lowercase();
    m.contains("maximum recursion depth")
        || m.contains("deterministic timeout")
        || m.contains("heartbeats")
        || m.contains("maxrecdepth")
        || m.contains("stack overflow")
}

fn parse_lake(output: &str) -> Vec<LeanMessage> {
    let mut out = Vec::new();
    for raw in output.lines() {
        let l = raw.trim_start();
        let Some(rest) = l.strip_prefix("error: ") else { continue };
        // `<path>:<line>:<col>: <message>`
        let mut parts = rest.splitn(4, ':');
        let (Some(file), Some(line), Some(_col), Some(msg)) = (parts.next(), parts.next(), parts.next(), parts.next()) else {
            out.push(LeanMessage { file: String::new(), line: 0, message: rest.to_string() });
            continue;
        };
        match line.trim().parse::<u32>() {
            Ok(n) => out.push(LeanMessage { file: file.trim().to_string(), line: n, message: msg.trim().to_string() }),
            Err(_) => out.push(LeanMessage { file: String::new(), line: 0, message: rest.to_string() }),
        }
    }
    out
}

/// `--check-lean <dir>`: the package was emitted from this program (its
/// identities match the program's), the files carry the manifest's
/// digests, `lake build` accepts every theorem, and a refusal is reported
/// at the claim's line.
pub(crate) fn check_lean(dir: &Path, program: &Identities, target: &Path) -> u8 {
    let manifest_path = dir.join("MANIFEST.json");
    let manifest: serde_json::Value = match std::fs::read_to_string(&manifest_path).map_err(|e| e.to_string()).and_then(|t| serde_json::from_str(&t).map_err(|e| e.to_string())) {
        Ok(v) => v,
        Err(e) => {
            eprintln!("--check-lean: {} is not a generated package: {}", dir.display(), e);
            return 2;
        }
    };
    if manifest.get("schema").and_then(|v| v.as_u64()) != Some(u64::from(PACKAGE_SCHEMA)) {
        eprintln!("--check-lean: {} was generated under another package schema; regenerate it with `hale verify --lean`", dir.display());
        return 2;
    }
    // The package states a judgment of ONE program: the one whose model,
    // law and inputs it was emitted from. A package of another program —
    // or of this program before its claims changed — proves nothing about
    // the program given here, however green its build.
    let stated = |key: &str| manifest.get(key).and_then(|v| v.as_str()).unwrap_or("").to_string();
    let stated = Identities {
        shape_hash: stated("shape_hash"),
        law_digest: stated("law_digest"),
        inputs_digest: manifest
            .get("toolchain")
            .and_then(|t| t.get("inputs_digest"))
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string(),
    };
    if stated != *program {
        eprintln!(
            "--check-lean: refusing {}: it was not emitted from `{}` as it is now (package shape_hash {} law_digest {} inputs_digest {}; the program's are {} {} {}). Its theorems are about another program. Regenerate it with `hale verify {} --lean {}`.",
            dir.display(),
            target.display(),
            stated.shape_hash,
            stated.law_digest,
            stated.inputs_digest,
            program.shape_hash,
            program.law_digest,
            program.inputs_digest,
            target.display(),
            dir.display()
        );
        return 1;
    }
    // Every file the manifest names carries its digest, and nothing else is there.
    let disk = on_disk(dir);
    let Some(files) = manifest.get("files").and_then(|v| v.as_object()) else {
        eprintln!("--check-lean: MANIFEST.json names no files");
        return 2;
    };
    let mut bad: Vec<String> = Vec::new();
    for (path, digest) in files {
        match disk.get(path) {
            None => bad.push(format!("missing: {}", path)),
            Some(bytes) => {
                let d = openssl::sha::sha256(bytes);
                let hex: String = d.iter().map(|b| format!("{:02x}", b)).collect();
                if Some(hex.as_str()) != digest.as_str() {
                    bad.push(format!("edited since generation (digest differs): {}", path));
                }
            }
        }
    }
    for path in disk.keys() {
        if path != "MANIFEST.json" && !files.contains_key(path) {
            bad.push(format!("not a generated file: {}", path));
        }
    }
    if !bad.is_empty() {
        eprintln!("--check-lean: refusing {}: the package is not the one `hale verify --lean` wrote", dir.display());
        for b in &bad {
            eprintln!("  {}", b);
        }
        eprintln!("Regenerate it with `hale verify --lean {}`; a generated package is never edited.", dir.display());
        return 1;
    }
    let Some(lake) = lake() else {
        eprintln!("--check-lean: `lake` is not on PATH (nor at ~/.elan/bin). Install the pinned toolchain: `elan toolchain install {}`.", toolchain());
        return 2;
    };
    let out = match std::process::Command::new(&lake).arg("build").current_dir(dir).output() {
        Ok(o) => o,
        Err(e) => {
            eprintln!("--check-lean: could not run {}: {}", lake.display(), e);
            return 2;
        }
    };
    let text = format!("{}\n{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    if out.status.success() {
        let n = manifest.get("theorems").and_then(|v| v.as_array()).map_or(0, |a| a.len());
        println!("ok: {} — Lean checked {} theorem(s) of {}", dir.display(), n, manifest.get("program").and_then(|v| v.as_str()).unwrap_or("the program"));
        return 0;
    }
    // Map each Lean error back to the claim it refused.
    let theorems = manifest.get("theorems").and_then(|v| v.as_array()).cloned().unwrap_or_default();
    let mut soundness = 0;
    let mut exhausted = 0;
    for msg in parse_lake(&text) {
        let in_proofs = Path::new(&msg.file).file_name().is_some_and(|f| f == "Proofs.lean");
        let hit = theorems.iter().find(|t| in_proofs && t.get("line").and_then(|v| v.as_u64()) == Some(u64::from(msg.line)));
        match hit {
            Some(t) if is_resource_limit(&msg.message) => {
                // The kernel did not finish: nothing was refused, and
                // nothing was proved. The remedy is a smaller certificate
                // (a model slice, a reshaped family), named as its own
                // outcome so it is never read as a false verdict.
                exhausted += 1;
                let src = t.get("source").and_then(|v| v.as_str()).unwrap_or("<unknown>");
                let line = t.get("source_line").and_then(|v| v.as_u64()).unwrap_or(0);
                let col = t.get("source_column").and_then(|v| v.as_u64()).unwrap_or(0);
                eprintln!(
                    "{}:{}:{}: claim `{}` (law ordinal {}): Lean ran out of a resource before it finished checking certificate {} — not a refusal and not a proof. The certificate is too large for the kernel's evaluation budget; this is a limit of the current projection, not a bug in the program or the judgment. Lean: {}",
                    src,
                    line,
                    col,
                    t.get("name").and_then(|v| v.as_str()).unwrap_or("?"),
                    t.get("ordinal").and_then(|v| v.as_u64()).unwrap_or(0),
                    t.get("ordinal").and_then(|v| v.as_u64()).unwrap_or(0),
                    msg.message
                );
            }
            Some(t) => {
                soundness += 1;
                let src = t.get("source").and_then(|v| v.as_str()).unwrap_or("<unknown>");
                let line = t.get("source_line").and_then(|v| v.as_u64()).unwrap_or(0);
                let col = t.get("source_column").and_then(|v| v.as_u64()).unwrap_or(0);
                eprintln!(
                    "{}:{}:{}: claim `{}` (law ordinal {}): the compiler certified it and Lean refused certificate {} — a soundness bug in the judgment or the projection, not in the program. Lean: {}",
                    src,
                    line,
                    col,
                    t.get("name").and_then(|v| v.as_str()).unwrap_or("?"),
                    t.get("ordinal").and_then(|v| v.as_u64()).unwrap_or(0),
                    t.get("ordinal").and_then(|v| v.as_u64()).unwrap_or(0),
                    msg.message
                );
            }
            None => eprintln!("--check-lean: the generated package did not build: {}{}", if msg.file.is_empty() { String::new() } else { format!("{}:{}: ", msg.file, msg.line) }, msg.message),
        }
    }
    if soundness > 0 {
        eprintln!("--check-lean: {} certified claim(s) refused by Lean. Report this as a soundness bug with the package.", soundness);
    }
    if exhausted > 0 {
        eprintln!("--check-lean: {} certificate(s) exceeded Lean's evaluation budget; nothing was proved about them.", exhausted);
    }
    1
}

#[cfg(test)]
mod tests {
    #[test]
    fn halecore_names_this_compilers_semantics_version() {
        assert_eq!(
            super::core_semantics_version(),
            Some(hale_types::evidence::ANALYSIS_SEMANTICS_VERSION),
            "lean/HaleCore/HaleCore/Version.lean must move with ANALYSIS_SEMANTICS_VERSION"
        );
    }

    #[test]
    fn the_manifest_sans_toolchain_drops_only_the_toolchain() {
        let a = br#"{"schema": 3, "shape_hash": "s", "toolchain": {"lean": "x", "compiler": "0.1.0", "inputs_digest": "1"}}"#;
        let b = br#"{"schema": 3, "shape_hash": "s", "toolchain": {"lean": "y", "compiler": "0.2.0", "inputs_digest": "2"}}"#;
        let c = br#"{"schema": 3, "shape_hash": "t", "toolchain": {"lean": "x", "compiler": "0.1.0", "inputs_digest": "1"}}"#;
        assert_eq!(super::manifest_sans_toolchain(a), super::manifest_sans_toolchain(b));
        assert_ne!(super::manifest_sans_toolchain(a), super::manifest_sans_toolchain(c));
    }

    #[test]
    fn the_toolchain_is_pinned() {
        assert!(super::toolchain().starts_with("leanprover/lean4:v"), "{}", super::toolchain());
    }

    #[test]
    fn a_resource_limit_is_not_a_refusal() {
        assert!(super::is_resource_limit("maximum recursion depth has been reached"));
        assert!(super::is_resource_limit("(kernel) deterministic timeout"));
        assert!(super::is_resource_limit("(deterministic) timeout at `whnf`, maximum number of heartbeats (200000) has been reached"));
        assert!(!super::is_resource_limit("decide failed: check claim_0 model cert_0 evaluated to false"));
    }

    #[test]
    fn lake_errors_parse_to_file_and_line() {
        let msgs = super::parse_lake("✖ [1/2] Building Proofs\nerror: ./Proofs.lean:12:33: decide failed\nSome required targets logged failures:\n");
        assert_eq!(msgs.len(), 1);
        assert_eq!(msgs[0].file, "./Proofs.lean");
        assert_eq!(msgs[0].line, 12);
        assert_eq!(msgs[0].message, "decide failed");
    }
}
