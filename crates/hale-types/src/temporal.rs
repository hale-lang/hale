//! The temporal claims (F.69, LN4; RFC #2332 Tier 2): `require always(P)`,
//! `require before(e₁, e₂)` and `forbid concurrent(e₁, e₂)`, judged over
//! the program's transition system ([`crate::sys`]) through an inductive
//! invariant — the `invariant Q` the author writes, or `P` itself.
//!
//! **The counts.** `published(topic T)` is the counter of `T`'s subject;
//! `pending(topic T [at G])` and `delivered(topic T [at G])` sum the
//! counters of the subscriptions to `T`'s subject (by a handler of a locus
//! of `G`, when `at G` is written); `sending(topic T [at G])` sums the
//! sends of `T` begun and not yet made (by a step of a locus of `G`); `born(G)`, `ran(G)`, `ended(G)` sum
//! the counters of `G`'s loci. An event counts its occurrences: `birth`
//! is `born`, `publish` `published`, `deliver` `delivered`, `run` `ran`,
//! `teardown` `ended`. An atom `L ⋈ R` is one or two linear facts `… ≥ 0`
//! over the counters (`<` is `≤ … − 1` over the integers).
//!
//! **The proof.** An invariant `Inv` is inductive when it holds at the
//! start (every counter zero) and every step keeps each of its atoms:
//! from `Inv` and the step's guard, the atom shifted by the least the step
//! moves it follows, by a linear certificate ([`crate::farkas`]). Then
//! `always(P)` needs `Inv ⊢ P`; `before(e₁, e₂)` needs `Inv, e₁ ≤ 0 ⊢
//! e₂ ≤ 0`; `concurrent(e₁, e₂)` needs `Inv` and the guards of a step of
//! each to contradict. The certificates are what the generated Lean
//! package re-checks (`HaleCore.Temporal`).
//!
//! **The verdicts.** A law whose check fails is `uncertified`, refused at
//! its line naming what failed: the atom the start breaks, the step that
//! leaves the invariant (its declaration as a related location, and why
//! when its outputs are unknown), the atom the invariant does not imply.
//! When a short run of the system reaches a state the claim rules out,
//! the refusal shows it, step by step. Only a claim the start itself
//! breaks is `violated`: the system over-approximates the program, so a
//! run of it is a lead, not a witness.

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use hale_model::{
    ApplicationModel, ClaimIr, ClaimIrTable, EntityRef, LocusDeclId, ProvenanceId, TAtomIr, TCmpIr, TCountIr, TCountKindIr, TLinIr,
    TemporalIr,
};
use hale_syntax::{Diag, Span};

use crate::farkas::{self, Cert};
use crate::judgment::{span_of, Judged};
use crate::sys::{self, Lin, Sys, Var};
use crate::verdict::Verdict;

/// A count's counters: (counter, coefficient 1) each.
/// The loci of a count's `at G`, or `None` for every locus.
fn group_loci(m: &ApplicationModel, c: &TCountIr) -> Option<BTreeSet<LocusDeclId>> {
    let r = &m.relations;
    c.group.as_ref().and_then(|g| g.group).map(|g| {
        r.group_members
            .iter()
            .filter(|x| x.group == g)
            .filter_map(|x| match x.member {
                EntityRef::LocusDecl(l) => Some(l),
                EntityRef::Function(f) => r.member_of.iter().find(|mo| mo.function == f).map(|mo| mo.locus),
                _ => None,
            })
            .collect()
    })
}

pub fn count_vars(m: &ApplicationModel, sys: &Sys, c: &TCountIr) -> Vec<usize> {
    let e = &m.entities;
    let r = &m.relations;
    let loci = group_loci(m, c);
    let subject = c.topic.as_ref().and_then(|t| t.topic).map(|t| e.topics[t.index()].subject);
    let locus_of = |f: hale_model::FunctionId| r.member_of.iter().find(|mo| mo.function == f).map(|mo| mo.locus);
    let mut out = Vec::new();
    match c.kind {
        TCountKindIr::Published => {
            if let Some(s) = subject {
                out.extend(sys.index(&Var::Published(s)));
            }
        }
        TCountKindIr::Pending | TCountKindIr::Delivered => {
            for (j, sub) in r.subscribes.iter().enumerate() {
                if Some(sub.subject) != subject {
                    continue;
                }
                if let Some(ls) = &loci {
                    if !locus_of(sub.handler).is_some_and(|l| ls.contains(&l)) {
                        continue;
                    }
                }
                let v = if c.kind == TCountKindIr::Pending { Var::Pending(j) } else { Var::Delivered(j) };
                out.extend(sys.index(&v));
            }
        }
        TCountKindIr::Sending => {
            for (v, var) in sys.vars.iter().enumerate() {
                let Var::Owed(t, s) = var else { continue };
                if Some(*s) != subject {
                    continue;
                }
                if let Some(ls) = &loci {
                    if !m.relations.transitions[*t].locus.is_some_and(|l| ls.contains(&l)) {
                        continue;
                    }
                }
                out.push(v);
            }
        }
        TCountKindIr::Born | TCountKindIr::Ran | TCountKindIr::Ended => {
            for l in loci.iter().flatten() {
                let v = match c.kind {
                    TCountKindIr::Born => Var::Born(*l),
                    TCountKindIr::Ran => Var::Ran(*l),
                    _ => Var::Ended(*l),
                };
                out.extend(sys.index(&v));
            }
        }
    }
    out.sort_unstable();
    out
}

/// Why a message count cannot be stated over the system's counters, when
/// it cannot: a subscription (of `G`'s loci, under `at G`) takes the topic
/// through a pattern that takes other subjects too, so its counters mix
/// them.
pub fn count_problem(m: &ApplicationModel, c: &TCountIr) -> Option<String> {
    if !matches!(c.kind, TCountKindIr::Pending | TCountKindIr::Delivered) {
        return None;
    }
    let e = &m.entities;
    let r = &m.relations;
    let subject = c.topic.as_ref().and_then(|t| t.topic).map(|t| e.topics[t.index()].subject)?;
    let text = &e.subjects[subject.index()].pattern;
    // Only the subscriptions the count reads: of `G`'s loci under `at G`.
    let loci = group_loci(m, c);
    let locus_of = |f: hale_model::FunctionId| r.member_of.iter().find(|mo| mo.function == f).map(|mo| mo.locus);
    r.subscribes.iter().filter(|sub| loci.as_ref().is_none_or(|ls| locus_of(sub.handler).is_some_and(|l| ls.contains(&l)))).find_map(|sub| {
        let pat = &e.subjects[sub.subject.index()].pattern;
        (sub.subject != subject && hale_model::wildcard_match(pat, text)).then(|| {
            format!(
                "`{}` cannot be counted: `{}` takes it through the pattern `{}`, which takes other subjects too",
                c.display(),
                e.functions[sub.handler.index()].display,
                pat
            )
        })
    })
}

/// The largest constant or coefficient a claim may write: past it, the
/// checker's 64-bit arithmetic could not represent what it derives (a
/// difference, a shift by a step's move), and it would check a different
/// inequality than the one written.
pub const RANGE: i64 = 1 << 31;

/// Why the claim's numbers are out of the checker's range, when one is.
pub fn range_problem(form: &TemporalIr, invariant: &Option<Vec<TAtomIr>>) -> Option<String> {
    let mut atoms: Vec<&TAtomIr> = Vec::new();
    if let TemporalIr::Always(p) = form {
        atoms.extend(p);
    }
    if let Some(q) = invariant {
        atoms.extend(q);
    }
    atoms.iter().flat_map(|a| [&a.lhs, &a.rhs]).find_map(|l| {
        std::iter::once(l.konst)
            .chain(l.terms.iter().map(|(k, _)| *k))
            .find(|n| n.unsigned_abs() > RANGE as u64)
            .map(|n| format!("`{n}` is past the checker's range: a constant or coefficient is at most 2³¹ in size"))
    })
}

/// A linear expression over the counters.
pub fn lin_of(m: &ApplicationModel, sys: &Sys, l: &TLinIr) -> Lin {
    let mut out = Lin::constant(l.konst);
    for (k, c) in &l.terms {
        for v in count_vars(m, sys, c) {
            out = out.add_scaled(&Lin::var(v), *k);
        }
    }
    out
}

/// An atom as facts `… ≥ 0`.
pub fn atom_facts(m: &ApplicationModel, sys: &Sys, a: &TAtomIr) -> Vec<Lin> {
    let l = lin_of(m, sys, &a.lhs);
    let r = lin_of(m, sys, &a.rhs);
    let ge = |x: &Lin, y: &Lin, k: i64| x.add_scaled(y, -1).add_scaled(&Lin::constant(k), 1);
    match a.cmp {
        TCmpIr::Le => vec![ge(&r, &l, 0)],
        TCmpIr::Lt => vec![ge(&r, &l, -1)],
        TCmpIr::Ge => vec![ge(&l, &r, 0)],
        TCmpIr::Gt => vec![ge(&l, &r, -1)],
        TCmpIr::Eq => vec![ge(&r, &l, 0), ge(&l, &r, 0)],
    }
}

/// A predicate's facts, each with the atom it came from.
pub fn pred_facts(m: &ApplicationModel, sys: &Sys, p: &[TAtomIr]) -> Vec<(Lin, usize)> {
    p.iter().enumerate().flat_map(|(i, a)| atom_facts(m, sys, a).into_iter().map(move |f| (f, i))).collect()
}

/// `l` shifted by the least step `i` moves it, or `None` when that is
/// unbounded below.
pub fn shift(sys: &Sys, i: usize, l: &Lin) -> Option<Lin> {
    // Past 64 bits, read as unbounded: refused, never wrapped.
    let mut d: i64 = 0;
    for (v, c) in &l.terms {
        let (lo, hi) = sys.effect(i, *v);
        d = d.checked_add(if *c >= 0 { c.checked_mul(lo)? } else { c.checked_mul(hi?)? })?;
    }
    Some(Lin { terms: l.terms.clone(), konst: l.konst.checked_add(d)? })
}

/// Why an invariant is not inductive, when it is not.
pub enum Failure {
    /// Fact `fact` does not hold at the start.
    Start { fact: usize },
    /// Step `step` can leave fact `fact`; `unbounded` when it moves it
    /// without bound.
    Step { step: usize, fact: usize, unbounded: bool },
}

/// The certificates of an inductive invariant: per step (in the system's
/// order), per fact.
pub type StepCerts = Vec<Vec<Cert>>;

/// Check `inv` inductive over `sys`; the certificates, or the first
/// failure.
pub fn inductive(sys: &Sys, inv: &[Lin]) -> Result<StepCerts, Failure> {
    let zero = vec![0i64; sys.vars.len()];
    for (k, f) in inv.iter().enumerate() {
        if f.eval(&zero) < 0 {
            return Err(Failure::Start { fact: k });
        }
    }
    let mut out: StepCerts = Vec::with_capacity(sys.steps.len());
    for (i, st) in sys.steps.iter().enumerate() {
        let mut hyps: Vec<Lin> = inv.to_vec();
        hyps.extend(st.guard.iter().cloned());
        let mut certs = Vec::with_capacity(inv.len());
        for (k, f) in inv.iter().enumerate() {
            let Some(t) = shift(sys, i, f) else {
                return Err(Failure::Step { step: i, fact: k, unbounded: true });
            };
            // Unmoved: the fact itself, by its own multiplier.
            let cert = if t == *f {
                let mut lambdas = vec![0; hyps.len()];
                lambdas[k] = 1;
                Cert { kappa: 1, lambdas }
            } else {
                match farkas::implies(&hyps, &t) {
                    Some(c) => c,
                    None => return Err(Failure::Step { step: i, fact: k, unbounded: false }),
                }
            };
            debug_assert!(farkas::check(&hyps, &t, &cert));
            certs.push(cert);
        }
        out.push(certs);
    }
    Ok(out)
}

/// What a temporal law's proof is: the invariant's facts and their
/// certificates, and the law's own.
#[derive(Clone, Debug)]
pub struct Proof {
    pub inv: Vec<Lin>,
    pub steps: StepCerts,
    pub tail: Tail,
}

/// The law's own certificates over the invariant.
#[derive(Clone, Debug)]
pub enum Tail {
    /// `always(P)`: P's facts, each from the invariant.
    Always { facts: Vec<Lin>, certs: Vec<Cert> },
    /// `before(e₁, e₂)`: `Inv, −e₁ ≥ 0 ⊢ −e₂ ≥ 0`.
    Before { e1: Lin, e2: Lin, cert: Cert },
    /// `concurrent(e₁, e₂)`: the steps of each, and a certificate per
    /// pair (in `as × bs` order) that the invariant and both guards
    /// contradict.
    Apart { a: Vec<usize>, b: Vec<usize>, certs: Vec<Cert> },
}

/// The steps an event names: those that move its counters up.
pub fn event_steps(sys: &Sys, vars: &[usize]) -> Vec<usize> {
    (0..sys.steps.len())
        .filter(|i| vars.iter().any(|v| sys.effect(*i, *v).1.is_none_or(|h| h > 0)))
        .collect()
}

/// The atom `−1 ≥ 0`.
fn absurd() -> Lin {
    Lin::constant(-1)
}

/// The outcome of one temporal law.
pub enum Outcome {
    Proved(Proof),
    /// The start breaks the claim: violated.
    Broken(String),
    /// Not shown: the reason, and the step and its trace when a run of
    /// the system leaves the invariant or the claim.
    Unproved { reason: String, step: Option<usize>, run: Vec<usize> },
}

/// Judge one law over `sys` (see the module doc).
pub fn prove(m: &ApplicationModel, sys: &Sys, form: &TemporalIr, invariant: &Option<Vec<TAtomIr>>) -> Outcome {
    if let Some(reason) = range_problem(form, invariant) {
        return Outcome::Unproved { reason, step: None, run: Vec::new() };
    }
    let zero = vec![0i64; sys.vars.len()];
    // The claim's own facts.
    let claim_facts: Vec<(Lin, usize)> = match form {
        TemporalIr::Always(p) => pred_facts(m, sys, p),
        _ => Vec::new(),
    };
    if let TemporalIr::Always(p) = form {
        for (f, a) in &claim_facts {
            if f.eval(&zero) < 0 {
                return Outcome::Broken(format!("`{}` does not hold at the start, where every count is zero", atom_display(&p[*a])));
            }
        }
    }
    // The invariant: the written one, else the claim's facts (always),
    // else the event order (`e₂ ≤ e₁`, before), else nothing.
    let (inv, inv_atoms): (Vec<Lin>, Vec<String>) = match (invariant, form) {
        (Some(q), _) => {
            let fs = pred_facts(m, sys, q);
            (fs.iter().map(|(f, _)| f.clone()).collect(), fs.iter().map(|(_, a)| atom_display(&q[*a])).collect())
        }
        (None, TemporalIr::Always(p)) => (claim_facts.iter().map(|(f, _)| f.clone()).collect(), claim_facts.iter().map(|(_, a)| atom_display(&p[*a])).collect()),
        (None, TemporalIr::Before(a, b)) => {
            let e1 = lin_of(m, sys, &TLinIr { terms: vec![(1, a.clone())], konst: 0 });
            let e2 = lin_of(m, sys, &TLinIr { terms: vec![(1, b.clone())], konst: 0 });
            (vec![e1.add_scaled(&e2, -1)], vec![format!("{} <= {}", b.display(), a.display())])
        }
        (None, TemporalIr::Concurrent(..)) => (Vec::new(), Vec::new()),
    };
    let steps = match inductive(sys, &inv) {
        Ok(s) => s,
        Err(Failure::Start { fact }) => {
            return Outcome::Unproved {
                reason: format!("the invariant `{}` does not hold at the start, where every count is zero", inv_atoms[fact]),
                step: None,
                run: Vec::new(),
            };
        }
        Err(Failure::Step { step, fact, unbounded }) => {
            let why = if unbounded { " without bound" } else { "" };
            let written = if invariant.is_some() { "the invariant" } else { "it" };
            let hint = if invariant.is_some() { "" } else { "; state an `invariant` it follows from" };
            let run = search(sys, |s| inv[fact].eval(s) < 0).unwrap_or_default();
            return Outcome::Unproved {
                reason: format!(
                    "{written} is not inductive: {} can leave `{}`{why}{hint}",
                    sys::describe_step(m, sys, step),
                    inv_atoms[fact]
                ),
                step: Some(step),
                run,
            };
        }
    };
    let tail = match form {
        TemporalIr::Always(p) => {
            let mut certs = Vec::new();
            for (f, a) in &claim_facts {
                match farkas::implies(&inv, f) {
                    Some(c) => certs.push(c),
                    None => {
                        return Outcome::Unproved {
                            reason: format!("the invariant does not imply `{}`", atom_display(&p[*a])),
                            step: None,
                            run: search(sys, |s| f.eval(s) < 0).unwrap_or_default(),
                        };
                    }
                }
            }
            Tail::Always { facts: claim_facts.into_iter().map(|(f, _)| f).collect(), certs }
        }
        TemporalIr::Before(a, b) => {
            let e1 = lin_of(m, sys, &TLinIr { terms: vec![(1, a.clone())], konst: 0 });
            let e2 = lin_of(m, sys, &TLinIr { terms: vec![(1, b.clone())], konst: 0 });
            let neg = |l: &Lin| Lin::default().add_scaled(l, -1);
            let mut hyps = inv.clone();
            hyps.push(neg(&e1));
            match farkas::implies(&hyps, &neg(&e2)) {
                Some(cert) => Tail::Before { e1, e2, cert },
                None => {
                    return Outcome::Unproved {
                        reason: format!("the invariant does not show `{}` never happens while `{}` has not", b.display(), a.display()),
                        step: None,
                        run: search(sys, |s| e2.eval(s) >= 1 && e1.eval(s) <= 0).unwrap_or_default(),
                    };
                }
            }
        }
        TemporalIr::Concurrent(a, b) => {
            let va = count_vars(m, sys, a);
            let vb = count_vars(m, sys, b);
            let sa = event_steps(sys, &va);
            let sb = event_steps(sys, &vb);
            let mut certs = Vec::new();
            for &i in &sa {
                for &j in &sb {
                    let mut hyps = inv.clone();
                    hyps.extend(sys.steps[i].guard.iter().cloned());
                    hyps.extend(sys.steps[j].guard.iter().cloned());
                    match farkas::implies(&hyps, &absurd()) {
                        Some(c) => certs.push(c),
                        None => {
                            let (gi, gj) = (sys.steps[i].guard.clone(), sys.steps[j].guard.clone());
                            let both = |s: &[i64]| gi.iter().all(|g| g.eval(s) >= 0) && gj.iter().all(|g| g.eval(s) >= 0);
                            return Outcome::Unproved {
                                reason: format!(
                                    "{} and {} can both be enabled in one state{}",
                                    sys::describe_step(m, sys, i),
                                    sys::describe_step(m, sys, j),
                                    if invariant.is_some() { " the invariant allows" } else { "; state an `invariant` that rules it out" }
                                ),
                                step: Some(j),
                                run: search(sys, both).unwrap_or_default(),
                            };
                        }
                    }
                }
            }
            Tail::Apart { a: sa, b: sb, certs }
        }
    };
    Outcome::Proved(Proof { inv, steps, tail })
}

fn atom_display(a: &TAtomIr) -> String {
    format!("{} {} {}", a.lhs.display(), a.cmp.as_str(), a.rhs.display())
}

/// A short run of the system (each step moving each counter by the top
/// of its interval, or the bottom) from the start to a state `bad` holds
/// at: the steps, in order. Bounded in depth and states; `None` when none
/// is found.
pub fn search(sys: &Sys, bad: impl Fn(&[i64]) -> bool) -> Option<Vec<usize>> {
    const DEPTH: usize = 10;
    const STATES: usize = 20_000;
    let start = vec![0i64; sys.vars.len()];
    if bad(&start) {
        return Some(Vec::new());
    }
    let mut seen: BTreeMap<Vec<i64>, (Option<Vec<i64>>, usize)> = BTreeMap::new();
    seen.insert(start.clone(), (None, usize::MAX));
    let mut q: VecDeque<(Vec<i64>, usize)> = VecDeque::new();
    q.push_back((start, 0));
    while let Some((s, depth)) = q.pop_front() {
        if depth >= DEPTH {
            continue;
        }
        for (i, st) in sys.steps.iter().enumerate() {
            if !st.guard.iter().all(|g| g.eval(&s) >= 0) {
                continue;
            }
            for full in [true, false] {
                let mut t = s.clone();
                let mut ok = true;
                for e in &st.effect {
                    let d = if full {
                        match e.hi {
                            Some(h) => h,
                            None => e.lo + 1,
                        }
                    } else {
                        e.lo
                    };
                    t[e.var] += d;
                    if t[e.var] < 0 {
                        ok = false;
                    }
                }
                if !ok || seen.contains_key(&t) {
                    continue;
                }
                seen.insert(t.clone(), (Some(s.clone()), i));
                if bad(&t) {
                    let mut run = Vec::new();
                    let mut cur = t;
                    while let Some((Some(prev), step)) = seen.get(&cur).cloned() {
                        run.push(step);
                        cur = prev;
                    }
                    run.reverse();
                    return Some(run);
                }
                if seen.len() > STATES {
                    return None;
                }
                q.push_back((t, depth + 1));
            }
        }
    }
    None
}

/// Judge every temporal law of the table.
pub fn judge_temporal(table: &ClaimIrTable, model: &ApplicationModel, source_bases: &[u32]) -> Vec<Judged> {
    let mut out = Vec::new();
    if !table.rows.iter().any(|r| matches!(r.law, ClaimIr::Temporal { .. })) {
        return out;
    }
    let claim_span = |pid: ProvenanceId| -> Span { span_of(&table.provenance, source_bases, pid) };
    let model_span = |pid: ProvenanceId| -> Span { span_of(&model.provenance, source_bases, pid) };
    let sys = sys::derive(model);
    let group_decl_names: Vec<&str> = model.entities.groups.iter().map(|g| g.display.as_str()).collect();
    for row in &table.rows {
        let ClaimIr::Temporal { form, invariant } = &row.law else { continue };
        let row_span = claim_span(row.provenance);
        let judged = |verdict: Verdict, diags: Vec<Diag>| Judged { ordinal: row.ordinal, verdict, diags, foreign: Vec::new() };
        // ---- validation: every operand names something ----
        let mut diags = Vec::new();
        for c in hale_model::claim_ir::temporal_counts(form, invariant) {
            if let Some(t) = &c.topic {
                if t.topic.is_none() {
                    diags.push(Diag::ty(
                        claim_span(t.provenance),
                        format!("claim `{}` names topic `{}`, which is never declared", row.name, t.name.display),
                    ));
                }
            }
            if let Some(g) = &c.group {
                if g.group.is_none() {
                    let mut near: Vec<&&str> = group_decl_names.iter().filter(|n| crate::effects::close(n, &g.name.display)).collect();
                    near.sort();
                    let hint = near.first().map(|n| format!(" Did you mean `{n}`?")).unwrap_or_default();
                    diags.push(Diag::ty(
                        claim_span(g.provenance),
                        format!(
                            "claim `{}` names group `{}`, which is never declared. Add `group {} = {{ … }};` at the top level.{}",
                            row.name, g.name.display, g.name.display, hint
                        ),
                    ));
                } else if !crate::judgment::domain_is_judgable(table, g) {
                    out.push(judged(Verdict::Invalid, Vec::new()));
                    diags.clear();
                    break;
                }
            }
        }
        if out.last().is_some_and(|j: &Judged| j.ordinal == row.ordinal) {
            continue;
        }
        if !diags.is_empty() {
            out.push(judged(Verdict::Invalid, diags));
            continue;
        }
        if let Some(why) = hale_model::claim_ir::temporal_counts(form, invariant).into_iter().find_map(|c| count_problem(model, c)) {
            out.push(judged(Verdict::Uncertified, vec![Diag::ty(row_span, format!("claim `{}` is uncertified: {why}", row.name))]));
            continue;
        }
        match prove(model, &sys, form, invariant) {
            Outcome::Proved(_) => out.push(judged(Verdict::Holds, Vec::new())),
            Outcome::Broken(why) => {
                out.push(judged(Verdict::Violated, vec![Diag::ty(row_span, format!("claim `{}` is violated: {why}", row.name))]));
            }
            Outcome::Unproved { reason, step, run } => {
                let mut msg = format!("claim `{}` is uncertified: {reason}", row.name);
                if let Some(i) = step {
                    let t = &model.relations.transitions[sys.steps[i].transition];
                    if let Some(u) = &t.unknown {
                        msg.push_str(&format!(" (its outputs are unknown: {u})"));
                    }
                }
                if !run.is_empty() {
                    msg.push_str(&format!(
                        ". A run of the transition system gets there: {}",
                        run.iter().map(|i| sys::describe_step(model, &sys, *i)).collect::<Vec<_>>().join(", then ")
                    ));
                }
                let mut d = Diag::ty(row_span, msg);
                // Where a step is: a send at its send site, any other at
                // its declaration, and the sites of what it sends.
                let place = |i: usize| -> hale_model::ProvenanceId {
                    let t = &model.relations.transitions[sys.steps[i].transition];
                    match sys.steps[i].send {
                        Some(sub) => t.outputs.iter().find(|o| o.subject == sub).map_or(t.provenance, |o| o.site),
                        None => t.provenance,
                    }
                };
                if let Some(i) = step {
                    d = d.with_related(model_span(place(i)), format!("the step: {}", sys::describe_step(model, &sys, i)));
                    if sys.steps[i].send.is_none() {
                        let t = &model.relations.transitions[sys.steps[i].transition];
                        for o in &t.outputs {
                            if o.site != t.provenance {
                                d = d.with_related(model_span(o.site), format!("it sends `{}` here", sys::subject_display(model, o.subject)));
                            }
                        }
                    }
                }
                for i in run.iter().filter(|i| Some(**i) != step) {
                    d = d.with_related(model_span(place(*i)), format!("on the run: {}", sys::describe_step(model, &sys, *i)));
                }
                out.push(judged(Verdict::Uncertified, vec![d]));
            }
        }
    }
    out
}
