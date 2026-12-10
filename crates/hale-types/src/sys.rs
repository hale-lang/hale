//! The transition system `Sys` of a program (F.69, LN4; RFC #2332 Tier 2):
//! a finite description over natural-number counters, read off the
//! model's `transitions`, `subscribes`, instances and the lifecycle's
//! birth-before-handler order.
//!
//! **A state** is a valuation of the counters, all zero at the start:
//!
//! | counter | counts |
//! |---|---|
//! | `published(s)` | messages put on subject `s`: the program's sends and arrivals from outside |
//! | `pending(j)` | messages subscription `j` holds for the instances of its locus, not yet handled |
//! | `delivered(j)` | deliveries of subscription `j` its handler has taken |
//! | `born(L)` | births of instances of locus `L` |
//! | `ran(L)` | `run`s of instances of `L` begun |
//! | `ended(L)` | teardowns of instances of `L` |
//! | `spawned(L)` | instances of `L` built outside the static tower |
//! | `main` | whether `fn main` has run |
//!
//! Everything else is abstracted away and never read: payload values and
//! keys, the order of a queue, which instance of a locus takes a delivery
//! (the counters are per declaration, summed over its instances), the
//! values of locus state (a transition's `writes` names them), time.
//!
//! **A step** is one row of `transitions`, taken whole: its guard (a
//! conjunction of linear atoms `Σ cᵢ·xᵢ + k ≥ 0`) holds, and each counter
//! moves by an amount in its interval `lo..=hi` (`hi` unbounded for a
//! send in a loop). A birth needs an instance left to bear (`born(L) <
//! n + spawned(L)`, `n` the exact instances); a `run` and a teardown one
//! born and not yet run or ended; a delivery an instance born and not
//! ended, and a pending message; `fn main` that it has not run. A
//! delivery takes one message (`pending(j) - 1`, `delivered(j) + 1`).
//! Every send of `s` adds to `published(s)` and to `pending(j)` of each
//! subscription `j` whose pattern matches `s`: as many as its locus has
//! instances when that is exact (an unkeyed subscription with no queue
//! bound, of a locus with `n` exact instances and none built elsewhere),
//! else anywhere from none to that many. A step whose outputs are
//! `unknown` may move every `published`, `pending` and `spawned` by any
//! amount: what a claim reads of it, it reads as unbounded.
//!
//! A step's sends land at its end. That is sound for the claims that read
//! the system: a send only adds to counters other steps' guards ask to be
//! large enough, so a step another thread takes between two of a
//! handler's sends is also enabled after them, and a state a handler
//! passes through halfway is a step's end with fewer sends — which the
//! safety checks cover by reading every output down to zero.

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
    Main,
    /// Whether some instance has begun a teardown or a recovery: after
    /// that a send's copies are read down to none.
    Torn,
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
    /// The value at a valuation.
    pub fn eval(&self, at: &[i64]) -> i64 {
        self.konst + self.terms.iter().map(|(v, a)| a * at[*v]).sum::<i64>()
    }
}

/// How far one step moves one counter: `lo..=hi` taken whole, `hi`
/// `None` unbounded; `plo` is the low end of a step stopped short of its
/// sends (its lifecycle moves made, none of its sends), the halfway
/// states a safety claim must cover.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Effect {
    pub var: usize,
    pub lo: i64,
    pub plo: i64,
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
    /// A teardown: a progress claim speaks of the program before it.
    pub teardown: bool,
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

    /// The low end of step `i`'s move of counter `v` when it stops short
    /// of its sends.
    pub fn partial_lo(&self, i: usize, v: usize) -> i64 {
        match self.steps[i].effect.binary_search_by(|e| e.var.cmp(&v)) {
            Ok(k) => self.steps[i].effect[k].plo,
            Err(_) => 0,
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
            Var::Main => "main".to_string(),
            Var::Torn => "torn".to_string(),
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
    let t = &m.relations.transitions[sys.steps[i].transition];
    let e = &m.entities;
    let locus = t.locus.map(|l| e.loci[l.index()].display.clone()).unwrap_or_default();
    match &t.trigger {
        Trigger::Main => "`fn main`".to_string(),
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
        vars.extend([Var::Born(l), Var::Ran(l), Var::Ended(l), Var::Spawned(l)]);
    }
    vars.push(Var::Main);
    vars.push(Var::Torn);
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

    let mut steps: Vec<Step> = Vec::new();
    for (ti, t) in r.transitions.iter().enumerate() {
        // The guards and the lifecycle effect of each step this row is:
        // a birth is one step per exact instance (in the birth order)
        // and one for an instance built outside the tower.
        let mut shapes: Vec<(Vec<Lin>, Vec<(usize, i64, Option<i64>)>)> = Vec::new();
        let alive = |l: LocusDeclId| Lin { terms: vec![(idx(&Var::Born(l)), 1), (idx(&Var::Ended(l)), -1)], konst: -1 };
        let mut teardown = false;
        let mut disturbs = false;
        match &t.trigger {
            Trigger::Main => {
                let v = idx(&Var::Main);
                shapes.push((vec![Lin { terms: vec![(v, -1)], konst: 0 }], vec![(v, 1, Some(1))]));
            }
            Trigger::Birth => {
                let l = t.locus.expect("a birth has a locus");
                let born = idx(&Var::Born(l));
                let ordered = |d: LocusDeclId| !open.contains(&d) && span_of(d).is_some();
                let mut rank = 0i64;
                for (i, inst) in e.locus_instances.iter().enumerate() {
                    if inst.decl != l {
                        continue;
                    }
                    rank += 1;
                    let mut guard = Vec::new();
                    if ordered(l) {
                        // This instance is the `rank`-th of its locus to be born.
                        guard.push(Lin { terms: vec![(born, -1)], konst: rank - 1 });
                    } else {
                        guard.push(Lin { terms: vec![(born, -1), (idx(&Var::Spawned(l)), 1)], konst: exact.get(&l).copied().unwrap_or(0) - 1 });
                    }
                    if let Some(&(c, p)) = order.at.get(&i) {
                        if p > 0 {
                            let prev = order.chains[c][p - 1];
                            let d = e.locus_instances[prev].decl;
                            if ordered(d) {
                                let prank = e.locus_instances[..=prev].iter().filter(|x| x.decl == d).count() as i64;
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
                shapes.push((vec![alive(l)], vec![(idx(&Var::Ended(l)), 1, Some(1)), (idx(&Var::Torn), 1, Some(1))]));
                teardown = true;
                disturbs = true;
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
            Trigger::Failure { .. } => {
                let l = t.locus.expect("a failure handler has a locus");
                shapes.push((vec![alive(l)], vec![(idx(&Var::Torn), 1, Some(1))]));
                disturbs = true;
            }
            Trigger::Hook { .. } | Trigger::Serve { .. } => {
                let l = t.locus.expect("a hook has a locus");
                shapes.push((vec![alive(l)], Vec::new()));
            }
            Trigger::Ingress { .. } => shapes.push((Vec::new(), Vec::new())),
        }
        // What the step sends: exact copies hold only while nothing has
        // been torn down or recovered (`torn` = 0); a step that tears
        // down or recovers, and every step once something has, reads
        // every copy down to none.
        let sends = |exact_ok: bool| -> Vec<(usize, i64, Option<i64>)> {
            let mut out = Vec::new();
            if t.unknown.is_some() {
                for (v, var) in vars.iter().enumerate() {
                    if matches!(var, Var::Published(_) | Var::Pending(_) | Var::Spawned(_)) {
                        out.push((v, 0, None));
                    }
                }
                return out;
            }
            for o in &t.outputs {
                let (lo, hi) = (i64::from(o.lo), o.hi.map(i64::from));
                out.push((idx(&Var::Published(o.subject)), lo, hi));
                for (j, copies) in recipients(o.subject, t.locus) {
                    let v = idx(&Var::Pending(j));
                    match copies {
                        Copies::Exact(n) if exact_ok => out.push((v, lo * n, hi.map(|h| h * n))),
                        Copies::Exact(n) | Copies::UpTo(n) => out.push((v, 0, hi.map(|h| h * n))),
                        Copies::Open => out.push((v, 0, None)),
                    }
                }
            }
            for l in &t.spawns {
                out.push((idx(&Var::Spawned(*l)), 0, None));
            }
            out
        };
        let exact_sends = sends(true);
        let loose_sends = sends(false);
        let torn = idx(&Var::Torn);
        let variants: Vec<(Option<Lin>, &Vec<(usize, i64, Option<i64>)>)> = if exact_sends == loose_sends || disturbs {
            vec![(None, &loose_sends)]
        } else {
            vec![
                (Some(Lin { terms: vec![(torn, -1)], konst: 0 }), &exact_sends),
                (Some(Lin { terms: vec![(torn, 1)], konst: -1 }), &loose_sends),
            ]
        };
        for (guard, life) in &shapes {
            for (extra, sent) in &variants {
                // (lo, plo, hi): a send's low end counts whole, never
                // halfway.
                let mut eff: BTreeMap<usize, (i64, i64, Option<i64>)> = BTreeMap::new();
                for ((v, lo, hi), is_send) in life.iter().map(|x| (x, false)).chain(sent.iter().map(|x| (x, true))) {
                    let slot = eff.entry(*v).or_insert((0, 0, Some(0)));
                    slot.0 += lo;
                    if !is_send {
                        slot.1 += lo;
                    }
                    slot.2 = match (slot.2, hi) {
                        (Some(a), Some(b)) => Some(a + b),
                        _ => None,
                    };
                }
                let effect: Vec<Effect> = eff
                    .into_iter()
                    .filter(|(_, (lo, plo, hi))| !(*lo == 0 && *plo == 0 && *hi == Some(0)))
                    .map(|(var, (lo, plo, hi))| Effect { var, lo, plo, hi })
                    .collect();
                let mut g = guard.clone();
                g.extend(extra.iter().cloned());
                g.sort();
                g.dedup();
                let step = Step { transition: ti, guard: g, effect, teardown };
                if !steps.contains(&step) {
                    steps.push(step);
                }
            }
        }
    }
    Sys { vars, steps }
}
