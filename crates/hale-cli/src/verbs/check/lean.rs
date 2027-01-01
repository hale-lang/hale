//! `hale verify --lean <dir>`, `--lean-check <dir>` and `--check-lean <dir>`:
//! the generated Lean 4 package in which a program's model is a definition,
//! each certified claim a theorem, and each theorem's proof a certificate
//! the compiler emits here and HaleCore's verified checker re-checks
//! (spec/verification.md § Claims as theorems, decision F.69).
//!
//! The inputs are the Hale source and optional linked bytes. Nothing here reads a `.lean` file
//! the author wrote: the package is regenerated from the model on every
//! emission, `--lean-check` refuses a directory that differs from a fresh
//! emission by one byte, and `--check-lean` refuses one whose files do not
//! carry the digests `MANIFEST.json` states. Lean never computes a
//! verdict the compiler did not. A claim theorem is emitted only for a law row
//! the judgment certified (`holds`), and a certificate Lean then refuses
//! is a soundness bug this verb fails the build over. Method proofs
//! and counterexamples have their own roots outside the claim ordinals.
//!
//! The projection HaleCore's `Model` states carries the reachability
//! family (`forbid reaches` with `via`, `avoiding`, `during` and an
//! `effects(…)` destination over user and interior vertices, `only edges`), the
//! endpoint family (`require publishes|subscribes`, `count`), `cover
//! keys` and `cover topic in seed`, `no_silent_loss` over a topic or a
//! group, `require sealed`, `require attributed` and `require
//! separate_domains` (RFC #2332, LN1 and LN2). A certified row the
//! projection cannot carry, such as `cover keys` without an interval,
//! appears in the manifest with its reason and has no theorem.

use crate::verbs::lean_evidence::lean_list;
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
    ("HaleCore/Sys.lean", include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/../../lean/HaleCore/HaleCore/Sys.lean"))),
    ("HaleCore/Temporal.lean", include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/../../lean/HaleCore/HaleCore/Temporal.lean"))),
    ("HaleCore/Progress.lean", include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/../../lean/HaleCore/HaleCore/Progress.lean"))),
    ("HaleCore/Model.lean", include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/../../lean/HaleCore/HaleCore/Model.lean"))),
    ("HaleCore/Claim.lean", include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/../../lean/HaleCore/HaleCore/Claim.lean"))),
    ("HaleCore/Check.lean", include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/../../lean/HaleCore/HaleCore/Check.lean"))),
    ("HaleCore/Slice.lean", include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/../../lean/HaleCore/HaleCore/Slice.lean"))),
    ("HaleCore/Lower.lean", include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/../../lean/HaleCore/HaleCore/Lower.lean"))),
    ("HaleCore/Derive.lean", include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/../../lean/HaleCore/HaleCore/Derive.lean"))),
    ("HaleCore/Semantics.lean", include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/../../lean/HaleCore/HaleCore/Semantics.lean"))),
];

/// `MANIFEST.json` `schema`: the layout and naming of the generated package.
/// Schema 2 (LN2): the model's sealed, phase, label, attribution,
/// placement, seed-topic and function-publish tables; `during`, the
/// `effects(…)` destination and the sealed, attributed, separate-domains,
/// seed-cover and group no-silent-loss claims; the `cover keys`
/// certificate is the stated rows; the manifest's `atoms` table.
/// Schema 3 (LN2b): the walked graph, effects, locus-subject and upstream
/// tables; the `bound`, `causes` and `depends` claims; every theorem over
/// a slice `model_<ordinal>` of the model, the shared tables stated once.
/// Schema 4 (LN3, F.69 set algebra): the `groupDefs` table and the
/// `groups_defined` theorem. Schema 5 (LN3, GH #2227): the `listens` table
/// and the `requireListens` claim. Schema 6 (LN3, GH #2224): the `builds`,
/// `locusBuilds` and `runs` tables, the manifest's `types` and `fields`
/// tables, and the `forbidBuilds` claim. Schema 7 (LN3, GH #2226): the
/// `fnodes`, `fedges` and `fcalls` tables (stated when a `forbid flows` law
/// reads them) and the `forbidFlows` claim with its `flows` certificate.
/// Schema 8 (LN4, F.41's second phase): `HaleCore.Sys`, the transition
/// system, and `Model.sys` (stated for a package with a temporal law).
/// Schema 9 (LN4): the `always`, `before` and `apart` claims over `Sys`,
/// their certificates (an inductive invariant with a linear certificate
/// per step and fact), `HaleCore.Temporal`, and the manifest's `counters`
/// table. Schema 10 (LN4): `eventually` (`HaleCore.Progress`: runs, weak
/// fairness, a ranking with its `ProgressCert`) and `conserves`. Schema 11
/// (LN5, the reference derivation): `HaleCore.Lower` and `HaleCore.Derive`;
/// with `--lean-derive`, `Lower.lean` (the lower rows: the typed call sites,
/// the send and subscription sites, the bindings, the absorbed publishes,
/// the subject and topic tables, `member_of`, and `full`, the model with
/// every edge stated) and `Derivation.lean` (`derivation_checked :
/// derivationOk lower full = true`); the manifest's `derivation` object.
/// Schema 12 (LN5, the semantics): `HaleCore.Semantics`; `Lower.lean`
/// states `prog` (the lower rows with the instances, the tower, the hooks
/// and the supervision edges) and `Derivation.lean`, for each `forbid
/// reaches` theorem inside budget, `c_<ordinal>_full` (the claim lifted
/// from its slice to `full` through `sliceOk`) and `c_<ordinal>_runs`, its
/// reading over the executions; the derivation's bus hops include an
/// absorbed publish delivered to a subscription.
/// Schema 13: `Model.directEffects` in place of `labels`, and `forbid
/// reaches(…, effects(C))` read over it, its roots included. `labels` held
/// author-declared classes only, so Lean accepted the claim for a program
/// whose reached function printed.
/// Schema 14 (GH #2520): both destinations include unmasked roots,
/// and both execution statements quantify over HaleCore.InScope.
/// Schema 15 (GH #2555) distinguishes literal routes from named
/// endpoints and lifts contracted exclusions to queued senders.
pub(crate) const PACKAGE_SCHEMA: u32 = 15;

/// The budget inside which a `forbid reaches` theorem's reading over the
/// executions is stated: the stated edges times the roots and closure the
/// kernel tests each edge against (`sliceOk`).
pub(crate) const RUNS_DEFAULT_BUDGET: usize = 1_000_000;

/// `--lean-derive` (F.69, LN5): whether the package states its lower rows
/// and proves the stated relations are their reference derivation, and the
/// budget — the most edges (stated plus derived) the kernel is asked to
/// sort — inside which it does; `None` is no budget. Off by default: the
/// check sorts every edge of the program in the kernel, a few seconds per
/// thousand, which the nightly corpus run pays and a build does not.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct LeanOptions<'a> {
    pub artifact: Option<&'a Path>,
    pub derive: Option<Option<usize>>,
    /// `--lean-runs-budget <n>`: the most edges-times-closure a `forbid
    /// reaches` theorem's reading over the executions may cost the kernel.
    pub runs_budget: Option<usize>,
}

/// The budget `--lean-derive` applies when none is given: edges stated
/// plus derived, each side sorted by the kernel (about 25 s at 4096 on a
/// laptop; 150 s at 16384).
pub(crate) const DERIVE_DEFAULT_BUDGET: usize = 4096;

/// What a package says about its derivation (`MANIFEST.json` `derivation`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Derivation {
    /// `--lean-derive` was not given: no lower rows, no theorem.
    Off,
    /// `Lower.lean` and `Derivation.lean` are written; the compiler's own
    /// comparison found these mismatches (none when it agrees with
    /// itself; the kernel's `derivation_checked` is the gate either way);
    /// the graph theorems read over the executions, and those
    /// left unread with why.
    Emitted { rows: usize, mismatches: Vec<String>, runs: Vec<u32>, runs_skipped: Vec<(u32, String)> },
    /// Over budget: nothing stated, and why.
    Skipped(String),
}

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

/// One successor event of a walked vertex (`HaleCore.WalkEvent`).
#[derive(Clone, PartialEq, Eq)]
enum WalkEv {
    Call { to: usize, in_loop: bool, group: Option<usize> },
    Publish { takers: Vec<usize>, in_loop: bool },
    Hole,
}

/// A walked vertex (`HaleCore.WalkVertex`).
#[derive(Clone, PartialEq, Eq)]
struct WalkVertexR {
    v: usize,
    atoms: Vec<usize>,
    events: Vec<WalkEv>,
}

/// The rows a theorem's slice of the model states, beside the shared tables.
enum Slice {
    Whole,
    /// Edges, with the rule rows were kept by.
    Edges(Vec<(EdgeKind, usize, usize, Option<usize>)>, &'static str),
    /// Calls, deliveries, effects and module membership in a typed reachability walk.
    Expanded(Box<hale_types::judgment::ExpandedReach>),
    /// Walked vertices, by id.
    Walk(Vec<usize>, &'static str),
    /// Upstream rows.
    Up(Vec<(usize, usize)>, &'static str),
}

/// A HaleCore `Model`: the relations the certified families read, every
/// row a row of the canonical model by index.
/// Whom a call site calls, as `HaleCore.FCallee` states it.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord)]
enum FCalleeR {
    Fn(usize),
    Outside(Vec<String>),
    Unknown,
}

/// One value of the data-dependence graph, as `HaleCore.FNode` states it.
struct FNodeR {
    kind: &'static str,
    holds: Option<Vec<usize>>,
    read: Option<(Option<usize>, usize)>,
    site: Option<(usize, usize)>,
    input: Option<(usize, usize)>,
    ret: Option<usize>,
    result: Option<usize>,
    /// The owner and the value, for the comment beside the row.
    text: String,
}

/// F.69 (GH #2226): the model's `flow_nodes`, `flow_edges` and
/// `flow_calls`, every value by its row index, every call site by its
/// index among the distinct (owner, call) pairs.
struct FlowProj {
    nodes: Vec<FNodeR>,
    edges: Vec<(usize, usize)>,
    calls: Vec<(usize, FCalleeR)>,
    /// value → the values one edge from it
    succ: Vec<Vec<usize>>,
    /// site → its callees, its value
    callees: Vec<Vec<FCalleeR>>,
    result_of: Vec<Option<usize>>,
    /// (function, input) → value; function → its return
    input_of: BTreeMap<(usize, usize), usize>,
    ret_of: BTreeMap<usize, usize>,
    /// group → the stdlib modules its selectors name, as paths
    group_mods: BTreeMap<usize, Vec<Vec<String>>>,
    /// the source types of the package's `forbid flows` laws, by the type table
    source_types: BTreeSet<usize>,
}

impl FlowProj {
    fn of(model: &ApplicationModel, type_names: &[(String, String)], field_names: &[String]) -> FlowProj {
        use hale_model::{FlowCallee, FlowDetail, FlowNode, FlowType};
        let e = &model.entities;
        let r = &model.relations;
        let type_id = |name: &str| type_names.binary_search_by(|(n, _)| n.as_str().cmp(name)).ok();
        let field_id = |name: &str| field_names.binary_search_by(|n| n.as_str().cmp(name)).ok();
        let mut site_of: BTreeMap<(EntityRef, u32), usize> = BTreeMap::new();
        for c in &r.flow_calls {
            let next = site_of.len();
            site_of.entry((c.owner, c.call)).or_insert(next);
        }
        let mut node_of: BTreeMap<(EntityRef, &FlowNode), usize> = BTreeMap::new();
        let owner_text = |o: &EntityRef| match o {
            EntityRef::Function(f) => e.functions[f.index()].display.clone(),
            EntityRef::LocusDecl(l) => e.loci[l.index()].display.clone(),
            _ => String::new(),
        };
        let mut nodes: Vec<FNodeR> = Vec::new();
        let mut input_of: BTreeMap<(usize, usize), usize> = BTreeMap::new();
        let mut ret_of: BTreeMap<usize, usize> = BTreeMap::new();
        let mut result_of: Vec<Option<usize>> = vec![None; site_of.len()];
        for (id, x) in r.flow_nodes.iter().enumerate() {
            node_of.insert((x.owner, &x.node), id);
            let f = match x.owner {
                EntityRef::Function(f) => Some(f.index()),
                _ => None,
            };
            let site = |call: u32| site_of.get(&(x.owner, call)).copied();
            let kind = match x.node {
                FlowNode::Arg { .. } | FlowNode::Receiver { .. } => "arg",
                FlowNode::Ret => "ret",
                FlowNode::Store { .. } => "store",
                _ => "value",
            };
            let holds = match &x.ty {
                Some(FlowType::Typed(ns)) => Some(ns.iter().filter_map(|n| type_id(n)).collect()),
                Some(FlowType::Untyped(_)) => None,
                None => Some(Vec::new()),
            };
            let read = match &x.detail {
                FlowDetail::Read { receiver, field } => field_id(field).and_then(|fi| match receiver {
                    Some(t) => type_id(t).map(|ti| (Some(ti), fi)),
                    None => Some((None, fi)),
                }),
                _ => None,
            };
            let (mut s_, mut input, mut ret, mut result) = (None, None, None, None);
            match x.node {
                FlowNode::Arg { call, index } => s_ = site(call).map(|s| (s, index as usize + 1)),
                FlowNode::Receiver { call } => s_ = site(call).map(|s| (s, 0)),
                FlowNode::Param(i) => input = f.map(|f| (f, i as usize + 1)),
                FlowNode::SelfValue => input = f.map(|f| (f, 0)),
                FlowNode::Ret => ret = f,
                FlowNode::Result { call } => result = site(call),
                _ => {}
            }
            if let Some(k) = input {
                input_of.entry(k).or_insert(id);
            }
            if let Some(f) = ret {
                ret_of.entry(f).or_insert(id);
            }
            if let Some(s) = result {
                if result_of[s].is_none() {
                    result_of[s] = Some(id);
                }
            }
            let what = match &x.node {
                FlowNode::Param(i) => format!("param {i}"),
                FlowNode::SelfValue => "self".to_string(),
                FlowNode::Ret => "return".to_string(),
                FlowNode::Arg { call, index } => format!("call {call} argument {index}"),
                FlowNode::Receiver { call } => format!("call {call} receiver"),
                FlowNode::Result { call } => format!("call {call} value"),
                FlowNode::Read { .. } => match &x.detail {
                    FlowDetail::Read { field, .. } => format!("read .{field}"),
                    _ => "read".to_string(),
                },
                FlowNode::Value { .. } | FlowNode::Store { .. } => match &x.detail {
                    FlowDetail::Note(w) => w.clone(),
                    _ => String::new(),
                },
            };
            nodes.push(FNodeR { kind, holds, read, site: s_, input, ret, result, text: format!("{}: {}", owner_text(&x.owner), what.replace('\n', " ")) });
        }
        let mut edges: Vec<(usize, usize)> = r
            .flow_edges
            .iter()
            .filter_map(|x| Some((*node_of.get(&(x.owner, &x.from))?, *node_of.get(&(x.owner, &x.to))?)))
            .collect();
        edges.sort_unstable();
        edges.dedup();
        let mut succ: Vec<Vec<usize>> = vec![Vec::new(); nodes.len()];
        for (a, b) in &edges {
            succ[*a].push(*b);
        }
        let mut calls: Vec<(usize, FCalleeR)> = Vec::new();
        let mut callees: Vec<Vec<FCalleeR>> = vec![Vec::new(); site_of.len()];
        for c in &r.flow_calls {
            let s = site_of[&(c.owner, c.call)];
            let callee = match &c.callee {
                FlowCallee::Function(f) => FCalleeR::Fn(f.index()),
                FlowCallee::Outside(p) => FCalleeR::Outside(p.split("::").map(str::to_string).collect()),
                FlowCallee::Unknown(_) => FCalleeR::Unknown,
            };
            callees[s].push(callee.clone());
            calls.push((s, callee));
        }
        calls.sort();
        calls.dedup();
        let mut group_mods: BTreeMap<usize, Vec<Vec<String>>> = BTreeMap::new();
        for gs in &r.group_selectors {
            if let hale_model::SelectorForm::StdModule { module, .. } = &gs.selector {
                group_mods.entry(gs.group.index()).or_default().push(module.split("::").map(str::to_string).collect());
            }
        }
        FlowProj { nodes, edges, calls, succ, callees, result_of, input_of, ret_of, group_mods, source_types: BTreeSet::new() }
    }

    /// `HaleCore.fstepTargets` under the summary `r`.
    fn step_targets(&self, sum: &BTreeSet<(usize, usize)>, a: usize) -> Vec<usize> {
        let mut out = self.succ[a].clone();
        if let Some((s, i)) = self.nodes[a].site {
            if self.callees[s].iter().any(|c| matches!(c, FCalleeR::Fn(f) if sum.contains(&(*f, i)))) {
                out.extend(self.result_of[s]);
            }
        }
        out
    }

    /// The closure of `from` under `HaleCore.fstepTargets`, `from` included.
    fn closure(&self, sum: &BTreeSet<(usize, usize)>, from: &[usize]) -> BTreeSet<usize> {
        let mut seen: BTreeSet<usize> = from.iter().copied().collect();
        let mut work: Vec<usize> = from.to_vec();
        while let Some(a) = work.pop() {
            for b in self.step_targets(sum, a) {
                if seen.insert(b) {
                    work.push(b);
                }
            }
        }
        seen
    }

    /// The least summary relation `HaleCore.Summarizes` admits, and for every
    /// input it leaves out, the closed set of values holding the input.
    fn summaries(&self) -> (BTreeSet<(usize, usize)>, Vec<(usize, usize, Vec<usize>)>) {
        let mut sum: BTreeSet<(usize, usize)> = BTreeSet::new();
        loop {
            let mut grew = false;
            for (&(f, i), &n) in &self.input_of {
                if sum.contains(&(f, i)) {
                    continue;
                }
                if let Some(r) = self.ret_of.get(&f) {
                    if self.closure(&sum, &[n]).contains(r) {
                        sum.insert((f, i));
                        grew = true;
                    }
                }
            }
            if !grew {
                break;
            }
        }
        let left: Vec<(usize, usize, Vec<usize>)> = self
            .input_of
            .iter()
            .filter(|(k, _)| !sum.contains(k))
            .map(|(&(f, i), &n)| (f, i, self.closure(&sum, &[n]).into_iter().collect()))
            .collect();
        (sum, left)
    }
}

/// A wire subject as `HaleCore.Pattern` states it: its dot-separated
/// segments, whether it is `root.**` (or `**`), and whether its text holds
/// a `*` at all — the three facts `hale_model::wildcard_match`,
/// `subjects_can_overlap` and `BoundSend::takes` read of the text.
fn pattern_of(s: &str) -> (Vec<String>, bool, bool) {
    let wild = s.contains('*');
    if let Some(pre) = s.strip_suffix("**") {
        if pre.is_empty() {
            return (Vec::new(), true, wild);
        }
        if let Some(root) = pre.strip_suffix('.') {
            // `.**` keeps its spelling: the one empty segment its dot
            // leaves. `subjects_can_overlap` reads its root as empty against
            // another `**` pattern (`Pattern.rootEmpty`), while against a
            // concrete subject `wildcard_match` wants the dot.
            return (root.split('.').map(str::to_string).collect(), true, wild);
        }
    }
    (s.split('.').map(str::to_string).collect(), false, wild)
}

fn lean_pattern(p: &(Vec<String>, bool, bool)) -> String {
    let segs: Vec<String> = p.0.iter().map(|s| lean_string(s)).collect();
    format!("⟨{}, {}, {}⟩", lean_list(&segs), p.1, p.2)
}

/// F.69 (LN5): the lower rows the reference derivation reads
/// (`HaleCore.Lower`), as the model states them.
#[derive(Default)]
struct LowerRows {
    /// each subject's pattern, by subject index
    subjects: Vec<(Vec<String>, bool, bool)>,
    /// (topic, subject, swallows an unmatched key)
    topics: Vec<(usize, usize, bool)>,
    /// (owner fn, callee fn): every `flow_calls` row between functions of
    /// the program whose site the checker resolved to one callee — the
    /// direct call sites as it typed them
    call_sites: Vec<(usize, usize)>,
    /// (owner fn, callee fn): the stated call edges the derivation carries
    /// rather than re-derives — a dispatch through an interface (the
    /// checker fans a site out to the conformers its structural check
    /// finds; the compiler narrows by what a slot stores, GH #540, and
    /// widens to conformance by name and arity), and a call a
    /// standard-library body makes or receives (the data-dependence walk
    /// does not enter the stdlib's merged bodies, and reads a call into
    /// one as a call outside the program). Counted in the manifest.
    carried: Vec<(usize, usize)>,
    /// how many carried edges are dispatches, how many stdlib bodies'
    carried_dispatch: usize,
    carried_stdlib: usize,
    /// how many typed sites fan out to more than one callee (dispatches
    /// the typed sites state and the derivation does not read)
    dispatch_sites: usize,
    /// (owner fn, subject, declared topic, may discard): every publish row
    sends: Vec<(usize, usize, Option<usize>, bool)>,
    /// (handler fn, subject, declared topic, sheds): every subscribe row
    subs: Vec<(usize, usize, Option<usize>, bool)>,
    /// (wire pattern, its subject when the table has it, the adapter's send)
    bindings: Vec<((Vec<String>, bool, bool), Option<usize>, usize)>,
    /// (entering fn, wire pattern, declared topic): a known publish inside
    /// an absorbed stdlib body
    absorbed_sends: Vec<(usize, (Vec<String>, bool, bool), Option<usize>)>,
    /// (entering fn, the bounding patterns): a computed publish inside one
    absorbed_holes: Vec<(usize, Vec<(Vec<String>, bool, bool)>)>,
    /// (fn, locus)
    member_of: Vec<(usize, usize)>,
    /// F.69 (LN5b): the program as the semantics runs it — (instance,
    /// locus) for every arranged instance
    instances: Vec<(usize, usize)>,
    /// (parent instance, child instance): the tower
    owns: Vec<(usize, usize)>,
    /// (owner locus, hook fn) for every lifecycle hook, and (None, fn)
    /// for `fn main`
    hooks: Vec<(Option<usize>, usize)>,
    /// (parent locus, child locus, failure handler of the parent)
    supervises: Vec<(usize, usize, usize)>,
}

struct Projection {
    /// F.69 (LN5): the lower rows the reference derivation reads.
    lower: LowerRows,
    /// (kind, src fn, dst fn, topic)
    edges: Vec<(EdgeKind, usize, usize, Option<usize>)>,
    /// group index → (fns, loci)
    groups: Vec<(Vec<usize>, Vec<usize>)>,
    /// F.69 (GH #2223): the groups declared as differences — (group,
    /// base, excluded fns, excluded loci), the exclusions expanded as
    /// members are, so `HaleCore.groupDefsOk` can hold the stated members
    /// to the base less them.
    group_defs: Vec<(usize, usize, Vec<usize>, Vec<usize>)>,
    /// groups a stdlib-module selector widens past the function table
    std_groups: BTreeSet<usize>,
    publishers_at: Vec<(usize, usize)>,
    subscribers_at: Vec<(usize, usize)>,
    literal_publishers: Vec<(usize, usize)>,
    literal_subscribers: Vec<(usize, usize)>,
    /// (topic, locus, instance, filter)
    registrations: Vec<(usize, usize, usize, Filter)>,
    /// topics whose subscriptions carry a filter the projection cannot
    /// state (an unknown predicate, a non-integer literal)
    opaque_topics: BTreeSet<usize>,
    /// topic → (swallow, shedding fns, discarding fns)
    routes: Vec<(usize, bool, Vec<usize>, Vec<usize>)>,
    /// loci declared `@sealed`
    sealed: Vec<usize>,
    /// F.69 (GH #2227): every listener site — (owner is a function, owner
    /// index, the address is loopback) — as `HaleCore.ListenRow` states it
    listens: Vec<(bool, usize, bool)>,
    /// F.69 (GH #2224): every construction site — (owner is a function,
    /// owner index, the type's index in `type_names` or `None` when
    /// unresolved, the type is a standard-library interior, the fields'
    /// indices in `field_names`, the param whose default holds it) — as
    /// `HaleCore.BuildRow` states it
    builds: Vec<(bool, usize, Option<usize>, bool, Vec<usize>, Option<usize>)>,
    /// (source is a function, source index, locus, supplied fields) for
    /// every program locus evaluating an owner's code builds, directly or
    /// through the defaults a build evaluates
    locus_builds: Vec<(bool, usize, usize, Vec<usize>)>,
    /// (source is a function, source index, fn, param) for everything
    /// evaluating an owner runs beyond its call edges: a built locus's
    /// hooks, a function an evaluated default calls
    runs: Vec<(bool, usize, usize, Option<usize>)>,
    /// the package's type table: every resolved type a construction row
    /// builds, by canonical name, with its display spelling
    type_names: Vec<(String, String)>,
    /// the package's field table: every field a construction row sets
    field_names: Vec<String>,
    /// the types of the type table that are the standard library's
    std_types: Vec<usize>,
    /// F.69 (GH #2226): the data-dependence graphs, projected when a
    /// `forbid flows` law reads them
    flows: Option<FlowProj>,
    /// F.69 (LN4): the transition system and its counters' spellings, for
    /// a package with a temporal law.
    sys: Option<(hale_types::sys::Sys, Vec<String>)>,
    /// F.69 (LN4): each temporal law's claim and certificate, by ordinal,
    /// or why the projection cannot state it.
    temporal: BTreeMap<u32, Result<(String, String), String>>,
    /// (fn, phase)
    phase_of: Vec<(usize, usize)>,
    /// the package's atom table: every effect-class spelling the model
    /// labels a function with or a function directly performs
    atoms: Vec<String>,
    /// fn → atoms it performs or declares itself (`Function.direct_effects`)
    direct_effects: Vec<(usize, Vec<usize>)>,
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
    /// fn → the atoms of its known effect lower bound (`effects_of`)
    effects: Vec<(usize, Vec<usize>)>,
    /// (publisher fn, handler fn) for every publish row (the program's
    /// and the absorbed interiors') that `may_deliver` to a subscription
    deliveries: Vec<(usize, usize)>,
    /// the walked graph `bound` counts over, by vertex id: a function by
    /// its index, an interior node by `functions.len() + its offset`
    walk: Vec<WalkVertexR>,
    /// (locus, subject) for every subscription a locus holds
    locus_subjects: Vec<(usize, usize)>,
    /// (locus, upstream locus): a publish that can deliver into the
    /// locus's subscription is made by a function the upstream locus
    /// owns, or one such a function transitively calls
    upstream: Vec<(usize, usize)>,
    /// effect class name → the atom names `effect_class_atoms` folds it to
    class_atom_names: BTreeMap<String, Vec<String>>,
    /// group → the wire subjects `route_loss::group_routes` collects for it,
    /// each as its declared topic, or `None` for a literal wire
    group_route_subjects: BTreeMap<usize, Vec<Option<usize>>>,
    /// topic → its wire subject
    topic_subject: Vec<usize>,
    /// topic → its canonical (raw) name, what a selector resolves against
    topic_name: Vec<String>,
    fn_display: Vec<String>,
    /// display of every walked vertex, by id
    vertex_display: Vec<String>,
    subject_display: Vec<String>,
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
    /// attributed(all C)`, `effects(C)`, `bound C`), so each has an atom id
    /// of its own whether or not a function carries or performs it; two
    /// claims over two classes are never one proposition. `claim_types`
    /// and `claim_fields` (F.69, GH #2224): every type (canonical name,
    /// display) and every field a `forbid builds` law names, so a law over
    /// a type nothing builds, or a field nothing sets, still has indices to
    /// be stated with.
    fn of(model: &ApplicationModel, claim_classes: &[String], claim_types: &[(String, String)], claim_fields: &[String]) -> Projection {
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
        // F.69: a difference's excluded functions stay out of its function
        // set, though a kept locus member expands to them (`groupDefsOk`
        // holds the set to the base's less exactly these).
        for (g, (fns, _)) in groups.iter_mut().enumerate() {
            let out = model.group_excluded_fns(hale_model::GroupId(g as u32));
            fns.retain(|f| !out.contains(&hale_model::FunctionId(*f as u32)));
        }
        for (fns, loci) in &mut groups {
            fns.sort_unstable();
            fns.dedup();
            loci.sort_unstable();
            loci.dedup();
        }
        // The differences: each excluded entity expands as a member does.
        let mut group_defs: Vec<(usize, usize, Vec<usize>, Vec<usize>)> = Vec::new();
        for (g, grp) in e.groups.iter().enumerate() {
            let Some(base) = grp.base else { continue };
            let mut ex_fns: Vec<usize> = Vec::new();
            let mut ex_loci: Vec<usize> = Vec::new();
            for gx in r.group_exclusions.iter().filter(|gx| gx.group.index() == g) {
                match gx.member {
                    EntityRef::LocusDecl(l) => {
                        for f in by_locus.get(&l.index()).into_iter().flatten() {
                            if summarized.contains(f) {
                                ex_fns.push(*f);
                            }
                        }
                        ex_loci.push(l.index());
                    }
                    EntityRef::Function(f) => ex_fns.push(f.index()),
                    _ => {}
                }
            }
            ex_fns.sort_unstable();
            ex_fns.dedup();
            ex_loci.sort_unstable();
            ex_loci.dedup();
            group_defs.push((g, base.index(), ex_fns, ex_loci));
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
                    edges.insert((EdgeKind::Bus, p.function.index(), s.handler.index(), p.declared_topic.map(|t| t.index())));
                }
            }
        }
        // A known publish inside an absorbed stdlib body steps from the
        // function that entered it to every subscription its wire overlaps
        // (LN5b: the judgment walks these, `subs_for`; the semantics
        // delivers them).
        for a in &model.analyses.stdlib_absorption {
            for node in &a.nodes {
                for ev in &node.events {
                    if let hale_model::AbsorbedEvent::Publish { subject, declared_topic, .. } = ev {
                        let wire = match declared_topic {
                            Some(t) => e.subjects[e.topics[t.index()].subject.index()].pattern.clone(),
                            None => subject.clone(),
                        };
                        for s in &r.subscribes {
                            if hale_model::subjects_can_overlap(&wire, pattern(s.subject)) {
                                edges.insert((EdgeKind::Bus, a.from.index(), s.handler.index(), declared_topic.map(|t| t.index())));
                            }
                        }
                    }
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
                    edges.insert((EdgeKind::Bus, p.function.index(), b.send.index(), p.declared_topic.map(|t| t.index())));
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
        // Wire routes of literal ends participate in loss accounting,
        // without conferring a declared endpoint or a grant.
        let mut publishers_at = BTreeSet::new();
        let mut literal_publishers = BTreeSet::new();
        for dp in &r.declares_publish {
            if let Some(t) = dp.declared_topic {
                publishers_at.insert((t.index(), dp.locus.index()));
            } else if let Some(t) = topic_of(None, dp.subject) {
                literal_publishers.insert((t, dp.locus.index()));
            }
        }
        let mut subscribers_at = BTreeSet::new();
        let mut literal_subscribers = BTreeSet::new();
        for s in &r.subscribes {
            let Some(&l) = locus_of.get(&s.handler.index()) else { continue };
            if let Some(t) = s.declared_topic {
                subscribers_at.insert((t.index(), l));
            } else if let Some(t) = topic_of(None, s.subject) {
                literal_subscribers.insert((t, l));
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
        // F.69 (GH #2227): the listeners, each by its owner and whether
        // its address is a constant in the loopback class; an unknown
        // address is stated as not loopback.
        let mut listens: Vec<(bool, usize, bool)> = r
            .listens
            .iter()
            .filter_map(|x| match x.owner {
                EntityRef::Function(f) => Some((true, f.index(), x.address.is_loopback())),
                EntityRef::LocusDecl(l) => Some((false, l.index(), x.address.is_loopback())),
                _ => None,
            })
            .collect();
        listens.sort_unstable();
        listens.dedup();
        // F.69 (GH #2224): the construction sites, each by its owner, the
        // type it builds (by the package's type table), whether that type
        // is a standard-library interior, and the fields it sets (by the
        // field table); the loci each function builds and the hooks
        // building them runs, the construction walk's steps.
        let mut type_names: Vec<(String, String)> = r
            .builds
            .iter()
            .filter(|b| b.how != hale_model::BuildKind::Call)
            .filter_map(|b| match &b.ty {
                hale_model::BuiltType::Known { name, display, .. } => Some((name.clone(), display.clone())),
                hale_model::BuiltType::Unknown(_) => None,
            })
            .chain(claim_types.iter().cloned())
            .collect();
        type_names.sort_unstable();
        type_names.dedup_by(|a, b| a.0 == b.0);
        let type_id = |name: &str| type_names.binary_search_by(|(n, _)| n.as_str().cmp(name)).ok();
        let mut field_names: Vec<String> = r
            .builds
            .iter()
            .flat_map(|b| b.fields.iter().cloned().chain(b.default_of.iter().cloned()))
            .chain(claim_fields.iter().cloned())
            .collect();
        field_names.sort_unstable();
        field_names.dedup();
        let field_id = |name: &str| field_names.binary_search_by(|n| n.as_str().cmp(name)).ok();
        let std_types: Vec<usize> = type_names.iter().enumerate().filter(|(_, (n, _))| hale_types::builds::is_stdlib_type(n)).map(|(i, _)| i).collect();
        let mut builds: Vec<(bool, usize, Option<usize>, bool, Vec<usize>, Option<usize>)> = Vec::new();
        let locus_index: BTreeMap<&str, usize> = e.loci.iter().enumerate().map(|(i, l)| (l.name.as_str(), i)).collect();
        // A literal of a program locus: the locus it builds, by index.
        let built_locus = |b: &hale_model::Builds| -> Option<usize> {
            match (&b.ty, b.how) {
                (hale_model::BuiltType::Known { name, opaque: false, .. }, hale_model::BuildKind::Literal) => locus_index.get(name.as_str()).copied(),
                _ => None,
            }
        };
        let owner_of = |o: EntityRef| -> Option<(bool, usize)> {
            match o {
                EntityRef::Function(f) => Some((true, f.index())),
                EntityRef::LocusDecl(l) => Some((false, l.index())),
                _ => None,
            }
        };
        for b in &r.builds {
            // A call row is a step of the walk (`runs`), not a construction.
            if b.how == hale_model::BuildKind::Call {
                continue;
            }
            let Some((is_fn, owner)) = owner_of(b.owner) else { continue };
            let (ty, interior) = match &b.ty {
                hale_model::BuiltType::Known { name, opaque, .. } => (type_id(name), *opaque),
                hale_model::BuiltType::Unknown(_) => (None, false),
            };
            let fields: Vec<usize> = b.fields.iter().filter_map(|f| field_id(f)).collect();
            builds.push((is_fn, owner, ty, interior, fields, b.default_of.as_deref().and_then(field_id)));
        }
        builds.sort_unstable();
        builds.dedup();
        // The loci each owner's code builds, transitively through the defaults
        // a build evaluates (`judge_forbid_builds`'s `built_from`), and what
        // evaluating each owner runs: the hooks of every locus built, the
        // functions an evaluated default calls.
        let fn_index: BTreeMap<&str, usize> = e.functions.iter().enumerate().map(|(i, f)| (f.name.as_str(), i)).collect();
        let mut locus_builds: Vec<(bool, usize, usize, Vec<usize>)> = Vec::new();
        for b in &r.builds {
            let (Some((is_fn, src)), Some(l0)) = (owner_of(b.owner), built_locus(b)) else { continue };
            let mut queue: Vec<(usize, Vec<String>)> = vec![(l0, b.fields.clone())];
            let mut seen: Vec<(usize, Vec<String>)> = Vec::new();
            while let Some((l, supplied)) = queue.pop() {
                if seen.contains(&(l, supplied.clone())) {
                    continue;
                }
                for x in r.builds.iter().filter(|x| x.owner == EntityRef::LocusDecl(hale_model::LocusDeclId(l as u32))) {
                    if x.default_of.as_ref().is_some_and(|p| supplied.contains(p)) {
                        continue;
                    }
                    if let Some(m) = built_locus(x) {
                        queue.push((m, x.fields.clone()));
                    }
                }
                let ids: Vec<usize> = supplied.iter().filter_map(|n| field_id(n)).collect();
                locus_builds.push((is_fn, src, l, ids));
                seen.push((l, supplied));
            }
        }
        locus_builds.sort_unstable();
        locus_builds.dedup();
        let built: BTreeSet<usize> = locus_builds.iter().map(|(_, _, l, _)| *l).collect();
        let mut runs: Vec<(bool, usize, usize, Option<usize>)> = r
            .member_of
            .iter()
            .filter(|mo| built.contains(&mo.locus.index()) && hale_types::builds::is_hook_a_build_runs(&e.functions[mo.function.index()].name))
            .map(|mo| (false, mo.locus.index(), mo.function.index(), None))
            .collect();
        for b in r.builds.iter().filter(|b| b.how == hale_model::BuildKind::Call) {
            let (Some((is_fn, src)), Some(f)) = (owner_of(b.owner), b.ty.name().and_then(|n| fn_index.get(n).copied())) else { continue };
            runs.push((is_fn, src, f, b.default_of.as_deref().and_then(field_id)));
        }
        runs.sort_unstable();
        runs.dedup();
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
            for c in f.attribution.iter().chain(&f.direct_effects) {
                atom_names.insert(c.clone());
            }
            for c in &f.effect_lower_bound {
                atom_names.extend(hale_types::model_query::effect_class_atoms(e, c));
            }
        }
        let absorption: Vec<&hale_model::StdlibAbsorption> =
            model.analyses.stdlib_absorption.iter().chain(&model.analyses.constructions).collect();
        for a in &absorption {
            for n in &a.nodes {
                atom_names.extend(n.carries.iter().cloned());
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
        // What the judgment tests an `effects(…)` destination against
        // (`judgment.rs`, `direct_of`), each spelling an atom as it is there.
        let direct_effects: Vec<(usize, Vec<usize>)> = e
            .functions
            .iter()
            .enumerate()
            .filter(|(_, f)| !f.direct_effects.is_empty())
            .map(|(i, f)| {
                let mut ids: Vec<usize> = f.direct_effects.iter().filter_map(|c| atom_id(c)).collect();
                ids.sort_unstable();
                ids.dedup();
                (i, ids)
            })
            .collect();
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
        // The known effect lower bound of each function (`effects_of`).
        let effects: Vec<(usize, Vec<usize>)> = e
            .functions
            .iter()
            .enumerate()
            .filter_map(|(i, f)| {
                let mut ids: Vec<usize> = f
                    .effect_lower_bound
                    .iter()
                    .flat_map(|c| hale_types::model_query::effect_class_atoms(e, c))
                    .filter_map(|n| atom_id(&n))
                    .collect();
                ids.sort_unstable();
                ids.dedup();
                (!ids.is_empty()).then_some((i, ids))
            })
            .collect();
        // Interior publishes, attributed to the user function they are
        // reached from, as publish rows with no key domain (as the
        // `causes` and `depends` walks read them).
        let subject_by_pattern = |pat: &str| e.subjects.iter().position(|s| s.pattern == pat).map(|i| hale_model::SubjectId(i as u32));
        let mut interior_publishes: Vec<hale_model::Publish> = Vec::new();
        for a in &model.analyses.stdlib_absorption {
            for node in &a.nodes {
                for ev in &node.events {
                    if let hale_model::AbsorbedEvent::Publish { subject, declared_topic, .. } = ev {
                        let sid = declared_topic.map(|t| e.topics[t.index()].subject).or_else(|| subject_by_pattern(subject));
                        if let Some(sid) = sid {
                            interior_publishes.push(hale_model::Publish {
                                function: a.from,
                                subject: sid,
                                declared_topic: None,
                                payload: hale_model::PayloadContractId(0),
                                site: 0,
                                in_loop: false,
                                key_domain: None,
                                disposition: PublishDisposition::Default,
                                provenance: hale_model::ProvenanceId(0),
                            });
                        }
                    }
                }
            }
        }
        let all_publishes: Vec<&hale_model::Publish> = r.publishes.iter().chain(interior_publishes.iter()).collect();
        // Deliveries: every publish row that may deliver into a subscription.
        let mut deliveries: BTreeSet<(usize, usize)> = BTreeSet::new();
        for pb in &all_publishes {
            for su in &r.subscribes {
                if hale_types::model_query::may_deliver(e, pb, su) {
                    deliveries.insert((pb.function.index(), su.handler.index()));
                }
            }
        }
        // The walked graph, as `judge_bound` walks it: user functions and
        // the interior nodes of absorbed stdlib bodies and locus builds.
        let n_fns = e.functions.len();
        let builds_from = model.analyses.stdlib_absorption.len();
        let mut offsets: Vec<usize> = Vec::with_capacity(absorption.len());
        let mut next = n_fns;
        for a in &absorption {
            offsets.push(next);
            next += a.nodes.len();
        }
        let vid = |ai: usize, ni: usize| offsets[ai] + ni;
        let mut vertex_display: Vec<String> = e.functions.iter().map(|f| f.display.clone()).collect();
        for a in &absorption {
            for n in &a.nodes {
                vertex_display.push(n.display.clone());
            }
        }
        let subscribers = hale_types::judgment::wire_subscribers(model);
        let bound_here: Vec<&hale_model::BoundSend> = model.analyses.bound_sends.iter().filter(|b| b.main.is_none()).collect();
        // The takers of a publish, one per matching subscription — a
        // handler registered twice takes it twice, and `bound` counts both,
        // as `judge_bound`'s `subs_for` does. Sorted, never deduplicated.
        let takers_of = |wire: &str| -> Vec<usize> {
            let mut out: Vec<usize> = subscribers(wire).into_iter().map(|(f, _)| f.index()).collect();
            out.extend(bound_here.iter().filter(|b| b.takes(wire)).map(|b| b.send.index()));
            out.sort_unstable();
            out
        };
        let wire_of_topic_or = |t: Option<hale_model::TopicId>, text: &str| -> String {
            match t {
                Some(t) => e.subjects[e.topics[t.index()].subject.index()].pattern.clone(),
                None => text.to_string(),
            }
        };
        #[derive(Clone, Copy)]
        enum FnHoleR {
            Unfollowable(Option<u32>),
            Computed(Option<u32>),
        }
        let mut holes_of: BTreeMap<usize, Vec<FnHoleR>> = BTreeMap::new();
        for h in &model.holes {
            if let EntityRef::Function(f) = h.at {
                let families = hale_model::RelationSet::CALLS.union(hale_model::RelationSet::PUBLISHES);
                if !h.hides.intersects(families) {
                    continue;
                }
                let hole = match &h.kind {
                    hale_model::HoleKind::ComputedSubject => FnHoleR::Computed(h.authored_site),
                    _ => FnHoleR::Unfollowable(h.authored_site),
                };
                holes_of.entry(f.index()).or_default().push(hole);
            }
        }
        let mut absorb_of: BTreeMap<usize, Vec<(u32, usize)>> = BTreeMap::new();
        let mut deliveries_of: BTreeMap<(usize, u32), Vec<usize>> = BTreeMap::new();
        for (ai, a) in absorption.iter().enumerate() {
            if a.entry_bus.is_some() {
                deliveries_of.entry((a.from.index(), a.site)).or_default().push(ai);
            } else {
                absorb_of.entry(a.from.index()).or_default().push((a.site, ai));
            }
        }
        let atoms_of_names = |names: &[String]| -> Vec<usize> {
            let mut ids: Vec<usize> = names.iter().filter_map(|n| atom_id(n)).collect();
            ids.sort_unstable();
            ids.dedup();
            ids
        };
        let label_atoms = |f: usize| -> Vec<usize> { labels.iter().find(|(ff, _)| *ff == f).map(|(_, a)| a.clone()).unwrap_or_default() };
        let mut walk: Vec<WalkVertexR> = Vec::new();
        for (fi, _) in e.functions.iter().enumerate() {
            let mut events: Vec<WalkEv> = Vec::new();
            // (site, kind, index): direct calls, absorbed entries, call holes.
            let mut items: Vec<(u32, u8, usize)> = Vec::new();
            let direct: Vec<&hale_model::Call> = r
                .calls
                .iter()
                .filter(|c| c.from.index() == fi && !matches!(c.dispatch, hale_model::DispatchKind::ViaStdlib))
                .collect();
            for (i, c) in direct.iter().enumerate() {
                items.push((c.site, 0, i));
            }
            let absorbed = absorb_of.get(&fi).cloned().unwrap_or_default();
            for (i, (site, _)) in absorbed.iter().enumerate() {
                items.push((*site, 1, i));
            }
            let holes = holes_of.get(&fi).cloned().unwrap_or_default();
            for (i, h) in holes.iter().enumerate() {
                if let FnHoleR::Unfollowable(site) = h {
                    items.push((site.unwrap_or(u32::MAX), 2, i));
                }
            }
            items.sort();
            for (site, kind, i) in items {
                match kind {
                    0 => events.push(WalkEv::Call { to: direct[i].to.index(), in_loop: direct[i].in_loop, group: Some(site as usize) }),
                    1 => {
                        let (_, ai) = absorbed[i];
                        events.push(WalkEv::Call {
                            to: vid(ai, 0),
                            in_loop: absorption[ai].entry_in_loop,
                            group: (ai < builds_from).then_some(site as usize),
                        });
                    }
                    _ => events.push(WalkEv::Hole),
                }
            }
            let mut pitems: Vec<(u32, u8, usize)> = Vec::new();
            let pubs: Vec<&hale_model::Publish> = r.publishes.iter().filter(|pb| pb.function.index() == fi).collect();
            for (i, pb) in pubs.iter().enumerate() {
                pitems.push((pb.site, 0, i));
            }
            for (i, h) in holes.iter().enumerate() {
                if let FnHoleR::Computed(site) = h {
                    pitems.push((site.unwrap_or(u32::MAX), 1, i));
                }
            }
            pitems.sort();
            for (_, kind, i) in pitems {
                if kind == 1 {
                    events.push(WalkEv::Hole);
                    continue;
                }
                let pb = pubs[i];
                events.push(WalkEv::Publish { takers: takers_of(pattern(pb.subject)), in_loop: pb.in_loop });
                for ai in deliveries_of.get(&(fi, pb.site)).into_iter().flatten() {
                    events.push(WalkEv::Call { to: vid(*ai, 0), in_loop: pb.in_loop, group: None });
                }
            }
            walk.push(WalkVertexR { v: fi, atoms: label_atoms(fi), events });
        }
        for (ai, a) in absorption.iter().enumerate() {
            for (ni, node) in a.nodes.iter().enumerate() {
                let mut events: Vec<WalkEv> = Vec::new();
                for ev in &node.events {
                    match ev {
                        hale_model::AbsorbedEvent::Call { target, in_loop, group, .. } => {
                            let to = match target {
                                hale_model::AbsorbedTarget::Interior(n2) => vid(ai, *n2 as usize),
                                hale_model::AbsorbedTarget::User(f2) => f2.index(),
                            };
                            events.push(WalkEv::Call { to, in_loop: *in_loop, group: group.map(|g| g as usize) });
                        }
                        hale_model::AbsorbedEvent::CallHole(_) => events.push(WalkEv::Hole),
                        hale_model::AbsorbedEvent::Publish { subject, in_loop, declared_topic } => {
                            let wire = wire_of_topic_or(*declared_topic, subject);
                            events.push(WalkEv::Publish { takers: takers_of(&wire), in_loop: *in_loop });
                        }
                        hale_model::AbsorbedEvent::PublishHole { .. } => events.push(WalkEv::Hole),
                        hale_model::AbsorbedEvent::Deliver { target, in_loop, .. } => {
                            events.push(WalkEv::Call { to: vid(ai, *target as usize), in_loop: *in_loop, group: None });
                        }
                        hale_model::AbsorbedEvent::Truncated => events.push(WalkEv::Hole),
                    }
                }
                walk.push(WalkVertexR { v: vid(ai, ni), atoms: atoms_of_names(&node.carries), events });
            }
        }
        // Loci, their subscriptions' subjects, and their upstreams, as the
        // `depends` walk reads them.
        let mut fns_of: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
        let mut owner_of: BTreeMap<usize, usize> = BTreeMap::new();
        for mo in &r.member_of {
            fns_of.entry(mo.locus.index()).or_default().push(mo.function.index());
            owner_of.insert(mo.function.index(), mo.locus.index());
        }
        let mut callers_of: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
        for c in &r.calls {
            callers_of.entry(c.to.index()).or_default().push(c.from.index());
        }
        for a in &model.analyses.stdlib_absorption {
            for node in &a.nodes {
                for ev in &node.events {
                    if let hale_model::AbsorbedEvent::Call { target: hale_model::AbsorbedTarget::User(u), .. } = ev {
                        callers_of.entry(u.index()).or_default().push(a.from.index());
                    }
                }
            }
        }
        let owning_loci = |f: usize| -> BTreeSet<usize> {
            let mut seen: BTreeSet<usize> = BTreeSet::new();
            let mut frontier = vec![f];
            let mut owners: BTreeSet<usize> = BTreeSet::new();
            while let Some(g) = frontier.pop() {
                if !seen.insert(g) {
                    continue;
                }
                if let Some(l) = owner_of.get(&g) {
                    owners.insert(*l);
                }
                frontier.extend(callers_of.get(&g).into_iter().flatten().copied());
            }
            owners
        };
        // A bound adapter's `send` takes the publishes on its bound subject
        // as a subscription of the adapter's locus.
        struct SubR<'a> {
            sub: hale_model::Subscribe,
            bound: Option<&'a hale_model::BoundSend>,
        }
        let subs_of = |l: usize| -> Vec<SubR> {
            let owned = fns_of.get(&l).cloned().unwrap_or_default();
            let mut out: Vec<SubR> = r
                .subscribes
                .iter()
                .filter(|su| owned.contains(&su.handler.index()))
                .map(|su| SubR { sub: su.clone(), bound: None })
                .collect();
            for (i, b) in bound_here.iter().enumerate() {
                if owner_of.get(&b.send.index()) != Some(&l) {
                    continue;
                }
                let Some(sid) = subject_by_pattern(&b.subject) else { continue };
                out.push(SubR {
                    sub: hale_model::Subscribe {
                        subject: sid,
                        declared_topic: None,
                        payload: hale_model::PayloadContractId(0),
                        handler: b.send,
                        site: u32::MAX - i as u32,
                        key_predicate: KeyPredicate::Any,
                        capacity: hale_model::Capacity::Unbounded,
                        shed: ShedPolicy::None,
                        provenance: hale_model::ProvenanceId(0),
                    },
                    bound: Some(b),
                });
            }
            out
        };
        let mut locus_subjects: BTreeSet<(usize, usize)> = BTreeSet::new();
        let mut upstream: BTreeSet<(usize, usize)> = BTreeSet::new();
        for li in 0..e.loci.len() {
            for sr in subs_of(li) {
                locus_subjects.insert((li, sr.sub.subject.index()));
                for pb in &all_publishes {
                    let delivers = match sr.bound {
                        Some(b) => b.takes(&e.subjects[pb.subject.index()].pattern),
                        None => hale_types::model_query::may_deliver(e, pb, &sr.sub),
                    };
                    if delivers {
                        for owner in owning_loci(pb.function.index()) {
                            upstream.insert((li, owner));
                        }
                    }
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
        // F.69 (LN5): the lower rows, as the derivation reads them.
        let lower = {
            let subjects: Vec<(Vec<String>, bool, bool)> = e.subjects.iter().map(|s| pattern_of(&s.pattern)).collect();
            let topics: Vec<(usize, usize, bool)> = e
                .topics
                .iter()
                .enumerate()
                .map(|(ti, t)| (ti, t.subject.index(), t.key.as_ref().is_some_and(|k| k.on_unmatched == KeyOnUnmatched::Swallow)))
                .collect();
            // The typed call sites, by (owner, call): a site with one
            // callee is a direct call the derivation reads; one with more
            // is a dispatch the compiler resolves otherwise (carried below).
            let mut by_site: BTreeMap<(usize, u32), Vec<usize>> = BTreeMap::new();
            for c in &r.flow_calls {
                if let (EntityRef::Function(o), hale_model::FlowCallee::Function(f)) = (c.owner, &c.callee) {
                    by_site.entry((o.index(), c.call)).or_default().push(f.index());
                }
            }
            let mut call_sites: Vec<(usize, usize)> = Vec::new();
            let mut dispatch_sites = 0usize;
            for ((o, _), mut fs) in by_site {
                fs.sort_unstable();
                fs.dedup();
                if fs.len() == 1 {
                    call_sites.push((o, fs[0]));
                } else {
                    dispatch_sites += 1;
                }
            }
            call_sites.sort_unstable();
            call_sites.dedup();
            // A function declared by a standard-library body the program
            // merged: its sites are interiors the typed walk does not enter.
            // A function declared by a standard-library body the program
            // merged (its declaration a span in the stdlib's own space) or
            // by appended runtime source: the typed walk enters neither,
            // as an owner or as a callee (`dependence.rs`: a member of a
            // standard-library locus is an `Outside` callee).
            let std_fn = |f: usize| -> bool {
                match model.provenance.records.get(e.functions[f].provenance.index()) {
                    Some(hale_model::Provenance::ForeignSpan { .. }) => true,
                    Some(hale_model::Provenance::Source { span, .. }) => {
                        hale_types::rpc_expand::is_appended_stdlib_pos(span.0)
                            || hale_types::rpc_expand::runtime_source_at(span.0).is_some()
                            || hale_types::rpc_expand::is_tcp_serve_appended_pos(span.0)
                    }
                    _ => false,
                }
            };
            let mut direct_pairs: BTreeSet<(usize, usize)> = BTreeSet::new();
            let mut all_pairs: BTreeSet<(usize, usize)> = BTreeSet::new();
            for c in &r.calls {
                all_pairs.insert((c.from.index(), c.to.index()));
                if c.dispatch == hale_model::DispatchKind::Direct {
                    direct_pairs.insert((c.from.index(), c.to.index()));
                }
            }
            let mut carried: Vec<(usize, usize)> = Vec::new();
            let mut carried_dispatch = 0usize;
            let mut carried_stdlib = 0usize;
            for pair in &all_pairs {
                if std_fn(pair.0) || std_fn(pair.1) {
                    carried_stdlib += 1;
                    carried.push(*pair);
                } else if !direct_pairs.contains(pair) {
                    carried_dispatch += 1;
                    carried.push(*pair);
                }
            }
            let sends: Vec<(usize, usize, Option<usize>, bool)> = r
                .publishes
                .iter()
                .map(|pb| (pb.function.index(), pb.subject.index(), pb.declared_topic.map(|t| t.index()), pb.disposition == PublishDisposition::Discard))
                .collect();
            let subs: Vec<(usize, usize, Option<usize>, bool)> = r
                .subscribes
                .iter()
                .map(|su| (su.handler.index(), su.subject.index(), su.declared_topic.map(|t| t.index()), !matches!(su.shed, ShedPolicy::None)))
                .collect();
            let subject_index = |pat: &str| e.subjects.iter().position(|s| s.pattern == pat);
            let bindings: Vec<((Vec<String>, bool, bool), Option<usize>, usize)> = model
                .analyses
                .bound_sends
                .iter()
                .map(|b| (pattern_of(&b.subject), subject_index(&b.subject), b.send.index()))
                .collect();
            let mut absorbed_sends: Vec<(usize, (Vec<String>, bool, bool), Option<usize>)> = Vec::new();
            let mut absorbed_holes: Vec<(usize, Vec<(Vec<String>, bool, bool)>)> = Vec::new();
            for a in &model.analyses.stdlib_absorption {
                for node in &a.nodes {
                    for ev in &node.events {
                        match ev {
                            hale_model::AbsorbedEvent::Publish { subject, declared_topic, .. } => {
                                let wire = match declared_topic {
                                    Some(t) => e.subjects[e.topics[t.index()].subject.index()].pattern.clone(),
                                    None => subject.clone(),
                                };
                                absorbed_sends.push((a.from.index(), pattern_of(&wire), declared_topic.map(|t| t.index())));
                            }
                            hale_model::AbsorbedEvent::PublishHole { patterns } if !patterns.is_empty() => {
                                absorbed_holes.push((a.from.index(), patterns.iter().map(|p| pattern_of(p)).collect()));
                            }
                            _ => {}
                        }
                    }
                }
            }
            absorbed_sends.sort();
            absorbed_sends.dedup();
            absorbed_holes.sort();
            absorbed_holes.dedup();
            let member_of: Vec<(usize, usize)> = r.member_of.iter().map(|mo| (mo.function.index(), mo.locus.index())).collect();
            // F.69 (LN5b): the instances, the tower, the hooks and the
            // supervision edges the semantics runs.
            let instances: Vec<(usize, usize)> = e.locus_instances.iter().enumerate().map(|(i, inst)| (i, inst.decl.index())).collect();
            let mut owns: Vec<(usize, usize)> = r.owns.iter().map(|o| (o.parent.index(), o.child.index())).collect();
            owns.sort_unstable();
            owns.dedup();
            let mut hooks: Vec<(Option<usize>, usize)> = e
                .functions
                .iter()
                .enumerate()
                .filter_map(|(i, f)| match f.kind {
                    hale_model::FunctionKind::Hook => Some((f.owner.map(|l| l.index()), i)),
                    hale_model::FunctionKind::Free if f.name == "main" => Some((None, i)),
                    _ => None,
                })
                .collect();
            hooks.sort_unstable();
            // Each supervision row joins the handler that declares it: by
            // the `on_failure` declaration's provenance (the row's span is
            // the handler's, interned once), else by the handler's name,
            // `Parent::on_failure(<child>,<error>)`. A row no handler of
            // the parent declares is not stated (a sibling's handler never
            // handles another child's failure).
            let mut supervises: Vec<(usize, usize, usize)> = Vec::new();
            for sv in &r.supervises {
                let hale_model::SupervisedRef::Locus(child) = &sv.child else { continue };
                let handlers: Vec<usize> = e
                    .functions
                    .iter()
                    .enumerate()
                    .filter(|(_, f)| f.kind == hale_model::FunctionKind::FailureHandler && f.owner == Some(sv.parent))
                    .map(|(i, _)| i)
                    .collect();
                let by_span: Vec<usize> = handlers.iter().copied().filter(|i| e.functions[*i].provenance == sv.provenance).collect();
                let chosen: Vec<usize> = if !by_span.is_empty() {
                    by_span
                } else {
                    let child_name = &e.loci[child.index()].name;
                    let wanted = format!("{}::on_failure({},{})", e.loci[sv.parent.index()].name, child_name, sv.error_type);
                    handlers.iter().copied().filter(|i| e.functions[*i].name == wanted).collect()
                };
                for h in chosen {
                    supervises.push((sv.parent.index(), child.index(), h));
                }
            }
            supervises.sort_unstable();
            supervises.dedup();
            LowerRows { subjects, topics, call_sites, carried, carried_dispatch, carried_stdlib, dispatch_sites, sends, subs, bindings, absorbed_sends, absorbed_holes, member_of, instances, owns, hooks, supervises }
        };
        Projection {
            lower,
            edges: edges.into_iter().collect(),
            groups,
            group_defs,
            std_groups,
            publishers_at: publishers_at.into_iter().collect(),
            subscribers_at: subscribers_at.into_iter().collect(),
            literal_publishers: literal_publishers.into_iter().collect(),
            literal_subscribers: literal_subscribers.into_iter().collect(),
            registrations,
            opaque_topics,
            routes,
            sealed,
            listens,
            builds,
            locus_builds,
            runs,
            type_names,
            field_names,
            std_types,
            flows: None,
            sys: None,
            temporal: BTreeMap::new(),
            phase_of,
            atoms,
            direct_effects,
            attribution,
            user_classed,
            placements,
            seed_topics,
            fn_publishes,
            enters_interior,
            class_atoms,
            effects,
            deliveries: deliveries.into_iter().collect(),
            walk,
            locus_subjects: locus_subjects.into_iter().collect(),
            upstream: upstream.into_iter().collect(),
            class_atom_names: {
                let mut m: BTreeMap<String, Vec<String>> = BTreeMap::new();
                for c in &e.effect_classes {
                    m.insert(c.name.clone(), hale_types::model_query::effect_class_atoms(e, &c.name).into_iter().collect());
                }
                for b in ["syscall", "ffi", "block", "publish", "time", "entropy", "env", "alloc", "secret_use", "stdio"] {
                    m.entry(b.to_string()).or_insert_with(|| hale_types::model_query::effect_class_atoms(e, b).into_iter().collect());
                }
                m
            },
            topic_subject: e.topics.iter().map(|t| t.subject.index()).collect(),
            topic_name: e.topics.iter().map(|t| t.name.clone()).collect(),
            group_route_subjects,
            fn_display: e.functions.iter().map(|f| f.display.clone()).collect(),
            vertex_display,
            subject_display: e.subjects.iter().map(|s| s.pattern.clone()).collect(),
            locus_display: e.loci.iter().map(|l| l.display.clone()).collect(),
            topic_display: e.topics.iter().map(|t| t.display.clone()).collect(),
            group_display: e.groups.iter().map(|g| g.display.clone()).collect(),
            phase_display: e.phases.iter().map(|p| p.name.clone()).collect(),
            seed_display: e.seeds.iter().map(|s| s.name.clone()).collect(),
            domain_display: e.thread_domains.iter().map(|d| d.name.clone()).collect(),
            instance_display: e.locus_instances.iter().map(|i| i.path.clone()).collect(),
        }
    }

    /// F.69 (LN5): the compiler's own reading of what `HaleCore.derivationOk`
    /// will compare — the relations derived from the lower rows against the
    /// stated ones — so an emission that the kernel will refuse is named
    /// here with the rows that differ. The kernel's verdict is the gate;
    /// this is the report beside it.
    fn derivation_mismatches(&self) -> Vec<String> {
        let lo = &self.lower;
        let text = |p: &(Vec<String>, bool, bool)| -> String {
            if p.1 {
                if p.0.is_empty() { "**".to_string() } else { format!("{}.**", p.0.join(".")) }
            } else {
                p.0.join(".")
            }
        };
        let pat = |s: usize| text(&lo.subjects[s]);
        let topic_of = |declared: Option<usize>, s: usize| declared.or_else(|| lo.topics.iter().find(|t| t.1 == s).map(|t| t.0));
        let takes = |b: &((Vec<String>, bool, bool), Option<usize>, usize), wire: &str| -> bool {
            let bw = text(&b.0);
            bw == wire || (wire.contains('*') && !bw.contains('*') && hale_model::subjects_can_overlap(&bw, wire))
        };
        let mut derived: BTreeSet<(EdgeKind, usize, usize, Option<usize>)> = BTreeSet::new();
        for (o, c) in lo.call_sites.iter().chain(lo.carried.iter()) {
            derived.insert((EdgeKind::Calls, *o, *c, None));
        }
        for s in &lo.sends {
            for q in &lo.subs {
                if hale_model::subjects_can_overlap(&pat(s.1), &pat(q.1)) {
                    derived.insert((EdgeKind::Bus, s.0, q.0, s.2));
                }
            }
        }
        for (f, wire, topic) in &lo.absorbed_sends {
            for q in &lo.subs {
                if hale_model::subjects_can_overlap(&text(wire), &pat(q.1)) {
                    derived.insert((EdgeKind::Bus, *f, q.0, *topic));
                }
            }
        }
        for b in &lo.bindings {
            for s in &lo.sends {
                if takes(b, &pat(s.1)) {
                    derived.insert((EdgeKind::Bus, s.0, b.2, s.2));
                }
            }
            for (f, wire, topic) in &lo.absorbed_sends {
                if takes(b, &text(wire)) {
                    derived.insert((EdgeKind::Bus, *f, b.2, *topic));
                }
            }
        }
        for (f, pats) in &lo.absorbed_holes {
            for pt in pats {
                for q in &lo.subs {
                    if hale_model::subjects_can_overlap(&pat(q.1), &text(pt)) {
                        derived.insert((EdgeKind::Bus, *f, q.0, None));
                    }
                }
                for b in &lo.bindings {
                    if takes(b, &text(pt)) {
                        derived.insert((EdgeKind::Bus, *f, b.2, None));
                    }
                }
            }
        }
        let stated: BTreeSet<(EdgeKind, usize, usize, Option<usize>)> = self.edges.iter().cloned().collect();
        let mut out: Vec<String> = Vec::new();
        let edge_text = |(k, a, b, t): &(EdgeKind, usize, usize, Option<usize>)| {
            format!(
                "{} {} → {}{}",
                match k { EdgeKind::Calls => "call", EdgeKind::Bus => "bus hop" },
                self.fn_display[*a],
                self.fn_display[*b],
                t.map_or(String::new(), |t| format!(" on {}", self.topic_display[t]))
            )
        };
        for x in derived.difference(&stated) {
            out.push(format!("edges: derived from the lower rows but not stated: {}", edge_text(x)));
        }
        for x in stated.difference(&derived) {
            out.push(format!("edges: stated but not derived from the lower rows: {}", edge_text(x)));
        }
        let fn_pub: BTreeSet<(usize, usize)> = lo.sends.iter().filter_map(|s| topic_of(s.2, s.1).map(|t| (s.0, t))).collect();
        let stated_pub: BTreeSet<(usize, usize)> = self.fn_publishes.iter().cloned().collect();
        for (f, tp) in fn_pub.symmetric_difference(&stated_pub) {
            out.push(format!("fnPublishes: {} publishes {} on one side only", self.fn_display[*f], self.topic_display[*tp]));
        }
        let locus_of = |f: usize| lo.member_of.iter().find(|m| m.0 == f).map(|m| m.1);
        let subs_at: BTreeSet<(usize, usize)> = lo.subs.iter().filter_map(|q| Some((q.2?, locus_of(q.0)?))).collect();
        let stated_subs: BTreeSet<(usize, usize)> = self.subscribers_at.iter().cloned().collect();
        for (tp, l) in subs_at.symmetric_difference(&stated_subs) {
            out.push(format!("subscribersAt: {} subscribes {} on one side only", self.locus_display[*l], self.topic_display[*tp]));
        }
        let literals: BTreeSet<_> = lo.subs.iter().filter(|q| q.2.is_none())
            .filter_map(|q| Some((topic_of(None, q.1)?, locus_of(q.0)?))).collect();
        let stated: BTreeSet<_> = self.literal_subscribers.iter().copied().collect();
        for (tp, l) in literals.symmetric_difference(&stated) {
            out.push(format!("literalSubscribers: {} on the wire of {} on one side only", self.locus_display[*l], self.topic_display[*tp]));
        }
        let mut ls: BTreeSet<(usize, usize)> = lo.subs.iter().filter_map(|q| Some((locus_of(q.0)?, q.1))).collect();
        for b in &lo.bindings {
            if let (Some(s), Some(l)) = (b.1, locus_of(b.2)) {
                ls.insert((l, s));
            }
        }
        let stated_ls: BTreeSet<(usize, usize)> = self.locus_subjects.iter().cloned().collect();
        for (l, s) in ls.symmetric_difference(&stated_ls) {
            out.push(format!("locusSubjects: {} subscribes {} on one side only", self.locus_display[*l], self.subject_display[*s]));
        }
        for (ti, s, swallow) in &lo.topics {
            let mut shedding: Vec<usize> = lo.subs.iter().filter(|q| hale_model::subjects_can_overlap(&pat(q.1), &pat(*s)) && q.3).map(|q| q.0).collect();
            shedding.sort_unstable();
            shedding.dedup();
            let mut discarding: Vec<usize> = lo.sends.iter().filter(|sd| sd.1 == *s && sd.3).map(|sd| sd.0).collect();
            discarding.sort_unstable();
            discarding.dedup();
            match self.routes.iter().find(|r| r.0 == *ti) {
                Some(r) if r.1 == *swallow && r.2 == shedding && r.3 == discarding => {}
                _ => out.push(format!("routes: the route of {} differs from its derivation", self.topic_display[*ti])),
            }
        }
        out
    }

    /// `model_query::effect_class_atoms`'s folding by name, for the classes
    /// a `causes:` declaration admits.
    fn class_atoms_full(&self, name: &str) -> Vec<String> {
        self.class_atom_names.get(name).cloned().unwrap_or_else(|| vec![name.to_string()])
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
        self.direct_effects.iter().any(|(ff, own)| *ff == f && own.iter().any(|a| atoms.contains(a)))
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
        for (t, l) in self.publishers_at.iter().chain(&self.subscribers_at)
            .chain(&self.literal_publishers).chain(&self.literal_subscribers) {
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
    /// The edges a reachability slice keeps: every edge whose source is a
    /// root or in the closure (`HaleCore.EdgeSlice` with that `keep`).
    fn edge_slice(&self, keep: &[usize]) -> Vec<(EdgeKind, usize, usize, Option<usize>)> {
        self.edges.iter().filter(|(_, a, _, _)| keep.contains(a)).cloned().collect()
    }
    /// The closure of one or more steps from the roots over an adjacency.
    fn closure_over(roots: &[usize], succ: &dyn Fn(usize) -> Vec<usize>) -> Vec<usize> {
        let mut closure: BTreeSet<usize> = BTreeSet::new();
        let mut queue: VecDeque<usize> = VecDeque::new();
        for a in roots {
            for b in succ(*a) {
                if closure.insert(b) {
                    queue.push_back(b);
                }
            }
        }
        while let Some(a) = queue.pop_front() {
            for b in succ(a) {
                if closure.insert(b) {
                    queue.push_back(b);
                }
            }
        }
        closure.into_iter().collect()
    }
    /// `HaleCore.wOf`, `contrib`, `ownOf`: the site-count equations, as the
    /// kernel evaluates them, so the fold is checked here as Lean will.
    fn contrib(w: &BTreeMap<usize, u64>, events: &[WalkEv]) -> u64 {
        let w_of = |t: usize| w.get(&t).copied().unwrap_or(0);
        let mut total: u64 = 0;
        let mut groups: Vec<usize> = Vec::new();
        for ev in events {
            match ev {
                WalkEv::Call { to, group: None, .. } => total += w_of(*to),
                WalkEv::Publish { takers, .. } => total += takers.iter().map(|t| w_of(*t)).sum::<u64>(),
                WalkEv::Call { group: Some(g), .. } => {
                    if !groups.contains(g) {
                        groups.push(*g);
                    }
                }
                WalkEv::Hole => {}
            }
        }
        for g in groups {
            let best = events
                .iter()
                .filter_map(|ev| match ev {
                    WalkEv::Call { to, group: Some(gg), .. } if *gg == g => Some(w_of(*to)),
                    _ => None,
                })
                .fold(0, u64::max);
            total += best;
        }
        total
    }
    fn own_of(atoms: &[usize], row: &WalkVertexR) -> u64 {
        if row.atoms.iter().any(|a| atoms.contains(a)) { 1 } else { 0 }
    }
    fn vertex(&self, v: usize) -> Option<&WalkVertexR> {
        self.walk.iter().find(|r| r.v == v)
    }
    /// The weight table of a `bound` claim: `judge_bound`'s `site_count`
    /// over the walked graph (a back edge counts nothing; a head that then
    /// carries a site is unbounded), then held to `HaleCore.foldOk`.
    fn fold(&self, atoms: &[usize], roots: &[usize]) -> Result<Vec<(usize, u64)>, String> {
        fn count(
            p: &Projection,
            atoms: &[usize],
            v: usize,
            stack: &mut Vec<usize>,
            recursed: &mut BTreeSet<usize>,
            memo: &mut BTreeMap<usize, u64>,
        ) -> Result<u64, String> {
            if let Some(w) = memo.get(&v) {
                return Ok(*w);
            }
            if stack.contains(&v) {
                recursed.insert(v);
                return Ok(0);
            }
            let Some(row) = p.vertex(v) else { return Err(format!("vertex {} has no row in the walked graph", v)) };
            let own = Projection::own_of(atoms, row);
            stack.push(v);
            let mut total: u64 = 0;
            let mut group_best: BTreeMap<usize, u64> = BTreeMap::new();
            for ev in &row.events {
                match ev {
                    WalkEv::Hole => {
                        stack.pop();
                        return Err(format!("`{}` has a call or publish the walk cannot follow; the judgment counts it unbounded", p.vertex_display[v]));
                    }
                    WalkEv::Call { to, in_loop, group } => {
                        let w = count(p, atoms, *to, stack, recursed, memo)?;
                        if *in_loop && w > 0 {
                            stack.pop();
                            return Err(format!("a carrier is reached from inside a loop in `{}`", p.vertex_display[v]));
                        }
                        match group {
                            Some(g) => {
                                let eb = group_best.entry(*g).or_insert(0);
                                *eb = (*eb).max(w);
                            }
                            None => total = total.saturating_add(w),
                        }
                    }
                    WalkEv::Publish { takers, in_loop } => {
                        for t in takers {
                            let w = count(p, atoms, *t, stack, recursed, memo)?;
                            if *in_loop && w > 0 {
                                stack.pop();
                                return Err(format!("a carrier is reached from inside a loop in `{}`", p.vertex_display[v]));
                            }
                            total = total.saturating_add(w);
                        }
                    }
                }
            }
            for w in group_best.into_values() {
                total = total.saturating_add(w);
            }
            stack.pop();
            let was_recursed = recursed.remove(&v);
            if was_recursed && own.saturating_add(total) > 0 {
                return Err(format!("`{}` is reachable from itself carrying a site", p.vertex_display[v]));
            }
            memo.insert(v, own + total);
            Ok(own + total)
        }
        let mut memo: BTreeMap<usize, u64> = BTreeMap::new();
        for root in roots {
            let mut stack = Vec::new();
            let mut recursed = BTreeSet::new();
            count(self, atoms, *root, &mut stack, &mut recursed, &mut memo)?;
        }
        // Held to the equations as `foldOk` states them.
        for (v, w) in &memo {
            let Some(row) = self.vertex(*v) else { return Err(format!("vertex {} has no row", v)) };
            for ev in &row.events {
                let (targets, in_loop): (Vec<usize>, bool) = match ev {
                    WalkEv::Hole => return Err(format!("`{}` holds a hole", self.vertex_display[*v])),
                    WalkEv::Call { to, in_loop, .. } => (vec![*to], *in_loop),
                    WalkEv::Publish { takers, in_loop } => (takers.clone(), *in_loop),
                };
                for t in &targets {
                    if !memo.contains_key(t) {
                        return Err(format!("the table lacks `{}`", self.vertex_display[*t]));
                    }
                    if in_loop && memo[t] > 0 {
                        return Err(format!("a loop-nested successor of `{}` weighs more than nothing", self.vertex_display[*v]));
                    }
                }
            }
            if *w != Projection::own_of(atoms, row) + Projection::contrib(&memo, &row.events) {
                return Err(format!("the weight of `{}` does not solve its equation", self.vertex_display[*v]));
            }
        }
        Ok(memo.into_iter().collect())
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

mod artifact;
pub(crate) mod publication;

/// What the native rendering reader is applied to, from a linked file:
/// the audit of an imported package finds it again there.
pub(crate) fn render_inputs(
    target: hale_types::target::TargetSpec,
    bytes: &[u8],
) -> Result<crate::verbs::lean_evidence::sampling::RenderInputs, String> {
    artifact::render_inputs(target, bytes)
}

/// Whether a Wasm32 module's `main` keeps a binary64 local: its
/// cells are then read in binary64.
pub(crate) fn float_main(module: &[u8]) -> bool {
    artifact::float_main(module)
}

/// The same for a sampled command with workers.
pub(crate) fn crew_inputs(
    target: hale_types::target::TargetSpec,
    bytes: &[u8],
    row: &serde_json::Value,
) -> Result<
    (
        Vec<crate::verbs::lean_evidence::sampling::CrewInput>,
        serde_json::Value,
    ),
    String,
> {
    artifact::crew_inputs(target, bytes, row)
}
mod expanded;
mod delivery;
mod idempotency;
mod inferred;
mod names;
mod replay;
mod slice_replay;
pub(crate) use replay::{expr as word_expression, condition as claim_expression};

/// Rows per emitted table definition, also used to join checks in table order.
const CHUNK: usize = 256;

// A table as a chain of chunk definitions; the expression that names it.
fn chunked(m: &mut String, name: &str, ty: &str, rows: &[String]) -> String {
    if rows.is_empty() {
        return "[]".to_string();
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
    parts.join(" ++ ")
}

// A small table can still contain thousands of members in one row.
// Keep short rows verbatim. For long lists split the indices themselves
// into definitions, preserving their order and the outer row number.
fn group_members(out: &mut String, name: &str, ty: &str, ids: &[usize]) -> String {
    if ids.len() <= CHUNK {
        return lean_list(ids);
    }
    let rows = ids.iter().map(|id| format!("{id},")).collect::<Vec<_>>();
    chunked(out, name, ty, &rows)
}

enum Proof {
    Graph { claim:String, cert:String },
    Terms { statement:String, proof:String },
}

/// One law, with the certificate or terms for its checker.
struct Theorem {
    ordinal: u32,
    name: String,
    proof: Proof,
    slice: Slice,
    /// (source path, byte start, byte end) of the law row
    provenance: Option<(String, u32, u32)>,
    /// F.69 (LN5b): a `forbid reaches` over a group or effect destination — its
    /// operands and its closure's size, for its reading over the
    /// executions (`c_<ordinal>_runs`).
    runs: Option<RunsOperands>,
}

/// The operands of a `forbid reaches` theorem's reading over the executions.
enum Destination {
    Group(usize),
    Effects { class: String, atoms: Vec<usize> },
}

struct RunsOperands {
    s: usize,
    d: Destination,
    via: (bool, bool),
    avoid: Vec<usize>,
    during: Option<usize>,
    closure: usize,
}

/// A certified row the projection does not carry, named in the manifest.
struct NotEmitted {
    ordinal: u32,
    name: String,
    verdict: &'static str,
    reason: String,
}

/// A Lean string literal.
pub(crate) fn lean_string(s: &str) -> String {
    let mut out = String::from("\"");
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// A lowered claim: the operands the package states, by index, with the
/// certificate and the slice of the model its theorem is proved over.
/// `lean` renders the `Claim` and `Cert` the package writes; `spelled`
/// renders the Hale law those same indices name, through the projection's
/// display tables, for the round-trip against the law row's stated form.
/// An index no table entry resolves is `None`, and the row is not emitted.
enum Lowered {
    ForbidReaches { s: usize, d: usize, via: (bool, bool), avoid: Vec<usize>, avoiding: Option<usize>, during: Option<usize>, closure: Vec<usize>, slice: Slice },
    ForbidReachesEffects { s: usize, class: String, atoms: Vec<usize>, via: (bool, bool), avoid: Vec<usize>, avoiding: Option<usize>, during: Option<usize>, closure: Vec<usize>, slice: Slice },
    OnlyEdges { s: usize, d: usize, grants: Vec<(bool, Option<usize>)>, slice: Slice },
    RequireEndpoint { publishers: bool, g: usize, t: usize, witness: usize, whole: Slice },
    Count { publishers: bool, t: usize, cmp: CountCmpIr, n: u64, rows: Vec<usize>, whole: Slice },
    CoverKeys { t: usize, lo: i64, hi: i64, g: usize, whole: Slice },
    NoSilentLoss { t: usize, whole: Slice },
    NoSilentLossGroup { g: usize, whole: Slice },
    RequireSealed { g: usize, whole: Slice },
    RequireListens { g: usize, class: hale_model::ListenClass, whole: Slice },
    /// F.69 (GH #2224): the closure holds the roots and everything the
    /// construction walk reaches from them.
    ForbidBuilds { g: usize, ty: usize, fields: Vec<usize>, closure: Vec<usize>, whole: Slice },
    /// F.69 (GH #2226): the summary relation, the closed sets of the inputs
    /// it leaves out, and the values the sources reach up and down.
    ForbidFlows {
        ty: usize,
        field: Option<usize>,
        g: usize,
        mods: Vec<Vec<String>>,
        sum: Vec<(usize, usize)>,
        left: Vec<(usize, usize, Vec<usize>)>,
        up: Vec<usize>,
        down: Vec<usize>,
        whole: Slice,
    },
    RequireAttributed { class: String, atom: usize, whole: Slice },
    SeparateDomains { a: usize, b: usize, whole: Slice },
    CoverSeed { seed: usize, g: usize, witnesses: Vec<(usize, usize)>, whole: Slice },
    Bound { g: usize, class: String, atoms: Vec<usize>, limit: u64, table: Vec<(usize, u64)>, slice: Slice },
    Causes { root: usize, classes: Vec<String>, allowed: Vec<usize>, closure: Vec<usize>, slice: Slice },
    /// `entries`: each selector as written, with the subject ids it resolved to.
    Depends { l: usize, entries: Vec<(String, Vec<usize>)>, declared: Vec<usize>, reached: Vec<usize>, slice: Slice },
    /// F.69 (LN4): a temporal law — the claim and the certificate over the
    /// stated system, and the law it was lowered from, which spells it.
    Temporal { claim: String, cert: String, law: Box<hale_model::ClaimRow>, whole: Slice },
}

impl Lowered {
    /// The slice the theorem is proved over, to take.
    fn slice_mut(&mut self) -> &mut Slice {
        match self {
            Lowered::ForbidReaches { slice, .. }
            | Lowered::ForbidReachesEffects { slice, .. }
            | Lowered::OnlyEdges { slice, .. }
            | Lowered::Bound { slice, .. }
            | Lowered::Causes { slice, .. }
            | Lowered::Depends { slice, .. } => slice,
            Lowered::RequireEndpoint { whole, .. }
            | Lowered::Count { whole, .. }
            | Lowered::CoverKeys { whole, .. }
            | Lowered::NoSilentLoss { whole, .. }
            | Lowered::NoSilentLossGroup { whole, .. }
            | Lowered::RequireSealed { whole, .. }
            | Lowered::RequireListens { whole, .. }
            | Lowered::ForbidBuilds { whole, .. }
            | Lowered::ForbidFlows { whole, .. }
            | Lowered::RequireAttributed { whole, .. }
            | Lowered::SeparateDomains { whole, .. }
            | Lowered::CoverSeed { whole, .. }
            | Lowered::Temporal { whole, .. } => whole,
        }
    }

    /// The `Claim` and `Cert` the package states.
    fn lean(&self, closure_cert: impl FnOnce(&[usize]) -> String) -> (String, String) {
        let cmp_text = |c: &CountCmpIr| match c {
            CountCmpIr::Eq => ".eq",
            CountCmpIr::Le => ".le",
            CountCmpIr::Ge => ".ge",
        };
        match self {
            Lowered::ForbidReaches { s, d, via, avoid, during, closure, .. } => (
                format!(".forbidReaches {} {} ⟨{}, {}⟩ {} {}", s, d, via.0, via.1, lean_list(avoid), opt(*during)),
                closure_cert(closure),
            ),
            Lowered::ForbidReachesEffects { s, atoms, via, avoid, during, closure, .. } => (
                format!(".forbidReachesEffects {} {} ⟨{}, {}⟩ {} {}", s, lean_list(atoms), via.0, via.1, lean_list(avoid), opt(*during)),
                closure_cert(closure),
            ),
            Lowered::OnlyEdges { s, d, grants, .. } => {
                let mut ts: Vec<Option<usize>> = grants.iter().map(|(_, t)| *t).collect();
                ts.sort_unstable();
                ts.dedup();
                let rendered: Vec<String> = ts.iter().map(|t| format!("⟨.bus, {}⟩", opt(*t))).collect();
                (format!(".onlyEdges {} {} {}", s, d, lean_list(&rendered)), ".none".to_string())
            }
            Lowered::RequireEndpoint { publishers, g, t, witness, .. } => (format!(".requireEndpoint {} {} {}", publishers, g, t), format!(".witness {}", witness)),
            Lowered::Count { publishers, t, cmp, n, rows, .. } => (format!(".count {} {} {} {}", publishers, t, cmp_text(cmp), n), format!(".rows {}", lean_list(rows))),
            Lowered::CoverKeys { t, lo, hi, g, .. } => (format!(".coverKeys {} {} {} {}", t, lo, hi, g), ".none".to_string()),
            Lowered::NoSilentLoss { t, .. } => (format!(".noSilentLoss {}", t), ".none".to_string()),
            Lowered::NoSilentLossGroup { g, .. } => (format!(".noSilentLossGroup {}", g), ".none".to_string()),
            Lowered::RequireSealed { g, .. } => (format!(".requireSealed {}", g), ".none".to_string()),
            Lowered::RequireListens { g, class, .. } => (format!(".requireListens {} .{}", g, class.as_str()), ".none".to_string()),
            Lowered::ForbidBuilds {
                g,
                ty,
                fields,
                closure,
                ..
            } => (
                format!(".forbidBuilds {} {} {}", g, ty, lean_list(fields)),
                closure_cert(closure),
            ),
            Lowered::ForbidFlows { ty, field, g, mods, sum, left, up, down, .. } => {
                let mods: Vec<String> = mods.iter().map(|m| lean_list(&m.iter().map(|x| lean_string(x)).collect::<Vec<_>>())).collect();
                let sum: Vec<String> = sum.iter().map(|(f, i)| format!("({}, {})", f, i)).collect();
                let left: Vec<String> = left.iter().map(|(f, i, set)| format!("({}, {}, {})", f, i, lean_list(set))).collect();
                (
                    format!(".forbidFlows {} {} {} {}", ty, opt(*field), g, lean_list(&mods)),
                    format!(".flows {} {} {} {}", lean_list(&sum), lean_list(&left), lean_list(up), lean_list(down)),
                )
            }
            Lowered::RequireAttributed { atom, .. } => (format!(".requireAttributed {}", atom), ".none".to_string()),
            Lowered::Temporal { claim, cert, .. } => (claim.clone(), cert.clone()),
            Lowered::SeparateDomains { a, b, .. } => (format!(".separateDomains {} {}", a, b), ".none".to_string()),
            Lowered::CoverSeed { seed, g, witnesses, .. } => {
                let rendered: Vec<String> = witnesses.iter().map(|(t, l)| format!("({}, {})", t, l)).collect();
                (format!(".coverSeed {} {}", seed, g), format!(".coverWitness {}", lean_list(&rendered)))
            }
            Lowered::Bound { g, atoms, limit, table, .. } => {
                let rendered: Vec<String> = table.iter().map(|(v, w)| format!("({}, {})", v, w)).collect();
                (format!(".bound {} {} {}", g, lean_list(atoms), limit), format!(".fold {}", lean_list(&rendered)))
            }
            Lowered::Causes {
                root,
                allowed,
                closure,
                ..
            } => (
                format!(".causes {} {}", root, lean_list(allowed)),
                closure_cert(closure),
            ),
            Lowered::Depends { l, declared, reached, .. } => (format!(".depends {} {}", l, lean_list(declared)), format!(".loci {}", lean_list(reached))),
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
        // A class stated as atoms: the stated atoms must be exactly the
        // class's expansion, every one an entry of the atom table.
        let class_is = |class: &str, atoms: &[usize]| -> Option<()> {
            let expansion = p.class_atoms.get(class)?;
            if expansion != atoms || atoms.iter().any(|a| *a >= p.atoms.len()) {
                return None;
            }
            Some(())
        };
        Some(match self {
            // F.69 (LN4): the law the facts were lowered from spells it;
            // the facts themselves are over the counters MANIFEST.json's
            // `counters` names.
            Lowered::Temporal { law, .. } => law.claims_form()?,
            Lowered::ForbidReaches { s, d, via, avoiding, during, .. } => {
                let av = match avoiding {
                    Some(g) => Some(group(*g)?),
                    None => None,
                };
                form::forbid_reaches(group(*s)?, group(*d)?, via.0, via.1, phase(*during)?, av)
            }
            Lowered::ForbidReachesEffects { s, class, atoms, via, avoiding, during, .. } => {
                class_is(class, atoms)?;
                let av = match avoiding {
                    Some(g) => Some(group(*g)?),
                    None => None,
                };
                form::forbid_reaches(group(*s)?, &form::effect_carriers(class), via.0, via.1, phase(*during)?, av)
            }
            Lowered::OnlyEdges { s, d, grants, .. } => {
                let mut gs: Vec<(bool, &str)> = Vec::new();
                for (publish, t) in grants {
                    gs.push((*publish, topic((*t)?)?));
                }
                form::only_edges(group(*s)?, group(*d)?, gs)
            }
            Lowered::RequireEndpoint { publishers, g, t, .. } => form::require_endpoint(*publishers, group(*g)?, topic(*t)?),
            Lowered::Count { publishers, t, cmp, n, .. } => form::count(*publishers, topic(*t)?, *cmp, *n),
            Lowered::CoverKeys { t, lo, hi, g, .. } => form::route_coverage(topic(*t)?, Some((*lo, *hi)), group(*g)?),
            Lowered::NoSilentLoss { t, .. } => form::require_no_silent_loss_topic(topic(*t)?),
            Lowered::NoSilentLossGroup { g, .. } => form::require_no_silent_loss_group(group(*g)?),
            Lowered::RequireSealed { g, .. } => form::require_sealed(group(*g)?),
            Lowered::RequireListens { g, class, .. } => form::require_listens(group(*g)?, class.as_str()),
            Lowered::ForbidBuilds { g, ty, fields, .. } => {
                let names: Vec<String> = fields.iter().map(|f| p.field_names.get(*f).cloned()).collect::<Option<Vec<_>>>()?;
                form::forbid_builds(group(*g)?, &p.type_names.get(*ty)?.1, &names)
            }
            Lowered::ForbidFlows { ty, field, g, mods, .. } => {
                // The modules the claim states are the sink group's own.
                let held = p.flows.as_ref()?.group_mods.get(g).cloned().unwrap_or_default();
                if held != *mods {
                    return None;
                }
                let field = match field {
                    Some(f) => Some(p.field_names.get(*f)?.as_str()),
                    None => None,
                };
                form::forbid_flows(&p.type_names.get(*ty)?.1, field, group(*g)?)
            }
            Lowered::RequireAttributed { class, atom, .. } => {
                if p.atoms.get(*atom)? != class {
                    return None;
                }
                form::require_attributed(class)
            }
            Lowered::SeparateDomains { a, b, .. } => form::require_separate_domains(group(*a)?, group(*b)?),
            Lowered::CoverSeed { seed, g, .. } => form::cover(p.seed_display.get(*seed)?, group(*g)?),
            Lowered::Bound { g, class, atoms, limit, .. } => {
                class_is(class, atoms)?;
                form::bound(class, *limit, group(*g)?)
            }
            Lowered::Causes { root, classes, allowed, .. } => {
                // The allowed atoms are the classes' expansions (a declared
                // `syscall` admitting `stdio`), every one in the table.
                let mut names: BTreeSet<String> = BTreeSet::new();
                for c in classes {
                    names.extend(p.class_atoms_full(c));
                }
                if names.contains("syscall") {
                    names.insert("stdio".to_string());
                }
                let mut expected: Vec<usize> = names.iter().filter_map(|n| p.atoms.iter().position(|a| a == n)).collect();
                expected.sort_unstable();
                let mut stated = allowed.clone();
                stated.sort_unstable();
                if expected != stated || stated.iter().any(|a| *a >= p.atoms.len()) {
                    return None;
                }
                form::causes(classes.iter().map(String::as_str), p.fn_display.get(*root)?)
            }
            Lowered::Depends { l, entries, declared, .. } => {
                spell_depends(entries, declared, &p.topic_subject, &p.topic_name, &p.subject_display, p.locus_display.get(*l)?)?
            }
        })
    }
}

/// The Hale law a `depends` row's stated subject ids spell. Each entry's
/// written selector is resolved again by the lowering's one rule
/// (`hale_model::bus_ref_matches`, the one definition `effects::topic_ref_matches` delegates to: exact name first, trailing name second,
/// over the topics' canonical names and the subjects' wires) and must
/// yield exactly the ids the entry states; the stated set must be exactly
/// their union. A stated id that is not what the entry resolves to cannot
/// borrow the entry's name, and an imported seed's unqualified selector
/// resolves as it does in the law.
fn spell_depends(
    entries: &[(String, Vec<usize>)],
    declared: &[usize],
    topic_subject: &[usize],
    topic_name: &[String],
    subject_pattern: &[String],
    locus: &str,
) -> Option<String> {
    let mut union: Vec<usize> = entries.iter().flat_map(|(_, ids)| ids.iter().copied()).collect();
    union.sort_unstable();
    union.dedup();
    let mut stated: Vec<usize> = declared.to_vec();
    stated.sort_unstable();
    stated.dedup();
    if union != stated {
        return None;
    }
    for (name, ids) in entries {
        let mut expected: Vec<usize> = topic_name
            .iter()
            .enumerate()
            .filter(|(_, n)| hale_model::bus_ref_matches(name, n))
            .map(|(t, _)| topic_subject[t])
            .collect();
        expected.extend(subject_pattern.iter().enumerate().filter(|(_, w)| hale_model::bus_ref_matches(name, w)).map(|(sb, _)| sb));
        expected.sort_unstable();
        expected.dedup();
        let mut have = ids.clone();
        have.sort_unstable();
        have.dedup();
        if expected.is_empty() || expected != have {
            return None;
        }
    }
    Some(hale_model::claim_form::depends(entries.iter().map(|(n, _)| n.as_str()), locus))
}

const KEEP_REACH: &str = "edges whose source is a root or in the closure";
const KEEP_SRC: &str = "edges whose source is in the source group";
const KEEP_WALK: &str = "walked vertices the weight table names";
const KEEP_UP: &str = "upstream rows of the loci the closure names";

/// Lower one certified law row to the operands its theorem states, its
/// certificate and its slice, checking the certificate here as HaleCore's
/// `check` will.
fn lower(p: &Projection, row: &hale_model::ClaimRow) -> Result<Lowered, String> {
    // `judge_bound` scopes a clause's walk to its main's world: the adapter
    // bindings of the main that owns the claim (`clause_main`), and the
    // functions a dispatch in an imported world never reaches
    // (`outside_world`). The projection states one walk, the closing
    // program's; a `bound` an imported main's constitution or claims block
    // owns would be checked against the wrong bindings, so it is not stated.
    if matches!(row.law, ClaimIr::Bound { .. })
        && matches!(row.origin, hale_model::ClaimOrigin::Main | hale_model::ClaimOrigin::Constitution { .. })
        && row.name.contains("::")
    {
        return Err(format!(
            "`{}` is a bound of an imported main's world; the projection's walked graph carries the closing program's adapter bindings, not that main's",
            row.name
        ));
    }
    // A `forbid flows` law an imported main owns is judged in that main's
    // world (`outside_world`); the projection states the closing program's
    // graphs whole, sources outside that world included.
    if matches!(row.law, ClaimIr::ForbidFlows { .. })
        && matches!(row.origin, hale_model::ClaimOrigin::Main | hale_model::ClaimOrigin::Constitution { .. })
        && row.name.contains("::")
    {
        return Err(format!(
            "`{}` is a flow law of an imported main's world; the projection states the closing program's data dependences whole",
            row.name
        ));
    }
    // F.69 (LN4): a temporal law's claim and certificate were computed with
    // the system the package states.
    if matches!(row.law, ClaimIr::Temporal { .. }) {
        return match p.temporal.get(&row.ordinal) {
            Some(Ok((claim, cert))) => {
                Ok(Lowered::Temporal { claim: claim.clone(), cert: cert.clone(), law: Box::new(row.clone()), whole: Slice::Whole })
            }
            Some(Err(why)) => Err(why.clone()),
            None => Err("the projection computed no proof for this temporal law".to_string()),
        };
    }
    lower_law(p, &row.law)
}

/// F.69 (LN4): the Lean spelling of a linear fact, `⟨[(v, c), …], k⟩`.
fn lean_lin(l: &hale_types::sys::Lin) -> String {
    let terms: Vec<String> = l.terms.iter().map(|(v, c)| format!("({}, {})", v, c)).collect();
    format!("⟨{}, {}⟩", lean_list(&terms), l.konst)
}

/// F.69 (LN4): a linear certificate, `⟨κ, [λ, …]⟩`.
fn lean_fcert(c: &hale_types::farkas::Cert) -> String {
    format!("⟨{}, {}⟩", c.kappa, lean_list(&c.lambdas))
}

/// F.69 (LN4): the claim and certificate of a temporal law proved over
/// `sys`, or why there is none (the judgment certified it, so a failure
/// here is a disagreement the manifest names).
fn lower_temporal(model: &ApplicationModel, sys: &hale_types::sys::Sys, form: &hale_model::TemporalIr, invariant: &Option<Vec<hale_model::TAtomIr>>) -> Result<(String, String), String> {
    use hale_types::temporal::{prove, Outcome, Tail};
    if let Some(why) = hale_model::claim_ir::temporal_counts(form, invariant).into_iter().find_map(|c| hale_types::temporal::count_problem(model, c)) {
        return Err(why);
    }
    let proof = match prove(model, sys, form, invariant) {
        Outcome::Proved(p) => p,
        Outcome::Broken(why) => return Err(format!("the projection's system breaks the claim: {}", why)),
        Outcome::Unproved { reason, .. } => return Err(format!("the projection's system does not prove the claim: {}", reason)),
    };
    let lins = |xs: &[hale_types::sys::Lin]| lean_list(&xs.iter().map(lean_lin).collect::<Vec<_>>());
    let certs = |xs: &[hale_types::farkas::Cert]| lean_list(&xs.iter().map(lean_fcert).collect::<Vec<_>>());
    let steps: Vec<String> = proof.steps.iter().map(|cs| certs(cs)).collect();
    let inv = format!("⟨{}, {}⟩", lins(&proof.inv), lean_list(&steps));
    Ok(match &proof.tail {
        Tail::Always { facts, certs: cs } => (format!(".always {}", lins(facts)), format!(".always {} {}", inv, certs(cs))),
        Tail::Before { e1, e2, cert } => (format!(".before {} {}", lean_lin(e1), lean_lin(e2)), format!(".before {} {}", inv, lean_fcert(cert))),
        Tail::Apart { a, b, certs: cs } => (format!(".apart {} {}", lean_list(a), lean_list(b)), format!(".apart {} {}", inv, certs(cs))),
        Tail::Eventually { facts, fair, born, cert } => {
            let opt_cert = |c: &Option<hale_types::farkas::Cert>| c.as_ref().map_or_else(|| "none".to_string(), |c| format!("some {}", lean_fcert(c)));
            let keep: Vec<String> = cert.keep.iter().map(|cs| certs(cs)).collect();
            let mono: Vec<String> = cert.mono.iter().map(opt_cert).collect();
            let help: Vec<String> = cert
                .help
                .iter()
                .map(|(h, gc, kc)| format!("({}, {}, {})", h, certs(gc), lean_list(&kc.iter().map(|cs| certs(cs)).collect::<Vec<_>>())))
                .collect();
            (
                format!(".eventually {} {} {}", lins(facts), lean_list(fair), lins(born)),
                format!(
                    ".eventually ⟨{}, {}, {}, {}, {}, {}⟩",
                    lean_lin(&cert.ranking),
                    inv,
                    lean_list(&keep),
                    lean_fcert(&cert.vnn),
                    lean_list(&mono),
                    lean_list(&help)
                ),
            )
        }
        Tail::Conserves { count, steps: g, certs: cs } => {
            let opt: Vec<String> = cs.iter().map(|c| c.as_ref().map_or_else(|| "none".to_string(), |c| format!("some {}", lean_fcert(c)))).collect();
            (format!(".conserves {} {}", lean_lin(count), lean_list(g)), format!(".conserves {} {}", inv, lean_list(&opt)))
        }
    })
}

fn lower_law(p: &Projection, law: &ClaimIr) -> Result<Lowered, String> {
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
            // HaleCore.Model.reachRoots: mask before testing or traversing.
            let mut roots = p.roots(s, during);
            roots.retain(|a| !avoid.contains(a));
            // Keep the positive closure separate from the zero-step roots.
            let closure = p.closure(*via_calls, *via_bus, &avoid, &roots);
            let mut keep: Vec<usize> = roots.clone();
            keep.extend(closure.iter().copied());
            match dst {
                SetIr::Group(d) => {
                    let d = group(d)?;
                    if let Some(hit) = roots.iter().chain(&closure).find(|b| p.group_fns(d).contains(b)) {
                        return Err(format!(
                            "the projection reaches `{}` from `{}`, which the judgment did not",
                            p.fn_display[*hit], p.group_display[s]
                        ));
                    }
                    Ok(Lowered::ForbidReaches { s, d, via: (*via_calls, *via_bus), avoid, avoiding: avoiding_g, during, closure, slice: Slice::Edges(p.edge_slice(&keep), KEEP_REACH) })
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
                    if let Some(hit) = roots.iter().chain(&closure).find(|b| p.carries_any(**b, &atoms)) {
                        return Err(format!(
                            "the projection reaches `{}`, which carries `{}`, from `{}`; the judgment did not",
                            p.fn_display[*hit], c.name, p.group_display[s]
                        ));
                    }
                    Ok(Lowered::ForbidReachesEffects { s, class: c.name.clone(), atoms, via: (*via_calls, *via_bus), avoid, avoiding: avoiding_g, during, closure, slice: Slice::Edges(p.edge_slice(&keep), KEEP_REACH) })
                }
            }
        }
        ClaimIr::RequireSealed { group: g } => {
            let g = group(g)?;
            if let Some(l) = p.group_loci(g).iter().find(|l| !p.sealed.contains(l)) {
                return Err(format!("the projection finds `{}` unsealed in `{}`, which the judgment did not", p.locus_display[*l], p.group_display[g]));
            }
            Ok(Lowered::RequireSealed { g, whole: Slice::Whole })
        }
        ClaimIr::RequireListens { group: g, class } => {
            let g = group(g)?;
            let fns = p.group_fns(g);
            let loci = p.group_loci(g);
            if let Some((is_fn, owner, _)) = p.listens.iter().find(|(is_fn, owner, loopback)| {
                !loopback && if *is_fn { fns.contains(owner) } else { loci.contains(owner) }
            }) {
                let who = if *is_fn { &p.fn_display[*owner] } else { &p.locus_display[*owner] };
                return Err(format!("the projection finds a listener of `{}` in `{}` outside the class, which the judgment did not", who, p.group_display[g]));
            }
            Ok(Lowered::RequireListens { g, class: *class, whole: Slice::Whole })
        }
        // F.69 (GH #2224): the closure is the roots and everything the
        // construction walk reaches — callees, and the hooks of every locus
        // a reached body builds — and every row it owns, every built locus's
        // and every root locus's, is clean as `HaleCore.BuildRow.clean`
        // reads it; a dirty row is the judgment's to have refused.
        ClaimIr::ForbidBuilds { group: g, ty, fields } => {
            let g = group(g)?;
            let Some(ty_ix) = p.type_names.binary_search_by(|(n, _)| n.as_str().cmp(&ty.name.raw)).ok() else {
                return Err(format!("type `{}` has no entry in the type table: nothing builds it", ty.name.display));
            };
            let Some(field_ix) = fields.iter().map(|f| p.field_names.binary_search(f).ok()).collect::<Option<Vec<usize>>>() else {
                return Err(format!("a field of `{}` has no entry in the field table", ty.name.display));
            };
            // `HaleCore.Model.runTargets`: what evaluating an owner runs.
            let run_targets = |is_fn: bool, o: usize| -> Vec<usize> {
                let mut out: Vec<usize> = p.runs.iter().filter(|(rf, rs, _, _)| *rf == is_fn && *rs == o).map(|(_, _, f, _)| *f).collect();
                for (bf, bs, l, supplied) in &p.locus_builds {
                    if *bf == is_fn && *bs == o {
                        out.extend(
                            p.runs
                                .iter()
                                .filter(|(rf, rs, _, param)| !*rf && rs == l && !param.is_some_and(|q| supplied.contains(&q)))
                                .map(|(_, _, f, _)| *f),
                        );
                    }
                }
                out
            };
            // `HaleCore.Model.buildRoots`.
            let mut roots = p.group_fns(g).to_vec();
            for l in p.group_loci(g) {
                roots.extend(run_targets(false, *l));
            }
            let succ = |a: usize| -> Vec<usize> {
                let mut out: Vec<usize> = p.edges.iter().filter(|(k, s, _, _)| *k == EdgeKind::Calls && *s == a).map(|(_, _, d, _)| *d).collect();
                out.extend(run_targets(true, a));
                out
            };
            let mut closure: Vec<usize> = roots.clone();
            closure.extend(Projection::closure_over(&roots, &succ));
            closure.sort_unstable();
            closure.dedup();
            let std_ty = p.std_types.contains(&ty_ix);
            let clean = |is_fn: bool, owner: usize, supplied: &[usize]| -> Option<String> {
                for (bf, bo, bty, interior, bfields, param) in &p.builds {
                    if *bf != is_fn || *bo != owner {
                        continue;
                    }
                    if param.is_some_and(|q| supplied.contains(&q)) {
                        continue;
                    }
                    let other = matches!(bty, Some(t) if *t != ty_ix) && !(*interior && std_ty);
                    let disjoint = bfields.iter().all(|f| !field_ix.contains(f));
                    if !(other || disjoint) {
                        let who = if is_fn { &p.fn_display[owner] } else { &p.locus_display[owner] };
                        return Some(who.clone());
                    }
                }
                None
            };
            let refused = |who: String| format!("the projection finds a construction in `{}` the law forbids, which the judgment did not", who);
            let built_clean = |is_fn: bool, o: usize| -> Option<String> {
                p.locus_builds.iter().filter(|(bf, bs, _, _)| *bf == is_fn && *bs == o).find_map(|(_, _, l, supplied)| clean(false, *l, supplied))
            };
            for l in p.group_loci(g) {
                if let Some(who) = clean(false, *l, &[]).or_else(|| built_clean(false, *l)) {
                    return Err(refused(who));
                }
            }
            for f in &closure {
                if let Some(who) = clean(true, *f, &[]).or_else(|| built_clean(true, *f)) {
                    return Err(refused(who));
                }
            }
            Ok(Lowered::ForbidBuilds { g, ty: ty_ix, fields: field_ix, closure, whole: Slice::Whole })
        }
        // F.69 (GH #2226): the certificate is computed here as HaleCore's
        // semantics reads the stated rows — the least summary relation and a
        // closed set for every input it leaves out; the sources; what they
        // reach upward (along steps and out through a return to every call)
        // and downward (into a callee through an argument, back out only by
        // the caller's summary) — and every value reached is clean as
        // `HaleCore.FNode.bad` reads it; a dirty one is the judgment's to
        // have refused.
        ClaimIr::ForbidFlows { source, field, sinks } => {
            let fp = p.flows.as_ref().ok_or("the package projects no data-dependence graphs")?;
            let Some(ty) = p.type_names.binary_search_by(|(n, _)| n.as_str().cmp(&source.name.raw)).ok() else {
                return Err(format!("type `{}` has no entry in the type table", source.name.display));
            };
            let field_ix = match field {
                Some(f) => Some(p.field_names.binary_search(&f.name.raw).map_err(|_| format!("field `{}` has no entry in the field table", f.name.display))?),
                None => None,
            };
            let g = sinks.group.ok_or_else(|| format!("group `{}` is unresolved", sinks.name.display))?.index();
            let mods: Vec<Vec<String>> = fp.group_mods.get(&g).cloned().unwrap_or_default();
            let sink_fns: BTreeSet<usize> = p.group_fns(g).iter().copied().collect();
            let under = |path: &[String]| mods.iter().any(|m| m.len() < path.len() && path.starts_with(m));
            let sink_site = |s: usize| {
                fp.callees[s].iter().any(|c| match c {
                    FCalleeR::Fn(f) => sink_fns.contains(f),
                    FCalleeR::Outside(path) => under(path),
                    FCalleeR::Unknown => false,
                })
            };
            let unknown_site = |s: usize| fp.callees[s].iter().any(|c| matches!(c, FCalleeR::Unknown));
            let leaves_site = |s: usize| fp.callees[s].iter().any(|c| !matches!(c, FCalleeR::Fn(_)));
            let is_source = |n: &FNodeR| {
                let holds_ty = n.holds.as_ref().is_none_or(|ts| ts.contains(&ty));
                let at_sink = n.site.is_some_and(|(s, _)| sink_site(s));
                let leaves = n.site.is_some_and(|(s, _)| leaves_site(s));
                match field_ix {
                    Some(f) => {
                        matches!(n.read, Some((recv, rf)) if rf == f && (recv == Some(ty) || recv.is_none()))
                            || (n.kind == "arg" && holds_ty && (at_sink || leaves))
                    }
                    None => (n.kind == "value" && holds_ty) || (n.kind == "arg" && holds_ty && at_sink),
                }
            };
            let is_bad = |n: &FNodeR| n.kind == "store" || n.site.is_some_and(|(s, _)| sink_site(s) || unknown_site(s));
            let (sum, left) = fp.summaries();
            let sources: Vec<usize> = fp.nodes.iter().enumerate().filter(|(_, n)| is_source(n)).map(|(i, _)| i).collect();
            // Up: steps, and a return to every call of its function.
            let ret_targets = |a: usize| -> Vec<usize> {
                let mut out = Vec::new();
                for (s, c) in &fp.calls {
                    if let FCalleeR::Fn(f) = c {
                        if fp.ret_of.get(f) == Some(&a) {
                            out.extend(fp.result_of[*s]);
                        }
                    }
                }
                out
            };
            let mut up: BTreeSet<usize> = sources.iter().copied().collect();
            let mut work: Vec<usize> = sources.clone();
            while let Some(a) = work.pop() {
                for b in fp.step_targets(&sum, a).into_iter().chain(ret_targets(a)) {
                    if up.insert(b) {
                        work.push(b);
                    }
                }
            }
            // Down: a callee's input from an argument reached either way, and
            // steps from there.
            let enter_targets = |a: usize| -> Vec<usize> {
                match fp.nodes[a].site {
                    Some((s, i)) => fp.callees[s]
                        .iter()
                        .filter_map(|c| match c {
                            FCalleeR::Fn(f) => fp.input_of.get(&(*f, i)).copied(),
                            _ => None,
                        })
                        .collect(),
                    None => Vec::new(),
                }
            };
            let mut down: BTreeSet<usize> = BTreeSet::new();
            let mut work: Vec<usize> = up.iter().flat_map(|a| enter_targets(*a)).collect();
            for b in &work {
                down.insert(*b);
            }
            while let Some(a) = work.pop() {
                for b in fp.step_targets(&sum, a).into_iter().chain(enter_targets(a)) {
                    if down.insert(b) {
                        work.push(b);
                    }
                }
            }
            if let Some(n) = up.iter().chain(down.iter()).find(|n| is_bad(&fp.nodes[**n])) {
                return Err(format!("the projection finds a value of the source reaching `{}`, which the judgment did not", fp.nodes[*n].text));
            }
            Ok(Lowered::ForbidFlows {
                ty,
                field: field_ix,
                g,
                mods,
                sum: sum.into_iter().collect(),
                left,
                up: up.into_iter().collect(),
                down: down.into_iter().collect(),
                whole: Slice::Whole,
            })
        }
        ClaimIr::RequireAttributed { class: c } => {
            let Some(atom) = p.atoms.iter().position(|a| a == &c.name) else {
                return Err(format!("class `{}` has no entry in the atom table", c.name));
            };
            if let Some((f, _)) = p.attribution.iter().find(|(f, cs)| cs.contains(&atom) && !p.user_classed.contains(f)) {
                return Err(format!("the projection finds `{}` performing `{}` with no user class, which the judgment did not", p.fn_display[*f], c.name));
            }
            Ok(Lowered::RequireAttributed { class: c.name.clone(), atom, whole: Slice::Whole })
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
            Ok(Lowered::SeparateDomains { a, b, whole: Slice::Whole })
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
            Ok(Lowered::CoverSeed { seed: s, g, witnesses, whole: Slice::Whole })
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
            Ok(Lowered::NoSilentLossGroup { g, whole: Slice::Whole })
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
            Ok(Lowered::OnlyEdges { s, d, grants: gs, slice: Slice::Edges(p.edge_slice(p.group_fns(s)), KEEP_SRC) })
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
            Ok(Lowered::RequireEndpoint { publishers: *publishers, g, t, witness: *l, whole: Slice::Whole })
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
            Ok(Lowered::Count { publishers: *publishers, t, cmp: *cmp, n: *n, rows: ends, whole: Slice::Whole })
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
            Ok(Lowered::CoverKeys { t, lo: *lo, hi: *hi, g, whole: Slice::Whole })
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
            Ok(Lowered::NoSilentLoss { t, whole: Slice::Whole })
        }
        ClaimIr::Bound { class: c, limit, from } => {
            let g = group(from)?;
            let atoms: Vec<usize> = p.class_atoms.get(&c.name).cloned().unwrap_or_default();
            let roots = p.group_fns(g).to_vec();
            let table = p.fold(&atoms, &roots).map_err(|why| format!("the projection's count of `{}` from `{}` is unbounded, which the judgment's was not: {}", c.name, p.group_display[g], why))?;
            if let Some((r, w)) = roots.iter().filter_map(|r| table.iter().find(|(v, _)| v == r)).find(|(_, w)| *w > *limit) {
                return Err(format!("the projection counts {} `{}` sites from `{}` (limit {}), which the judgment did not", w, c.name, p.vertex_display[*r], limit));
            }
            let keep: Vec<usize> = table.iter().map(|(v, _)| *v).collect();
            Ok(Lowered::Bound { g, class: c.name.clone(), atoms, limit: *limit, table, slice: Slice::Walk(keep, KEEP_WALK) })
        }
        ClaimIr::EffectCauses { at, classes } => {
            let Some(root) = at.0.map(|f| f.index()) else { return Err(format!("`{}` is outside the analyzable universe", at.1.display)) };
            // The allowed atoms, as `judge_causes` folds them: a declared
            // `syscall` admits `stdio`.
            let mut allowed_names: BTreeSet<String> = BTreeSet::new();
            for c in classes {
                allowed_names.extend(p.class_atoms_full(&c.name));
            }
            if allowed_names.contains("syscall") {
                allowed_names.insert("stdio".to_string());
            }
            let mut allowed: Vec<usize> = allowed_names.iter().filter_map(|n| p.atoms.iter().position(|a| a == n)).collect();
            allowed.sort_unstable();
            let succ = |a: usize| -> Vec<usize> {
                let mut out: Vec<usize> = p.edges.iter().filter(|(k, s, _, _)| *k == EdgeKind::Calls && *s == a).map(|(_, _, d, _)| *d).collect();
                out.extend(p.deliveries.iter().filter(|(s, _)| *s == a).map(|(_, d)| *d));
                out
            };
            let closure = Projection::closure_over(&[root], &succ);
            let mut keep: Vec<usize> = vec![root];
            keep.extend(closure.iter().copied());
            for (s, h) in &p.deliveries {
                if !keep.contains(s) {
                    continue;
                }
                let eff = p.effects.iter().find(|(f, _)| f == h).map(|(_, a)| a.clone()).unwrap_or_default();
                if let Some(a) = eff.iter().find(|a| !allowed.contains(a)) {
                    return Err(format!("the projection reaches handler `{}`, which carries `{}` outside the declared set, from `{}`; the judgment did not", p.fn_display[*h], p.atoms[*a], p.fn_display[root]));
                }
            }
            let mut edges: Vec<(EdgeKind, usize, usize, Option<usize>)> =
                p.edges.iter().filter(|(k, s, _, _)| *k == EdgeKind::Calls && keep.contains(s)).cloned().collect();
            edges.extend(p.deliveries.iter().filter(|(s, _)| keep.contains(s)).map(|(s, d)| (EdgeKind::Bus, *s, *d, None)));
            edges.sort();
            edges.dedup();
            Ok(Lowered::Causes { root, classes: classes.iter().map(|c| c.name.clone()).collect(), allowed, closure, slice: Slice::Edges(edges, KEEP_REACH) })
        }
        ClaimIr::DependsSet { locus, entries } => {
            let Some(l) = locus.0.map(|l| l.index()) else { return Err(format!("locus `{}` is unresolved", locus.1.display)) };
            let mut declared: Vec<usize> = Vec::new();
            let mut resolved: Vec<(String, Vec<usize>)> = Vec::new();
            for sel in entries {
                if sel.subjects.is_empty() && sel.topics.is_empty() {
                    return Err(format!("entry `{}` names no subject", sel.name));
                }
                let mut ids: Vec<usize> = sel.subjects.iter().map(|s| s.index()).collect();
                ids.extend(sel.topics.iter().map(|t| p.topic_subject[t.index()]));
                ids.sort_unstable();
                ids.dedup();
                declared.extend(ids.iter().copied());
                resolved.push((sel.name.clone(), ids));
            }
            declared.sort_unstable();
            declared.dedup();
            let succ = |a: usize| -> Vec<usize> { p.upstream.iter().filter(|(x, _)| *x == a).map(|(_, y)| *y).collect() };
            let mut reached: Vec<usize> = vec![l];
            reached.extend(Projection::closure_over(&[l], &succ));
            reached.sort_unstable();
            reached.dedup();
            for x in &reached {
                if let Some((_, sb)) = p.locus_subjects.iter().find(|(ll, sb)| ll == x && !declared.contains(sb)) {
                    return Err(format!("the projection finds `{}` upstream of `{}` subscribing `{}`, which the declaration does not name; the judgment did not", p.locus_display[*x], p.locus_display[l], p.subject_display[*sb]));
                }
            }
            let rows: Vec<(usize, usize)> = p.upstream.iter().filter(|(x, _)| reached.contains(x)).cloned().collect();
            Ok(Lowered::Depends { l, entries: resolved, declared, reached, slice: Slice::Up(rows, KEEP_UP) })
        }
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
    /// Separate counts for method proofs, refutations and open markers.
    pub idempotency: Option<String>,
    /// How many law rows did not: not certified, or outside the projection.
    pub not_emitted: usize,
    /// F.69 (LN5): what the package says about its derivation.
    pub derivation: Derivation,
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

/// A command belongs to these equations only if they contain all its
/// dependencies and it actually calls a member or the specification.
fn structural_command<'a>(
    p: &hale_types::proof::structural::Proof<'a>,
) -> Option<&'a hale_model::proof::structural::Command> {
    let command = p.program.command.as_ref()?;
    let relevant = command.order.contains(&p.spec.1)
        || p.entries.iter().any(|(_, i, _)| command.order.contains(i));
    let observers = command.order.iter().filter(|i| !p.order.contains(i)).count();
    (relevant && p.order.len() + observers <= STRUCTURAL_FUNCTIONS
        && command.equalities.len() <= 64).then_some(command)
}

/// The limit for adding closed-command observers. Independent comparisons
/// can contribute more definitions to the source projection alone.
const STRUCTURAL_FUNCTIONS: usize = 192;

// Report existing auxiliary implications only if the complete vector of
// premises is represented. Never drop an index or arithmetic constraint.
fn byte_premises<'a>(p: &'a hale_types::proof::structural::Proof<'_>) -> Option<&'a [usize]> {
    use hale_types::proof::structural::range::indexed::Requirement;
    let plan = p.bytes.as_ref()?.transport.as_ref()?;
    let f = p.spec.1;
    let selected = |&j| plan.contracts.inputs.get(&(f, j)) == Some(&Requirement::Selected);
    (!plan.inputs.is_empty() && plan.inputs.iter().all(selected)).then_some(&plan.inputs)
}

/// The functions a projection defines: those of the claim, then those
/// only its command calls, such as a digest of a decoded list. The
/// second part takes no part in the claim's proof, so its rewriting
/// still uses `p.order` alone. Callees come before callers in both.
fn structural_functions(p: &hale_types::proof::structural::Proof<'_>) -> Vec<usize> {
    let mut order = p.order.clone();
    if let Some(command) = structural_command(p) {
        order.extend(command.order.iter().filter(|i| !p.order.contains(i)));
    }
    order
}

/// Each transfer is conditional on an actual command observation. Its
/// name records the same request indices as the execution projection.
fn word_transfers<'a>(
    p: &'a hale_types::proof::structural::Proof<'_>,
    ordinal: u32,
) -> impl Iterator<Item = (usize, String)> + 'a {
    let reference = p.spec.1;
    let word = p.program.functions[reference].result == hale_model::proof::structural::Sort::Word;
    p.entries.iter().filter(move |_| word).map(move |(_, i, _)| {
        (*i, format!("c_{ordinal}_print_{i}_as_{reference}"))
    })
}

/// Emit the package for the checked program: the model, one theorem per
/// certified row the projection carries, and the manifest.
pub(crate) fn emit(snap: &Snapshot, target: &Path, opts: LeanOptions<'_>) -> Result<Emission, String> {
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
    let mut claim_types: Vec<(String, String)> = Vec::new();
    let mut claim_fields: Vec<String> = Vec::new();
    for row in &table.rows {
        match &row.law {
            ClaimIr::RequireAttributed { class } => claim_classes.push(class.name.clone()),
            ClaimIr::ForbidReaches { dst: SetIr::EffectCarriers(c), .. } => claim_classes.push(c.name.clone()),
            ClaimIr::Bound { class, .. } => claim_classes.push(class.name.clone()),
            ClaimIr::EffectCauses { classes, .. } => claim_classes.extend(classes.iter().map(|c| c.name.clone())),
            ClaimIr::ForbidBuilds { ty, fields, .. } if ty.resolved => {
                claim_types.push((ty.name.raw.clone(), ty.name.display.clone()));
                claim_fields.extend(fields.iter().cloned());
            }
            ClaimIr::ForbidFlows { source, field, .. } if source.resolved => {
                claim_types.push((source.name.raw.clone(), source.name.display.clone()));
                claim_fields.extend(field.iter().map(|f| f.name.raw.clone()));
            }
            _ => {}
        }
    }
    let mut p = Projection::of(model, &claim_classes, &claim_types, &claim_fields);
    // F.69 (GH #2226): the data-dependence graphs, for a package with a
    // `forbid flows` law alone: every body has one, and a package that does
    // not read them states none.
    if table.rows.iter().any(|r| matches!(r.law, ClaimIr::ForbidFlows { .. })) {
        let mut fp = FlowProj::of(model, &p.type_names, &p.field_names);
        for row in &table.rows {
            if let ClaimIr::ForbidFlows { source, .. } = &row.law {
                if let Ok(t) = p.type_names.binary_search_by(|(n, _)| n.as_str().cmp(&source.name.raw)) {
                    fp.source_types.insert(t);
                }
            }
        }
        p.flows = Some(fp);
    }
    // F.69 (LN4): the transition system, for a package with a temporal law
    // alone, and each such law's claim and certificate over it.
    if table.rows.iter().any(|r| matches!(r.law, ClaimIr::Temporal { .. })) {
        let sys = hale_types::sys::derive(model);
        let names: Vec<String> = (0..sys.vars.len()).map(|v| sys.describe(model, v)).collect();
        for row in &table.rows {
            if let ClaimIr::Temporal { form, invariant } = &row.law {
                p.temporal.insert(row.ordinal, lower_temporal(model, &sys, form, invariant));
            }
        }
        p.sys = Some((sys, names));
    }
    // F.69 (LN5): whether the package states its lower rows and proves
    // the derivation, and inside what budget.
    let derive_rows = p.edges.len() + p.lower.call_sites.len() + p.lower.sends.len() * p.lower.subs.len().max(1);
    let derivation = match opts.derive {
        None => Derivation::Off,
        Some(Some(budget)) if derive_rows > budget => Derivation::Skipped(format!(
            "over budget: the derivation would sort {} rows in the kernel, the budget is {} (raise it with --lean-derive-budget)",
            derive_rows, budget
        )),
        Some(_) => Derivation::Emitted { rows: derive_rows, mismatches: p.derivation_mismatches(), runs: Vec::new(), runs_skipped: Vec::new() },
    };
    let with_derivation = matches!(derivation, Derivation::Emitted { .. });
    let routine_sites = with_derivation.then_some(p.lower.call_sites.as_slice());
    let mut sampling = Vec::new();
    let mut sample_bounds = replay::sampling::capacity::Index::default();
    let mut theorems: Vec<Theorem> = Vec::new();
    let mut cert_members = String::new();
    let mut not_emitted: Vec<NotEmitted> = Vec::new();
    let mut diagnostics = BTreeMap::new();
    let mut structural_definitions = String::new();
    let mut modules = replay::equations::Modules::default();
    let mut has_structural_command = false;
    let mut has_offsets = false;
    let mut sequence_bounds = Vec::new();
    let mut projections = Vec::new();
    let mut positions = false;
    // Derive fresh evidence independently of the topology judgments.
    let replay_checks = hale_types::proof::Evaluation::new(laws.derive_theorems, &table, model);
    let mut restarts = Vec::new();
    let mut keyed = false;
    let mut measured = false;
    let mut algebraic = false;
    let mut obligations = Vec::new();
    let mut state_groups = BTreeSet::new();
    let mut strengthened = Vec::new();
    let functional = model.analyses.proof_bodies.subjects.values().any(Result::is_ok);
    let method_programs = functional || model.analyses.proof_bodies.methods.values().any(Result::is_ok);
    let signed_wasm = opts.artifact.is_some()
        && snap.demand_target().is_ok_and(|t| t.is_wasm32())
        && matches!(
            model.analyses.proof_bodies.command.as_ref().map(|c| &c.output),
            Some(hale_model::proof::Print::Signed(_))
        );
    let mut has_refinement = method_programs || signed_wasm;
    let mut has_bits = false;
    let mut has_interval = false;
    let mut transfers = Vec::new();
    let mut expanded_rows = None;
    let mut public_names = names::Names::new(snap, &bundle, laws, &table);
    let mut histories = BTreeMap::new();
    let mut deliveries = BTreeMap::new();
    let mut incoming = BTreeMap::new();
    for row in &law_rows {
        let verdict: &'static str = match row.verdict.as_str() {
            "holds" => "holds",
            "violated" => "violated",
            "uncertified" => "uncertified",
            _ => "invalid",
        };
        let ir = table.rows.iter().find(|r| r.ordinal == row.ordinal);
        if let Some((claim, q)) = ir.and_then(|r| match &r.law {
            ClaimIr::Proof(q) => Some((r, q)),
            _ => None,
        }) {
            let engine = hale_types::proof::Engine::for_predicate(&q.predicate);
            state_groups.extend(q.groups.iter().filter_map(|g| g.group));
            obligations.push(format!(
                "{{\"ordinal\": {}, \"engine\": {}, \"verdict\": {}, \"law\": {}}}",
                row.ordinal, json_str(engine.name()), json_str(verdict),
                claim.law_payload_json(&model.entities, &table.provenance)
            ));
            // The topology verdict gates admission. Reconstruct its operands
            // from the same model and refuse any disagreement.
            let reason = match replay_checks.evaluate(q) {
                Ok(evidence) if verdict == "holds" => {
                    if opts.derive.is_some() {
                        sample_bounds.record(&evidence, row.ordinal);
                        sampling.extend(replay::sampling::discover(&evidence, row.ordinal));
                    }
                    algebraic |= evidence.iter().any(replay::uses_algebra);
                    for (member, ev) in evidence.iter().enumerate() {
                        if let hale_types::proof::Evidence::Algebra(ap) = ev {
                            measured |= replay::quantity::uniform_quantity_domain(&ap.domains, ap.result_domain.as_ref()).is_some();
                        }
                        if let hale_types::proof::Evidence::Refinement { entries, .. } = ev {
                            measured |= replay::quantity::refinement_uniform_quantity(entries).is_some();
                        }
                        measured |= matches!(ev, hale_types::proof::Evidence::Measured { .. } | hale_types::proof::Evidence::Conversion { .. });
                        keyed |= matches!(ev, hale_types::proof::Evidence::KeyedSession { .. });
                        positions |= replay::uses_position(ev);
                        if let hale_types::proof::Evidence::Inductive { strengthened: true, .. } = ev {
                            strengthened.push(serde_json::json!({"ordinal":row.ordinal,"member":member}));
                        }
                    }
                    has_refinement |= matches!(q.predicate, hale_model::proof::Predicate::Refines(_));
                    has_bits |= evidence.iter().any(replay::uses_bits);
                    for e in &evidence {
                        if let hale_types::proof::Evidence::Structural(p) = e {
                            has_offsets |= p.entries.iter().any(|(_, _, d)| d.uses_offsets());
                            let functions: Vec<_> = structural_functions(p).iter().map(|i| {
                                serde_json::json!({"index":i,"name":p.program.functions[*i].name})
                            }).collect();
                            let mut projection = serde_json::json!({
                                "ordinal":row.ordinal,"theorem":format!("c_{}_projection",row.ordinal),
                                "functions":functions
                            });
                            let transfers: Vec<_> = word_transfers(p, row.ordinal).map(|(i, name)| {
                                serde_json::json!({
                                    "theorem":name, "request":i, "reference":p.spec.1,
                                    "conditional":true, "requires":["member_execution","prints_word"]
                                })
                            }).collect();
                            if !transfers.is_empty() {
                                projection["word_transfers"] = transfers.into();
                            }
                            if let Some(command) = structural_command(p) {
                                has_structural_command = true;
                                projection["command"] = serde_json::json!(format!("c_{}_command", row.ordinal));
                                if p.observation(command).is_some() {
                                    projection["outcome"] = serde_json::json!(format!("c_{}_outcome",row.ordinal));
                                }
                            }
                            let rounds: Vec<_> = p.entries.iter().filter_map(|(_, index, proof)| {
                                if let hale_types::proof::structural::Derivation::Closure {round, ..} = proof {
                                    Some(serde_json::json!({"index":index,"round":round}))
                                } else {
                                    None
                                }
                            }).collect();
                            if !rounds.is_empty() {
                                projection["closure"] = serde_json::json!(rounds);
                            }
                            if let Some(w) = &p.expansion {
                                projection["writer_size"] = serde_json::json!({
                                    "theorem": format!("c_{}_size", row.ordinal),
                                    "member": w.member, "reference": p.spec.1,
                                    "unit": "nonterminal_constructor", "scope": "model",
                                    "overhead": w.overhead(), "per_element": w.stride,
                                    "byte_fit": w.bytes
                                });
                            }
                            if let Some(t) = &p.traversal {
                                let mut measure = serde_json::json!({
                                    "theorem": format!("c_{}_traversal_bound",row.ordinal),
                                    "scope": "model", "unit": "nonterminal_constructor",
                                    "reference": p.spec.1,
                                    "members": p.entries.iter().map(|(_,i,_)| i).collect::<Vec<_>>(),
                                    "arguments": p.program.functions[p.spec.1].inputs.len(),
                                    "input": 0
                                });
                                if let Some(h) = &t.prepared {
                                    measure["prepared"] = serde_json::json!({
                                        "tag":h.tag, "field":h.field, "producer":h.producer
                                    });
                                }
                                projection["traversal_bound"] = measure;
                            }
                            if let Some(m) = &p.payload {
                                use hale_model::proof::structural::PayloadProof;
                                let mut measure = serde_json::json!({
                                    "theorem": format!("c_{}_payload_size",row.ordinal),
                                    "reference": p.spec.1,
                                    "members": p.entries.iter().map(|(_,i,_)| i).collect::<Vec<_>>(),
                                    "arguments": p.program.functions[p.spec.1].inputs.len(),
                                    "scope": "model", "unit": "nonterminal_constructor",
                                    "tag": m.tag, "field": m.field
                                });
                                match m.proof {
                                    PayloadProof::Identity => measure["preserves_input"] = true.into(),
                                    PayloadProof::Parse { delay, copied, .. } => {
                                        measure["minimum_overhead"] = (delay + 1).into();
                                        if copied.is_some() {
                                            measure["slice"] = serde_json::json!({
                                                "theorem": format!("c_{}_payload_slice",row.ordinal),
                                                "trailing":delay
                                            });
                                        }
                                    }
                                }
                                projection["payload_size"] = measure;
                            }
                            if let Some(m) = &p.map_size {
                                projection["map_size"] = serde_json::json!({
                                    "theorem": format!("c_{}_map_size",row.ordinal),
                                    "reference": p.spec.1,
                                    "members": p.entries.iter().map(|(_,i,_)| i).collect::<Vec<_>>(),
                                    "arguments": p.program.functions[p.spec.1].inputs.len(),
                                    "unit": "nonterminal_constructor", "scope": "model"
                                });
                                use hale_model::proof::structural::MapCount;
                                let row = &mut projection["map_size"];
                                match &m.count {
                                    MapCount::Fixed { stride, suffix } => {
                                        row["per_element"] = (*stride).into();
                                        row["overhead"] = (*suffix).into();
                                    }
                                    MapCount::Aligned { phases } => row["round_to"] = phases.len().into(),
                                }
                            }
                            if let Some(c) = &p.consumption {
                                projection["reader_bound"] = serde_json::json!({
                                    "theorem": format!("c_{}_consumption", row.ordinal),
                                    "member": c.member, "reference": p.spec.1,
                                    "unit": "nonterminal_constructor", "scope": "model",
                                    "input_per_output": c.stride
                                });
                            }
                            if p.capacity.is_none() && p.bytes.is_some() {
                                projection["word_fit"] = serde_json::json!({
                                    "theorem": format!("c_{}_word_fit", row.ordinal),
                                    "scope": "model", "proves": "each_word_fits_one_byte",
                                    "reference": p.spec.1,
                                    "members": p.entries.iter().map(|(_,i,_)| i).collect::<Vec<_>>(),
                                    "arguments": p.program.functions[p.spec.1].inputs.len()
                                });
                            }
                            projections.push(projection);
                            if let Some(bound) = &p.capacity {
                                let parent = hale_lean::capacity::theorem(bound, row.ordinal);
                                let mut record = serde_json::json!({
                                    "ordinal": row.ordinal, "theorem": parent,
                                    "argument": bound.budget, "unit": "nonterminal_constructor",
                                    "interpretation": "unsigned"
                                });
                                if bound.byte_output(p.program).is_some() {
                                    record["byte_output"] = serde_json::json!({
                                        "theorem": format!("{parent}_buffer"), "capacity": parent,
                                        "scope": "model", "conditional": true,
                                        "requires": ["address_and_room_fit", "each_word_fits_one_byte"],
                                        "backend_requires": ["input_mapping", "owned_writable_span",
                                            "disjoint_live_inputs", "matching_stores_count_and_terminal"]
                                    });
                                }
                                if p.bytes.as_ref().is_some_and(|plan| plan.unconditional()) {
                                    record["word_fit"] = serde_json::json!({
                                        "theorem":format!("{parent}_bytes"), "adapter":format!("{parent}_buffer"),
                                        "proves":"each_word_fits_one_byte", "scope":"model"
                                    });
                                } else if let Some(slots) = byte_premises(p) {
                                    use hale_model::proof::structural::Sort;
                                    let requires = slots.iter().map(|&j| {
                                        let predicate = match p.program.functions[p.spec.1].inputs[j] {
                                            Sort::Word => "byte".to_owned(),
                                            Sort::Data(k) if k == bound.result => "exact_words".to_owned(),
                                            Sort::Data(k) => format!("selected_{k}"),
                                        };
                                        serde_json::json!({"argument": j, "predicate": predicate})
                                    }).collect::<Vec<_>>();
                                    record["conditional_word_fit"] = serde_json::json!({
                                        "theorem": format!("HaleIR.Equations{}.conditionalReady", row.ordinal),
                                        "adapter": format!("{parent}_buffer"), "scope":"model",
                                        "proves":"each_word_fits_one_byte", "requires":requires
                                    });
                                }
                                sequence_bounds.push(record);
                            }
                        }
                    }
                    has_interval |= evidence.iter().any(replay::uses_interval);
                    let (statement, proof, extra) = replay::statement(
                        &evidence,
                        row.ordinal,
                        &mut structural_definitions,
                        routine_sites,
                        &mut modules,
                    );
                    public_names.terms(row.ordinal, model, q, &evidence);
                    transfers.extend(extra);
                    theorems.push(Theorem { ordinal: row.ordinal, name: row.name.clone(),
                        proof: Proof::Terms { statement, proof }, slice: Slice::Whole,
                        provenance: row.provenance.clone(), runs: None });
                    continue;
                }
                Err(hale_types::proof::Refusal::Restart { key, reason }) if verdict == "violated" => {
                    restarts.push((row.ordinal, replay::restart(row.ordinal, key)));
                    reason
                }
                Err(hale_types::proof::Refusal::KeyedRestart(reason)) if verdict == "violated" => {
                    keyed = true;
                    let key = q.topics.first().and_then(|t| t.topic)
                        .and_then(|t| model.analyses.proof_bodies.meanings.topic_key(t))
                        .ok_or("missing recovery key domain")?;
                    restarts.push((row.ordinal, replay::keyed_restart(row.ordinal, &key.ty)));
                    reason
                }
                Err(e @ (hale_types::proof::Refusal::Missing(_) | hale_types::proof::Refusal::Open(_))) if verdict != "holds" => {
                    let p = e.diagnostic(row.ordinal,q);
                    diagnostics.insert(row.ordinal, hale_types::proof::diagnostic::json(&p));
                    hale_types::proof::diagnostic::describe(&p)
                }
                Err(hale_types::proof::Refusal::Invalid(s) | hale_types::proof::Refusal::Violated(s)) if verdict != "holds" => s,
                _ => return Err(format!("inconsistent proof verdict for `{}`",row.name)),
            };
            not_emitted.push(NotEmitted { ordinal: row.ordinal, name: row.name.clone(), verdict, reason });
            continue;
        }
        if verdict != "holds" {
            not_emitted.push(NotEmitted {
                ordinal: row.ordinal,
                name: row.name.clone(),
                verdict,
                reason: "the judgment did not certify this row; nothing is proved about it".to_string(),
            });
            continue;
        }
        let Some(ir) = ir else {
            not_emitted.push(NotEmitted { ordinal: row.ordinal, name: row.name.clone(), verdict, reason: "the law row has no lowered claim".to_string() });
            continue;
        };
        let lowered = lower(&p, ir).or_else(|reason| {
            if !matches!(ir.law, ClaimIr::ForbidReaches { .. }) {
                return Err(reason);
            }
            let graphs = expanded_rows.get_or_insert_with(|| hale_types::judgment::expanded_reaches(&table,model));
            let graph = graphs.remove(&ir.ordinal).ok_or(reason)?;
            expanded::lower(&p, &ir.law, graph)
        });
        match lowered {
            Ok(mut lowered) => {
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
                let slice = std::mem::replace(lowered.slice_mut(), Slice::Whole);
                let (claim, cert) = lowered.lean(|ids| {
                    if matches!(slice, Slice::Expanded(_)) {
                        // The last-step proof reads the edges and effect labels directly.
                        return ".none".into();
                    }
                    // One closure may exceed Lean's list elaboration depth even
                    // when the edge checks themselves are already split.
                    if ids.len() <= CHUNK {
                        return format!(".closure {}", lean_list(ids));
                    }
                    let name = format!("closureFns_{}", row.ordinal);
                    let members = group_members(&mut cert_members, &name, "Fn", ids);
                    format!(".closure ({members})")
                });
                match &lowered {
                    Lowered::Depends { l, declared, .. } => {
                        incoming.insert(row.ordinal, delivery::Incoming { locus: *l, declared: declared.clone() });
                    }
                    Lowered::NoSilentLoss { t, .. } => {
                        deliveries.insert(row.ordinal, delivery::Route::Topic(*t));
                    }
                    Lowered::NoSilentLossGroup { g, .. } => {
                        deliveries.insert(row.ordinal, delivery::Route::Group(*g));
                    }
                    Lowered::OnlyEdges { .. } => {
                        histories.insert(row.ordinal, expanded::History::Boundary);
                    }
                    Lowered::Causes { root, allowed, .. } => {
                        histories.insert(row.ordinal, expanded::History::Causes { root: *root, allowed: allowed.clone() });
                    }
                    _ => {}
                }
                let runs = match &lowered {
                    Lowered::ForbidReaches { s, d, via, avoid, during, closure, .. } => {
                        Some(RunsOperands { s: *s, d: Destination::Group(*d), via: *via, avoid: avoid.clone(), during: *during, closure: closure.len() })
                    }
                    Lowered::ForbidReachesEffects { s, class, atoms, via, avoid, during, closure, .. } => {
                        Some(RunsOperands { s: *s, d: Destination::Effects { class: class.clone(), atoms: atoms.clone() }, via: *via, avoid: avoid.clone(), during: *during, closure: closure.len() })
                    }
                    _ => None,
                };
                theorems.push(Theorem {
                    ordinal: row.ordinal,
                    name: row.name.clone(),
                    proof: Proof::Graph { claim, cert },
                    slice,
                    provenance: row.provenance.clone(),
                    runs,
                });
            }
            Err(reason) => not_emitted.push(NotEmitted { ordinal: row.ordinal, name: row.name.clone(), verdict, reason }),
        }
    }

    let mut runs_stated: Vec<u32> = Vec::new();
    let mut runs_skipped: Vec<(u32, String)> = Vec::new();
    let mut files: BTreeMap<String, String> = BTreeMap::new();
    for (path, text) in HALECORE {
        files.insert((*path).to_string(), (*text).to_string());
    }
    files.insert(
        "lakefile.toml".to_string(),
        format!(
            "# Generated by `hale verify --lean`; regenerated every build. Do not edit:\n# `hale verify --lean-check` refuses a directory that differs from a fresh\n# emission, and `--check-lean` refuses files whose digests MANIFEST.json\n# does not state.\nname = \"hale_program\"\nversion = \"0.1.0\"\ndefaultTargets = [\"Hale\"]\n\n[[lean_lib]]\nname = \"HaleCore\"\n\n[[lean_lib]]\nname = \"Hale\"\nroots = [{}{}{}]\n",
            if with_derivation {
                "\"Model\", \"Claims\", \"Certs\", \"Proofs\", \"Lower\", \"Derivation\", \"Main\""
            } else {
                "\"Model\", \"Claims\", \"Certs\", \"Proofs\", \"Main\""
            },
            if opts.artifact.is_some() { ", \"Artifact\"" } else { "" },
            modules.roots()
        ),
    );
    // Model.lean: the projection's rows, in the model's canonical order.
    // Each table is a chain of definitions of at most `CHUNK` rows: a list
    // literal elaborates recursively, and one of sixteen thousand rows (a
    // DNA tree's call edges) reached the elaborator's recursion limit
    // before the kernel saw anything.
    let edge_rows = |edges: &[(EdgeKind, usize, usize, Option<usize>)]| -> Vec<String> {
        edges.iter().map(|(k, a, b, t)| {
            let kind = match k { EdgeKind::Calls => ".calls", EdgeKind::Bus => ".bus" };
            format!("⟨{}, {}, {}, {}⟩, -- L_fn_{} ({}) → L_fn_{} ({})", kind, a, b, opt(*t), a, p.fn_display[*a], b, p.fn_display[*b])
        }).collect()
    };
    let walk_rows = |keep: &[usize]| -> Vec<String> {
        p.walk.iter().filter(|r| keep.contains(&r.v)).map(|r| {
            let evs: Vec<String> = r.events.iter().map(|ev| match ev {
                WalkEv::Call { to, in_loop, group } => format!(".call {} {} {}", to, in_loop, opt(*group)),
                WalkEv::Publish { takers, in_loop } => format!(".publish {} {}", lean_list(takers), in_loop),
                WalkEv::Hole => ".hole".to_string(),
            }).collect();
            format!("⟨{}, {}, {}⟩, -- L_vertex_{} ({})", r.v, lean_list(&r.atoms), lean_list(&evs), r.v, p.vertex_display[r.v])
        }).collect()
    };
    let up_rows = |rows: &[(usize, usize)]| -> Vec<String> {
        rows.iter().map(|(l, u)| format!("⟨{}, {}⟩, -- L_locus_{} ({}) ← L_locus_{} ({})", l, u, l, p.locus_display[*l], u, p.locus_display[*u])).collect()
    };
    let mut m = String::new();
    m.push_str("-- Generated by `hale verify --lean`: the program's model, every row a row of\n-- the canonical model by index (spec/model.md). Display spellings are comments.\n-- A table is a chain of definitions of at most 256 rows each, which keeps a\n-- large list inside the elaborator's recursion limit. The shared tables are\n-- stated once in `model`; each theorem's slice `model_<ordinal>` adds the\n-- edges, walked vertices or upstream rows its claim can look at\n-- (HaleCore.Slice).\nimport HaleCore\nopen HaleCore\n\n");
    let mut tables: Vec<(&str, &str, Vec<String>)> = Vec::new();
    tables.push((
        "groups",
        "GroupRow",
        p.groups
            .iter()
            .enumerate()
            .map(|(g, (fns, loci))| {
                let fs = group_members(&mut m, &format!("groupFns_{g}"), "Fn", fns);
                let ls = group_members(&mut m, &format!("groupLoci_{g}"), "Locus", loci);
                format!("⟨{g}, {fs}, {ls}⟩, -- L_group_{g} ({})", p.group_display[g])
            })
            .collect(),
    ));
    tables.push((
        "groupDefs",
        "GroupDef",
        p.group_defs
            .iter()
            .enumerate()
            .map(|(i, (g, b, fns, loci))| {
                let fs = group_members(&mut m, &format!("exceptFns_{i}"), "Fn", fns);
                let ls = group_members(&mut m, &format!("exceptLoci_{i}"), "Locus", loci);
                format!(
                    "⟨{g}, {b}, {fs}, {ls}⟩, -- L_group_{g} ({}) = L_group_{b} ({}) except …",
                    p.group_display[*g], p.group_display[*b]
                )
            })
            .collect(),
    ));
    tables.push(("publishersAt", "EndpointRow", p.publishers_at.iter().map(|(t, l)| {
        format!("⟨{}, {}⟩, -- L_topic_{} ({}) ← L_locus_{} ({})", t, l, t, p.topic_display[*t], l, p.locus_display[*l])
    }).collect()));
    tables.push(("subscribersAt", "EndpointRow", p.subscribers_at.iter().map(|(t, l)| {
        format!("⟨{}, {}⟩, -- L_topic_{} ({}) → L_locus_{} ({})", t, l, t, p.topic_display[*t], l, p.locus_display[*l])
    }).collect()));
    for (name, rows) in [("literalPublishers", &p.literal_publishers), ("literalSubscribers", &p.literal_subscribers)] {
        if !rows.is_empty() {
            tables.push((name, "EndpointRow", rows.iter().map(|(t, l)| format!("⟨{t}, {l}⟩,")).collect()));
        }
    }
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
    tables.push(("listens", "ListenRow", p.listens.iter().map(|(is_fn, owner, loopback)| {
        if *is_fn {
            format!("⟨.fn {}, {}⟩, -- L_fn_{} ({}) listens{}", owner, loopback, owner, p.fn_display[*owner], if *loopback { " on loopback" } else { "" })
        } else {
            format!("⟨.locus {}, {}⟩, -- L_locus_{} ({}) listens{}", owner, loopback, owner, p.locus_display[*owner], if *loopback { " on loopback" } else { "" })
        }
    }).collect()));
    tables.push(("builds", "BuildRow", p.builds.iter().map(|(is_fn, owner, ty, interior, fields, param)| {
        let who = if *is_fn { format!(".fn {}", owner) } else { format!(".locus {}", owner) };
        let who_display = if *is_fn { &p.fn_display[*owner] } else { &p.locus_display[*owner] };
        let ty_display = match ty {
            Some(t) => p.type_names[*t].1.as_str(),
            None => "an unresolved type",
        };
        let names: Vec<&str> = fields.iter().map(|f| p.field_names[*f].as_str()).collect();
        let in_default = match param {
            Some(q) => format!(" in the default of `{}`", p.field_names[*q]),
            None => String::new(),
        };
        format!("⟨{}, {}, {}, {}, {}⟩, -- {} sets [{}] of {}{}{}", who, opt(*ty), interior, lean_list(fields), opt(*param), who_display, names.join(", "), ty_display, if *interior { " (an interior)" } else { "" }, in_default)
    }).collect()));
    let owner_text = |is_fn: bool, o: usize| -> (String, String) {
        if is_fn {
            (format!(".fn {}", o), format!("L_fn_{} ({})", o, p.fn_display[o]))
        } else {
            (format!(".locus {}", o), format!("L_locus_{} ({})", o, p.locus_display[o]))
        }
    };
    tables.push(("locusBuilds", "LocusBuild", p.locus_builds.iter().map(|(is_fn, src, l, supplied)| {
        let (src_lean, src_text) = owner_text(*is_fn, *src);
        format!("⟨{}, {}, {}⟩, -- {} builds L_locus_{} ({})", src_lean, l, lean_list(supplied), src_text, l, p.locus_display[*l])
    }).collect()));
    tables.push(("runs", "RunRow", p.runs.iter().map(|(is_fn, src, f, param)| {
        let (src_lean, src_text) = owner_text(*is_fn, *src);
        let in_default = match param {
            Some(q) => format!(" in the default of `{}`", p.field_names[*q]),
            None => String::new(),
        };
        format!("⟨{}, {}, {}⟩, -- {} runs L_fn_{} ({}){}", src_lean, f, opt(*param), src_text, f, p.fn_display[*f], in_default)
    }).collect()));
    tables.push(("stdTypes", "TypeName", p.std_types.iter().map(|t| format!("{}, -- {}", t, p.type_names[*t].1)).collect()));
    // F.69 (GH #2226): the data-dependence graphs, when a law reads them.
    if let Some(fp) = &p.flows {
        let some_list = |xs: &Option<Vec<usize>>| match xs {
            Some(v) => format!("some {}", lean_list(v)),
            None => "none".to_string(),
        };
        let pair = |x: &Option<(usize, usize)>| match x {
            Some((a, b)) => format!("some ({}, {})", a, b),
            None => "none".to_string(),
        };
        tables.push(("fnodes", "FNode", fp.nodes.iter().enumerate().map(|(i, n)| {
            let read = match n.read {
                Some((recv, f)) => format!("some ({}, {})", opt(recv), f),
                None => "none".to_string(),
            };
            format!(
                "⟨{}, .{}, {}, {}, {}, {}, {}, {}⟩, -- {}",
                i, n.kind, some_list(&n.holds), read, pair(&n.site), pair(&n.input), opt(n.ret), opt(n.result), n.text.replace('\n', " ")
            )
        }).collect()));
        tables.push(("fedges", "(Node × Node)", fp.edges.iter().map(|(a, b)| format!("({}, {}),", a, b)).collect()));
        tables.push(("fcalls", "FCall", fp.calls.iter().map(|(s, c)| {
            let callee = match c {
                FCalleeR::Fn(f) => format!(".fn {}", f),
                FCalleeR::Outside(path) => format!(".outside {}", lean_list(&path.iter().map(|x| lean_string(x)).collect::<Vec<_>>())),
                FCalleeR::Unknown => ".unknown".to_string(),
            };
            format!("⟨{}, {}⟩,", s, callee)
        }).collect()));
    }
    tables.push(("phaseOf", "PhaseRow", p.phase_of.iter().map(|(f, ph)| {
        format!("⟨{}, {}⟩, -- L_fn_{} ({}) in L_phase_{} ({})", f, ph, f, p.fn_display[*f], ph, p.phase_display[*ph])
    }).collect()));
    tables.push(("directEffects", "LabelRow", p.direct_effects.iter().map(|(f, atoms)| {
        let names: Vec<&str> = atoms.iter().map(|a| p.atoms[*a].as_str()).collect();
        format!("⟨{}, {}⟩, -- L_fn_{} ({}) performs or declares {}", f, lean_list(atoms), f, p.fn_display[*f], names.join(", "))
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
    tables.push(("effects", "LabelRow", p.effects.iter().map(|(f, atoms)| {
        let names: Vec<&str> = atoms.iter().map(|a| p.atoms[*a].as_str()).collect();
        format!("⟨{}, {}⟩, -- L_fn_{} ({}) has effects {}", f, lean_list(atoms), f, p.fn_display[*f], names.join(", "))
    }).collect()));
    tables.push(("locusSubjects", "LocusSubject", p.locus_subjects.iter().map(|(l, sb)| {
        format!("⟨{}, {}⟩, -- L_locus_{} ({}) subscribes L_subject_{} ({})", l, sb, l, p.locus_display[*l], sb, p.subject_display[*sb])
    }).collect()));
    let mut fields: Vec<String> = Vec::new();
    for (name, ty, rows) in &tables {
        let expr = chunked(&mut m, name, ty, rows);
        fields.push(format!("  {} := {}", name, expr));
    }
    // F.69 (LN4): the transition system, each step with what it is.
    if let Some((sys, _)) = &p.sys {
        let rows: Vec<String> = sys
            .steps
            .iter()
            .enumerate()
            .map(|(i, st)| {
                let guard: Vec<String> = st.guard.iter().map(lean_lin).collect();
                let effect: Vec<String> = st
                    .effect
                    .iter()
                    .map(|e| format!("⟨{}, {}, {}⟩", e.var, e.lo, e.hi.map_or_else(|| "none".to_string(), |h| format!("some ({})", h))))
                    .collect();
                format!(
                    "⟨{}, {}, {}, {}⟩, -- step {}: {}",
                    st.transition,
                    lean_list(&guard),
                    lean_list(&effect),
                    st.teardown,
                    i,
                    hale_types::sys::describe_step(model, sys, i).replace('\n', " ")
                )
            })
            .collect();
        let expr = chunked(&mut m, "sysSteps", "Transition", &rows);
        fields.push(format!("  sys := {{ vars := {}, steps := {} }}", sys.vars.len(), expr));
    }
    fields.push("  edges := []".to_string());
    fields.push("  walk := []".to_string());
    fields.push("  upstream := []".to_string());
    m.push_str("def model : Model := {\n");
    m.push_str(&fields.join(",\n"));
    m.push_str("\n}\n\n");
    // Each theorem's slice.
    let mut model_of: BTreeMap<u32, String> = BTreeMap::new();
    let mut slice_rule: BTreeMap<u32, &'static str> = BTreeMap::new();
    for t in &theorems {
        let (field, ty, rows, rule) = match &t.slice {
            Slice::Whole => {
                model_of.insert(t.ordinal, "model".to_string());
                continue;
            }
            Slice::Expanded(graph) => {
                expanded::emit(&mut m, t.ordinal, &p, graph);
                model_of.insert(t.ordinal, format!("model_{}",t.ordinal));
                slice_rule.insert(t.ordinal, expanded::RULE);
                continue;
            }
            Slice::Edges(edges, rule) => ("edges", "Edge", edge_rows(edges), *rule),
            Slice::Walk(keep, rule) => ("walk", "WalkVertex", walk_rows(keep), *rule),
            Slice::Up(rows, rule) => ("upstream", "Upstream", up_rows(rows), *rule),
        };
        let expr = chunked(&mut m, &format!("{}_{}", field, t.ordinal), ty, &rows);
        m.push_str(&format!("/-- The slice `{}` (law ordinal {}) is proved over: {}. -/\ndef model_{} : Model := {{ model with {} := {} }}\n\n", t.name, t.ordinal, rule, t.ordinal, field, expr));
        model_of.insert(t.ordinal, format!("model_{}", t.ordinal));
        slice_rule.insert(t.ordinal, rule);
    }
    files.insert("Model.lean".to_string(), m);
    // A global absence proof is valid on every edge slice. It checks
    // the actual label rows once, avoiding a closure scan for every
    // vertex in a dense dependency graph.
    let absent = |t: &Theorem| !matches!(t.slice, Slice::Expanded(_)) && match t.runs.as_ref().map(|r| &r.d) {
        Some(Destination::Effects { atoms, .. }) => p.direct_effects.iter()
            .all(|(_, own)| own.iter().all(|a| !atoms.contains(a))),
        _ => false,
    };
    let prove_absence = theorems.iter().any(absent);
    let effects = include_str!("../../../../../lean/Verification/Effects.lean")
        .strip_prefix("import HaleCore\n").unwrap();
    // F.69 (LN5): the lower rows and the derivation theorem.
    if with_derivation {
        let lo = &p.lower;
        let mut lw = String::new();
        lw.push_str("-- Generated by `hale verify --lean --lean-derive`: the lower rows the reference\n-- derivation reads (HaleCore.Lower) — the call sites as the checker typed them,\n-- the send and subscription sites, the adapters a main binds, the publishes\n-- inside absorbed standard-library bodies, the subject and topic tables — and\n-- `full`, the model with every edge stated. `Derivation.lean` proves the stated\n-- relations are what HaleCore.Derive derives from these rows.\nimport HaleCore\nimport Model\nopen HaleCore\n\n");
        let subject_rows: Vec<String> = lo.subjects.iter().enumerate().map(|(i, pt)| format!("({}, {}), -- L_subject_{} ({})", i, lean_pattern(pt), i, p.subject_display[i])).collect();
        let topic_rows: Vec<String> = lo.topics.iter().map(|(ti, s, sw)| format!("⟨{}, {}, {}⟩, -- L_topic_{} ({}) on L_subject_{}", ti, s, sw, ti, p.topic_display[*ti], s)).collect();
        let call_rows: Vec<String> = lo.call_sites.iter().map(|(o, c)| format!("⟨{}, {}⟩, -- L_fn_{} ({}) calls L_fn_{} ({})", o, c, o, p.fn_display[*o], c, p.fn_display[*c])).collect();
        let carried_rows: Vec<String> = lo.carried.iter().map(|(o, c)| format!("⟨{}, {}⟩, -- L_fn_{} ({}) calls L_fn_{} ({}), as the compiler states", o, c, o, p.fn_display[*o], c, p.fn_display[*c])).collect();
        let send_rows: Vec<String> = lo.sends.iter().map(|(o, s, tp, d)| format!("⟨{}, {}, {}, {}⟩, -- L_fn_{} ({}) sends on L_subject_{} ({})", o, s, opt(*tp), d, o, p.fn_display[*o], s, p.subject_display[*s])).collect();
        let sub_rows: Vec<String> = lo.subs.iter().map(|(h, s, tp, sh)| format!("⟨{}, {}, {}, {}⟩, -- L_fn_{} ({}) subscribes L_subject_{} ({})", h, s, opt(*tp), sh, h, p.fn_display[*h], s, p.subject_display[*s])).collect();
        let binding_rows: Vec<String> = lo.bindings.iter().map(|(w, s, f)| format!("⟨{}, {}, {}⟩, -- L_fn_{} ({}) is bound", lean_pattern(w), opt(*s), f, f, p.fn_display[*f])).collect();
        let asend_rows: Vec<String> = lo.absorbed_sends.iter().map(|(f, w, tp)| format!("⟨{}, {}, {}⟩, -- from L_fn_{} ({})", f, lean_pattern(w), opt(*tp), f, p.fn_display[*f])).collect();
        let ahole_rows: Vec<String> = lo.absorbed_holes.iter().map(|(f, pats)| {
            let ps: Vec<String> = pats.iter().map(lean_pattern).collect();
            format!("⟨{}, {}⟩, -- from L_fn_{} ({})", f, lean_list(&ps), f, p.fn_display[*f])
        }).collect();
        let member_rows: Vec<String> = lo.member_of.iter().map(|(f, l)| format!("({}, {}), -- L_fn_{} ({}) of L_locus_{} ({})", f, l, f, p.fn_display[*f], l, p.locus_display[*l])).collect();
        let lower_tables: Vec<(&str, &str, Vec<String>)> = vec![
            ("subjects", "(Subject × Pattern)", subject_rows),
            ("topics", "TopicRow", topic_rows),
            ("callSites", "CallSite", call_rows),
            ("carried", "CallSite", carried_rows),
            ("sends", "SendSite", send_rows),
            ("subs", "SubSite", sub_rows),
            ("bindings", "Binding", binding_rows),
            ("absorbedSends", "AbsorbedSend", asend_rows),
            ("absorbedHoles", "AbsorbedHole", ahole_rows),
            ("memberOf", "(Fn × Locus)", member_rows),
        ];
        let mut lower_fields: Vec<String> = Vec::new();
        for (name, ty, rows) in &lower_tables {
            let expr = chunked(&mut lw, &format!("lower_{}", name), ty, rows);
            lower_fields.push(format!("  {} := {}", name, expr));
        }
        lw.push_str("/-- The lower rows (HaleCore.Lower). -/\ndef lower : Lower := {\n");
        lw.push_str(&lower_fields.join(",\n"));
        lw.push_str("\n}\n\n");
        let all_edges = chunked(&mut lw, "edgesAll", "Edge", &edge_rows(&p.edges));
        lw.push_str(&format!("/-- The model with every edge stated: what the derivation is held to. -/\ndef full : Model := {{ model with edges := {} }}\n\n", all_edges));
        // F.69 (LN5b): the program the semantics runs.
        let inst_rows: Vec<String> = lo.instances.iter().map(|(i, l)| format!("({}, {}), -- L_instance_{} ({}) of L_locus_{} ({})", i, l, i, p.instance_display[*i], l, p.locus_display[*l])).collect();
        let owns_rows: Vec<String> = lo.owns.iter().map(|(a, b)| format!("({}, {}), -- L_instance_{} ({}) owns L_instance_{} ({})", a, b, a, p.instance_display[*a], b, p.instance_display[*b])).collect();
        let hook_rows: Vec<String> = lo.hooks.iter().map(|(l, f)| format!("({}, {}), -- L_fn_{} ({})", opt(*l), f, f, p.fn_display[*f])).collect();
        let sup_rows: Vec<String> = lo.supervises.iter().map(|(a, b, h)| format!("({}, {}, {}), -- L_locus_{} ({}) supervises L_locus_{} ({}) by L_fn_{} ({})", a, b, h, a, p.locus_display[*a], b, p.locus_display[*b], h, p.fn_display[*h])).collect();
        let prog_tables: Vec<(&str, &str, Vec<String>)> = vec![
            ("instances", "(Instance × Locus)", inst_rows),
            ("owns", "(Instance × Instance)", owns_rows),
            ("hooks", "(Option Locus × Fn)", hook_rows),
            ("supervises", "(Locus × Locus × Fn)", sup_rows),
        ];
        let mut prog_fields: Vec<String> = vec!["  lower := lower".to_string()];
        for (name, ty, rows) in &prog_tables {
            let expr = chunked(&mut lw, &format!("prog_{}", name), ty, rows);
            prog_fields.push(format!("  {} := {}", name, expr));
        }
        lw.push_str("/-- The program as the semantics runs it (HaleCore.Semantics): the lower rows\nwith the arranged instances, the tower, the lifecycle hooks and `fn main`, and the\nsupervision edges. -/\ndef prog : Prog := {\n");
        lw.push_str(&prog_fields.join(",\n"));
        lw.push_str("\n}\n");
        files.insert("Lower.lean".to_string(), lw);
        let mut dv = String::from("-- Generated by `hale verify --lean --lean-derive`: the stated relations are the\n-- reference derivation's (spec/verification.md § The reference derivation).\n-- A refusal here is a soundness bug in the derivation or the projection.\nimport HaleCore\nimport Lower\nimport Claims\nimport Proofs\nopen HaleCore\n\n/-- The edges, function publishes, subscribers, locus subjects and routes the\npackage states are exactly those HaleCore.Derive derives from the lower rows. -/\ntheorem derivation_checked : derivationOk lower full = true := by decide +kernel\n");
        // F.69 (LN5b): each `forbid reaches` theorem's reading over the
        // executions, inside the budget `sliceOk` costs the kernel.
        let mut effects_loaded = prove_absence;
        let mut slice_loaded = false;
        let mut observations_loaded = false;
        let mut delivery_loaded = false;
        let mut incoming_loaded = false;
        let runs_budget = opts.runs_budget.unwrap_or(RUNS_DEFAULT_BUDGET);
        for t in &theorems {
            if let Some(path) = incoming.get(&t.ordinal) {
                match path.emit(&mut dv, &p, t.ordinal, runs_budget, &mut observations_loaded, &mut incoming_loaded) {
                    Ok(()) => runs_stated.push(t.ordinal),
                    Err(why) => runs_skipped.push((t.ordinal, why)),
                }
                continue;
            }
            if let Some(route) = deliveries.get(&t.ordinal) {
                match route.emit(&mut dv, &p, t.ordinal, runs_budget, &mut delivery_loaded) {
                    Ok(()) => runs_stated.push(t.ordinal),
                    Err(why) => runs_skipped.push((t.ordinal, why)),
                }
                continue;
            }
            if let Some(history) = histories.get(&t.ordinal) {
                match history.emit(&mut dv, &p, t.ordinal, runs_budget, &mut observations_loaded) {
                    Ok(()) => runs_stated.push(t.ordinal),
                    Err(why) => runs_skipped.push((t.ordinal, why)),
                }
                continue;
            }
            let Some(ro) = &t.runs else { continue };
            if let Slice::Expanded(graph) = &t.slice {
                match expanded::execution(&mut dv, &p, graph, ro, t.ordinal, runs_budget, &mut observations_loaded) {
                    Ok(()) => runs_stated.push(t.ordinal),
                    Err(why) => runs_skipped.push((t.ordinal, why)),
                }
                continue;
            }
            let cost = p.edges.len() * (ro.closure + p.roots(ro.s, ro.during).len()).max(1);
            if cost > runs_budget {
                runs_skipped.push((t.ordinal, format!("over budget: {} edges against {} roots and closure members, the budget is {}", p.edges.len(), ro.closure + p.roots(ro.s, ro.during).len(), runs_budget)));
                continue;
            }
            let md = model_of.get(&t.ordinal).cloned().unwrap_or_else(|| "model".to_string());
            expanded::observations(&mut dv, &mut observations_loaded);
            let (n, src, av, d) = (t.ordinal, ro.s, lean_list(&ro.avoid), opt(ro.during));
            let via = format!("⟨{}, {}⟩", ro.via.0, ro.via.1);
            let check = match &t.slice {
                Slice::Edges(edges, _)
                    if slice_replay::split(edges.len(), p.edges.len()) && !absent(t) =>
                    slice_replay::emit(&mut dv, &mut slice_loaded, n, ro, edges.len(), p.edges.len()),
                _ => "(by decide +kernel)".to_string(),
            };
            let (lift, property, proof) = match &ro.d {
                Destination::Group(dest) => (
                    format!("holds_full_of_slice (s := {md}) (S := (match cert_{n} with | .closure S => S | _ => [])) rfl rfl rfl rfl {check} c_{n}"),
                    format!("fr.fn ∈ full.groupFns {dest} → ∀ a ∈ full.roots {src} {d}, ¬ InScope {via} {av} a fr"),
                    format!("forbidReaches_semantics (P := prog) (m := full) (s := {src}) (d := {dest}) (v := {via}) (av := {av}) (during := {d}) derivation_checked c_{n}_full"),
                ),
                Destination::Effects { atoms, .. } => {
                    if !effects_loaded {
                        dv.push_str(effects);
                        effects_loaded = true;
                    }
                    let atoms = lean_list(atoms);
                    let lift = if absent(t) {
                        "absent_effects (by decide +kernel)".to_owned()
                    } else {
                        format!("effects_full (s := {md}) (src := {src}) (atoms := {atoms}) (av := {av}) (d := {d})
    (v := {via}) (S := match cert_{n} with | .closure S => S | _ => [])
    rfl rfl rfl rfl {check} c_{n}")
                    };
                    (
                        lift,
                        format!("∀ a ∈ full.roots {src} {d}, InScope {via} {av} a fr → full.carriesAny fr.fn {atoms} = false"),
                        format!("effects_runs (P := prog) (m := full) (s := {src}) (atoms := {atoms}) (av := {av}) (d := {d}) (v := {via}) derivation_checked c_{n}_full"),
                    )
                }
            };
            dv.push_str(&format!(
                "\n/-- `{}` (law ordinal {n}), lifted to the whole model. -/\ntheorem c_{n}_full : claim_{n}.holds full :=\n  {lift}\n",
                t.name
            ));
            expanded::contracted(&mut dv, n, &property, &proof);
            runs_stated.push(t.ordinal);
        }
        files.insert("Derivation.lean".to_string(), dv);
    }
    // Claims.lean, Certs.lean, Proofs.lean: one definition per certified row.
    let mut c = String::from("-- Generated by `hale verify --lean`: the certified law rows as claims, in law\n-- ordinal order. A row the judgment did not certify, or the projection does\n-- not carry, is named in MANIFEST.json and has no claim here.\nimport HaleCore\nopen HaleCore\n\n");
    let mut k = String::from("-- Generated by `hale verify --lean`: the compiler's certificate for each claim.\nimport HaleCore\nopen HaleCore\n\n");
    k.push_str(&cert_members);
    let mut pr = String::from("-- Generated by `hale verify --lean`: each claim, proved from its certificate by\n-- HaleCore.check_sound; the kernel evaluates `check` on the stated rows.\nimport HaleCore\nimport Model\nimport Claims\nimport Certs\n");
    let has_terms = theorems.iter().any(|t| matches!(t.proof, Proof::Terms { .. }));
    let adapters = !model.analyses.proof_bodies.adapters.is_empty();
    let arrays = replay::buffer::selected(model);
    let ordered_arrays = !replay::buffer::sequences(model).is_empty();
    let returns = theorems.iter().any(|t| matches!(&t.proof, Proof::Terms { statement, .. } if statement.contains("HaleTrace.Arrays.Returns")));
    has_refinement |= !arrays.is_empty() || ordered_arrays;
    has_interval |= arrays.values().any(|b| replay::buffer::multiple(b));
    let mut buffer_definitions = String::new();
    let (buffers, array_steps, mapped_weights, buffer_pipelines) =
        if arrays.is_empty() && !ordered_arrays {
            Default::default()
        } else {
            replay::buffer::shapes(
                &mut buffer_definitions,
                arrays,
                &mut transfers,
                model,
                routine_sites,
                &mut structural_definitions,
                returns,
            )
        };
    algebraic |= buffer_definitions.contains("HaleIR.Algebra.")
        || structural_definitions.contains("HaleIR.Algebra.");
    has_interval |= buffer_definitions.contains("HaleIR.Range.")
        || structural_definitions.contains("HaleIR.Range.");
    if (adapters || functional || replay::binds_calls(&structural_definitions)) && with_derivation {
        pr.push_str("import Lower\n");
    }
    pr.push_str("open HaleCore\n\n");
    let (mut states, inferred) = if obligations.is_empty() {
        Default::default()
    } else {
        inferred::emit(model, &state_groups, with_derivation.then_some(&p.lower.call_sites))
    };
    if has_terms || !restarts.is_empty() || adapters || !buffers.is_empty() || ordered_arrays || !inferred.is_empty() {
        // Only the graph rows have parallel HaleCore Claim / Cert entries.
        c.push_str("-- Term obligations are stated directly in Proofs.lean.\n");
        pr.push_str("-- Term obligations use the stated expressions and control projection.\n");
        pr.push_str(include_str!("../../../../../lean/Verification/Control.lean"));
        pr.push_str(include_str!("../../../../../lean/Verification/Histories.lean"));
        if measured {
            pr.push_str(include_str!("../../../../../lean/Verification/Quantity.lean"));
            pr.push_str(include_str!("../../../../../lean/Verification/Measured.lean"));
        }
        if algebraic {
            pr.push_str(include_str!("../../../../../lean/Verification/Algebra.lean"));
        }
        if keyed {
            pr.push_str(include_str!("../../../../../lean/Verification/KeyedHistory.lean"));
            pr.push_str(include_str!("../../../../../lean/Verification/KeyedRecords.lean"));
        }
        if has_refinement || adapters || has_bits {
            pr.push_str(include_str!("../../../../../lean/Verification/Refinement.lean"));
        }
        if has_refinement {
            pr.push_str(include_str!("../../../../../lean/Verification/Program.lean"));
        }
        if has_interval {
            pr.push_str(include_str!("../../../../../lean/Verification/Interval.lean"));
        }
        if has_bits {
            pr.push_str(BIT_ROUTES);
        }
        pr.push('\n');
    } else if method_programs || signed_wasm {
        // Standalone method frames and signed Wasm output can use
        // the shared observations without a separate history claim.
        pr.push_str(include_str!("../../../../../lean/Verification/Control.lean"));
        pr.push_str(include_str!("../../../../../lean/Verification/Refinement.lean"));
        pr.push('\n');
    }
    let libraries = |pr: &mut String| {
        pr.push_str(include_str!(
            "../../../../../lean/Verification/Structural.lean"
        ));
        if has_offsets {
            pr.push_str(include_str!(
                "../../../../../lean/Verification/Offsets.lean"
            ));
        }
        if has_structural_command {
            pr.push_str(include_str!(
                "../../../../../lean/Verification/StructuralCommand.lean"
            ));
        }
    };
    if modules.split() {
        libraries(&mut pr);
        modules.emit(&mut files, &mut pr, &mut structural_definitions);
    }
    // A negative witness can be replayed even when no positive law
    // was admitted. Keep the failed ordinal out of the theorem list.
    for (_, witness) in &restarts {
        pr.push_str(witness);
    }
    if prove_absence {
        pr.push_str("-- Globally absent effects are proved directly from the label rows.\n");
        pr.push_str(effects);
        pr.push('\n');
    }
    if theorems.iter().any(|t| matches!(t.slice, Slice::Expanded(_))) {
        pr.push_str(include_str!("../../../../../lean/Verification/Expanded.lean"));
        pr.push('\n');
    }
    pr.push_str(&buffer_definitions);
    // Artifact imports Proofs. A caller buffer and a linked heap
    // must refer to the same byte span and replacement operation.
    let stream_size = projections.iter().any(|p| {
        p.get("writer_size").is_some()
            || p.get("reader_bound").is_some()
            || p.get("word_fit").is_some()
    });
    if (stream_size || !sequence_bounds.is_empty() || opts.artifact.is_some()) && !replay::buffer::uses_memory(model) {
        pr.push_str(include_str!("../../../../../lean/Verification/Spans.lean"));
    }
    if !modules.split() && !structural_definitions.is_empty() {
        libraries(&mut pr);
    }
    if positions {
        pr.push_str(include_str!("../../../../../lean/Verification/Position.lean"));
    }
    let linked_history = opts.artifact.is_some()
        && snap.demand_target().is_ok_and(|t| t.is_wasm32())
        && !crate::shared::wasm_service::invocations(model, &table).is_empty();
    let (mut extra, mut idempotency, stable) =
        idempotency::emit(model, &mut pr, with_derivation, linked_history);
    let (methods, lifecycle, direct) = idempotency::functional::emit(
        model, &mut pr, with_derivation, &p.lower.call_sites, &stable, &mut idempotency,
    );
    extra.push_str(&methods);
    pr.push_str(&inferred);
    idempotency::partition::emit(&mut pr, model, &mut states, &stable, &direct);
    if linked_history && !lifecycle.is_empty() {
        let partition = include_str!("../../../../../lean/Verification/Partition.lean");
        if !pr.contains(partition) {
            pr.push_str(partition);
        }
    }
    pr.push_str(&structural_definitions);
    // Keep the public theorems on consecutive lines for source diagnostics.
    let mut closure_checks = BTreeMap::new();
    for t in &theorems {
        if let (Slice::Edges(edges, _), Some(ro)) = (&t.slice, &t.runs) {
            if edges.len() > CHUNK && !absent(t) {
                let proof = slice_replay::certificate(
                    &mut pr,
                    closure_checks.is_empty(),
                    t.ordinal,
                    ro,
                    edges.len(),
                );
                closure_checks.insert(t.ordinal, proof);
            }
        }
    }
    let proofs_header_lines = pr.lines().count();
    let mut manifest_theorems: Vec<String> = Vec::new();
    for (i, t) in theorems.iter().enumerate() {
        match &t.proof {
            Proof::Terms { statement, proof } => {
                pr.push_str(&format!("theorem c_{} : {} := {}\n", t.ordinal, statement, proof));
            }
            Proof::Graph { claim, cert } => {
                c.push_str(&format!("/-- `{}` (law ordinal {}) -/\ndef claim_{} : Claim := {}\n\n", t.name, t.ordinal, t.ordinal, claim));
                k.push_str(&format!("def cert_{} : Cert := {}\n", t.ordinal, cert));
                // `decide +kernel`: the kernel evaluates `check` on the stated rows
                // and the elaborator builds no `Decidable` term of its own, whose
                // depth grew with every key and edge and reached the elaborator's
                // recursion limit at a few hundred.
                let md = model_of.get(&t.ordinal).cloned().unwrap_or_else(|| "model".to_string());
                let n = t.ordinal;
                if let Some(row) = table.rows.iter().find(|r| r.ordinal == n) {
                    public_names.graph(n, &row.law, &md);
                }
                let proof = if matches!(t.slice, Slice::Expanded(_)) {
                    format!("HaleExpanded.sound claim_{n} {md} (by decide +kernel)")
                } else if absent(t) {
                    "absent_effects (by decide +kernel)".to_owned()
                } else {
                    let checked = closure_checks
                        .get(&n)
                        .map(String::as_str)
                        .unwrap_or("(by decide +kernel)");
                    format!("check_sound claim_{n} {md} cert_{n} {checked}")
                };
                pr.push_str(&format!("theorem c_{n} : claim_{n}.holds {md} := {proof}\n"));
            }
        }
        let line = proofs_header_lines + 1 + i;
        let (src, start, end, l, col) = match &t.provenance {
            Some((path, s, e)) => {
                let (l, col) = locate(snap, &artifact_sources, path, *s);
                (json_str(path), *s, *e, l, col)
            }
            None => ("null".to_string(), 0, 0, 0, 0),
        };
        let slice = match slice_rule.get(&t.ordinal) {
            Some(rule) => json_str(rule),
            None => "null".to_string(),
        };
        manifest_theorems.push(format!(
            "    {{\"ordinal\": {}, \"name\": {}, \"theorem\": \"c_{}\", \"line\": {}, \"model\": {}, \"slice\": {}, \"source\": {}, \"start\": {}, \"end\": {}, \"source_line\": {}, \"source_column\": {}}}",
            t.ordinal, json_str(&t.name), t.ordinal, line, json_str(model_of.get(&t.ordinal).map(String::as_str).unwrap_or("model")), slice, src, start, end, l, col
        ));
    }
    // F.69 (GH #2223): the differences hold to their definitions before
    // any claim over them is read; one theorem over the whole model.
    if !p.group_defs.is_empty() {
        pr.push_str("\n/-- Every `group g = base except { … }` states the base's members less its exclusions. -/\ntheorem groups_defined : groupDefsOk model = true := by decide +kernel\n");
    }
    let names: Vec<String> = theorems.iter().filter(|t| matches!(t.proof, Proof::Graph { .. })).map(|t| format!("claim_{}", t.ordinal)).collect();
    let graph = if has_terms { "graph " } else { "" };
    c.push_str(&format!("/-- Every {graph}claim this package proves, in law ordinal order. -/\ndef claims : List Claim := {}\n", lean_list(&names)));
    let cert_names: Vec<String> = theorems.iter().filter(|t| matches!(t.proof, Proof::Graph { .. })).map(|t| format!("cert_{}", t.ordinal)).collect();
    k.push_str(&format!("\ndef certs : List Cert := {}\n", lean_list(&cert_names)));
    files.insert("Claims.lean".to_string(), c);
    files.insert("Certs.lean".to_string(), k);
    let mut sampled = Vec::new();
    if with_derivation && !sampling.is_empty() {
        pr.push_str(include_str!("../../../../../lean/Verification/Sampling.lean"));
        let mut capacity = false;
        let mut output = false;
        let mut crew = false;
        let mut visibility = false;
        let mut scene = false;
        for mut law in sampling {
            if sample_bounds.attach(&mut law) && !capacity {
                pr.push_str(include_str!("../../../../../lean/Verification/Capacity.lean"));
                capacity = true;
            }
            if replay::sampling::sweep::attach(model, &mut law) && !output {
                pr.push_str(include_str!("../../../../../lean/Verification/Sweep.lean"));
                pr.push_str(include_str!("../../../../../lean/Verification/SampledTrace.lean"));
                pr.push_str(include_str!("../../../../../lean/Verification/ObservedFrames.lean"));
                pr.push_str(include_str!("../../../../../lean/Verification/SampledCommand.lean"));
                output = true;
            }
            if !crew && law.row["output"]["crew"]["status"] == "checked" {
                pr.push_str(include_str!("../../../../../lean/Verification/Fleet.lean"));
                pr.push_str(include_str!("../../../../../lean/Verification/FleetCommand.lean"));
                crew = true;
            }
            if !visibility && law.row["output"]["visibility"]["status"] == "checked" {
                pr.push_str(include_str!("../../../../../lean/Verification/Visibility.lean"));
                pr.push_str(include_str!("../../../../../lean/Verification/Depth.lean"));
                visibility = true;
            }
            if !scene && law.row["output"]["visibility"]["scene"]["status"] == "checked" {
                pr.push_str(include_str!("../../../../../lean/Verification/Orthographic.lean"));
                pr.push_str(include_str!("../../../../../lean/Verification/Marginal.lean"));
                pr.push_str(include_str!("../../../../../lean/Verification/ObservedCamera.lean"));
                scene = true;
            }
            law.emit(&mut pr);
            sampled.push(law.row);
        }
        extra.push_str(&format!("  \"sampling\": {},\n", serde_json::to_string(&sampled).unwrap()));
    }
    files.insert("Proofs.lean".to_string(), pr);
    files.insert(
        "Main.lean".to_string(),
        format!(
            "-- Generated by `hale verify --lean`: the module `lake build` builds; every\n-- theorem of Proofs.lean is checked when it does.\nimport Proofs\n{}",
            if with_derivation { "import Derivation\n" } else { "" }
        ),
    );
    if !obligations.is_empty() {
        if !states.is_empty() {
            let summary = serde_json::json!({"states":states, "strengthened":strengthened});
            extra.push_str(&format!("  \"saturation\": {summary},\n"));
        }
        extra.push_str(&format!("  \"obligations\": [{}],\n", obligations.join(", ")));
    }
    if !transfers.is_empty() {
        extra.push_str(&format!("  \"external_transfers\": {},\n", serde_json::json!(transfers)));
    }
    if !buffers.is_empty() {
        extra.push_str(&format!("  \"buffers\": {},\n", serde_json::Value::Array(buffers)));
    }
    if !array_steps.is_empty() {
        extra.push_str(&format!("  \"array_routines\": {},\n", serde_json::Value::Array(array_steps)));
    }
    if !mapped_weights.is_empty() {
        extra.push_str(&format!("  \"mapped_weights\": {},\n", serde_json::json!(mapped_weights)));
    }
    if !buffer_pipelines.is_empty() {
        extra.push_str(&format!("  \"buffer_pipelines\": {},\n", serde_json::json!(buffer_pipelines)));
    }
    if !projections.is_empty() {
        extra.push_str(&format!("  \"structural_projections\": {},\n", serde_json::json!(projections)));
    }
    if !sequence_bounds.is_empty() {
        extra.push_str(&format!("  \"sequence_bounds\": {},\n", serde_json::json!(sequence_bounds)));
    }
    if has_terms {
        let ids: Vec<_> = theorems.iter().filter(|t| matches!(t.proof, Proof::Terms { .. })).map(|t| t.ordinal).collect();
        extra.push_str(&format!("  \"term_proofs\": {},\n",lean_list(&ids)));
    }
    let mut public = public_names.definitions();
    for t in &theorems {
        public_names.model(&mut public, t.ordinal);
    }
    for (n, _) in restarts {
        public_names.counterexample(&mut public, n);
    }
    if let Some(path) = opts.artifact {
        let (mut module, artifact) =
            artifact::emit(
                snap,
                path,
                model,
                &replay_checks,
                &table,
                &p,
                &theorems,
                &model_of,
                &stable,
                &lifecycle,
                &states,
                &sampled,
                &transfers,
                &mapped_weights,
                &buffer_pipelines,
            )?;
        for part in replay::buffer::TRACE.into_iter().chain([BIT_ROUTES]) {
            if files["Proofs.lean"].contains(part)
                || files
                    .get("HaleEquations0.lean")
                    .is_some_and(|s| s.contains(part))
            {
                module = module.replace(part, "");
            }
        }
        files.insert("Artifact.lean".into(), module);
        files.get_mut("Main.lean").unwrap().push_str("import Artifact\n");
        public_names.linked(&mut public, &artifact["bindings"]);
        let meta = format!("  \"artifact\": {artifact},\n");
        extra.push_str(&meta);
        extra.push_str(&crate::verbs::build::build_record::manifest_field(path, &meta));
    }
    files.get_mut("Main.lean").unwrap().push_str(&public);
    let not: Vec<String> = not_emitted
        .iter()
        .map(|n| {
            let proof = diagnostics.get(&n.ordinal)
                .map(|p|format!(", \"proof\": {p}")).unwrap_or_default();
            format!("    {{\"ordinal\": {}, \"name\": {}, \"verdict\": \"{}\", \"reason\": {}{proof}}}", n.ordinal, json_str(&n.name), n.verdict, json_str(&n.reason))
        })
        .collect();
    let mut digests: Vec<String> = Vec::new();
    for (path, text) in &files {
        let d = openssl::sha::sha256(text.as_bytes());
        let hex: String = d.iter().map(|b| format!("{:02x}", b)).collect();
        digests.push(format!("    {}: \"{}\"", json_str(path), hex));
    }
    let atoms: Vec<String> = p.atoms.iter().map(|a| json_str(a)).collect();
    // F.69 (GH #2224): the type and field tables a `builds` row indexes.
    let types: Vec<String> = p.type_names.iter().map(|(_, d)| json_str(d)).collect();
    let field_names: Vec<String> = p.field_names.iter().map(|f| json_str(f)).collect();
    // F.69 (LN4): the counters a temporal fact's terms index, for a package
    // that states the system.
    let counters = match &p.sys {
        Some((_, names)) => format!("  \"counters\": [{}],\n", names.iter().map(|n| json_str(n)).collect::<Vec<_>>().join(", ")),
        None => String::new(),
    };
    // F.69 (LN5): what the package says about its derivation.
    let derivation = match derivation {
        Derivation::Emitted { rows, mismatches, .. } => Derivation::Emitted { rows, mismatches, runs: runs_stated.clone(), runs_skipped: runs_skipped.clone() },
        other => other,
    };
    let derivation_json = match &derivation {
        Derivation::Off => "null".to_string(),
        Derivation::Emitted { rows, mismatches, runs, runs_skipped } => format!(
            "{{\"theorem\": \"derivation_checked\", \"rows\": {}, \"carried\": {{\"dispatch\": {}, \"stdlib\": {}, \"dispatch_sites\": {}}}, \"mismatches\": [{}], \"runs\": [{}], \"runs_skipped\": [{}]}}",
            rows,
            p.lower.carried_dispatch,
            p.lower.carried_stdlib,
            p.lower.dispatch_sites,
            mismatches.iter().map(|m| json_str(m)).collect::<Vec<_>>().join(", "),
            runs.iter().map(|o| {
                let extra = if deliveries.contains_key(o) {
                    ", \"loss_permissions\": \"excluded\", \"balance\": \"conditional\", \"requires\": [\"Execution.Journal.honors\"]"
                } else { "" };
                format!("{{\"ordinal\": {}, \"theorem\": \"c_{}_runs\"{}}}", o, o, extra)
            }).collect::<Vec<_>>().join(", "),
            runs_skipped.iter().map(|(o, why)| format!("{{\"ordinal\": {}, \"reason\": {}}}", o, json_str(why))).collect::<Vec<_>>().join(", ")
        ),
        Derivation::Skipped(reason) => format!("{{\"skipped\": {}}}", json_str(reason)),
    };
    let manifest = format!(
        "{{\n  \"schema\": {},\n  \"core_version\": \"{:016x}\",\n  \"analysis_semantics_version\": {},\n  \"shape_hash\": \"{}\",\n  \"law_digest\": \"{}\",\n  \"program\": {},\n  \"toolchain\": {{\"lean\": {}, \"compiler\": {}, \"inputs_digest\": \"{}\"}},\n  \"atoms\": [{}],\n  \"types\": [{}],\n  \"fields\": [{}],\n{}  \"derivation\": {},\n  \"theorems\": [\n{}\n  ],\n  \"not_emitted\": [\n{}\n  ],\n  \"files\": {{\n{}\n  }}\n}}\n",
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
        types.join(", "),
        field_names.join(", "),
        format_args!("{counters}{extra}"),
        derivation_json,
        manifest_theorems.join(",\n"),
        not.join(",\n"),
        digests.join(",\n"),
    );
    files.insert("MANIFEST.json".to_string(), manifest);
    Ok(Emission {
        files,
        identities: Identities { shape_hash, law_digest, inputs_digest },
        theorems: theorems.len(),
        idempotency,
        not_emitted: not_emitted.len(),
        derivation,
    })
}

const BIT_ROUTES: &str = include_str!("../../../../../lean/Verification/Bits.lean");

/// The top-level modules an emission writes or not by its options (F.69,
/// LN5: the derivation's), the only files a re-emission may remove.
const OPTIONAL_MODULES: &[&str] = &["Lower.lean", "Derivation.lean", "Artifact.lean"];

fn needs_replay(em: &Emission, dir: &Path, manifest: &serde_json::Value) -> bool {
    // Check in both directions, including a removed marker in the new source.
    em.files.contains_key("Artifact.lean") || dir.join("Artifact.lean").exists()
        || em.files["MANIFEST.json"].contains("\"obligations\":")
        || em.idempotency.is_some() || manifest.get("idempotency").is_some()
        || manifest.get("inferred_repetition").is_some()
        || em.files["MANIFEST.json"].contains("\"method_projections\":") || manifest.get("method_projections").is_some()
}

/// Write an emission to `dir`, replacing the generated files; `.lake/` (the
/// build directory) is left alone.
pub(crate) fn write(em: &Emission, dir: &Path) -> Result<(), String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("could not create {}: {}", dir.display(), e))?;
    // A file an earlier emission wrote that this one does not (the
    // derivation switched off, or over its budget) is removed, so the
    // directory is the emission and both gates pass it. Only a file the
    // previous MANIFEST.json names, with the digest it states, is the
    // emission's to remove: anything else in the directory is left alone,
    // and the gates name it.
    let previous: Vec<(String, String)> = std::fs::read_to_string(dir.join("MANIFEST.json"))
        .ok()
        .and_then(|text| serde_json::from_str::<serde_json::Value>(&text).ok())
        .and_then(|m| m.get("files")?.as_object().map(|files| files.iter().filter_map(|(k, v)| Some((k.clone(), v.as_str()?.to_string()))).collect()))
        .unwrap_or_default();
    for (path, digest) in previous {
        // Only a module this emitter writes optionally, at the package's
        // root, is ever removed: a manifest naming anything else names
        // nothing the emitter owns, whatever digest it states.
        let optional = OPTIONAL_MODULES.contains(&path.as_str()) || replay::equations::part(&path);
        if !optional || em.files.contains_key(&path) {
            continue;
        }
        let full = dir.join(&path);
        let Ok(bytes) = std::fs::read(&full) else { continue };
        let hex: String = openssl::sha::sha256(&bytes).iter().map(|b| format!("{:02x}", b)).collect();
        if hex == digest {
            std::fs::remove_file(&full).map_err(|e| format!("could not remove the stale generated file {}: {}", full.display(), e))?;
        }
    }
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

/// A fresh-emission comparison skips build provenance but keeps the
/// artifact digest. It also skips `toolchain`, which names the compiler
/// and the digest of everything that compiler's analysis took in (the whole
/// bundled stdlib among it), which moves with every toolchain change
/// whether or not the program's model does; `--check-lean` binds a package
/// to its program through it, a fresh-emission gate does not.
pub(crate) fn manifest_sans_toolchain(text: &[u8]) -> Option<serde_json::Value> {
    let mut v: serde_json::Value = serde_json::from_slice(text).ok()?;
    let manifest = v.as_object_mut()?;
    manifest.remove("toolchain");
    manifest.remove("build");
    Some(v)
}

/// `--lean-check <dir>`: the directory equals a fresh emission, byte for byte
/// (`MANIFEST.json` less `toolchain` and `build`), with no file a fresh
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
pub(crate) fn lake() -> Option<PathBuf> {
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
/// heartbeats, or memory — rather than a checker that evaluated to `false`.
/// A certificate the kernel never finished evaluating was not refused.
pub(crate) fn is_resource_limit(message: &str) -> bool {
    let m = message.to_ascii_lowercase();
    m.contains("maximum recursion depth")
        || m.contains("deterministic timeout")
        || m.contains("heartbeats")
        || m.contains("maxrecdepth")
        || m.contains("stack overflow")
        || m.contains("excessive memory")
        || m.contains("maximum memory")
        || m.contains("out of memory")
        || m.contains("memory allocation failed")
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

/// Keep the diagnostic stream valid NDJSON when package generation
/// or replay is requested in the same invocation.
pub(super) fn status(message: std::fmt::Arguments<'_>) {
    if std::env::args().any(|a| a == "--json") {
        eprintln!("{message}");
    } else {
        println!("{message}");
    }
}

/// `--check-lean <dir>`: the package was emitted from this program (its
/// identities match the program's), the files carry the manifest's
/// digests, `lake build` accepts every theorem, and a refusal is reported
/// at the claim's line.
pub(crate) fn check_lean(dir: &Path, em: &Emission, target: &Path) -> u8 {
    let program = &em.identities;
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
    // Graph identities omit bodies and external bytes. Compare every
    // file, including the method report, with a fresh emission.
    if needs_replay(em, dir, &manifest) {
        if let Err(problems) = check_emission(em, dir) {
            eprintln!("--check-lean: stale proof inputs. Repeat the original Lean flags and regenerate the package. {}", problems.join(", "));
            return 1;
        }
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
        let derived = manifest.get("derivation").and_then(|d| d.get("theorem")).is_some();
        let label = if em.idempotency.is_some() { "claim " } else { "" };
        status(format_args!(
            "ok: {} — Lean checked {} {label}theorem(s) of {}{}",
            dir.display(),
            n,
            manifest.get("program").and_then(|v| v.as_str()).unwrap_or("the program"),
            if derived { " and the derivation of its relations" } else { "" }
        ));
        if let Some(summary) = &em.idempotency {
            status(format_args!("Lean checked the emitted roots for {summary}"));
        }
        if let Some(artifact) = manifest.get("artifact") {
            status(format_args!("Lean checked the artifact bindings {}",artifact));
        }
        return 0;
    }
    if manifest.get("artifact").is_some() && text.contains("Artifact.lean:") {
        eprintln!("artifact proof refused. Check the target profile, linked entry, returned value and reachable calls.");
        crate::verbs::build::build_record::report(&manifest);
    }
    // Map each Lean error back to the claim it refused.
    let theorems = manifest.get("theorems").and_then(|v| v.as_array()).cloned().unwrap_or_default();
    let mut soundness = 0;
    let mut exhausted = 0;
    let mut derivation = 0;
    for msg in parse_lake(&text) {
        // F.69 (LN5): the derivation theorem refused — the stated relations
        // are not what the lower rows derive to. Nothing is proved about any
        // claim over them.
        if Path::new(&msg.file).file_name().is_some_and(|f| f == "Derivation.lean") {
            if is_resource_limit(&msg.message) {
                exhausted += 1;
                eprintln!(
                    "{}: derivation: Lean ran out of a resource before it finished re-deriving the model's relations from the lower rows — not a refusal and not a proof; lower --lean-derive-budget or run the check nightly. Lean: {}",
                    target.display(),
                    msg.message
                );
            } else {
                derivation += 1;
                let mismatches: Vec<String> = manifest
                    .get("derivation")
                    .and_then(|d| d.get("mismatches"))
                    .and_then(|v| v.as_array())
                    .map(|a| a.iter().filter_map(|m| m.as_str().map(str::to_string)).collect())
                    .unwrap_or_default();
                eprintln!(
                    "{}: derivation: the compiler stated relations that are not what its own lower rows derive to (Lean refused `derivation_checked`) — a soundness bug in the derivation or the projection, not in the program. {}Lean: {}",
                    target.display(),
                    if mismatches.is_empty() { String::new() } else { format!("The compiler's own comparison: {}. ", mismatches.join("; ")) },
                    msg.message
                );
            }
            continue;
        }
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
    if derivation > 0 {
        eprintln!("--check-lean: the derivation check failed: the package's relations are not its lower rows' derivation. Report this as a soundness bug with the package.");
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
    fn a_depends_row_spells_only_the_subjects_it_states() {
        // Topics `Plan` (subject 0) and `Done` (subject 1). An entry `Plan`
        // resolved to subject 0 spells back; the same entry stated with
        // subject 1 — another valid id — does not borrow the name.
        // Topics by canonical name: the program's `Plan`, an imported seed's
        // `relay::SumLookup` (subject 2). A selector resolves as the lowering
        // resolves it: exactly, or by trailing name.
        let topic_subject = vec![0usize, 1, 2];
        let topic_name = vec!["Plan".to_string(), "Done".to_string(), "__lib_relay__SumLookup".to_string()];
        let subject_pattern = vec!["ann.plan".to_string(), "ann.done".to_string(), "relay.sum".to_string()];
        let ok = super::spell_depends(&[("Plan".to_string(), vec![0])], &[0], &topic_subject, &topic_name, &subject_pattern, "Archive");
        assert_eq!(ok.as_deref(), Some("depends {Plan} on {Archive}"));
        let swapped = super::spell_depends(&[("Plan".to_string(), vec![1])], &[1], &topic_subject, &topic_name, &subject_pattern, "Archive");
        assert_eq!(swapped, None, "a stated id that is not the entry's must not spell the entry's name");
        let widened = super::spell_depends(&[("Plan".to_string(), vec![0])], &[0, 1], &topic_subject, &topic_name, &subject_pattern, "Archive");
        assert_eq!(widened, None, "a stated set wider than the entries' must not spell");
        let literal = super::spell_depends(&[("ann.done".to_string(), vec![1])], &[1], &topic_subject, &topic_name, &subject_pattern, "Archive");
        assert_eq!(literal.as_deref(), Some("depends {ann.done} on {Archive}"));
        let imported = super::spell_depends(&[("SumLookup".to_string(), vec![2])], &[2], &topic_subject, &topic_name, &subject_pattern, "Launderer");
        assert_eq!(imported.as_deref(), Some("depends {SumLookup} on {Launderer}"), "an unqualified selector resolves by trailing name, as in the law");
        let misdirected = super::spell_depends(&[("SumLookup".to_string(), vec![0])], &[0], &topic_subject, &topic_name, &subject_pattern, "Launderer");
        assert_eq!(misdirected, None);
    }

    #[test]
    fn a_wire_pattern_is_read_as_the_matcher_reads_it() {
        assert_eq!(super::pattern_of("**"), (vec![], true, true));
        assert_eq!(super::pattern_of(".**"), (vec![String::new()], true, true), "the dot's empty segment is kept: `.**` takes `.x` and not `orders.entry`");
        assert_eq!(super::pattern_of("log.**"), (vec!["log".to_string()], true, true));
        assert_eq!(super::pattern_of("log."), (vec!["log".to_string(), String::new()], false, false));
        assert_eq!(super::pattern_of("log**"), (vec!["log**".to_string()], false, true), "malformed: a literal, as wildcard_match reads it");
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
        assert!(super::is_resource_limit("excessive memory consumption detected at `whnf` (threshold: 4096 MiB)"));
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
