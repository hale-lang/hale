//! The transition system `Sys` of a program (F.69, LN4; RFC #2332 Tier 2):
//! a finite description over natural-number counters, read off the
//! model's `transitions`, `subscribes`, instances and the static tower's
//! birth order.
//!
//! **A state** is a valuation of the counters, all zero at the start:
//!
//! | counter | counts |
//! |---|---|
//! | `published(s)` | messages put on subject `s`: the program's sends and arrivals from outside |
//! | `pending(j)` | messages subscription `j` holds for the instances of its locus, not yet handled |
//! | `delivered(j)` | deliveries of subscription `j` its handler has taken |
//! | `owed(t, s)` | sends of `s` a step of transition `t` has begun and not yet made |
//! | `born(L)`, `ran(L)`, `ended(L)` | births, `run`s begun and teardowns of instances of locus `L` |
//! | `spawned(L)` | instances of `L` built outside the static tower |
//! | `settled(L)` | instances of `L` whose params' defaults have run |
//! | `main` | whether `fn main` has run |
//! | `torn` | whether a teardown or a recovery has begun |
//!
//! Everything else is abstracted away and never read: payload values and
//! keys, the order of a queue, which instance of a locus takes a delivery
//! (the counters are per declaration, summed over its instances), the
//! values of locus state (a transition's `writes` names them), time.
//!
//! **A step** is a guard (a conjunction of linear atoms `Σ cᵢ·xᵢ + k ≥ 0`)
//! and an interval `lo..=hi` each counter moves by (`hi` unbounded where a
//! send repeats without bound). Every transition row is a step: a birth
//! of an exact instance follows its predecessor in the birth order and
//! adds one to `born(L)` (a locus built elsewhere is born once per spawn);
//! a `run`, a teardown, a hook, a failure handler or a served call needs
//! an instance born and not torn down; a delivery also a pending message,
//! and takes it (`pending(j) − 1`, `delivered(j) + 1`); `fn main` runs
//! once. What the row sends is owed: `owed(t, s)` grows by the row's
//! `lo..=hi`. Each send is a step of its own: it needs one owed, pays it,
//! adds one to `published(s)` and to `pending(j)` of each subscription
//! whose pattern matches `s` — exactly as many as its locus has instances
//! when every one surely takes it (an unkeyed subscription with no queue
//! bound, of a locus with exact instances only, each born before any
//! instance of the sender, or the sender's own single instance; and
//! nothing torn yet: the send splits into a `torn ≤ 0` and a `torn ≥ 1`
//! step), anywhere from none to that many otherwise. A row whose outputs
//! are `unknown` owes every subject any number of sends, each a step of
//! its own, and may spawn any locus.
//!
//! **Why sends are steps.** A handler's sends happen while it runs, and
//! another thread's steps interleave with them; one step per send makes
//! every such interleaving a run of the system, and a send's counters move
//! together, as they do in the program. A send step may come later than
//! the program would make it (before the handler's next delivery), which
//! only adds runs.

use std::collections::{BTreeMap, BTreeSet};

use hale_model::{ApplicationModel, Capacity, KeyPredicate, LocusDeclId, SubjectId, Trigger};

/// A counter of the system.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Var {
    Published(SubjectId),
    /// By the subscription's index in `relations.subscribes`.
    Pending(usize),
    Delivered(usize),
    Born(LocusDeclId),
    Ran(LocusDeclId),
    Ended(LocusDeclId),
    Spawned(LocusDeclId),
    /// Instances of a locus whose params' defaults have been evaluated.
    Settled(LocusDeclId),
    Main,
    /// Whether some instance has begun a teardown or a recovery: after
    /// that a send's copies are read down to none.
    Torn,
    /// Sends of a subject a step of a transition (by its index in
    /// `relations.transitions`) has begun and not yet made.
    Owed(usize, SubjectId),
}

/// A linear expression `Σ cᵢ·xᵢ + k` over the counters, by index into
/// [`Sys::vars`]; terms sorted by counter, no zero coefficient.
#[derive(Clone, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Lin {
    pub terms: Vec<(usize, i64)>,
    pub konst: i64,
}

impl Lin {
    pub fn constant(k: i64) -> Lin {
        Lin { terms: Vec::new(), konst: k }
    }
    pub fn var(v: usize) -> Lin {
        Lin { terms: vec![(v, 1)], konst: 0 }
    }
    /// `self + c·other`.
    pub fn add_scaled(&self, other: &Lin, c: i64) -> Lin {
        let mut m: BTreeMap<usize, i64> = self.terms.iter().copied().collect();
        for (v, a) in &other.terms {
            *m.entry(*v).or_insert(0) += c * a;
        }
        Lin { terms: m.into_iter().filter(|(_, a)| *a != 0).collect(), konst: self.konst + c * other.konst }
    }
    pub fn coeff(&self, v: usize) -> i64 {
        self.terms.iter().find(|(x, _)| *x == v).map_or(0, |(_, a)| *a)
    }
    /// The value at a valuation, held to the `i64` range (its sign is
    /// exact: the sum is taken in 128 bits).
    pub fn eval(&self, at: &[i64]) -> i64 {
        let wide = self.terms.iter().fold(i128::from(self.konst), |acc, (v, a)| acc.saturating_add(i128::from(*a) * i128::from(at[*v])));
        wide.clamp(i128::from(i64::MIN), i128::from(i64::MAX)) as i64
    }
}

/// How far one step moves one counter: `lo..=hi`, `hi` `None` unbounded.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Effect {
    pub var: usize,
    pub lo: i64,
    pub hi: Option<i64>,
}

/// One step: the transition row it is, its guard and its effect.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Step {
    /// Index into `relations.transitions`.
    pub transition: usize,
    /// Atoms `lin ≥ 0`, all of which hold where the step is enabled.
    pub guard: Vec<Lin>,
    /// Sorted by counter; a counter it leaves alone has no entry.
    pub effect: Vec<Effect>,
    /// A teardown, or a send of one: a progress claim speaks of the
    /// program before it.
    pub teardown: bool,
    /// For a send step, the subject it sends.
    pub send: Option<SubjectId>,
}

/// The system: its counters (the start is all zeros) and its steps.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Sys {
    pub vars: Vec<Var>,
    pub steps: Vec<Step>,
}

impl Sys {
    pub fn index(&self, v: &Var) -> Option<usize> {
        self.vars.binary_search(v).ok()
    }

    /// The effect of step `i` on counter `v`: `0..=0` when it has none.
    pub fn effect(&self, i: usize, v: usize) -> (i64, Option<i64>) {
        match self.steps[i].effect.binary_search_by(|e| e.var.cmp(&v)) {
            Ok(k) => (self.steps[i].effect[k].lo, self.steps[i].effect[k].hi),
            Err(_) => (0, Some(0)),
        }
    }


    /// A counter's author spelling, for diagnostics and the artifact.
    pub fn describe(&self, m: &ApplicationModel, v: usize) -> String {
        let e = &m.entities;
        let r = &m.relations;
        let sub = |j: usize| {
            let s = &r.subscribes[j];
            let topic = s.declared_topic.map_or_else(|| e.subjects[s.subject.index()].pattern.clone(), |t| e.topics[t.index()].display.clone());
            format!("{topic} at {}", e.functions[s.handler.index()].display)
        };
        match &self.vars[v] {
            Var::Published(s) => format!("published({})", subject_display(m, *s)),
            Var::Pending(j) => format!("pending({})", sub(*j)),
            Var::Delivered(j) => format!("delivered({})", sub(*j)),
            Var::Born(l) => format!("born({})", e.loci[l.index()].display),
            Var::Ran(l) => format!("ran({})", e.loci[l.index()].display),
            Var::Ended(l) => format!("ended({})", e.loci[l.index()].display),
            Var::Spawned(l) => format!("spawned({})", e.loci[l.index()].display),
            Var::Settled(l) => format!("settled({})", e.loci[l.index()].display),
            Var::Main => "main".to_string(),
            Var::Torn => "torn".to_string(),
            Var::Owed(t, s) => format!("owed({}, {})", subject_display(m, *s), describe_transition(m, *t)),
        }
    }
}

/// A subject as the author names it: its declared topic's spelling, or
/// the wire subject.
pub fn subject_display(m: &ApplicationModel, s: SubjectId) -> String {
    m.entities
        .topics
        .iter()
        .find(|t| t.subject == s)
        .map_or_else(|| m.entities.subjects[s.index()].pattern.clone(), |t| t.display.clone())
}

/// What a step is, in the author's terms: `the delivery of Requests to
/// Server::on_request`, `the birth of Client`.
pub fn describe_step(m: &ApplicationModel, sys: &Sys, i: usize) -> String {
    match sys.steps[i].send {
        Some(s) => format!("a send of `{}` by {}", subject_display(m, s), describe_transition(m, sys.steps[i].transition)),
        None => describe_transition(m, sys.steps[i].transition),
    }
}

/// A transition row in the author's terms.
pub fn describe_transition(m: &ApplicationModel, ti: usize) -> String {
    let t = &m.relations.transitions[ti];
    let e = &m.entities;
    let locus = t.locus.map(|l| e.loci[l.index()].display.clone()).unwrap_or_default();
    match &t.trigger {
        Trigger::Main => "`fn main`".to_string(),
        Trigger::Settle => format!("the evaluation of `{locus}`'s params"),
        Trigger::Birth => format!("the birth of `{locus}`"),
        Trigger::Run => format!("`{locus}`'s `run`"),
        Trigger::Teardown => format!("the teardown of `{locus}`"),
        Trigger::Hook { phase } => format!("`{locus}`'s `{phase}`"),
        Trigger::Deliver { subject, handler, .. } => {
            format!("the delivery of `{}` to `{}`", subject_display(m, *subject), e.functions[handler.index()].display)
        }
        Trigger::Failure { handler } => format!("the failure handler `{}`", e.functions[handler.index()].display),
        Trigger::Serve { handler } => format!("a call of `{}` from outside", e.functions[handler.index()].display),
        Trigger::Ingress { subject } => format!("a message on `{}` from outside", subject_display(m, *subject)),
    }
}

/// The static tower's birth sequence (spec/semantics.md § Birth order is
/// load-bearing): from each root instance, every params field in
/// declaration order, a field's whole subtree before the next field, an
/// instance after its children. One chain per root; instances of two
/// chains are not ordered.
pub struct BirthOrder {
    /// The chains, each a list of instance indexes in birth order.
    pub chains: Vec<Vec<usize>>,
    /// Instance → (chain, position).
    pub at: BTreeMap<usize, (usize, usize)>,
}

impl BirthOrder {
    pub fn of(m: &ApplicationModel) -> BirthOrder {
        let e = &m.entities;
        let mut kids: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
        let mut child: BTreeSet<usize> = BTreeSet::new();
        for o in &m.relations.owns {
            kids.entry(o.parent.index()).or_default().push(o.child.index());
            child.insert(o.child.index());
        }
        // A child's place among its parent's fields: the param it is
        // (its path past the parent's, before any `[replica]`), in the
        // parent declaration's order, then its replica, then its path.
        let key = |parent: usize, c: usize| -> (usize, u32, String) {
            let pp = &e.locus_instances[parent].path;
            let cp = &e.locus_instances[c].path;
            let field = cp.strip_prefix(pp.as_str()).and_then(|r| r.strip_prefix('.')).unwrap_or(cp);
            let field = field.split(['[', '.']).next().unwrap_or(field);
            let decl = &e.loci[e.locus_instances[parent].decl.index()];
            let pos = decl.params.iter().position(|p| p.name == field).unwrap_or(usize::MAX);
            (pos, e.locus_instances[c].replica.unwrap_or(0), cp.clone())
        };
        for (p, cs) in kids.iter_mut() {
            cs.sort_by_key(|c| key(*p, *c));
        }
        fn post(i: usize, kids: &BTreeMap<usize, Vec<usize>>, out: &mut Vec<usize>, depth: usize) {
            if depth > 4096 {
                return;
            }
            for c in kids.get(&i).into_iter().flatten() {
                post(*c, kids, out, depth + 1);
            }
            out.push(i);
        }
        let mut roots: Vec<usize> = (0..e.locus_instances.len()).filter(|i| !child.contains(i)).collect();
        roots.sort_by(|a, b| e.locus_instances[*a].path.cmp(&e.locus_instances[*b].path));
        let mut chains = Vec::new();
        let mut at = BTreeMap::new();
        for r in roots {
            let mut chain = Vec::new();
            post(r, &kids, &mut chain, 0);
            for (pos, i) in chain.iter().enumerate() {
                at.insert(*i, (chains.len(), pos));
            }
            chains.push(chain);
        }
        BirthOrder { chains, at }
    }
}

/// The system of `m` (see the module doc).
pub fn derive(m: &ApplicationModel) -> Sys {
    let e = &m.entities;
    let r = &m.relations;
    let mut vars: Vec<Var> = Vec::new();
    for i in 0..e.subjects.len() {
        vars.push(Var::Published(SubjectId(i as u32)));
    }
    for j in 0..r.subscribes.len() {
        vars.push(Var::Pending(j));
        vars.push(Var::Delivered(j));
    }
    for i in 0..e.loci.len() {
        let l = LocusDeclId(i as u32);
        vars.extend([Var::Born(l), Var::Ran(l), Var::Ended(l), Var::Spawned(l), Var::Settled(l)]);
    }
    vars.push(Var::Main);
    vars.push(Var::Torn);
    for (ti, t) in r.transitions.iter().enumerate() {
        if t.unknown.is_some() {
            for i in 0..e.subjects.len() {
                vars.push(Var::Owed(ti, SubjectId(i as u32)));
            }
        } else {
            for o in &t.outputs {
                vars.push(Var::Owed(ti, o.subject));
            }
        }
    }
    vars.sort();
    vars.dedup();
    let idx = |v: &Var| vars.binary_search(v).expect("a counter of the system");

    // The exact instances of each locus, and the loci something builds
    // outside the static tower (their population is open).
    let mut exact: BTreeMap<LocusDeclId, i64> = BTreeMap::new();
    for inst in &e.locus_instances {
        *exact.entry(inst.decl).or_insert(0) += 1;
    }
    let mut open: BTreeSet<LocusDeclId> = BTreeSet::new();
    for t in &r.transitions {
        open.extend(t.spawns.iter().copied());
    }
    if r.transitions.iter().any(|t| t.unknown.is_some()) {
        open.extend((0..e.loci.len()).map(|i| LocusDeclId(i as u32)));
    }
    let order = BirthOrder::of(m);
    // Where a locus's exact instances sit in the birth order: one chain,
    // and the first and last positions; `None` across chains.
    let span_of = |l: LocusDeclId| -> Option<(usize, usize, usize)> {
        let mut out: Option<(usize, usize, usize)> = None;
        for (i, inst) in e.locus_instances.iter().enumerate() {
            if inst.decl != l {
                continue;
            }
            let (c, p) = *order.at.get(&i)?;
            out = match out {
                None => Some((c, p, p)),
                Some((c0, lo, hi)) if c0 == c => Some((c, lo.min(p), hi.max(p))),
                Some(_) => return None,
            };
        }
        out
    };
    // Every instance of `to` is registered before any step of `from`
    // runs: all born earlier in one chain, or `to` is `from`'s one
    // instance (whose subscriptions precede its own `birth`).
    let registered = |from: Option<LocusDeclId>, to: LocusDeclId| -> bool {
        let Some(from) = from else { return false };
        if open.contains(&to) || open.contains(&from) {
            return false;
        }
        if from == to {
            return exact.get(&to) == Some(&1);
        }
        match (span_of(to), span_of(from)) {
            (Some((ct, _, last_to)), Some((cf, first_from, _))) => ct == cf && last_to < first_from,
            _ => false,
        }
    };
    let locus_of: BTreeMap<hale_model::FunctionId, LocusDeclId> = r.member_of.iter().map(|x| (x.function, x.locus)).collect();
    // Who receives a send of each subject, as seen from a step of `from`:
    // (subscription, copies) — `Exact(n)` when every one of the locus's
    // `n` instances takes it (unkeyed, no queue bound, registered),
    // `UpTo(n)` when some of them may, `Open` when the population is.
    enum Copies {
        Exact(i64),
        UpTo(i64),
        Open,
    }
    let recipients = |s: SubjectId, from: Option<LocusDeclId>| -> Vec<(usize, Copies)> {
        let text = &e.subjects[s.index()].pattern;
        r.subscribes
            .iter()
            .enumerate()
            .filter(|(_, sub)| sub.subject == s || hale_model::wildcard_match(&e.subjects[sub.subject.index()].pattern, text))
            .map(|(j, sub)| {
                let Some(l) = locus_of.get(&sub.handler).copied() else { return (j, Copies::Open) };
                if open.contains(&l) {
                    return (j, Copies::Open);
                }
                let n = exact.get(&l).copied().unwrap_or(0);
                if sub.key_predicate == KeyPredicate::Any && sub.capacity == Capacity::Unbounded && registered(from, l) {
                    (j, Copies::Exact(n))
                } else {
                    (j, Copies::UpTo(n))
                }
            })
            .collect()
    };

    let torn = idx(&Var::Torn);
    let mut steps: Vec<Step> = Vec::new();
    let push = |steps: &mut Vec<Step>, step: Step| {
        if !steps.contains(&step) {
            steps.push(step);
        }
    };
    let effect_of = |moves: Vec<(usize, i64, Option<i64>)>| -> Vec<Effect> {
        let mut eff: BTreeMap<usize, (i64, Option<i64>)> = BTreeMap::new();
        for (v, lo, hi) in moves {
            let slot = eff.entry(v).or_insert((0, Some(0)));
            slot.0 += lo;
            slot.1 = match (slot.1, hi) {
                (Some(a), Some(b)) => Some(a + b),
                _ => None,
            };
        }
        eff.into_iter().filter(|(_, (lo, hi))| !(*lo == 0 && *hi == Some(0))).map(|(var, (lo, hi))| Effect { var, lo, hi }).collect()
    };
    for (ti, t) in r.transitions.iter().enumerate() {
        // The guards and the lifecycle moves of each step this row is:
        // a birth is one step per exact instance (in the birth order)
        // and one for an instance built outside the tower.
        let mut shapes: Vec<(Vec<Lin>, Vec<(usize, i64, Option<i64>)>)> = Vec::new();
        let alive = |l: LocusDeclId| Lin { terms: vec![(idx(&Var::Born(l)), 1), (idx(&Var::Ended(l)), -1)], konst: -1 };
        let mut teardown = false;
        match &t.trigger {
            Trigger::Main => {
                let v = idx(&Var::Main);
                shapes.push((vec![Lin { terms: vec![(v, -1)], konst: 0 }], vec![(v, 1, Some(1))]));
            }
            // Once per instance, at any time: a default can run before a
            // sibling, or its own fields, exist.
            Trigger::Settle => {
                let l = t.locus.expect("a settle has a locus");
                let settled = idx(&Var::Settled(l));
                let n = exact.get(&l).copied().unwrap_or(0);
                shapes.push((
                    vec![Lin { terms: vec![(settled, -1), (idx(&Var::Spawned(l)), 1)], konst: n - 1 }],
                    vec![(settled, 1, Some(1))],
                ));
            }
            Trigger::Birth => {
                let l = t.locus.expect("a birth has a locus");
                let born = idx(&Var::Born(l));
                let ordered = |d: LocusDeclId| !open.contains(&d) && span_of(d).is_some();
                // An instance's rank among its locus's is its place in the
                // birth order, never in the instance table (sorted by path).
                let rank_of = |i: usize| -> Option<i64> {
                    let (c, p) = *order.at.get(&i)?;
                    let d = e.locus_instances[i].decl;
                    Some(order.chains[c][..=p].iter().filter(|x| e.locus_instances[**x].decl == d).count() as i64)
                };
                for (i, inst) in e.locus_instances.iter().enumerate() {
                    if inst.decl != l {
                        continue;
                    }
                    let mut guard = Vec::new();
                    match rank_of(i).filter(|_| ordered(l)) {
                        // This instance is the `rank`-th of its locus to be born.
                        Some(rank) => guard.push(Lin { terms: vec![(born, -1)], konst: rank - 1 }),
                        None => guard.push(Lin {
                            terms: vec![(born, -1), (idx(&Var::Spawned(l)), 1)],
                            konst: exact.get(&l).copied().unwrap_or(0) - 1,
                        }),
                    }
                    if let Some(&(c, p)) = order.at.get(&i) {
                        if p > 0 {
                            let prev = order.chains[c][p - 1];
                            let d = e.locus_instances[prev].decl;
                            if let Some(prank) = rank_of(prev).filter(|_| ordered(d)) {
                                guard.push(Lin { terms: vec![(idx(&Var::Born(d)), 1)], konst: -prank });
                            }
                        }
                    }
                    shapes.push((guard, vec![(born, 1, Some(1))]));
                }
                if open.contains(&l) {
                    // A built instance: one per spawn.
                    let n = exact.get(&l).copied().unwrap_or(0);
                    shapes.push((
                        vec![Lin { terms: vec![(born, -1), (idx(&Var::Spawned(l)), 1)], konst: n - 1 }],
                        vec![(born, 1, Some(1))],
                    ));
                }
            }
            Trigger::Run => {
                let l = t.locus.expect("a run has a locus");
                shapes.push((
                    vec![Lin { terms: vec![(idx(&Var::Born(l)), 1), (idx(&Var::Ran(l)), -1)], konst: -1 }],
                    vec![(idx(&Var::Ran(l)), 1, Some(1))],
                ));
            }
            Trigger::Teardown => {
                let l = t.locus.expect("a teardown has a locus");
                shapes.push((vec![alive(l)], vec![(idx(&Var::Ended(l)), 1, Some(1)), (torn, 1, Some(1))]));
                teardown = true;
            }
            Trigger::Deliver { subject, handler, site } => {
                let l = t.locus.expect("a delivery has a locus");
                let j = r
                    .subscribes
                    .iter()
                    .position(|s| s.subject == *subject && s.handler == *handler && s.site == *site)
                    .expect("a delivery's subscription");
                let p = idx(&Var::Pending(j));
                shapes.push((
                    vec![alive(l), Lin { terms: vec![(p, 1)], konst: -1 }],
                    vec![(p, -1, Some(-1)), (idx(&Var::Delivered(j)), 1, Some(1))],
                ));
            }
            // A child can fail, and be accepted or released, while its
            // owner is still being built (its params settle before its
            // `birth`): no guard.
            Trigger::Failure { .. } => shapes.push((Vec::new(), vec![(torn, 1, Some(1))])),
            Trigger::Hook { .. } => shapes.push((Vec::new(), Vec::new())),
            Trigger::Serve { .. } => {
                let l = t.locus.expect("a served handler has a locus");
                shapes.push((vec![alive(l)], Vec::new()));
            }
            Trigger::Ingress { .. } => shapes.push((Vec::new(), Vec::new())),
        }
        // What the row owes, builds, or — its outputs unknown — may do to
        // any counter.
        // What the row may send: its outputs, or — its outputs unknown —
        // any subject, any number of times. Each send is a step of its own
        // either way, so another thread's steps fall between them.
        let sent: Vec<(SubjectId, i64, Option<i64>)> = if t.unknown.is_some() {
            (0..e.subjects.len()).map(|i| (SubjectId(i as u32), 0, None)).collect()
        } else {
            t.outputs.iter().map(|o| (o.subject, i64::from(o.lo), o.hi.map(i64::from))).collect()
        };
        let mut owes: Vec<(usize, i64, Option<i64>)> = Vec::new();
        for (sub, lo, hi) in &sent {
            owes.push((idx(&Var::Owed(ti, *sub)), *lo, *hi));
        }
        if t.unknown.is_some() {
            for (v, var) in vars.iter().enumerate() {
                if matches!(var, Var::Spawned(_)) {
                    owes.push((v, 0, None));
                }
            }
        } else {
            for l in &t.spawns {
                owes.push((idx(&Var::Spawned(*l)), 0, None));
            }
        }
        for (guard, life) in &shapes {
            let mut g = guard.clone();
            g.sort();
            g.dedup();
            let effect = effect_of(life.iter().cloned().chain(owes.iter().cloned()).collect());
            push(&mut steps, Step { transition: ti, guard: g, effect, teardown, send: None });
        }
        // Each send, a step of its own. Copies are exact only for a row
        // that runs once its locus is born (its birth, `run`, a delivery, a
        // teardown, a served call): the birth order says who is subscribed
        // then. An `accept`, a `release` or a failure handler can run while
        // its owner's params are still being built, before a later field
        // is even constructed; `fn main` and an arrival belong to no locus.
        let after_birth = matches!(t.trigger, Trigger::Birth | Trigger::Run | Trigger::Deliver { .. } | Trigger::Teardown | Trigger::Serve { .. });
        // (`Settle` is not: a default runs while its locus's fields are
        // still being built, before a later field exists.)
        {
            for (subject, _, _) in &sent {
                let owed = idx(&Var::Owed(ti, *subject));
                let pay = Lin { terms: vec![(owed, 1)], konst: -1 };
                let sends = |exact_ok: bool| -> Vec<(usize, i64, Option<i64>)> {
                    let mut out = vec![(owed, -1, Some(-1)), (idx(&Var::Published(*subject)), 1, Some(1))];
                    for (j, copies) in recipients(*subject, t.locus) {
                        let v = idx(&Var::Pending(j));
                        match copies {
                            Copies::Exact(n) if exact_ok => out.push((v, n, Some(n))),
                            Copies::Exact(n) | Copies::UpTo(n) => out.push((v, 0, Some(n))),
                            Copies::Open => out.push((v, 0, None)),
                        }
                    }
                    out
                };
                let (exact_sends, loose_sends) = (sends(after_birth), sends(false));
                if exact_sends == loose_sends || teardown {
                    push(&mut steps, Step { transition: ti, guard: vec![pay], effect: effect_of(loose_sends), teardown, send: Some(*subject) });
                } else {
                    let mut g1 = vec![pay.clone(), Lin { terms: vec![(torn, -1)], konst: 0 }];
                    g1.sort();
                    let mut g2 = vec![pay, Lin { terms: vec![(torn, 1)], konst: -1 }];
                    g2.sort();
                    push(&mut steps, Step { transition: ti, guard: g1, effect: effect_of(exact_sends), teardown, send: Some(*subject) });
                    push(&mut steps, Step { transition: ti, guard: g2, effect: effect_of(loose_sends), teardown, send: Some(*subject) });
                }
            }
        }
    }
    Sys { vars, steps }
}
