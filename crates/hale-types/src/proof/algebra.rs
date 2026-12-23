//! Proof-producing algebraic normalization, guarded signed-word reasoning,
//! domain-aware counterexamples and independent certificate replay.
//!
//! Default verification continues to use the lightweight `entails` check so
//! normal `hale check` and `hale verify` runs incur zero compile overhead.
pub mod lean_emit;
pub(crate) mod linear;
pub mod replay;
pub mod ring;
pub(crate) mod signed;

pub use lean_emit::{emit_lean_statement_and_proof, render_cond, render_word};
pub use replay::{replay, ReplayError};
pub use ring::mod_inv_u64;

use super::{
    decide::mask,
    diagnostic::{limit, INPUTS, NODES, STEPS},
};
use hale_model::{
    proof::{
        algebra::{Derivation, DomainError, InputDomain, Limits, Proof, SignedProof, WellDefined},
        meaning::{Carrier, ConversionKind, Kind, Meaning, Meanings, Overflow, Returned, Site},
        Body, Compare, Condition, Formula, Reference, Term, Word,
    },
    FunctionId,
};
use hale_syntax::error::ProofBudget;
use std::collections::{BTreeMap, BTreeSet};

const TERMS: usize = 24;
const DEGREE: usize = 16;
const MONOMIALS: usize = 128;
type Poly = BTreeMap<Vec<usize>, u64>;
const WORK: usize = 4096;
const FACTS: usize = 64;

struct Work<'a> {
    remaining: usize,
    limits: &'a mut Vec<ProofBudget>,
}

impl Work<'_> {
    fn spend(&mut self) -> Option<()> {
        if self.remaining == 0 {
            self.record("polynomial_steps", WORK, WORK + 1);
            return None;
        }
        self.remaining -= 1;
        Some(())
    }
    fn record(&mut self, name: &'static str, budget: usize, requested: usize) {
        if !self.limits.iter().any(|b| b.name == name) {
            self.limits.push(limit(name, budget, requested));
        }
    }
}

fn add(fuel: &mut Work<'_>, p: &mut Poly, key: Vec<usize>, delta: u64) -> Option<()> {
    let n = p.get(&key).copied().unwrap_or(0).wrapping_add(delta);
    if n == 0 {
        p.remove(&key);
    } else {
        p.insert(key, n);
    }
    if p.len() > MONOMIALS {
        fuel.record("monomials", MONOMIALS, p.len());
    }
    (p.len() <= MONOMIALS).then_some(())
}

fn polynomial(t: &Term, aliases: &BTreeMap<usize, Term>, fuel: &mut Work<'_>) -> Option<Poly> {
    fuel.spend()?;
    let mut p = Poly::new();
    match t {
        Term::Lit(x) => add(fuel, &mut p, vec![], *x as u64)?,
        Term::Arg(i) => match aliases.get(i).unwrap_or(t) {
            Term::Arg(j) => add(fuel, &mut p, vec![*j], 1)?,
            Term::Lit(k) => add(fuel, &mut p, vec![], *k as u64)?,
            _ => return None,
        },
        Term::Neg(x) => {
            p = polynomial(x, aliases, fuel)?;
            for v in p.values_mut() {
                *v = v.wrapping_neg();
            }
        }
        Term::Add(x, y) | Term::Sub(x, y) => {
            p = polynomial(x, aliases, fuel)?;
            for (key, v) in polynomial(y, aliases, fuel)? {
                add(
                    fuel,
                    &mut p,
                    key,
                    if matches!(t, Term::Sub(..)) {
                        v.wrapping_neg()
                    } else {
                        v
                    },
                )?
            }
        }
        Term::Mul(x, y) => {
            let lhs = polynomial(x, aliases, fuel)?;
            let rhs = polynomial(y, aliases, fuel)?;
            for (a, u) in &lhs {
                for (b, v) in &rhs {
                    fuel.spend()?;
                    if a.len() + b.len() > DEGREE {
                        fuel.record("polynomial_degree", DEGREE, a.len() + b.len());
                        return None;
                    }
                    let mut key = a.clone();
                    key.extend(b);
                    key.sort_unstable();
                    add(fuel, &mut p, key, u.wrapping_mul(*v))?
                }
            }
        }
        Term::BitAnd(..)
        | Term::BitOr(..)
        | Term::BitXor(..)
        | Term::Shl(..)
        | Term::Shr(..)
        | Term::BitNot(..)
        | Term::If(..)
        | Term::Repeat(..) => return None,
    }
    Some(p)
}

// Each bit is a possible order (<, =, >). Propagate only relations
// that hold for all surviving choices of the two incident comparisons.
fn compose(x: u8, y: u8) -> u8 {
    if x & 1 != 0 && y & 4 != 0 || x & 4 != 0 && y & 1 != 0 {
        return 7;
    }
    let mut out = x & y;
    if x & 2 != 0 {
        out |= y
    }
    if y & 2 != 0 {
        out |= x
    }
    out
}

pub(super) fn entails(
    op: Compare,
    a: &Term,
    b: &Term,
    facts: &[(Condition<usize>, bool)],
    limits: &mut Vec<ProofBudget>,
) -> bool {
    let mut aliases = BTreeMap::new();
    if facts.len() > FACTS {
        limits.push(limit("comparison_facts", FACTS, facts.len()));
    }
    if !facts.is_empty() && facts.len() <= FACTS {
        let mut terms = vec![a, b];
        let mut edges = vec![];
        for (p, yes) in facts {
            let Condition::Compare(c, x, y) = p else {
                continue;
            };
            let mut index = |t| {
                if let Some(i) = terms.iter().position(|v| *v == t) {
                    i
                } else {
                    terms.push(t);
                    terms.len() - 1
                }
            };
            let i = index(x);
            let j = index(y);
            if terms.len() > TERMS {
                limits.push(limit("comparison_terms", TERMS, terms.len()));
                return false;
            }
            edges.push((i, j, if *yes { *c } else { c.negate() }));
        }
        let n = terms.len();
        let mut r = [[7u8; TERMS]; TERMS];
        for (i, x) in terms.iter().enumerate() {
            r[i][i] = 2;
            for (j, y) in terms.iter().enumerate() {
                if let (Term::Lit(u), Term::Lit(v)) = (x, y) {
                    r[i][j] = if u < v {
                        1
                    } else if u == v {
                        2
                    } else {
                        4
                    };
                }
            }
        }
        for (i, j, c) in edges {
            r[i][j] &= mask(c);
            r[j][i] &= mask(c.reverse());
        }
        loop {
            let mut changed = false;
            for k in 0..n {
                for i in 0..n {
                    if r[i][k] == 7 {
                        continue;
                    }
                    for j in 0..n {
                        let reach = r[i][j] & compose(r[i][k], r[k][j]);
                        if reach == 0 {
                            return true;
                        }
                        if reach != r[i][j] {
                            r[i][j] = reach;
                            changed = true;
                        }
                    }
                }
            }
            if r[0][1] & !mask(op) == 0 {
                return true;
            }
            if !changed {
                break;
            }
        }
        for (i, t) in terms.iter().enumerate() {
            let Term::Arg(x) = t else { continue };
            let mut best = *x;
            for (j, other) in terms.iter().enumerate() {
                if r[i][j] != 2 {
                    continue;
                }
                match other {
                    Term::Lit(v) => {
                        aliases.insert(*x, Term::Lit(*v));
                        break;
                    }
                    Term::Arg(y) => best = best.min(*y),
                    _ => {}
                }
            }
            aliases.entry(*x).or_insert(Term::Arg(best));
        }
    }
    if !op.holds(0, 0) {
        return false;
    }
    let mut fuel = Work {
        remaining: WORK,
        limits,
    };
    matches!(
        (polynomial(a, &aliases, &mut fuel), polynomial(b, &aliases, &mut fuel)),
        (Some(l), Some(r)) if l == r
    )
}

// ---------------------------------------------------------------------------
// Opt-in proof-producing algebraic normalization & guarded signed reasoning
// ---------------------------------------------------------------------------

#[derive(Clone, Debug)]
pub enum Failure {
    InvalidDomain(DomainError),
    InvalidFormula(String),
    Counterexample(Vec<i64>),
    Exhausted {
        obligation: Condition<usize>,
        positive: bool,
        assumptions: Vec<(Condition<usize>, bool)>,
        budgets: Vec<ProofBudget>,
    },
    Unresolved {
        obligation: Condition<usize>,
        positive: bool,
        assumptions: Vec<(Condition<usize>, bool)>,
        unsupported: Vec<&'static str>,
        budgets: Vec<ProofBudget>,
    },
}

struct Leaf {
    goal: Condition<usize>,
    positive: bool,
    facts: Vec<(Condition<usize>, bool)>,
    limits: Vec<ProofBudget>,
}

struct ProofSearch {
    remaining: usize,
    exhausted: bool,
    record: bool,
    first: Option<Leaf>,
}

impl ProofSearch {
    fn new(record: bool) -> Self {
        Self {
            remaining: STEPS,
            exhausted: false,
            record,
            first: None,
        }
    }

    fn fail(
        &mut self,
        goal: &Condition<usize>,
        positive: bool,
        facts: &[(Condition<usize>, bool)],
        limits: Vec<ProofBudget>,
    ) {
        if self.record && self.first.is_none() {
            self.first = Some(Leaf {
                goal: goal.clone(),
                positive,
                facts: facts.to_vec(),
                limits,
            });
        }
    }

    fn into_failure(self, fallback_goal: &Condition<usize>) -> Failure {
        let leaf = self.first.unwrap_or_else(|| Leaf {
            goal: fallback_goal.clone(),
            positive: true,
            facts: Vec::new(),
            limits: Vec::new(),
        });
        let mut budgets = vec![ProofBudget {
            name: "proof_steps",
            configured: STEPS,
            consumed: STEPS - self.remaining,
            exhausted: self.exhausted,
            requested: self.exhausted.then_some(STEPS + 1),
        }];
        budgets.extend(leaf.limits);
        if budgets.iter().any(|b| b.exhausted) {
            return Failure::Exhausted {
                obligation: leaf.goal,
                positive: leaf.positive,
                assumptions: leaf.facts,
                budgets,
            };
        }
        let mut unsupported = Vec::new();
        if matches!(
            &leaf.goal,
            Condition::Compare(Compare::Ge | Compare::Gt | Compare::Le | Compare::Lt, a, b)
            if [a, b].iter().any(|t| matches!(t, Term::Sub(..) | Term::Add(..) | Term::Mul(..) | Term::Neg(..)))
        ) {
            unsupported.push("signed_order_over_wrapping_arithmetic");
        }
        Failure::Unresolved {
            obligation: leaf.goal,
            positive: leaf.positive,
            assumptions: leaf.facts,
            unsupported,
            budgets,
        }
    }
}

fn split_cond_guard(c: &Condition<usize>) -> Option<Condition<usize>> {
    match c {
        Condition::Bool(_) => None,
        Condition::Compare(_, a, b) => split_guard(a).or_else(|| split_guard(b)),
        Condition::Not(p) => split_cond_guard(p),
        Condition::And(a, b) | Condition::Or(a, b) | Condition::Implies(a, b) => {
            split_cond_guard(a).or_else(|| split_cond_guard(b))
        }
    }
}

fn split_guard(t: &Term) -> Option<Condition<usize>> {
    match t {
        Term::If(p, ..) => split_cond_guard(p).or_else(|| Some(*p.clone())),
        Term::Repeat(n, ..) => {
            split_guard(n).or_else(|| Some(Condition::Compare(Compare::Gt, *n.clone(), Term::Lit(0))))
        }
        Term::Neg(x) | Term::BitNot(x) | Term::Shl(x, _) | Term::Shr(x, _) => split_guard(x),
        Term::Add(x, y)
        | Term::Sub(x, y)
        | Term::Mul(x, y)
        | Term::BitAnd(x, y)
        | Term::BitOr(x, y)
        | Term::BitXor(x, y) => {
            split_guard(x).or_else(|| split_guard(y))
        }
        Term::Lit(_) | Term::Arg(_) => None,
    }
}

fn prove_erased_repeats_defined(
    cond: &Condition<usize>,
    guard: &Condition<usize>,
    domains: &[InputDomain],
    result_domain: Option<&InputDomain>,
    facts: &[(Condition<usize>, bool)],
    cfg: &Limits,
) -> Option<Vec<SignedProof>> {
    let mut erased = Vec::new();
    replay::collect_erased_repeats_in_cond(cond, guard, domains, result_domain, &mut erased)
        .ok()?;
    let mut certs = Vec::with_capacity(erased.len());
    for (c_spec, x_term) in erased {
        let mut limits = Vec::new();
        let sp = signed::certify_compare_defined(
            &x_term,
            &x_term,
            Some(c_spec),
            domains,
            result_domain,
            facts,
            cfg,
            &mut limits,
        )?;
        certs.push(sp);
    }
    Some(certs)
}

fn prove_cond_defined(
    cond: &Condition<usize>,
    domains: &[InputDomain],
    result_domain: Option<&InputDomain>,
    facts: &mut Vec<(Condition<usize>, bool)>,
    cfg: &Limits,
    depth: usize,
    search: &mut ProofSearch,
) -> Option<WellDefined> {
    if ring::cond_is_total_wrapping_i64(cond, domains, result_domain) {
        return Some(WellDefined::Total);
    }
    if search.remaining == 0 {
        search.exhausted = true;
        return None;
    }
    search.remaining -= 1;
    if depth > cfg.max_depth {
        return None;
    }

    match cond {
        Condition::Bool(_) => Some(WellDefined::Total),
        Condition::Not(p) => {
            let inner =
                prove_cond_defined(p, domains, result_domain, facts, cfg, depth + 1, search)?;
            Some(WellDefined::Not(inner.into()))
        }
        Condition::And(a, b) | Condition::Implies(a, b) => {
            if let Some(sc) =
                probe_derivation(a, false, domains, result_domain, facts, cfg, depth + 1, search)
            {
                return Some(WellDefined::AlwaysShortCircuits(sc.into()));
            }
            let left =
                prove_cond_defined(a, domains, result_domain, facts, cfg, depth + 1, search)?;
            let saved = facts.len();
            replay::assume_push(facts, a, true);
            let right_res =
                prove_cond_defined(b, domains, result_domain, facts, cfg, depth + 1, search);
            facts.truncate(saved);
            Some(WellDefined::ShortCircuit {
                left: left.into(),
                right: right_res?.into(),
            })
        }
        Condition::Or(a, b) => {
            if let Some(sc) =
                probe_derivation(a, true, domains, result_domain, facts, cfg, depth + 1, search)
            {
                return Some(WellDefined::AlwaysShortCircuits(sc.into()));
            }
            let left =
                prove_cond_defined(a, domains, result_domain, facts, cfg, depth + 1, search)?;
            let saved = facts.len();
            replay::assume_push(facts, a, false);
            let right_res =
                prove_cond_defined(b, domains, result_domain, facts, cfg, depth + 1, search);
            facts.truncate(saved);
            Some(WellDefined::ShortCircuit {
                left: left.into(),
                right: right_res?.into(),
            })
        }
        Condition::Compare(_, a, b) => {
            let mut limits = Vec::new();
            if let Some(sp) = signed::certify_compare_defined(
                a,
                b,
                None,
                domains,
                result_domain,
                facts,
                cfg,
                &mut limits,
            ) {
                return Some(WellDefined::Compare(Box::new(sp)));
            }
            if let Some(unreach) = probe_derivation(
                &Condition::Bool(false),
                true,
                domains,
                result_domain,
                facts,
                cfg,
                depth + 1,
                search,
            ) {
                return Some(WellDefined::Unreachable(unreach.into()));
            }
            let guard = split_guard(a).or_else(|| split_guard(b))?;
            let guard_defined =
                prove_cond_defined(&guard, domains, result_domain, facts, cfg, depth + 1, search)?;

            let sub_true = replay::select_cond_branch(cond, &guard, true);
            let saved = facts.len();
            replay::assume_push(facts, &guard, true);
            let wt_res = prove_cond_defined(
                &sub_true,
                domains,
                result_domain,
                facts,
                cfg,
                depth + 1,
                search,
            );
            facts.truncate(saved);
            let when_true = wt_res?;

            let sub_false = replay::select_cond_branch(cond, &guard, false);
            replay::assume_push(facts, &guard, false);
            let erased_res =
                prove_erased_repeats_defined(cond, &guard, domains, result_domain, facts, cfg);
            let wf_res = if erased_res.is_some() {
                prove_cond_defined(
                    &sub_false,
                    domains,
                    result_domain,
                    facts,
                    cfg,
                    depth + 1,
                    search,
                )
            } else {
                None
            };
            facts.truncate(saved);
            Some(WellDefined::Branch {
                guard,
                guard_defined: guard_defined.into(),
                erased_defined: erased_res?,
                when_true: when_true.into(),
                when_false: wf_res?.into(),
            })
        }
    }
}

fn probe_cond_defined(
    cond: &Condition<usize>,
    domains: &[InputDomain],
    result_domain: Option<&InputDomain>,
    facts: &mut Vec<(Condition<usize>, bool)>,
    cfg: &Limits,
    depth: usize,
    search: &mut ProofSearch,
) -> Option<WellDefined> {
    let saved = search.record;
    search.record = false;
    let res = prove_cond_defined(cond, domains, result_domain, facts, cfg, depth, search);
    search.record = saved;
    res
}

fn probe_derivation(
    goal: &Condition<usize>,
    positive: bool,
    domains: &[InputDomain],
    result_domain: Option<&InputDomain>,
    facts: &mut Vec<(Condition<usize>, bool)>,
    cfg: &Limits,
    depth: usize,
    search: &mut ProofSearch,
) -> Option<Derivation> {
    let saved = search.record;
    search.record = false;
    let res = derive_goal(
        goal,
        positive,
        domains,
        result_domain,
        facts,
        cfg,
        depth,
        search,
    );
    search.record = saved;
    res
}

fn derive_goal(
    goal: &Condition<usize>,
    positive: bool,
    domains: &[InputDomain],
    result_domain: Option<&InputDomain>,
    facts: &mut Vec<(Condition<usize>, bool)>,
    cfg: &Limits,
    depth: usize,
    search: &mut ProofSearch,
) -> Option<Derivation> {
    let had_leaf = search.first.is_some();
    let res = attempt_goal(
        goal,
        positive,
        domains,
        result_domain,
        facts,
        cfg,
        depth,
        search,
    );
    if res.is_some() && !had_leaf {
        search.first = None;
    }
    res
}

fn attempt_goal(
    goal: &Condition<usize>,
    positive: bool,
    domains: &[InputDomain],
    result_domain: Option<&InputDomain>,
    facts: &mut Vec<(Condition<usize>, bool)>,
    cfg: &Limits,
    depth: usize,
    search: &mut ProofSearch,
) -> Option<Derivation> {
    if search.remaining == 0 {
        search.exhausted = true;
        search.fail(goal, positive, facts, vec![]);
        return None;
    }
    search.remaining -= 1;

    if depth > cfg.max_depth {
        search.fail(
            goal,
            positive,
            facts,
            vec![limit("algebra_depth", cfg.max_depth, depth)],
        );
        return None;
    }

    if let Some(pos) = facts
        .iter()
        .position(|(p, b)| p == goal && *b == positive)
    {
        return Some(Derivation::ExactAssumption(pos));
    }

    match goal {
        Condition::Bool(b) => {
            if *b == positive {
                Some(Derivation::BoolLiteral)
            } else {
                search.fail(goal, positive, facts, vec![]);
                None
            }
        }
        Condition::Not(p) => {
            let inner =
                derive_goal(p, !positive, domains, result_domain, facts, cfg, depth + 1, search)?;
            Some(Derivation::Not(inner.into()))
        }
        Condition::And(a, b) | Condition::Or(a, b) => {
            let is_conj = positive == matches!(goal, Condition::And(..));
            if is_conj {
                let da =
                    derive_goal(a, positive, domains, result_domain, facts, cfg, depth + 1, search)?;
                let db =
                    derive_goal(b, positive, domains, result_domain, facts, cfg, depth + 1, search)?;
                Some(Derivation::Both(da.into(), db.into()))
            } else if let Some(da) = probe_derivation(
                a,
                positive,
                domains,
                result_domain,
                facts,
                cfg,
                depth + 1,
                search,
            ) {
                Some(Derivation::Either {
                    left: true,
                    left_defined: None,
                    proof: da.into(),
                })
            } else {
                let Some(a_defined) =
                    probe_cond_defined(a, domains, result_domain, facts, cfg, depth + 1, search)
                else {
                    search.fail(goal, positive, facts, vec![]);
                    return None;
                };
                if let Some(db) = probe_derivation(
                    b,
                    positive,
                    domains,
                    result_domain,
                    facts,
                    cfg,
                    depth + 1,
                    search,
                ) {
                    return Some(Derivation::Either {
                        left: false,
                        left_defined: Some(a_defined.into()),
                        proof: db.into(),
                    });
                }
                // Classical disjunction / De Morgan: prove `b` (with `positive`) under `(a, !positive)`!
                let saved = facts.len();
                replay::assume_push(facts, a, !positive);
                let db_res =
                    derive_goal(b, positive, domains, result_domain, facts, cfg, depth + 1, search);
                facts.truncate(saved);
                let db = db_res?;
                let hyp = (**a).clone();
                if positive {
                    Some(Derivation::ClassicalSplit {
                        hypothesis: hyp,
                        defined: a_defined.clone().into(),
                        when_true: Derivation::Either {
                            left: true,
                            left_defined: None,
                            proof: Derivation::ExactAssumption(saved).into(),
                        }
                        .into(),
                        when_false: Derivation::Either {
                            left: false,
                            left_defined: Some(a_defined.into()),
                            proof: db.into(),
                        }
                        .into(),
                    })
                } else {
                    Some(Derivation::ClassicalSplit {
                        hypothesis: hyp,
                        defined: a_defined.clone().into(),
                        when_true: Derivation::Either {
                            left: false,
                            left_defined: Some(a_defined.into()),
                            proof: db.into(),
                        }
                        .into(),
                        when_false: Derivation::Either {
                            left: true,
                            left_defined: None,
                            proof: Derivation::ExactAssumption(saved).into(),
                        }
                        .into(),
                    })
                }
            }
        }
        Condition::Implies(a, b) if !positive => {
            let da = derive_goal(a, true, domains, result_domain, facts, cfg, depth + 1, search)?;
            let db = derive_goal(b, false, domains, result_domain, facts, cfg, depth + 1, search)?;
            Some(Derivation::Both(da.into(), db.into()))
        }
        Condition::Implies(a, b) => {
            if let Some(refute_a) =
                probe_derivation(a, false, domains, result_domain, facts, cfg, depth + 1, search)
            {
                return Some(Derivation::VacuousImplies(refute_a.into()));
            }
            let Some(premise_defined) =
                probe_cond_defined(a, domains, result_domain, facts, cfg, depth + 1, search)
            else {
                search.fail(goal, positive, facts, vec![]);
                return None;
            };
            let saved = facts.len();
            replay::assume_push(facts, a, true);
            let res = derive_goal(b, true, domains, result_domain, facts, cfg, depth + 1, search);
            facts.truncate(saved);
            Some(Derivation::Implies {
                premise_defined: premise_defined.into(),
                body: res?.into(),
            })
        }
        Condition::Compare(op, a, b) => {
            let eff = if positive { *op } else { op.negate() };
            let mut limits = Vec::new();

            if let Some(outcome) =
                ring::decide_ring(eff, a, b, domains, result_domain, facts, cfg, &mut limits)
            {
                return Some(match outcome {
                    ring::RingOutcome::Contradiction {
                        hypothesis,
                        cert,
                        constant,
                    } => Derivation::RingContradiction {
                        hypothesis,
                        cert,
                        constant,
                    },
                    ring::RingOutcome::Equal(cert) => Derivation::RingEq(cert),
                    ring::RingOutcome::NotEqualConst { cert, constant } => {
                        Derivation::RingNeConst { cert, constant }
                    }
                });
            }

            if let Some(sp) =
                signed::decide_signed(eff, a, b, domains, result_domain, facts, cfg, &mut limits)
            {
                return Some(Derivation::Signed(Box::new(sp)));
            }

            let Some(guard) = split_guard(a).or_else(|| split_guard(b)) else {
                search.fail(goal, positive, facts, limits);
                return None;
            };

            // Check if one branch of `guard` is provably dead before splitting both arms!
            for live_polarity in [true, false] {
                if let Some(dead_proof) = probe_derivation(
                    &guard,
                    live_polarity,
                    domains,
                    result_domain,
                    facts,
                    cfg,
                    depth + 1,
                    search,
                ) {
                    let sub_live = replay::select_cond_branch(goal, &guard, live_polarity);
                    let saved = facts.len();
                    replay::assume_push(facts, &guard, live_polarity);
                    let erased_opt = if live_polarity {
                        Some(Vec::new())
                    } else {
                        prove_erased_repeats_defined(
                            goal,
                            &guard,
                            domains,
                            result_domain,
                            facts,
                            cfg,
                        )
                    };
                    let live_res = if erased_opt.is_some() {
                        derive_goal(
                            &sub_live,
                            positive,
                            domains,
                            result_domain,
                            facts,
                            cfg,
                            depth + 1,
                            search,
                        )
                    } else {
                        None
                    };
                    facts.truncate(saved);
                    if let (Some(erased_defined), Some(live_proof)) = (erased_opt, live_res) {
                        return Some(Derivation::DeadBranch {
                            guard,
                            live_polarity,
                            erased_defined,
                            dead_proof: dead_proof.into(),
                            live_proof: live_proof.into(),
                        });
                    }
                }
            }

            let Some(guard_defined) =
                probe_cond_defined(&guard, domains, result_domain, facts, cfg, depth + 1, search)
            else {
                search.fail(goal, positive, facts, limits);
                return None;
            };

            let sub_true = replay::select_cond_branch(goal, &guard, true);
            let saved = facts.len();
            replay::assume_push(facts, &guard, true);
            let dt = derive_goal(
                &sub_true,
                positive,
                domains,
                result_domain,
                facts,
                cfg,
                depth + 1,
                search,
            );
            facts.truncate(saved);
            let when_true = dt?;

            let sub_false = replay::select_cond_branch(goal, &guard, false);
            replay::assume_push(facts, &guard, false);
            let erased_opt =
                prove_erased_repeats_defined(goal, &guard, domains, result_domain, facts, cfg);
            let df = if erased_opt.is_some() {
                derive_goal(
                    &sub_false,
                    positive,
                    domains,
                    result_domain,
                    facts,
                    cfg,
                    depth + 1,
                    search,
                )
            } else {
                search.fail(goal, positive, facts, vec![]);
                None
            };
            facts.truncate(saved);
            let when_false = df?;

            Some(Derivation::CaseSplit {
                guard,
                guard_defined: guard_defined.into(),
                erased_defined: erased_opt?,
                when_true: when_true.into(),
                when_false: when_false.into(),
            })
        }
    }
}

// ---------------------------------------------------------------------------
// Domain-aware counterexample finder (respecting ranges and Overflow::Violate)
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq)]
enum EvalOutcome {
    Value(i128),
    Violated,
    Ambiguous,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum CondEval {
    Value(bool),
    Violated,
    Ambiguous,
}

#[allow(clippy::too_many_arguments)]
fn eval_word_in_domain(
    t: &Term,
    xs: &[i64],
    domains: &[InputDomain],
    result_domain: Option<&InputDomain>,
    cmin: i128,
    cmax: i128,
    wraps_64: bool,
) -> EvalOutcome {
    let check = |v: i128| {
        if v < cmin || v > cmax {
            EvalOutcome::Violated
        } else {
            EvalOutcome::Value(v)
        }
    };
    let bin = |a: EvalOutcome, b: EvalOutcome, f: &dyn Fn(i128, i128) -> EvalOutcome| match (a, b)
    {
        (EvalOutcome::Value(u), EvalOutcome::Value(v)) => f(u, v),
        (EvalOutcome::Violated, _) | (_, EvalOutcome::Violated) => EvalOutcome::Violated,
        _ => EvalOutcome::Ambiguous,
    };
    match t {
        Term::Arg(i) => {
            if wraps_64 {
                return EvalOutcome::Value(i128::from(xs[*i]));
            }
            let dom = &domains[*i];
            let val = if !dom.carrier.signed && dom.carrier.bits == 64 {
                i128::from(xs[*i] as u64)
            } else {
                i128::from(xs[*i])
            };
            check(val)
        }
        Term::Lit(k) => {
            if wraps_64 {
                EvalOutcome::Value(i128::from(*k))
            } else {
                check(i128::from(*k))
            }
        }
        Term::Neg(x) => {
            match eval_word_in_domain(x, xs, domains, result_domain, cmin, cmax, wraps_64) {
                EvalOutcome::Value(v) if wraps_64 => {
                    EvalOutcome::Value(i128::from((v as i64).wrapping_neg()))
                }
                EvalOutcome::Value(v) => v.checked_neg().map_or(EvalOutcome::Violated, check),
                EvalOutcome::Violated => EvalOutcome::Violated,
                EvalOutcome::Ambiguous => EvalOutcome::Ambiguous,
            }
        }
        Term::BitNot(x) => {
            match eval_word_in_domain(x, xs, domains, result_domain, cmin, cmax, wraps_64) {
                EvalOutcome::Value(v) if wraps_64 => EvalOutcome::Value(i128::from(!(v as i64))),
                EvalOutcome::Violated => EvalOutcome::Violated,
                _ => EvalOutcome::Ambiguous,
            }
        }
        Term::Shl(x, k) => {
            match eval_word_in_domain(x, xs, domains, result_domain, cmin, cmax, wraps_64) {
                EvalOutcome::Value(v) if wraps_64 && *k < 64 => {
                    EvalOutcome::Value(i128::from((v as i64).wrapping_shl(u32::from(*k))))
                }
                EvalOutcome::Violated => EvalOutcome::Violated,
                _ => EvalOutcome::Ambiguous,
            }
        }
        Term::Shr(x, k) => {
            match eval_word_in_domain(x, xs, domains, result_domain, cmin, cmax, wraps_64) {
                EvalOutcome::Value(v) if wraps_64 && *k < 64 => {
                    EvalOutcome::Value(i128::from(((v as i64 as u64) >> u32::from(*k)) as i64))
                }
                EvalOutcome::Violated => EvalOutcome::Violated,
                _ => EvalOutcome::Ambiguous,
            }
        }
        Term::BitAnd(x, y) => bin(
            eval_word_in_domain(x, xs, domains, result_domain, cmin, cmax, wraps_64),
            eval_word_in_domain(y, xs, domains, result_domain, cmin, cmax, wraps_64),
            &|a, b| {
                if wraps_64 {
                    EvalOutcome::Value(i128::from((a as i64) & (b as i64)))
                } else {
                    EvalOutcome::Ambiguous
                }
            },
        ),
        Term::BitOr(x, y) => bin(
            eval_word_in_domain(x, xs, domains, result_domain, cmin, cmax, wraps_64),
            eval_word_in_domain(y, xs, domains, result_domain, cmin, cmax, wraps_64),
            &|a, b| {
                if wraps_64 {
                    EvalOutcome::Value(i128::from((a as i64) | (b as i64)))
                } else {
                    EvalOutcome::Ambiguous
                }
            },
        ),
        Term::BitXor(x, y) => bin(
            eval_word_in_domain(x, xs, domains, result_domain, cmin, cmax, wraps_64),
            eval_word_in_domain(y, xs, domains, result_domain, cmin, cmax, wraps_64),
            &|a, b| {
                if wraps_64 {
                    EvalOutcome::Value(i128::from((a as i64) ^ (b as i64)))
                } else {
                    EvalOutcome::Ambiguous
                }
            },
        ),
        Term::Add(x, y) => bin(
            eval_word_in_domain(x, xs, domains, result_domain, cmin, cmax, wraps_64),
            eval_word_in_domain(y, xs, domains, result_domain, cmin, cmax, wraps_64),
            &|a, b| {
                if wraps_64 {
                    EvalOutcome::Value(i128::from((a as i64).wrapping_add(b as i64)))
                } else {
                    a.checked_add(b).map_or(EvalOutcome::Violated, check)
                }
            },
        ),
        Term::Sub(x, y) => bin(
            eval_word_in_domain(x, xs, domains, result_domain, cmin, cmax, wraps_64),
            eval_word_in_domain(y, xs, domains, result_domain, cmin, cmax, wraps_64),
            &|a, b| {
                if wraps_64 {
                    EvalOutcome::Value(i128::from((a as i64).wrapping_sub(b as i64)))
                } else {
                    a.checked_sub(b).map_or(EvalOutcome::Violated, check)
                }
            },
        ),
        Term::Mul(x, y) => bin(
            eval_word_in_domain(x, xs, domains, result_domain, cmin, cmax, wraps_64),
            eval_word_in_domain(y, xs, domains, result_domain, cmin, cmax, wraps_64),
            &|a, b| {
                if wraps_64 {
                    EvalOutcome::Value(i128::from((a as i64).wrapping_mul(b as i64)))
                } else {
                    a.checked_mul(b).map_or(EvalOutcome::Violated, check)
                }
            },
        ),
        Term::Repeat(n, x, s) => match (
            eval_word_in_domain(n, xs, domains, result_domain, cmin, cmax, wraps_64),
            eval_word_in_domain(x, xs, domains, result_domain, cmin, cmax, wraps_64),
            eval_word_in_domain(s, xs, domains, result_domain, cmin, cmax, wraps_64),
        ) {
            (EvalOutcome::Value(cn), EvalOutcome::Value(vx), EvalOutcome::Value(vs))
                if wraps_64 =>
            {
                let count = (cn as i64).max(0);
                EvalOutcome::Value(i128::from(
                    (vs as i64).wrapping_add(count.wrapping_mul(vx as i64)),
                ))
            }
            (EvalOutcome::Value(cn), EvalOutcome::Value(vx), EvalOutcome::Value(vs)) => {
                let count = cn.max(0);
                count
                    .checked_mul(vx)
                    .and_then(|p| vs.checked_add(p))
                    .map_or(EvalOutcome::Violated, check)
            }
            (EvalOutcome::Violated, _, _)
            | (_, EvalOutcome::Violated, _)
            | (_, _, EvalOutcome::Violated) => EvalOutcome::Violated,
            _ => EvalOutcome::Ambiguous,
        },
        Term::If(p, x, y) => match eval_cond_in_domain(p, xs, domains, result_domain) {
            CondEval::Value(true) => {
                eval_word_in_domain(x, xs, domains, result_domain, cmin, cmax, wraps_64)
            }
            CondEval::Value(false) => {
                eval_word_in_domain(y, xs, domains, result_domain, cmin, cmax, wraps_64)
            }
            CondEval::Violated => EvalOutcome::Violated,
            CondEval::Ambiguous => EvalOutcome::Ambiguous,
        },
    }
}

/// Evaluate `c` respecting carrier overflow policies (`CondEval::Violated` = evaluated
/// runtime overflow trap; `CondEval::Ambiguous` = unresolved / mixed comparison carrier,
/// which never counts as a counterexample witness).
fn eval_cond_in_domain(
    c: &Condition<usize>,
    xs: &[i64],
    domains: &[InputDomain],
    result_domain: Option<&InputDomain>,
) -> CondEval {
    match c {
        Condition::Bool(b) => CondEval::Value(*b),
        Condition::Not(p) => match eval_cond_in_domain(p, xs, domains, result_domain) {
            CondEval::Value(v) => CondEval::Value(!v),
            other => other,
        },
        Condition::And(a, b) => match eval_cond_in_domain(a, xs, domains, result_domain) {
            CondEval::Value(false) => CondEval::Value(false),
            CondEval::Value(true) => eval_cond_in_domain(b, xs, domains, result_domain),
            other => other,
        },
        Condition::Or(a, b) => match eval_cond_in_domain(a, xs, domains, result_domain) {
            CondEval::Value(true) => CondEval::Value(true),
            CondEval::Value(false) => eval_cond_in_domain(b, xs, domains, result_domain),
            other => other,
        },
        Condition::Implies(a, b) => match eval_cond_in_domain(a, xs, domains, result_domain) {
            CondEval::Value(false) => CondEval::Value(true),
            CondEval::Value(true) => eval_cond_in_domain(b, xs, domains, result_domain),
            other => other,
        },
        Condition::Compare(op, a, b) => {
            let Some((carrier, cmin, cmax)) = signed::common_carrier(domains, result_domain, &[a, b])
            else {
                return CondEval::Ambiguous;
            };
            let wraps_64 =
                carrier.overflow == Overflow::Wrap && carrier.bits == 64 && carrier.signed;
            let (va, vb) = match (
                eval_word_in_domain(a, xs, domains, result_domain, cmin, cmax, wraps_64),
                eval_word_in_domain(b, xs, domains, result_domain, cmin, cmax, wraps_64),
            ) {
                (EvalOutcome::Value(va), EvalOutcome::Value(vb)) => (va, vb),
                (EvalOutcome::Violated, _) | (_, EvalOutcome::Violated) => {
                    return CondEval::Violated
                }
                _ => return CondEval::Ambiguous,
            };
            CondEval::Value(match op {
                Compare::Eq => va == vb,
                Compare::Ne => va != vb,
                Compare::Lt => va < vb,
                Compare::Le => va <= vb,
                Compare::Gt => va > vb,
                Compare::Ge => va >= vb,
            })
        }
    }
}

fn collect_goal_literals(c: &Condition<usize>, out: &mut BTreeSet<i64>) {
    fn walk_term(t: &Term, out: &mut BTreeSet<i64>) {
        match t {
            Term::Lit(k) => {
                out.insert(*k);
                out.insert(k.saturating_add(1));
                out.insert(k.saturating_sub(1));
                out.insert(k.wrapping_neg());
            }
            Term::Arg(_) => {}
            Term::Neg(x) | Term::BitNot(x) | Term::Shl(x, _) | Term::Shr(x, _) => {
                walk_term(x, out)
            }
            Term::Add(x, y)
            | Term::Sub(x, y)
            | Term::Mul(x, y)
            | Term::BitAnd(x, y)
            | Term::BitOr(x, y)
            | Term::BitXor(x, y) => {
                walk_term(x, out);
                walk_term(y, out);
            }
            Term::Repeat(n, x, s) => {
                walk_term(n, out);
                walk_term(x, out);
                walk_term(s, out);
            }
            Term::If(p, x, y) => {
                collect_goal_literals(p, out);
                walk_term(x, out);
                walk_term(y, out);
            }
        }
    }
    match c {
        Condition::Bool(_) => {}
        Condition::Compare(_, a, b) => {
            walk_term(a, out);
            walk_term(b, out);
        }
        Condition::Not(p) => collect_goal_literals(p, out),
        Condition::And(a, b) | Condition::Or(a, b) | Condition::Implies(a, b) => {
            collect_goal_literals(a, out);
            collect_goal_literals(b, out);
        }
    }
}

/// Search for a concrete assignment within each `InputDomain`'s carrier and enforced range
/// that falsifies `goal` (or triggers an intermediate overflow violation on `Overflow::Violate`).
/// Unresolved / mixed-carrier comparisons (`CondEval::Ambiguous`) never produce a witness.
pub fn counterexample_for(domains: &[InputDomain], goal: &Condition<usize>) -> Option<Vec<i64>> {
    counterexample_for_with_result(domains, None, goal)
}

fn counterexample_for_with_result(
    domains: &[InputDomain],
    result_domain: Option<&InputDomain>,
    goal: &Condition<usize>,
) -> Option<Vec<i64>> {
    let falsifies = |xs: &[i64]| {
        matches!(
            eval_cond_in_domain(goal, xs, domains, result_domain),
            CondEval::Value(false) | CondEval::Violated
        )
    };
    let n = domains.len();
    if n == 0 {
        return falsifies(&[]).then(Vec::new);
    }

    let mut extra_lits = BTreeSet::new();
    collect_goal_literals(goal, &mut extra_lits);

    let seeds: &[i64] = &[
        0,
        1,
        -1,
        2,
        -2,
        3,
        -3,
        i64::MAX,
        i64::MIN,
        i64::MAX - 1,
        i64::MIN + 1,
        1_i64 << 62,
        -(1_i64 << 62),
        1_i64 << 32,
        -(1_i64 << 32),
        1_i64 << 31,
        -(1_i64 << 31),
        3_037_000_500,
        -3_037_000_500,
        3_037_000_499,
        i128::from(i32::MAX) as i64,
        i128::from(i32::MIN) as i64,
    ];

    let mut per_slot: Vec<Vec<i64>> = Vec::with_capacity(n);
    let mut defaults: Vec<i64> = Vec::with_capacity(n);
    for dom in domains {
        let (mut lo, mut hi) = dom.carrier_bounds().ok()?;
        if let Some((rlo, rhi)) = dom.range {
            lo = lo.max(rlo);
            hi = hi.min(rhi - 1);
        }
        if !dom.carrier.signed && dom.carrier.bits == 64 {
            // Representable directly in non-negative i64 subset `[0, i64::MAX]` plus `u64::MAX` (`-1_i64`).
            let mut vals = Vec::new();
            for &u in &[0_u64, 1, 2, u32::MAX as u64, (1_u64 << 32), i64::MAX as u64, u64::MAX] {
                let u128_v = i128::from(u);
                if u128_v >= lo && u128_v <= hi {
                    vals.push(u as i64);
                }
            }
            if vals.is_empty() {
                vals.push(lo as u64 as i64);
            }
            defaults.push(vals[0]);
            per_slot.push(vals);
            continue;
        }
        let lo_i = i64::try_from(lo).unwrap_or(i64::MIN);
        let hi_i = i64::try_from(hi).unwrap_or(i64::MAX);
        let mut cands = Vec::new();
        let mut push_if_in = |v: i64| {
            let v128 = i128::from(v);
            if v128 >= lo && v128 <= hi && !cands.contains(&v) {
                cands.push(v);
            }
        };
        if 0 >= lo && 0 <= hi {
            push_if_in(0);
        }
        push_if_in(lo_i);
        push_if_in(hi_i);
        push_if_in(lo_i.saturating_add(1));
        push_if_in(hi_i.saturating_sub(1));
        push_if_in(((lo + hi) / 2) as i64);
        for &s in seeds {
            push_if_in(s);
        }
        for &lit in &extra_lits {
            push_if_in(lit);
        }
        if cands.is_empty() {
            return None;
        }
        defaults.push(cands[0]);
        per_slot.push(cands);
    }

    let mut xs = defaults.clone();
    if falsifies(&xs) {
        return Some(xs);
    }

    // 1. Single-coordinate & uniform sweeps.
    for slot in 0..n {
        for &v in &per_slot[slot] {
            xs[slot] = v;
            if falsifies(&xs) {
                return Some(xs);
            }
        }
        xs[slot] = defaults[slot];
    }
    for k_idx in 0..per_slot[0].len() {
        let v = per_slot[0][k_idx];
        for slot in 0..n {
            xs[slot] = if per_slot[slot].contains(&v) {
                v
            } else {
                per_slot[slot][0]
            };
        }
        if falsifies(&xs) {
            return Some(xs);
        }
    }
    xs.copy_from_slice(&defaults);

    // 2. Pairwise combinations over first 14 candidates of any two coordinates `(i, j)` (catches
    //    `2 * x == 2 * y => x == y` at `(0, i64::MIN)`, `0 <= p1 => p0 - p1 <= p0` at `(i64::MIN, 1)`,
    //    `(x - y) >= 0 => x >= y` at `(i64::MIN, 1)`, overflowing binary ops on `I32`, etc.!).
    if n >= 2 && n <= 16 {
        for i in 0..n {
            for j in (i + 1)..n {
                for &vi in per_slot[i].iter().take(14) {
                    xs[i] = vi;
                    for &vj in per_slot[j].iter().take(14) {
                        xs[j] = vj;
                        if falsifies(&xs) {
                            return Some(xs);
                        }
                    }
                }
                xs[i] = defaults[i];
                xs[j] = defaults[j];
            }
        }
    }

    None
}

// ---------------------------------------------------------------------------
// Public entrypoints over `InputDomain`s and `Meanings`
// ---------------------------------------------------------------------------

/// Prove `goal` over resolved `domains`, independently replaying the generated
/// certificate before returning, or refuting / reporting resource limits.
pub fn prove_typed(
    domains: &[InputDomain],
    goal: &Condition<usize>,
    cfg: Limits,
) -> Result<Proof, Failure> {
    prove_typed_with_result(domains, None, goal, cfg)
}

/// Prove `goal` over resolved `domains` and optional `result_domain` (preserving
/// the checked return carrier even when `domains` is empty).
pub fn prove_typed_with_result(
    domains: &[InputDomain],
    result_domain: Option<InputDomain>,
    goal: &Condition<usize>,
    cfg: Limits,
) -> Result<Proof, Failure> {
    if let Some(rd) = &result_domain {
        for dom in domains {
            if dom.carrier != rd.carrier {
                return Err(Failure::InvalidDomain(DomainError::IncompatibleCarrier {
                    left: rd.carrier,
                    right: dom.carrier,
                }));
            }
        }
    }
    for dom in domains.iter().chain(&result_domain) {
        let (cmin, cmax) = dom.carrier_bounds().map_err(Failure::InvalidDomain)?;
        if let Some((lo, hi)) = dom.range {
            if lo >= hi || lo < cmin || hi - 1 > cmax {
                return Err(Failure::InvalidDomain(DomainError::InvalidRange {
                    name: format!("{:?}", dom.meaning),
                    lo,
                    hi,
                }));
            }
        }
    }
    if domains.len() > INPUTS || goal.nodes() > NODES {
        let b = if domains.len() > INPUTS {
            limit("inputs", INPUTS, domains.len())
        } else {
            limit("condition_nodes", NODES, goal.nodes())
        };
        return Err(Failure::Exhausted {
            obligation: goal.clone(),
            positive: true,
            assumptions: Vec::new(),
            budgets: vec![b],
        });
    }

    let mut search = ProofSearch::new(true);
    let mut facts = Vec::new();
    if let Some(root) = derive_goal(
        goal,
        true,
        domains,
        result_domain.as_ref(),
        &mut facts,
        &cfg,
        0,
        &mut search,
    ) {
        let proof = Proof {
            domains: domains.to_vec(),
            result_domain,
            goal: goal.clone(),
            root,
        };
        replay(&proof).map_err(|e| Failure::InvalidFormula(format!("replay failed: {e}")))?;
        return Ok(proof);
    }

    if let Some(witness) = counterexample_for_with_result(domains, result_domain.as_ref(), goal) {
        return Err(Failure::Counterexample(witness));
    }

    Err(search.into_failure(goal))
}

/// Validate `meanings.functions`, `meanings.returns`, `meanings.expressions` and
/// `meanings.conversions` for `fn_id` against `body` so no unmodeled cast, narrowing,
/// stale return term, distinct identity, unresolved subexpression or foreign carrier
/// can slip into word-level algebraic normalization.
pub fn validate_function_meanings(
    meanings: &Meanings,
    fn_id: FunctionId,
    body: &Body,
) -> Result<(Vec<InputDomain>, Option<InputDomain>), DomainError> {
    let sig = meanings
        .functions
        .get(&fn_id)
        .ok_or(DomainError::MissingSignature(fn_id))?;
    let (domains, ret_dom) = InputDomain::from_function(meanings, fn_id)?;
    if sig.params.len() != body.inputs.len()
        || !sig
            .params
            .iter()
            .zip(&body.inputs)
            .all(|(p, name)| &p.name == name)
    {
        return Err(DomainError::ReturnMismatch(fn_id));
    }

    if let Ok(term) = &body.term {
        match meanings.returns.get(&fn_id) {
            Some(Returned::Cast { .. }) => return Err(DomainError::ReturnMismatch(fn_id)),
            Some(Returned::Expression(ret_term)) if ret_term != term => {
                return Err(DomainError::ReturnMismatch(fn_id));
            }
            _ => {}
        }
    }

    let expected_carrier = ret_dom
        .as_ref()
        .map(|d| d.carrier)
        .or_else(|| domains.first().map(|d| d.carrier));
    if let Some(ec) = expected_carrier {
        for p in &domains {
            let _ = p.carrier_bounds()?;
            if p.carrier != ec {
                return Err(DomainError::IncompatibleCarrier {
                    left: ec,
                    right: p.carrier,
                });
            }
        }
    }
    if let Some(ret) = &ret_dom {
        let _ = ret.carrier_bounds()?;
    }

    let expr_sites: Vec<_> = meanings
        .expressions
        .range((fn_id, 0, 0)..=(fn_id, u32::MAX, u32::MAX))
        .collect();
    if expr_sites.is_empty() {
        return Err(DomainError::MissingExpressions(fn_id));
    }
    for (&(_, start, end), site_ty) in expr_sites {
        if matches!(site_ty, Meaning::Bool | Meaning::Unit) {
            continue;
        }
        let site_dom = InputDomain::check_expression(meanings, fn_id, start, end)?;
        if let Some(ec) = expected_carrier {
            if site_dom.carrier != ec {
                return Err(DomainError::IncompatibleCarrier {
                    left: ec,
                    right: site_dom.carrier,
                });
            }
        }
        if let Some(ret) = &ret_dom {
            if matches!(ret.kind, Some(Kind::Quantity | Kind::Point))
                && matches!(site_dom.kind, Some(Kind::Quantity | Kind::Point))
            {
                if site_dom.dimension != ret.dimension {
                    return Err(DomainError::IncompatibleDimension {
                        left: ret.dimension.clone(),
                        right: site_dom.dimension.clone(),
                    });
                }
                if site_dom.scale != ret.scale {
                    return Err(DomainError::IncompatibleScale {
                        left: ret.scale.clone(),
                        right: site_dom.scale.clone(),
                    });
                }
            }
        }
    }

    if let Some(convs) = meanings.conversions.get(&fn_id) {
        for c in convs {
            if c.from == Meaning::Unknown || c.to == Meaning::Unknown {
                return Err(DomainError::UnknownMeaning(format!(
                    "{}..{}",
                    c.start, c.end
                )));
            }
            if !c.path.is_empty()
                || !matches!(c.site, Site::Operator | Site::Value)
                || c.kind == ConversionKind::Narrowing
                || c.policy.is_some()
                || c.offset != 0
                || c.split.is_some()
                || c.printed.is_some()
                || c.scale
                    .as_ref()
                    .is_some_and(|r| r.numerator != "1" || r.denominator != "1")
            {
                return Err(DomainError::LossyConversion {
                    start: c.start,
                    end: c.end,
                });
            }
        }
    }

    if let Some(deps) = &body.dependencies {
        for dep_name in deps {
            if dep_name == &sig.name {
                continue;
            }
            let Some((&dep_id, _)) = meanings
                .functions
                .iter()
                .find(|(_, s)| &s.name == dep_name)
            else {
                return Err(DomainError::UnknownMeaning(dep_name.clone()));
            };
            let _ = InputDomain::from_function(meanings, dep_id)?;
            let dep_exprs: Vec<_> = meanings
                .expressions
                .range((dep_id, 0, 0)..=(dep_id, u32::MAX, u32::MAX))
                .collect();
            if dep_exprs.is_empty() {
                return Err(DomainError::MissingExpressions(dep_id));
            }
            for (&(_, start, end), site_ty) in dep_exprs {
                if matches!(site_ty, Meaning::Bool | Meaning::Unit) {
                    continue;
                }
                let site_dom = InputDomain::check_expression(meanings, dep_id, start, end)?;
                if let Some(ec) = expected_carrier {
                    if site_dom.carrier != ec {
                        return Err(DomainError::IncompatibleCarrier {
                            left: ec,
                            right: site_dom.carrier,
                        });
                    }
                }
            }
            if let Some(dep_convs) = meanings.conversions.get(&dep_id) {
                for c in dep_convs {
                    if c.from == Meaning::Unknown
                        || c.to == Meaning::Unknown
                        || !c.path.is_empty()
                        || !matches!(c.site, Site::Operator | Site::Value)
                        || c.kind == ConversionKind::Narrowing
                        || c.policy.is_some()
                        || c.offset != 0
                        || c.split.is_some()
                        || c.printed.is_some()
                        || c.scale
                            .as_ref()
                            .is_some_and(|r| r.numerator != "1" || r.denominator != "1")
                    {
                        return Err(DomainError::LossyConversion {
                            start: c.start,
                            end: c.end,
                        });
                    }
                }
            }
        }
    }

    Ok((domains, ret_dom))
}

fn resolve_function_term<'a>(
    meanings: &'a Meanings,
    fn_id: FunctionId,
    body: &'a Body,
) -> Result<&'a Term, Failure> {
    match (meanings.returns.get(&fn_id), &body.term) {
        (Some(Returned::Cast { .. }), _) => {
            Err(Failure::InvalidDomain(DomainError::ReturnMismatch(fn_id)))
        }
        (Some(Returned::Expression(ret_term)), Ok(body_term)) => {
            if ret_term != body_term {
                return Err(Failure::InvalidDomain(DomainError::ReturnMismatch(fn_id)));
            }
            Ok(ret_term)
        }
        (Some(Returned::Expression(ret_term)), Err(_)) => Ok(ret_term),
        (None, Ok(body_term)) => Ok(body_term),
        (None, Err(why)) => Err(Failure::InvalidFormula((*why).to_string())),
    }
}

#[derive(Clone, Debug)]
enum FormulaVal {
    ZeroLit,
    RawLit,
    Typed(InputDomain),
}

impl FormulaVal {
    fn is_plain_integer(&self) -> bool {
        matches!(self, Self::ZeroLit | Self::RawLit)
            || matches!(
                self,
                Self::Typed(d) if matches!(d.kind, None | Some(Kind::Range))
            )
    }
}

fn check_spec_domains(
    param_domains: &[InputDomain],
    ret_dom: &InputDomain,
    inputs: &[String],
    binders: &[String],
    body: &Condition<Reference>,
) -> Result<(), Failure> {
    fn plain_of(d: &InputDomain) -> InputDomain {
        InputDomain {
            meaning: Meaning::Integer(d.carrier),
            carrier: d.carrier,
            range: None,
            kind: None,
            dimension: None,
            unit: None,
            scale: None,
            frame: None,
            origin: None,
        }
    }

    fn delta_of(point: &InputDomain) -> InputDomain {
        InputDomain {
            meaning: point.meaning.clone(),
            carrier: point.carrier,
            range: None,
            kind: Some(Kind::Quantity),
            dimension: point.dimension.clone(),
            unit: point.unit.clone(),
            scale: point.scale.clone(),
            frame: None,
            origin: None,
        }
    }

    fn same_unit_delta(point: &InputDomain, qty: &InputDomain) -> Result<(), Failure> {
        delta_of(point)
            .check_compatible(qty)
            .map_err(Failure::InvalidDomain)
    }

    fn infer_word(
        t: &Word<Reference>,
        param_domains: &[InputDomain],
        ret_dom: &InputDomain,
        inputs: &[String],
        binders: &[String],
    ) -> Result<FormulaVal, Failure> {
        match t {
            Word::Lit(0) => Ok(FormulaVal::ZeroLit),
            Word::Lit(_) => Ok(FormulaVal::RawLit),
            Word::Arg(r) => match r {
                Reference::Count(..) | Reference::Element(..) => Err(Failure::InvalidFormula(
                    "list observations require receiver state".into(),
                )),
                Reference::Result => Ok(FormulaVal::Typed(ret_dom.clone())),
                Reference::Current(x) => {
                    if let Some(idx) = inputs.iter().position(|n| n == x) {
                        Ok(FormulaVal::Typed(param_domains[idx].clone()))
                    } else if binders.iter().any(|n| n == x) {
                        Ok(FormulaVal::Typed(InputDomain::int_word()))
                    } else {
                        Err(Failure::InvalidFormula(format!("unknown parameter `{x}`")))
                    }
                }
                Reference::Old(x) => inputs
                    .iter()
                    .position(|n| n == x)
                    .map(|idx| FormulaVal::Typed(param_domains[idx].clone()))
                    .ok_or_else(|| Failure::InvalidFormula(format!("unknown parameter `{x}`"))),
            },
            Word::Neg(x) => match infer_word(x, param_domains, ret_dom, inputs, binders)? {
                FormulaVal::ZeroLit => Ok(FormulaVal::ZeroLit),
                FormulaVal::RawLit => Ok(FormulaVal::RawLit),
                FormulaVal::Typed(d) if d.kind == Some(Kind::Point) => {
                    Err(Failure::InvalidFormula("cannot negate an affine point".into()))
                }
                FormulaVal::Typed(d) => Ok(FormulaVal::Typed(d)),
            },
            Word::BitNot(x) | Word::Shl(x, _) | Word::Shr(x, _) => {
                if matches!(t, Word::Shl(_, k) | Word::Shr(_, k) if *k >= 64) {
                    return Err(Failure::InvalidFormula("shift amount out of range".into()));
                }
                let v = infer_word(x, param_domains, ret_dom, inputs, binders)?;
                if !v.is_plain_integer() {
                    return Err(Failure::InvalidFormula(
                        "bitwise operations require plain integers".into(),
                    ));
                }
                Ok(match v {
                    FormulaVal::Typed(d) => FormulaVal::Typed(plain_of(&d)),
                    _ => FormulaVal::RawLit,
                })
            }
            Word::BitAnd(a, b) | Word::BitOr(a, b) | Word::BitXor(a, b) => {
                let va = infer_word(a, param_domains, ret_dom, inputs, binders)?;
                let vb = infer_word(b, param_domains, ret_dom, inputs, binders)?;
                if !va.is_plain_integer() || !vb.is_plain_integer() {
                    return Err(Failure::InvalidFormula(
                        "bitwise operations require plain integers".into(),
                    ));
                }
                match (va, vb) {
                    (FormulaVal::Typed(d1), FormulaVal::Typed(d2)) => {
                        d1.check_compatible(&d2).map_err(Failure::InvalidDomain)?;
                        Ok(FormulaVal::Typed(plain_of(&d1)))
                    }
                    (FormulaVal::Typed(d), _) | (_, FormulaVal::Typed(d)) => {
                        Ok(FormulaVal::Typed(plain_of(&d)))
                    }
                    _ => Ok(FormulaVal::RawLit),
                }
            }
            Word::Add(a, b) => match (
                infer_word(a, param_domains, ret_dom, inputs, binders)?,
                infer_word(b, param_domains, ret_dom, inputs, binders)?,
            ) {
                (FormulaVal::ZeroLit, other) | (other, FormulaVal::ZeroLit) => Ok(other),
                (FormulaVal::RawLit, FormulaVal::RawLit) => Ok(FormulaVal::RawLit),
                (FormulaVal::Typed(d), FormulaVal::RawLit)
                | (FormulaVal::RawLit, FormulaVal::Typed(d)) => {
                    if matches!(d.kind, None | Some(Kind::Range)) {
                        Ok(FormulaVal::Typed(plain_of(&d)))
                    } else {
                        Err(Failure::InvalidFormula(
                            "cannot add a raw integer literal to a unit quantity or point".into(),
                        ))
                    }
                }
                (FormulaVal::Typed(d1), FormulaVal::Typed(d2)) => match (d1.kind, d2.kind) {
                    (Some(Kind::Point), Some(Kind::Point)) => Err(Failure::InvalidFormula(
                        "cannot add two affine points".into(),
                    )),
                    (Some(Kind::Point), Some(Kind::Quantity)) => {
                        same_unit_delta(&d1, &d2)?;
                        Ok(FormulaVal::Typed(d1))
                    }
                    (Some(Kind::Quantity), Some(Kind::Point)) => {
                        same_unit_delta(&d2, &d1)?;
                        Ok(FormulaVal::Typed(d2))
                    }
                    _ => {
                        d1.check_compatible(&d2).map_err(Failure::InvalidDomain)?;
                        Ok(FormulaVal::Typed(d1))
                    }
                },
            },
            Word::Sub(a, b) => match (
                infer_word(a, param_domains, ret_dom, inputs, binders)?,
                infer_word(b, param_domains, ret_dom, inputs, binders)?,
            ) {
                (other, FormulaVal::ZeroLit) => Ok(other),
                (FormulaVal::ZeroLit, FormulaVal::Typed(d)) if d.kind == Some(Kind::Point) => {
                    Err(Failure::InvalidFormula(
                        "cannot subtract an affine point from zero".into(),
                    ))
                }
                (FormulaVal::ZeroLit, other) => Ok(other),
                (FormulaVal::RawLit, FormulaVal::RawLit) => Ok(FormulaVal::RawLit),
                (FormulaVal::Typed(d), FormulaVal::RawLit)
                | (FormulaVal::RawLit, FormulaVal::Typed(d)) => {
                    if matches!(d.kind, None | Some(Kind::Range)) {
                        Ok(FormulaVal::Typed(plain_of(&d)))
                    } else {
                        Err(Failure::InvalidFormula(
                            "cannot mix a raw integer literal with a unit quantity or point".into(),
                        ))
                    }
                }
                (FormulaVal::Typed(d1), FormulaVal::Typed(d2)) => match (d1.kind, d2.kind) {
                    (Some(Kind::Point), Some(Kind::Point)) => {
                        d1.check_compatible(&d2).map_err(Failure::InvalidDomain)?;
                        Ok(FormulaVal::Typed(delta_of(&d1)))
                    }
                    (Some(Kind::Point), Some(Kind::Quantity)) => {
                        same_unit_delta(&d1, &d2)?;
                        Ok(FormulaVal::Typed(d1))
                    }
                    (_, Some(Kind::Point)) => Err(Failure::InvalidFormula(
                        "cannot subtract an affine point from a non-point".into(),
                    )),
                    _ => {
                        d1.check_compatible(&d2).map_err(Failure::InvalidDomain)?;
                        Ok(FormulaVal::Typed(d1))
                    }
                },
            },
            Word::Mul(a, b) => match (
                infer_word(a, param_domains, ret_dom, inputs, binders)?,
                infer_word(b, param_domains, ret_dom, inputs, binders)?,
            ) {
                (FormulaVal::Typed(d), _) | (_, FormulaVal::Typed(d))
                    if d.kind == Some(Kind::Point) =>
                {
                    Err(Failure::InvalidFormula(
                        "cannot multiply an affine point".into(),
                    ))
                }
                (FormulaVal::ZeroLit, FormulaVal::ZeroLit | FormulaVal::RawLit)
                | (FormulaVal::RawLit, FormulaVal::ZeroLit) => Ok(FormulaVal::ZeroLit),
                (FormulaVal::RawLit, FormulaVal::RawLit) => Ok(FormulaVal::RawLit),
                (FormulaVal::ZeroLit | FormulaVal::RawLit, FormulaVal::Typed(d))
                | (FormulaVal::Typed(d), FormulaVal::ZeroLit | FormulaVal::RawLit) => {
                    Ok(FormulaVal::Typed(d))
                }
                (FormulaVal::Typed(d1), FormulaVal::Typed(d2)) => {
                    if d1.carrier != d2.carrier {
                        return Err(Failure::InvalidDomain(DomainError::IncompatibleCarrier {
                            left: d1.carrier,
                            right: d2.carrier,
                        }));
                    }
                    match (d1.kind, d2.kind) {
                        (None | Some(Kind::Range), None | Some(Kind::Range)) => {
                            Ok(FormulaVal::Typed(plain_of(&d1)))
                        }
                        (Some(Kind::Quantity), None | Some(Kind::Range)) => {
                            Ok(FormulaVal::Typed(d1))
                        }
                        (None | Some(Kind::Range), Some(Kind::Quantity)) => {
                            Ok(FormulaVal::Typed(d2))
                        }
                        _ => Err(Failure::InvalidFormula(
                            "multiplying two unit quantities changes dimension".into(),
                        )),
                    }
                }
            },
            Word::Repeat(n, x, s) => {
                let vn = infer_word(n, param_domains, ret_dom, inputs, binders)?;
                if !vn.is_plain_integer() {
                    return Err(Failure::InvalidFormula(
                        "loop count must be a plain integer".into(),
                    ));
                }
                infer_word(
                    &Word::Add(s.clone(), x.clone()),
                    param_domains,
                    ret_dom,
                    inputs,
                    binders,
                )
            }
            Word::If(p, x, y) => {
                check_cond(p, param_domains, ret_dom, inputs, binders)?;
                match (
                    infer_word(x, param_domains, ret_dom, inputs, binders)?,
                    infer_word(y, param_domains, ret_dom, inputs, binders)?,
                ) {
                    (FormulaVal::ZeroLit, other) | (other, FormulaVal::ZeroLit)
                        if !matches!(&other, FormulaVal::Typed(d) if d.kind == Some(Kind::Point)) =>
                    {
                        Ok(other)
                    }
                    (FormulaVal::RawLit, FormulaVal::RawLit) => Ok(FormulaVal::RawLit),
                    (FormulaVal::Typed(d), FormulaVal::RawLit)
                    | (FormulaVal::RawLit, FormulaVal::Typed(d))
                        if matches!(d.kind, None | Some(Kind::Range)) =>
                    {
                        Ok(FormulaVal::Typed(plain_of(&d)))
                    }
                    (FormulaVal::Typed(d1), FormulaVal::Typed(d2)) => {
                        d1.check_compatible(&d2).map_err(Failure::InvalidDomain)?;
                        Ok(FormulaVal::Typed(d1))
                    }
                    _ => Err(Failure::InvalidFormula(
                        "incompatible branch domains in conditional expression".into(),
                    )),
                }
            }
        }
    }

    fn check_cond(
        c: &Condition<Reference>,
        param_domains: &[InputDomain],
        ret_dom: &InputDomain,
        inputs: &[String],
        binders: &[String],
    ) -> Result<(), Failure> {
        match c {
            Condition::Bool(_) => Ok(()),
            Condition::Not(p) => check_cond(p, param_domains, ret_dom, inputs, binders),
            Condition::And(a, b) | Condition::Or(a, b) | Condition::Implies(a, b) => {
                check_cond(a, param_domains, ret_dom, inputs, binders)?;
                check_cond(b, param_domains, ret_dom, inputs, binders)
            }
            Condition::Compare(_, a, b) => match (
                infer_word(a, param_domains, ret_dom, inputs, binders)?,
                infer_word(b, param_domains, ret_dom, inputs, binders)?,
            ) {
                (FormulaVal::Typed(d1), FormulaVal::Typed(d2)) => {
                    d1.check_compatible(&d2).map_err(Failure::InvalidDomain)
                }
                (FormulaVal::Typed(d), FormulaVal::ZeroLit)
                | (FormulaVal::ZeroLit, FormulaVal::Typed(d)) => {
                    if d.kind == Some(Kind::Point) {
                        Err(Failure::InvalidFormula(
                            "cannot compare an affine point directly with zero".into(),
                        ))
                    } else {
                        Ok(())
                    }
                }
                (FormulaVal::Typed(d), FormulaVal::RawLit)
                | (FormulaVal::RawLit, FormulaVal::Typed(d)) => {
                    if matches!(d.kind, None | Some(Kind::Range)) {
                        Ok(())
                    } else {
                        Err(Failure::InvalidFormula(
                            "cannot compare a unit quantity or point with a raw integer literal"
                                .into(),
                        ))
                    }
                }
                (
                    FormulaVal::ZeroLit | FormulaVal::RawLit,
                    FormulaVal::ZeroLit | FormulaVal::RawLit,
                ) => Ok(()),
            },
        }
    }

    check_cond(body, param_domains, ret_dom, inputs, binders)
}

fn conjoin_body_defined(goal: Condition<usize>, term: &Term) -> Condition<usize> {
    match goal {
        Condition::Implies(pre, post) => {
            Condition::Implies(pre, Box::new(conjoin_body_defined(*post, term)))
        }
        other => Condition::And(
            Box::new(Condition::Compare(Compare::Eq, term.clone(), term.clone())),
            Box::new(other),
        ),
    }
}

/// Prove a `Formula` contract on a resolved function in `Meanings`, preserving
/// parameter meanings, ranges, units, carriers, expression sites, returns and
/// conversion evidence.
pub fn prove_function_contract(
    meanings: &Meanings,
    fn_id: FunctionId,
    body: &Body,
    spec: &Formula,
    cfg: Limits,
) -> Result<Proof, Failure> {
    let (mut domains, ret_dom) =
        validate_function_meanings(meanings, fn_id, body).map_err(Failure::InvalidDomain)?;
    let Some(ret_dom) = ret_dom else {
        return Err(Failure::InvalidFormula(
            "function has no arithmetic return value".into(),
        ));
    };
    let term = resolve_function_term(meanings, fn_id, body)?;
    if body
        .inputs
        .iter()
        .any(|x| x == "result" || spec.binders.contains(x))
    {
        return Err(Failure::InvalidFormula(
            "parameter shadowed by contract binder".into(),
        ));
    }
    check_spec_domains(&domains, &ret_dom, &body.inputs, &spec.binders, &spec.body)?;
    // Unannotated `forall(x, ...)` binders in `Formula` denote plain 64-bit `Int` words
    // and never inherit any range refinement, unit or checked carrier from the result type.
    if !spec.binders.is_empty() {
        if let Some(non_int) = domains
            .iter()
            .chain(std::iter::once(&ret_dom))
            .find(|d| !d.is_wrapping_i64())
        {
            return Err(Failure::InvalidDomain(DomainError::IncompatibleCarrier {
                left: non_int.carrier,
                right: Carrier::INT,
            }));
        }
    }
    for _ in &spec.binders {
        domains.push(InputDomain::int_word());
    }
    let mut fuel = NODES;
    let mut goal = spec
        .body
        .bind(&mut |v| match v {
            Reference::Count(..) | Reference::Element(..) => Err(Failure::InvalidFormula(
                "list observations require receiver state".into(),
            )),
            Reference::Result => {
                fuel = fuel.checked_sub(term.nodes()).ok_or_else(|| {
                    let mut b = limit("substitution_nodes", NODES, NODES - fuel + term.nodes());
                    b.consumed = NODES - fuel;
                    Failure::Exhausted {
                        obligation: Condition::Bool(false),
                        positive: true,
                        assumptions: Vec::new(),
                        budgets: vec![b],
                    }
                })?;
                Ok(term.clone())
            }
            Reference::Current(x) => body
                .inputs
                .iter()
                .chain(&spec.binders)
                .position(|n| n == x)
                .map(Term::Arg)
                .ok_or_else(|| Failure::InvalidFormula(format!("unknown parameter `{x}`"))),
            Reference::Old(x) => body
                .inputs
                .iter()
                .position(|n| n == x)
                .map(Term::Arg)
                .ok_or_else(|| Failure::InvalidFormula(format!("unknown parameter `{x}`"))),
        })?;
    if ret_dom.carrier.overflow == Overflow::Violate
        || domains.iter().any(|d| d.carrier.overflow == Overflow::Violate)
    {
        goal = conjoin_body_defined(goal, term);
    }
    prove_typed_with_result(&domains, Some(ret_dom), &goal, cfg)
}

/// Prove algebraic equivalence between two resolved functions in `Meanings`,
/// rejecting incompatible carriers, distinct identities, enforced ranges,
/// unit dimensions, denomination scales or point origins even when raw 64-bit
/// terms coincide.
pub fn prove_function_equivalence(
    meanings: &Meanings,
    lhs_id: FunctionId,
    lhs_body: &Body,
    rhs_id: FunctionId,
    rhs_body: &Body,
    cfg: Limits,
) -> Result<Proof, Failure> {
    let (lhs_params, lhs_ret) =
        validate_function_meanings(meanings, lhs_id, lhs_body).map_err(Failure::InvalidDomain)?;
    let (rhs_params, rhs_ret) =
        validate_function_meanings(meanings, rhs_id, rhs_body).map_err(Failure::InvalidDomain)?;
    if lhs_params.len() != rhs_params.len() {
        return Err(Failure::InvalidFormula("different parameter counts".into()));
    }
    for (lp, rp) in lhs_params.iter().zip(&rhs_params) {
        lp.check_signature_compatible(rp)
            .map_err(Failure::InvalidDomain)?;
    }
    let (Some(lr), Some(rr)) = (&lhs_ret, &rhs_ret) else {
        return Err(Failure::InvalidFormula(
            "function has no arithmetic return value".into(),
        ));
    };
    lr.check_signature_compatible(rr)
        .map_err(Failure::InvalidDomain)?;

    let lhs_term = resolve_function_term(meanings, lhs_id, lhs_body)?;
    let rhs_term = resolve_function_term(meanings, rhs_id, rhs_body)?;
    let goal = Condition::Compare(Compare::Eq, lhs_term.clone(), rhs_term.clone());
    prove_typed_with_result(&lhs_params, Some(lr.clone()), &goal, cfg)
}

#[cfg(test)]
mod tests {
    use super::*;
    use hale_model::proof::algebra::{LinStep, SignedConclusion, SignedNode};

    #[test]
    fn composition_preserves_every_possible_order() {
        for xy in 1..8 {
            for yz in 1..8 {
                let sign = |x, y| {
                    if x < y {
                        1
                    } else if x == y {
                        2
                    } else {
                        4
                    }
                };
                let mut expected = 0;
                for x in 0..3 {
                    for y in 0..3 {
                        for z in 0..3 {
                            if sign(x, y) & xy != 0 && sign(y, z) & yz != 0 {
                                expected |= sign(x, z);
                            }
                        }
                    }
                }
                assert_eq!(compose(xy, yz), expected);
            }
        }
    }

    fn ints(n: usize) -> Vec<InputDomain> {
        vec![InputDomain::int_word(); n]
    }

    fn add_t(a: Term, b: Term) -> Term {
        Term::Add(a.into(), b.into())
    }
    fn sub_t(a: Term, b: Term) -> Term {
        Term::Sub(a.into(), b.into())
    }
    fn mul_t(a: Term, b: Term) -> Term {
        Term::Mul(a.into(), b.into())
    }
    fn neg_t(a: Term) -> Term {
        Term::Neg(a.into())
    }
    fn cmp_c(op: Compare, a: Term, b: Term) -> Condition<usize> {
        Condition::Compare(op, a, b)
    }
    fn imp_c(a: Condition<usize>, b: Condition<usize>) -> Condition<usize> {
        Condition::Implies(a.into(), b.into())
    }
    fn and_c(a: Condition<usize>, b: Condition<usize>) -> Condition<usize> {
        Condition::And(a.into(), b.into())
    }

    #[test]
    fn multivariate_polynomials_odd_unit_cancellation_and_zero_divisor_counterexamples() {
        // 1. Lagrange's two-square identity: (a^2 + b^2)(c^2 + d^2) == (ac - bd)^2 + (ad + bc)^2
        let (a, b, c, d) = (Term::Arg(0), Term::Arg(1), Term::Arg(2), Term::Arg(3));
        let lhs = mul_t(
            add_t(mul_t(a.clone(), a.clone()), mul_t(b.clone(), b.clone())),
            add_t(mul_t(c.clone(), c.clone()), mul_t(d.clone(), d.clone())),
        );
        let ac_bd = sub_t(mul_t(a.clone(), c.clone()), mul_t(b.clone(), d.clone()));
        let ad_bc = add_t(mul_t(a.clone(), d.clone()), mul_t(b.clone(), c.clone()));
        let rhs = add_t(
            mul_t(ac_bd.clone(), ac_bd),
            mul_t(ad_bc.clone(), ad_bc),
        );
        let proof =
            prove_typed(&ints(4), &cmp_c(Compare::Eq, lhs, rhs), Limits::default()).unwrap();
        assert!(replay(&proof).is_ok());

        // 2. Odd-unit multiplicative + additive cancellation in Z/2^64Z:
        //    `3 * x + mask == 3 * y + mask => x * x == y * y`
        let (x, y, mask_v) = (Term::Arg(0), Term::Arg(1), Term::Arg(2));
        let hyp_odd = cmp_c(
            Compare::Eq,
            add_t(mul_t(Term::Lit(3), x.clone()), mask_v.clone()),
            add_t(mul_t(Term::Lit(3), y.clone()), mask_v.clone()),
        );
        let sq_eq = cmp_c(
            Compare::Eq,
            mul_t(x.clone(), x.clone()),
            mul_t(y.clone(), y.clone()),
        );
        let odd_proof =
            prove_typed(&ints(3), &imp_c(hyp_odd, sq_eq), Limits::default()).unwrap();
        assert!(replay(&odd_proof).is_ok());

        // 3. Invalid even zero-divisor cancellation in Z/2^64Z:
        //    `2 * x + mask == 2 * y + mask => x == y` is FALSE at `(0, i64::MIN, 0)`!
        let hyp_even = cmp_c(
            Compare::Eq,
            add_t(mul_t(Term::Lit(2), x.clone()), mask_v.clone()),
            add_t(mul_t(Term::Lit(2), y.clone()), mask_v),
        );
        let xy_eq = cmp_c(Compare::Eq, x.clone(), y.clone());
        match prove_typed(&ints(3), &imp_c(hyp_even, xy_eq.clone()), Limits::default()) {
            Err(Failure::Counterexample(ce)) => {
                assert_ne!(ce[0], ce[1]);
                assert_eq!(ce[0].wrapping_mul(2), ce[1].wrapping_mul(2));
            }
            other => panic!("expected zero-divisor counterexample, got {other:?}"),
        }

        // 4. Wrapping constant-offset disequality: `x + 1 != x` for ALL 64-bit wrapping words!
        let ne_proof = prove_typed(
            &ints(1),
            &cmp_c(Compare::Ne, add_t(x.clone(), Term::Lit(1)), x.clone()),
            Limits::default(),
        )
        .unwrap();
        assert!(replay(&ne_proof).is_ok());

        // 5. Opaque subterm cancellation: `(choose(x > 0, y, -y) + 7) - choose(x > 0, y, -y) == 7`
        let branch = Term::If(
            cmp_c(Compare::Gt, x, Term::Lit(0)).into(),
            y.clone().into(),
            neg_t(y).into(),
        );
        let opaque_goal = cmp_c(
            Compare::Eq,
            sub_t(add_t(branch.clone(), Term::Lit(7)), branch),
            Term::Lit(7),
        );
        let opaque_proof = prove_typed(&ints(2), &opaque_goal, Limits::default()).unwrap();
        assert!(replay(&opaque_proof).is_ok());
    }

    #[test]
    fn guarded_signed_inequalities_wrapping_cancellation_and_overflow_controls() {
        let (p0, p1, mask_v) = (Term::Arg(0), Term::Arg(1), Term::Arg(2));

        // 1. Int64.sub_le: `0 <= p1 && p1 <= p0 => p0 - p1 <= p0`
        let sub_le = imp_c(
            and_c(
                cmp_c(Compare::Le, Term::Lit(0), p1.clone()),
                cmp_c(Compare::Le, p1.clone(), p0.clone()),
            ),
            cmp_c(Compare::Le, sub_t(p0.clone(), p1.clone()), p0.clone()),
        );
        let sub_le_proof = prove_typed(&ints(2), &sub_le, Limits::default()).unwrap();
        assert!(replay(&sub_le_proof).is_ok());

        // Negative control: drop `p1 <= p0`: `0 <= p1 => p0 - p1 <= p0` wraps at `p0 = i64::MIN, p1 = 1`!
        let unguarded_sub = imp_c(
            cmp_c(Compare::Le, Term::Lit(0), p1.clone()),
            cmp_c(Compare::Le, sub_t(p0.clone(), p1.clone()), p0.clone()),
        );
        match prove_typed(&ints(2), &unguarded_sub, Limits::default()) {
            Err(Failure::Counterexample(ce)) => {
                assert!(ce[1] >= 0 && ce[0].wrapping_sub(ce[1]) > ce[0]);
            }
            other => panic!("expected underflow counterexample, got {other:?}"),
        }

        // 2. Wrapping mask cancellation BEFORE signed inequality:
        //    `0 <= fee && fee <= revenue => ((revenue + mask) - fee) - mask >= 0 && <= revenue`
        //    Even though `revenue + mask` can wrap for arbitrary 64-bit `mask`!
        let masked = sub_t(
            sub_t(add_t(p0.clone(), mask_v.clone()), p1.clone()),
            mask_v,
        );
        let masked_goal = imp_c(
            and_c(
                cmp_c(Compare::Le, Term::Lit(0), p1.clone()),
                cmp_c(Compare::Le, p1, p0.clone()),
            ),
            and_c(
                cmp_c(Compare::Ge, masked.clone(), Term::Lit(0)),
                cmp_c(Compare::Le, masked, p0),
            ),
        );
        let masked_proof = prove_typed(&ints(3), &masked_goal, Limits::default()).unwrap();
        assert!(replay(&masked_proof).is_ok());

        // 3. Guarded negation (`-x >= 0`): requires `x > i64::MIN`!
        let x = Term::Arg(0);
        let bad_neg = imp_c(
            cmp_c(Compare::Le, x.clone(), Term::Lit(0)),
            cmp_c(Compare::Ge, neg_t(x.clone()), Term::Lit(0)),
        );
        match prove_typed(&ints(1), &bad_neg, Limits::default()) {
            Err(Failure::Counterexample(ce)) => assert_eq!(ce[0], i64::MIN),
            other => panic!("expected i64::MIN negation counterexample, got {other:?}"),
        }
        let good_neg = imp_c(
            and_c(
                cmp_c(Compare::Le, x.clone(), Term::Lit(0)),
                cmp_c(Compare::Gt, x.clone(), Term::Lit(i64::MIN)),
            ),
            cmp_c(Compare::Ge, neg_t(x.clone()), Term::Lit(0)),
        );
        assert!(prove_typed(&ints(1), &good_neg, Limits::default()).is_ok());

        // 4. Bounded square nonnegativity (`|x| <= 3037000499 => x * x >= 0`),
        //    and counterexample at `|x| <= 3037000500`!
        let ok_sq = imp_c(
            and_c(
                cmp_c(Compare::Ge, x.clone(), Term::Lit(-3_037_000_499)),
                cmp_c(Compare::Le, x.clone(), Term::Lit(3_037_000_499)),
            ),
            cmp_c(Compare::Ge, mul_t(x.clone(), x.clone()), Term::Lit(0)),
        );
        assert!(prove_typed(&ints(1), &ok_sq, Limits::default()).is_ok());

        let bad_sq = imp_c(
            and_c(
                cmp_c(Compare::Ge, x.clone(), Term::Lit(-3_037_000_500)),
                cmp_c(Compare::Le, x.clone(), Term::Lit(3_037_000_500)),
            ),
            cmp_c(Compare::Ge, mul_t(x.clone(), x), Term::Lit(0)),
        );
        match prove_typed(&ints(1), &bad_sq, Limits::default()) {
            Err(Failure::Counterexample(ce)) => assert!(ce[0].wrapping_mul(ce[0]) < 0),
            other => panic!("expected square overflow counterexample, got {other:?}"),
        }

        // 5. Guarded even integral cancellation when products do NOT wrap:
        //    `-1_000_000 <= a <= 1_000_000 && -1_000_000 <= b <= 1_000_000 && 2 * a <= 2 * b => a <= b`
        let (a, b) = (Term::Arg(0), Term::Arg(1));
        let guarded_even_cancel = imp_c(
            and_c(
                and_c(
                    cmp_c(Compare::Ge, a.clone(), Term::Lit(-1_000_000)),
                    cmp_c(Compare::Le, a.clone(), Term::Lit(1_000_000)),
                ),
                and_c(
                    and_c(
                        cmp_c(Compare::Ge, b.clone(), Term::Lit(-1_000_000)),
                        cmp_c(Compare::Le, b.clone(), Term::Lit(1_000_000)),
                    ),
                    cmp_c(
                        Compare::Le,
                        mul_t(Term::Lit(2), a.clone()),
                        mul_t(Term::Lit(2), b.clone()),
                    ),
                ),
            ),
            cmp_c(Compare::Le, a, b),
        );
        assert!(prove_typed(&ints(2), &guarded_even_cancel, Limits::default()).is_ok());
    }

    #[test]
    fn non_wrapping_carriers_reject_unbounded_cancellation_and_replay_rejects_tampering() {
        use hale_model::proof::meaning::{Carrier, Meaning};

        // 1. On `I32` (`Overflow::Violate`), `(x + y) - y == x` traps at `(i32::MAX, 1)`!
        let i32_dom = InputDomain {
            meaning: Meaning::Integer(Carrier {
                bits: 32,
                signed: true,
                overflow: Overflow::Violate,
            }),
            carrier: Carrier {
                bits: 32,
                signed: true,
                overflow: Overflow::Violate,
            },
            range: None,
            kind: None,
            dimension: None,
            unit: None,
            scale: None,
            frame: None,
            origin: None,
        };
        let (x, y) = (Term::Arg(0), Term::Arg(1));
        let cancel_goal = cmp_c(
            Compare::Eq,
            sub_t(add_t(x.clone(), y.clone()), y.clone()),
            x.clone(),
        );
        assert!(matches!(
            prove_typed(&[i32_dom.clone(), i32_dom.clone()], &cancel_goal, Limits::default()),
            Err(Failure::Counterexample(_))
        ));
        // But when `x, y` are bounded in `[-1000, 1000]` on `I32`, `(x + y) - y == x` DOES hold without trap!
        let bounded_i32_cancel = imp_c(
            and_c(
                and_c(
                    cmp_c(Compare::Ge, x.clone(), Term::Lit(-1000)),
                    cmp_c(Compare::Le, x.clone(), Term::Lit(1000)),
                ),
                and_c(
                    cmp_c(Compare::Ge, y.clone(), Term::Lit(-1000)),
                    cmp_c(Compare::Le, y, Term::Lit(1000)),
                ),
            ),
            cancel_goal,
        );
        let i32_proof = prove_typed(
            &[i32_dom.clone(), i32_dom.clone()],
            &bounded_i32_cancel,
            Limits::default(),
        )
        .unwrap();
        assert!(replay(&i32_proof).is_ok());

        // 1b. Constant-only arithmetic on checked carrier `I32` must respect intermediate `I32` bounds:
        //     `(2147483647 + 1) - 1 == 2147483647` traps on the addition!
        let const_i32_trap = cmp_c(
            Compare::Eq,
            sub_t(add_t(Term::Lit(i64::from(i32::MAX)), Term::Lit(1)), Term::Lit(1)),
            Term::Lit(i64::from(i32::MAX)),
        );
        assert!(matches!(
            prove_typed(std::slice::from_ref(&i32_dom), &const_i32_trap, Limits::default()),
            Err(Failure::Counterexample(_))
        ));
        let forged_const_ring = Proof {
            domains: vec![i32_dom.clone()],
            result_domain: None,
            goal: const_i32_trap.clone(),
            root: Derivation::RingEq(hale_model::proof::algebra::RingCert {
                atoms: vec![],
                factors: vec![],
            }),
        };
        assert!(replay(&forged_const_ring).is_err());
        let forged_mixed_const_ring = Proof {
            domains: vec![InputDomain::int_word(), i32_dom.clone()],
            result_domain: None,
            goal: const_i32_trap,
            root: Derivation::RingEq(hale_model::proof::algebra::RingCert {
                atoms: vec![],
                factors: vec![],
            }),
        };
        assert!(replay(&forged_mixed_const_ring).is_err());
        // Ambiguous carrier on `1 == 1` (`[I32, Int]`) must NEVER produce a false counterexample!
        let ambig_one_eq_one = cmp_c(Compare::Eq, Term::Lit(1), Term::Lit(1));
        assert_eq!(
            counterexample_for(&[i32_dom.clone(), InputDomain::int_word()], &ambig_one_eq_one),
            None
        );
        assert!(matches!(
            prove_typed(
                &[i32_dom.clone(), InputDomain::int_word()],
                &ambig_one_eq_one,
                Limits::default()
            ),
            Err(Failure::Unresolved { .. })
        ));
        assert!(matches!(
            prove_typed(
                &[i32_dom.clone(), InputDomain::int_word()],
                &cmp_c(Compare::Eq, Term::Arg(0), Term::Arg(1)),
                Limits::default()
            ),
            Err(Failure::Unresolved { .. })
        ));
        // Non-overflowing constant-only `I32` equality still proves via `SignedFits`:
        let const_i32_ok = cmp_c(
            Compare::Eq,
            sub_t(add_t(Term::Lit(100), Term::Lit(1)), Term::Lit(1)),
            Term::Lit(100),
        );
        let const_i32_proof =
            prove_typed(std::slice::from_ref(&i32_dom), &const_i32_ok, Limits::default()).unwrap();
        assert!(replay(&const_i32_proof).is_ok());

        // 1c. Logical shortcuts and branch splits must never hide a trap on an evaluated path:
        let trap_cmp = cmp_c(Compare::Gt, add_t(x.clone(), Term::Lit(1)), x.clone());
        let trap_or_true = Condition::Or(trap_cmp.clone().into(), Condition::Bool(true).into());
        match prove_typed(std::slice::from_ref(&i32_dom), &trap_or_true, Limits::default()) {
            Err(Failure::Counterexample(ce)) => assert_eq!(ce, vec![i64::from(i32::MAX)]),
            other => panic!("expected i32::MAX trap counterexample on (x + 1 > x) || true, got {other:?}"),
        }
        // Forged `Either { left: false }` with `None` or `WellDefined::Total` on `I32` is rejected by replay!
        for bad_wd in [None, Some(Box::new(WellDefined::Total))] {
            let forged_either = Proof {
                domains: vec![i32_dom.clone()],
                result_domain: None,
                goal: trap_or_true.clone(),
                root: Derivation::Either {
                    left: false,
                    left_defined: bad_wd,
                    proof: Derivation::BoolLiteral.into(),
                },
            };
            assert!(replay(&forged_either).is_err());
        }
        // Reversed `true || (x + 1 > x)` short-circuits on the left and proves safely!
        let true_or_trap = Condition::Or(Condition::Bool(true).into(), trap_cmp.clone().into());
        let short_circuit_proof =
            prove_typed(std::slice::from_ref(&i32_dom), &true_or_trap, Limits::default()).unwrap();
        assert!(replay(&short_circuit_proof).is_ok());

        // Guarded `(x < 1000 && x + 1 > x) || true` proves `x + 1 > x` well-defined under `x < 1000`!
        let guarded_or_true = Condition::Or(
            and_c(cmp_c(Compare::Lt, x.clone(), Term::Lit(1000)), trap_cmp.clone()).into(),
            Condition::Bool(true).into(),
        );
        let guarded_or_proof =
            prove_typed(std::slice::from_ref(&i32_dom), &guarded_or_true, Limits::default())
                .unwrap();
        assert!(replay(&guarded_or_proof).is_ok());

        // `implies(x + 1 > x, true)` traps at `i32::MAX`, whereas `implies(x < 1000 && x + 1 > x, true)` proves!
        let trap_imp_true = imp_c(trap_cmp.clone(), Condition::Bool(true));
        match prove_typed(std::slice::from_ref(&i32_dom), &trap_imp_true, Limits::default()) {
            Err(Failure::Counterexample(ce)) => assert_eq!(ce, vec![i64::from(i32::MAX)]),
            other => panic!("expected i32::MAX trap counterexample on implies(x + 1 > x, true), got {other:?}"),
        }
        let guarded_imp_true = imp_c(
            and_c(cmp_c(Compare::Lt, x.clone(), Term::Lit(1000)), trap_cmp),
            Condition::Bool(true),
        );
        assert!(
            prove_typed(std::slice::from_ref(&i32_dom), &guarded_imp_true, Limits::default())
                .is_ok()
        );

        // Erased `Repeat(0, x + 1, 0) == 0` traps on `x + 1` at `i32::MAX` unless `x` is bounded!
        let rep_trap = cmp_c(
            Compare::Eq,
            Term::Repeat(
                Term::Lit(0).into(),
                add_t(x.clone(), Term::Lit(1)).into(),
                Term::Lit(0).into(),
            ),
            Term::Lit(0),
        );
        match prove_typed(std::slice::from_ref(&i32_dom), &rep_trap, Limits::default()) {
            Err(Failure::Counterexample(ce)) => assert_eq!(ce, vec![i64::from(i32::MAX)]),
            other => panic!("expected i32::MAX trap on erased Repeat step, got {other:?}"),
        }
        let rep_guarded = imp_c(cmp_c(Compare::Lt, x.clone(), Term::Lit(1000)), rep_trap);
        let rep_ok =
            prove_typed(std::slice::from_ref(&i32_dom), &rep_guarded, Limits::default()).unwrap();
        assert!(replay(&rep_ok).is_ok());

        // 2. Tampering with a valid certificate is caught by `replay`:
        let (p0, p1) = (Term::Arg(0), Term::Arg(1));
        let sub_le = imp_c(
            and_c(
                cmp_c(Compare::Le, Term::Lit(0), p1.clone()),
                cmp_c(Compare::Le, p1.clone(), p0.clone()),
            ),
            cmp_c(Compare::Le, sub_t(p0.clone(), p1), p0),
        );
        let valid = prove_typed(&ints(2), &sub_le, Limits::default()).unwrap();

        // Tamper 1: strengthen conclusion from `<=` (`Le`) to `<` (`Lt`) without updating proof.
        let mut tampered_goal = valid.clone();
        if let Condition::Implies(g, post) = &valid.goal {
            if let Condition::Compare(_, l, r) = post.as_ref() {
                tampered_goal.goal = imp_c((**g).clone(), cmp_c(Compare::Lt, l.clone(), r.clone()));
            }
        }
        assert!(replay(&tampered_goal).is_err());

        // Tamper 2: corrupt a `LinStep` scale inside the signed proof.
        let mut tampered_step = valid;
        if let Derivation::Implies { body: inner, .. } = &mut tampered_step.root {
            if let Derivation::Signed(sp) = inner.as_mut() {
                if let SignedConclusion::Order { cert, .. } = &mut sp.conclusion {
                    for s in &mut cert.steps {
                        if let LinStep::Combine { scale_left, .. } = s {
                            *scale_left += 1;
                        }
                    }
                }
                // Also test cyclic stage schedule rejection:
                let mut cyclic = (**sp).clone();
                if let Some((stage, _)) = cyclic.base_facts.first_mut() {
                    *stage = cyclic.nodes.len() + 1;
                }
                let bad_cyclic = Proof {
                    domains: ints(2),
                    result_domain: None,
                    goal: cmp_c(Compare::Le, Term::Arg(0), Term::Arg(0)),
                    root: Derivation::Signed(Box::new(cyclic)),
                };
                assert!(replay(&bad_cyclic).is_err());
            }
        }
        assert!(replay(&tampered_step).is_err());

        // Tamper 3: forge a `TypeRangeLower` fact on an unrefined `Int` domain!
        let forged_range = Proof {
            domains: ints(1),
            result_domain: None,
            goal: cmp_c(Compare::Ge, Term::Arg(0), Term::Lit(0)),
            root: Derivation::Signed(Box::new(hale_model::proof::algebra::SignedProof {
                nodes: vec![SignedNode::Input(0), SignedNode::Literal(0)],
                base_facts: vec![
                    (1, hale_model::proof::algebra::BaseFact::TypeRangeLower { node: 0 }),
                    (
                        2,
                        hale_model::proof::algebra::BaseFact::LiteralExact {
                            node: 1,
                            upper: true,
                        },
                    ),
                ],
                conclusion: SignedConclusion::Order {
                    op: Compare::Ge,
                    left_node: 0,
                    right_node: 1,
                    cert: hale_model::proof::algebra::LinRefuteCert {
                        used_facts: vec![0, 1],
                        steps: vec![
                            LinStep::Hyp(0),
                            LinStep::Hyp(1),
                            LinStep::Combine {
                                left: 0,
                                scale_left: 1,
                                right: 1,
                                scale_right: 1,
                            },
                            LinStep::Hyp(2),
                            LinStep::Combine {
                                left: 2,
                                scale_left: 1,
                                right: 3,
                                scale_right: 1,
                            },
                        ],
                        contradiction_step: 4,
                        contradiction_const: -1,
                    },
                },
            })),
        };
        assert!(replay(&forged_range).is_err());
    }

    #[test]
    fn checked_hale_programs_preserve_type_semantics_returns_expressions_and_limits() {
        use hale_frontend::snapshot::{Config, Snapshot};
        use hale_model::{
            proof::{Formula, Predicate, Reference, Word},
            ApplicationModel,
        };

        let compile = |src: &str| -> ApplicationModel {
            let program = hale_syntax::parse_source(src).expect("valid Hale syntax");
            let Ok(snap) = Snapshot::from_program(program, vec![], Config::check(true, false))
            else {
                panic!("checked snapshot")
            };
            snap.demand_model().expect("valid application model").clone()
        };

        let parse_formula = |expr_src: &str| -> Formula {
            let prog = hale_syntax::parse_source(&format!("fn main() {{ let x = {expr_src}; }}\n"))
                .expect("valid formula wrapper");
            let hale_syntax::ast::TopDecl::Fn(f) = &prog.items[0] else {
                unreachable!()
            };
            let hale_syntax::ast::Stmt::Let { value, .. } = &f.body.stmts[0] else {
                unreachable!()
            };
            match crate::proof::formula::lower("ensures", value, None) {
                Predicate::Contract(f) => f,
                Predicate::Ensures(name, k) => Formula {
                    binders: vec![],
                    body: Condition::Compare(
                        Compare::Eq,
                        Word::Arg(Reference::Result),
                        Word::Mul(
                            Word::Arg(Reference::Current(name)).into(),
                            Word::Lit(k).into(),
                        ),
                    ),
                },
                other => panic!("unexpected lowered predicate: {other:?}"),
            }
        };

        let src = r#"
            unit cent;
            unit USD = 100 cent;
            unit token;
            unit kwh;
            unit mK;
            type Money = quantity Int in cent;
            type Dollars = Money in USD;
            type Credits = quantity Int in token;
            type HeadroomEnergy = quantity Int in kwh { range: 0..1000; }
            type DeltaTemp = quantity Int in mK;
            type Kelvin = point DeltaTemp;
            type Celsius = point DeltaTemp { origin: 273_150 mK; }
            type OrderId = distinct Int;
            type Percent = Int { range: 0..101; }

            @export fn escrow_masked(rev: Money, fee: Money, mask: Money) -> Money {
                return ((rev + mask) - fee) - mask;
            }
            @export fn escrow_plain(rev: Money, fee: Money, mask: Money) -> Money {
                return rev - fee;
            }
            @export fn zero_money(rev: Money) -> Money {
                return rev - rev;
            }
            @export fn dollar_plain(rev: Dollars, fee: Dollars, mask: Dollars) -> Dollars {
                return rev - fee;
            }
            @export fn span_plain(rev: Credits, fee: Credits, mask: Credits) -> Credits {
                return rev - fee;
            }
            @export fn headroom_id(x: HeadroomEnergy) -> HeadroomEnergy {
                return x;
            }
            @export fn kelvin_id(t: Kelvin) -> Kelvin { return t; }
            @export fn celsius_id(t: Celsius) -> Celsius { return t; }
            @export fn order_keep(id: OrderId) -> OrderId { return id; }
            @export fn pct_id(x: Percent) -> Percent { return x; }
            @export fn add_percent(a: Percent, b: Percent) -> Int { return a + b; }
            @export fn guarded_add_percent(a: Percent, b: Percent) -> Int {
                return ((a + 7) + b) - 7;
            }
            @export fn wide_add(a: Int, b: Int) -> Int {
                if a < 0 { return 0; }
                return a + b;
            }
            @export fn clamp_percent(x: Int) -> Percent { return Percent(x) or clamp; }
            @export fn settle_usd(x: Money) -> Dollars { return Dollars(x) or half_even; }
            @export fn cancel_i32(x: I32, y: I32) -> I32 { return (x + y) - y; }
            @export fn first_i32(x: I32, y: I32) -> I32 { return x; }
            @export fn nullary_one_i32() -> I32 { return 1; }
            @export fn nullary_overflow_i32() -> I32 { return (1 + 2147483647) - 2147483647; }

            fn clamp_eff(rebate: Int, cap: Int) -> Int {
                if rebate < 0 {
                    return 0;
                }
                if rebate > cap {
                    return cap;
                }
                return rebate;
            }

            @export fn piecewise_rebate(gross: Int, rebate: Int, cap: Int) -> Int {
                if gross <= 0 {
                    return 0;
                }
                let eff = clamp_eff(rebate, cap);
                if eff >= gross {
                    return 0;
                }
                return gross - eff;
            }

            @export fn energy_2d(dx: Int, dy: Int) -> Int {
                return (dx * dx) + (dy * dy);
            }
            @export fn energy_2d_factored(dx: Int, dy: Int) -> Int {
                return ((dx + dy) * (dx + dy)) - (2 * dx * dy);
            }

            @export fn stride_accum(base: Int, steps: Int, delta: Int) -> Int {
                let mut acc = base;
                for i in 0..steps {
                    acc += delta;
                }
                return acc;
            }

            group g = { energy_2d };
            claims {
                sym: require ensures(all g, result == (dy * dy) + (dx * dx));
            }
            fn main() {}
        "#;

        let model = compile(src);
        let facts = &model.analyses.proof_bodies;
        let meanings = &facts.meanings;
        let fn_of = |name: &str| -> (FunctionId, &Body) {
            let (&id, _) = meanings
                .functions
                .iter()
                .find(|(_, s)| s.name == name)
                .unwrap_or_else(|| panic!("missing function `{name}`"));
            (id, &facts.functions[name])
        };

        // 1. Money (`quantity Int in cent`): wrapping mask cancellation + guarded signed bounds + equivalence!
        let (escrow_m_id, escrow_m_b) = fn_of("escrow_masked");
        let (escrow_p_id, escrow_p_b) = fn_of("escrow_plain");
        let money_eq = prove_function_equivalence(
            meanings,
            escrow_m_id,
            escrow_m_b,
            escrow_p_id,
            escrow_p_b,
            Limits::default(),
        )
        .expect("Money masked equivalence");
        assert_eq!(money_eq.domains[0].dimension.as_deref(), Some("cent"));
        assert_eq!(money_eq.domains[0].unit.as_deref(), Some("cent"));

        let money_bounds = parse_formula("implies(0 <= fee && fee <= rev, 0 <= result && result <= rev)");
        let money_proof = prove_function_contract(
            meanings,
            escrow_m_id,
            escrow_m_b,
            &money_bounds,
            Limits::default(),
        )
        .expect("Money masked signed bounds");
        assert!(replay(&money_proof).is_ok());

        // 2. Unit scale, dimension and point-origin mismatches are rejected even on identical 64-bit terms!
        let (dollar_id, dollar_b) = fn_of("dollar_plain");
        assert!(matches!(
            prove_function_equivalence(
                meanings,
                escrow_p_id,
                escrow_p_b,
                dollar_id,
                dollar_b,
                Limits::default()
            ),
            Err(Failure::InvalidDomain(DomainError::IncompatibleScale { .. }))
        ));

        let (span_id, span_b) = fn_of("span_plain");
        assert!(matches!(
            prove_function_equivalence(
                meanings,
                escrow_p_id,
                escrow_p_b,
                span_id,
                span_b,
                Limits::default()
            ),
            Err(Failure::InvalidDomain(DomainError::IncompatibleDimension { .. }))
        ));

        let (kelvin_id, kelvin_b) = fn_of("kelvin_id");
        let (celsius_id, celsius_b) = fn_of("celsius_id");
        assert!(matches!(
            prove_function_equivalence(
                meanings,
                kelvin_id,
                kelvin_b,
                celsius_id,
                celsius_b,
                Limits::default()
            ),
            Err(Failure::InvalidDomain(DomainError::IncompatibleOrigin { .. }))
        ));

        // 3. Distinct identity (`OrderId`) admits no arithmetic normalization!
        let (order_id, order_b) = fn_of("order_keep");
        assert!(matches!(
            prove_function_contract(
                meanings,
                order_id,
                order_b,
                &parse_formula("result == id"),
                Limits::default()
            ),
            Err(Failure::InvalidDomain(DomainError::DistinctIdentity(_)))
        ));

        // 4. Enforced `Kind::Range` (`Percent = Int { range: 0..101; }`) supplies `[0, 100]` bounds,
        //    whereas descriptive `Kind::Quantity` range (`HeadroomMoney`) NEVER supplies value bounds!
        let (pct_id, pct_b) = fn_of("add_percent");
        let pct_proof = prove_function_contract(
            meanings,
            pct_id,
            pct_b,
            &parse_formula("0 <= result && result <= 200"),
            Limits::default(),
        )
        .expect("enforced range bounds prove 0 <= a + b <= 200");
        assert!(replay(&pct_proof).is_ok());

        // Function equivalence rejects mismatched enforced parameter ranges in BOTH argument orders
        // (never fabricating out-of-domain counterexamples or ignoring the wider signature), while
        // proving equivalence symmetrically when both functions share `(Percent, Percent) -> Int`!
        let (wide_id, wide_b) = fn_of("wide_add");
        let (gpct_id, gpct_b) = fn_of("guarded_add_percent");
        for ((lid, lb), (rid, rb)) in [
            ((wide_id, wide_b), (pct_id, pct_b)),
            ((pct_id, pct_b), (wide_id, wide_b)),
        ] {
            assert!(matches!(
                prove_function_equivalence(meanings, lid, lb, rid, rb, Limits::default()),
                Err(Failure::InvalidDomain(DomainError::IncompatibleRange { .. }))
            ));
        }
        for ((lid, lb), (rid, rb)) in [
            ((gpct_id, gpct_b), (pct_id, pct_b)),
            ((pct_id, pct_b), (gpct_id, gpct_b)),
        ] {
            let eq_pct = prove_function_equivalence(meanings, lid, lb, rid, rb, Limits::default())
                .expect("symmetric Percent equivalence");
            assert!(replay(&eq_pct).is_ok());
            let (eq_stmt, _) = emit_lean_statement_and_proof(&eq_pct).unwrap();
            assert!(eq_stmt.contains("((0 : Int) ≤ x0.toInt)"));
        }

        let (head_id, head_b) = fn_of("headroom_id");
        assert!(matches!(
            prove_function_contract(
                meanings,
                head_id,
                head_b,
                &parse_formula("0 <= result"),
                Limits::default()
            ),
            Err(Failure::Counterexample(_))
        ));

        // 4b. Universal `forall(k, ...)` binders denote unbounded `Int`, never borrowing `Percent`'s range!
        let (pid_id, pid_b) = fn_of("pct_id");
        match prove_function_contract(
            meanings,
            pid_id,
            pid_b,
            &parse_formula("forall(k, k >= 0)"),
            Limits::default(),
        ) {
            Err(Failure::Counterexample(ce)) => assert!(ce[1] < 0, "expected k < 0, got {ce:?}"),
            other => panic!("expected k < 0 counterexample on forall(k, k >= 0), got {other:?}"),
        }
        let pct_forall_ok = prove_function_contract(
            meanings,
            pid_id,
            pid_b,
            &parse_formula("forall(k, (result + k) - k == x)"),
            Limits::default(),
        )
        .expect("unbounded Int binder k cancels around Percent result");
        assert_eq!(pct_forall_ok.domains[0].range, Some((0, 101)));
        assert_eq!(pct_forall_ok.domains[1].range, None);
        let (forall_stmt, _) = emit_lean_statement_and_proof(&pct_forall_ok).unwrap();
        assert!(forall_stmt.contains("x0.toInt") && !forall_stmt.contains("x1.toInt"));

        // Dimensional & affine-point formula hygiene:
        assert!(matches!(
            prove_function_contract(
                meanings,
                escrow_p_id,
                escrow_p_b,
                &parse_formula("forall(k, result == k)"),
                Limits::default()
            ),
            Err(Failure::InvalidDomain(DomainError::IncompatibleKind { .. }))
        ));
        assert!(matches!(
            prove_function_contract(
                meanings,
                escrow_p_id,
                escrow_p_b,
                &parse_formula("result == rev + 5"),
                Limits::default()
            ),
            Err(Failure::InvalidFormula(_))
        ));
        assert!(matches!(
            prove_function_contract(
                meanings,
                kelvin_id,
                kelvin_b,
                &parse_formula("result >= 0"),
                Limits::default()
            ),
            Err(Failure::InvalidFormula(_))
        ));
        let kelvin_delta_zero = prove_function_contract(
            meanings,
            kelvin_id,
            kelvin_b,
            &parse_formula("result - t == 0"),
            Limits::default(),
        )
        .expect("Point - Point == 0 delta");
        assert!(replay(&kelvin_delta_zero).is_ok());

        // Nullary unit quantity returning `0cent` preserves its `Money` return meaning before substitution:
        let (zm_id, zm_b) = fn_of("zero_money");
        assert!(matches!(
            prove_function_contract(
                meanings,
                zm_id,
                zm_b,
                &parse_formula("result == 5"),
                Limits::default()
            ),
            Err(Failure::InvalidFormula(_))
        ));
        assert!(matches!(
            prove_function_contract(
                meanings,
                zm_id,
                zm_b,
                &parse_formula("forall(k, result == k)"),
                Limits::default()
            ),
            Err(Failure::InvalidDomain(DomainError::IncompatibleKind { .. }))
        ));
        let zm_ok = prove_function_contract(
            meanings,
            zm_id,
            zm_b,
            &parse_formula("result == 0"),
            Limits::default(),
        )
        .expect("zero_money == 0");
        assert!(replay(&zm_ok).is_ok());

        // 5. Narrowing / rounding cast conversions (`Percent(x) or clamp`, `Dollars(x) or half_even`) are rejected!
        for cast_fn in ["clamp_percent", "settle_usd"] {
            let (cid, cb) = fn_of(cast_fn);
            assert!(matches!(
                prove_function_contract(
                    meanings,
                    cid,
                    cb,
                    &parse_formula("result == result"),
                    Limits::default()
                ),
                Err(Failure::InvalidDomain(
                    DomainError::LossyConversion { .. }
                        | DomainError::ReturnMismatch(_)
                        | DomainError::IncompatibleScale { .. }
                ))
            ));
        }

        // 6. Non-wrapping `I32` (`Overflow::Violate`) rejects `(x + y) - y == x` due to intermediate overflow trap,
        //    while proving it under explicit non-overflowing bounds!
        let (ci32_id, ci32_b) = fn_of("cancel_i32");
        let (fi32_id, fi32_b) = fn_of("first_i32");
        assert!(matches!(
            prove_function_equivalence(
                meanings,
                ci32_id,
                ci32_b,
                fi32_id,
                fi32_b,
                Limits::default()
            ),
            Err(Failure::Counterexample(_))
        ));
        let bounded_i32 = prove_function_contract(
            meanings,
            ci32_id,
            ci32_b,
            &parse_formula("implies(-1000 <= x && x <= 1000 && -1000 <= y && y <= 1000, result == x)"),
            Limits::default(),
        )
        .expect("bounded I32 cancellation without trap");
        assert!(replay(&bounded_i32).is_ok());

        // 6b. Nullary checked `I32` functions retain their return carrier across both contract and equivalence,
        //     and ambiguous `[I32, Int]` universal quantification never fabricates a false counterexample!
        let (n1_id, n1_b) = fn_of("nullary_one_i32");
        let (no_id, no_b) = fn_of("nullary_overflow_i32");
        assert_eq!(
            match prove_function_contract(
                meanings,
                n1_id,
                n1_b,
                &parse_formula("((result + 2147483647) - 2147483647) == result"),
                Limits::default(),
            ) {
                Err(Failure::Counterexample(ce)) => ce,
                other => panic!("expected empty counterexample on nullary I32 overflow, got {other:?}"),
            },
            Vec::<i64>::new()
        );
        assert!(matches!(
            prove_function_equivalence(meanings, no_id, no_b, n1_id, n1_b, Limits::default()),
            Err(Failure::Counterexample(ce)) if ce.is_empty()
        ));
        let nullary_i32_ok = prove_function_contract(
            meanings,
            n1_id,
            n1_b,
            &parse_formula("((result + 10) - 10) == result"),
            Limits::default(),
        )
        .expect("non-overflowing nullary I32 equality");
        assert!(nullary_i32_ok.domains.is_empty() && nullary_i32_ok.result_domain.is_some());
        assert!(replay(&nullary_i32_ok).is_ok());
        assert!(emit_lean_statement_and_proof(&nullary_i32_ok).is_err());
        // Cross-carrier `forall(k, ...)` over `I32` functions (including nullary literal/overflowing bodies)
        // is rejected before substitution and at `replay`:
        for (fid, fb, expr) in [
            (no_id, no_b, "forall(k, result + k == 1 + k)"),
            (n1_id, n1_b, "forall(k, result + k == 1 + k)"),
            (no_id, no_b, "forall(k, 1 == 1)"),
            (fi32_id, fi32_b, "forall(k, 1 == 1)"),
        ] {
            assert!(matches!(
                prove_function_contract(meanings, fid, fb, &parse_formula(expr), Limits::default()),
                Err(Failure::InvalidDomain(DomainError::IncompatibleCarrier { .. }))
            ));
        }
        // Nullary `I32` body overflow is caught even when `result` is omitted or short-circuited:
        for expr in ["true", "1 == 1", "true || result == 1"] {
            assert!(
                matches!(
                    prove_function_contract(
                        meanings,
                        no_id,
                        no_b,
                        &parse_formula(expr),
                        Limits::default()
                    ),
                    Err(Failure::Counterexample(ref ce)) if ce.is_empty()
                ),
                "expected empty counterexample on `{expr}` for overflowing nullary I32"
            );
        }
        let forged_nullary_ring = Proof {
            domains: vec![],
            result_domain: nullary_i32_ok.result_domain.clone(),
            goal: cmp_c(Compare::Eq, Term::Lit(1), Term::Lit(1)),
            root: Derivation::RingEq(hale_model::proof::algebra::RingCert {
                atoms: vec![],
                factors: vec![],
            }),
        };
        assert!(replay(&forged_nullary_ring).is_err());
        let forged_mixed_result_ring = Proof {
            domains: vec![InputDomain::int_word()],
            result_domain: nullary_i32_ok.result_domain.clone(),
            goal: cmp_c(
                Compare::Eq,
                add_t(
                    sub_t(
                        add_t(Term::Lit(1), Term::Lit(i64::from(i32::MAX))),
                        Term::Lit(i64::from(i32::MAX)),
                    ),
                    Term::Arg(0),
                ),
                add_t(Term::Lit(1), Term::Arg(0)),
            ),
            root: Derivation::RingEq(hale_model::proof::algebra::RingCert {
                atoms: vec![hale_model::proof::algebra::RingAtom::Input(0)],
                factors: vec![],
            }),
        };
        assert!(replay(&forged_mixed_result_ring).is_err());

        // 7. Piecewise guarded rebate (`if` + nested `choose`), 2D energy (`dx^2 + dy^2`), and bounded `for` loop (`repeat_add`)!
        let (reb_id, reb_b) = fn_of("piecewise_rebate");
        let reb_proof = prove_function_contract(
            meanings,
            reb_id,
            reb_b,
            &parse_formula("implies(cap >= 0, 0 <= result && (gross <= 0 || result <= gross))"),
            Limits::default(),
        )
        .expect("piecewise rebate bounds");
        assert!(replay(&reb_proof).is_ok());

        let (e1_id, e1_b) = fn_of("energy_2d");
        let (e2_id, e2_b) = fn_of("energy_2d_factored");
        let e_eq = prove_function_equivalence(meanings, e1_id, e1_b, e2_id, e2_b, Limits::default())
            .expect("2D energy polynomial identity");
        assert!(replay(&e_eq).is_ok());
        let e_pos = prove_function_contract(
            meanings,
            e1_id,
            e1_b,
            &parse_formula("implies(-1000000 <= dx && dx <= 1000000 && -1000000 <= dy && dy <= 1000000, 0 <= result && result <= 2000000000000)"),
            Limits::default(),
        )
        .expect("2D energy nonnegativity and upper bound");
        assert!(replay(&e_pos).is_ok());

        let (st_id, st_b) = fn_of("stride_accum");
        let st_proof = prove_function_contract(
            meanings,
            st_id,
            st_b,
            &parse_formula("implies(0 <= base && base <= 1000 && 0 <= steps && steps <= 100 && 0 <= delta && delta <= 50, base <= result && result <= 6000)"),
            Limits::default(),
        )
        .expect("bounded repeat_add loop monotonicity");
        assert!(replay(&st_proof).is_ok());

        // 8. Tampering with `meanings.returns` or stripping `meanings.expressions` is rejected!
        let mut stale_returns = meanings.clone();
        stale_returns
            .returns
            .insert(e1_id, Returned::Expression(Term::Lit(0)));
        assert!(matches!(
            prove_function_contract(
                &stale_returns,
                e1_id,
                e1_b,
                &parse_formula("result == (dx * dx) + (dy * dy)"),
                Limits::default()
            ),
            Err(Failure::InvalidDomain(DomainError::ReturnMismatch(_)))
        ));

        let mut stripped_exprs = meanings.clone();
        stripped_exprs
            .expressions
            .retain(|&(fid, _, _), _| fid != e1_id);
        assert!(matches!(
            prove_function_contract(
                &stripped_exprs,
                e1_id,
                e1_b,
                &parse_formula("result == (dx * dx) + (dy * dy)"),
                Limits::default()
            ),
            Err(Failure::InvalidDomain(DomainError::MissingExpressions(_)))
        ));

        // 9. Explicit deterministic budget exhaustion diagnostics!
        let (a, b, c, d) = (Term::Arg(0), Term::Arg(1), Term::Arg(2), Term::Arg(3));
        let deg4 = mul_t(
            mul_t(add_t(a.clone(), b.clone()), add_t(b.clone(), c.clone())),
            mul_t(add_t(c.clone(), d.clone()), add_t(d.clone(), a.clone())),
        );
        // Use a false goal without small counterexample or check budget directly via impossible / guarded query:
        let guarded_deg4 = imp_c(
            cmp_c(Compare::Eq, mul_t(a.clone(), a.clone()), Term::Lit(2)),
            cmp_c(Compare::Eq, deg4.clone(), Term::Lit(0)),
        );
        let check_budget = |cfg: Limits, expected_name: &str| {
            match prove_typed(&ints(4), &guarded_deg4, cfg) {
                Err(Failure::Exhausted { budgets, .. }) => {
                    assert!(
                        budgets.iter().any(|x| x.name == expected_name && x.exhausted),
                        "expected exhausted `{expected_name}`, got {budgets:?}"
                    );
                }
                other => panic!("expected Exhausted({expected_name}), got {other:?}"),
            }
        };
        check_budget(
            Limits {
                max_steps: 2,
                ..Limits::default()
            },
            "polynomial_steps",
        );
        check_budget(
            Limits {
                max_degree: 2,
                ..Limits::default()
            },
            "polynomial_degree",
        );
        check_budget(
            Limits {
                max_monomials: 2,
                ..Limits::default()
            },
            "monomials",
        );
        check_budget(
            Limits {
                max_depth: 0,
                ..Limits::default()
            },
            "algebra_depth",
        );

        let deep_lin_guard = imp_c(
            and_c(
                cmp_c(Compare::Eq, mul_t(a.clone(), a.clone()), Term::Lit(2)),
                and_c(
                    cmp_c(Compare::Le, a.clone(), b.clone()),
                    cmp_c(Compare::Le, b, c.clone()),
                ),
            ),
            cmp_c(Compare::Le, a, c),
        );
        match prove_typed(
            &ints(4),
            &deep_lin_guard,
            Limits {
                max_facts: 1,
                ..Limits::default()
            },
        ) {
            Err(Failure::Exhausted { budgets, .. }) => {
                assert!(budgets.iter().any(|x| x.name == "comparison_facts"));
            }
            other => panic!("expected comparison_facts exhaustion, got {other:?}"),
        }
    }

    #[test]
    fn emitted_lean_certificates_replay_in_kernel_and_reject_weakened_premises() {
        use std::fmt::Write as _;
        use std::path::Path;
        use std::process::Command;

        let (x0, x1, x2, x3) = (Term::Arg(0), Term::Arg(1), Term::Arg(2), Term::Arg(3));
        let mut cases: Vec<(&str, Vec<InputDomain>, Condition<usize>)> = Vec::new();

        // 0. Int64.sub_le (original goal + BOTH premises `0 <= x1` and `x1 <= x0`!)
        cases.push((
            "thm_sub_le",
            ints(2),
            imp_c(
                cmp_c(Compare::Le, Term::Lit(0), x1.clone()),
                imp_c(
                    cmp_c(Compare::Le, x1.clone(), x0.clone()),
                    cmp_c(Compare::Le, sub_t(x0.clone(), x1.clone()), x0.clone()),
                ),
            ),
        ));

        // 1. Lagrange two-square polynomial identity (`eq_of_norm`)
        let lhs_lag = mul_t(
            add_t(mul_t(x0.clone(), x0.clone()), mul_t(x1.clone(), x1.clone())),
            add_t(mul_t(x2.clone(), x2.clone()), mul_t(x3.clone(), x3.clone())),
        );
        let ac_bd = sub_t(mul_t(x0.clone(), x2.clone()), mul_t(x1.clone(), x3.clone()));
        let ad_bc = add_t(mul_t(x0.clone(), x3.clone()), mul_t(x1.clone(), x2.clone()));
        let rhs_lag = add_t(mul_t(ac_bd.clone(), ac_bd), mul_t(ad_bc.clone(), ad_bc));
        cases.push(("thm_lagrange", ints(4), cmp_c(Compare::Eq, lhs_lag, rhs_lag)));

        // 2. Compound multi-equation ideal + odd-unit cancellation (`eq_of_ideal`)
        //    `5 * x0 + x2 == x3 && x3 - x2 == 5 * x1 => x0 * x0 == x1 * x1`
        cases.push((
            "thm_odd_ideal",
            ints(4),
            imp_c(
                and_c(
                    cmp_c(
                        Compare::Eq,
                        add_t(mul_t(Term::Lit(5), x0.clone()), x2.clone()),
                        x3.clone(),
                    ),
                    cmp_c(
                        Compare::Eq,
                        sub_t(x3.clone(), x2.clone()),
                        mul_t(Term::Lit(5), x1.clone()),
                    ),
                ),
                cmp_c(
                    Compare::Eq,
                    mul_t(x0.clone(), x0.clone()),
                    mul_t(x1.clone(), x1.clone()),
                ),
            ),
        ));

        // 3. Wrapping constant-offset disequality (`ne_of_ideal_const`)
        cases.push((
            "thm_ne_const",
            ints(2),
            cmp_c(
                Compare::Ne,
                sub_t(add_t(x0.clone(), add_t(x1.clone(), Term::Lit(9))), x1.clone()),
                add_t(x0.clone(), Term::Lit(4)),
            ),
        ));

        // 4. Wrapping contradiction (`false_of_ideal_const` / `VacuousImplies`)
        cases.push((
            "thm_ring_contra",
            ints(2),
            imp_c(
                cmp_c(Compare::Eq, add_t(x0.clone(), Term::Lit(1)), x0.clone()),
                cmp_c(Compare::Eq, x0.clone(), x1.clone()),
            ),
        ));

        // 5. Wrapping mask cancellation BEFORE signed inequality (`SignedNode::Rewrite` + `subFitsLin`)
        let masked = sub_t(
            sub_t(add_t(x0.clone(), x2.clone()), x1.clone()),
            x2.clone(),
        );
        cases.push((
            "thm_masked_escrow",
            ints(3),
            imp_c(
                and_c(
                    cmp_c(Compare::Le, Term::Lit(0), x1.clone()),
                    cmp_c(Compare::Le, x1.clone(), x0.clone()),
                ),
                and_c(
                    cmp_c(Compare::Ge, masked.clone(), Term::Lit(0)),
                    cmp_c(Compare::Le, masked, x0.clone()),
                ),
            ),
        ));

        // 6. Guarded negation (`negFitsLin`)
        cases.push((
            "thm_guarded_neg",
            ints(1),
            imp_c(
                and_c(
                    cmp_c(Compare::Le, x0.clone(), Term::Lit(0)),
                    cmp_c(Compare::Gt, x0.clone(), Term::Lit(i64::MIN)),
                ),
                cmp_c(Compare::Ge, neg_t(x0.clone()), Term::Lit(0)),
            ),
        ));

        // 7. Bounded 2D squared distance (`squareFitsLin` + `addFitsLin`)
        let dist2 = add_t(mul_t(x0.clone(), x0.clone()), mul_t(x1.clone(), x1.clone()));
        cases.push((
            "thm_dist_sq_2d",
            ints(2),
            imp_c(
                and_c(
                    and_c(
                        cmp_c(Compare::Ge, x0.clone(), Term::Lit(-1_000_000)),
                        cmp_c(Compare::Le, x0.clone(), Term::Lit(1_000_000)),
                    ),
                    and_c(
                        cmp_c(Compare::Ge, x1.clone(), Term::Lit(-1_000_000)),
                        cmp_c(Compare::Le, x1.clone(), Term::Lit(1_000_000)),
                    ),
                ),
                and_c(
                    cmp_c(Compare::Ge, dist2.clone(), Term::Lit(0)),
                    cmp_c(Compare::Le, dist2, Term::Lit(2_000_000_000_000)),
                ),
            ),
        ));

        // 8. General bilinear bounded product (`mulBoundedFitsLin`)
        let prod_xy = mul_t(x0.clone(), x1.clone());
        cases.push((
            "thm_mul_bounded",
            ints(2),
            imp_c(
                and_c(
                    and_c(
                        cmp_c(Compare::Ge, x0.clone(), Term::Lit(-500)),
                        cmp_c(Compare::Le, x0.clone(), Term::Lit(1000)),
                    ),
                    and_c(
                        cmp_c(Compare::Ge, x1.clone(), Term::Lit(-300)),
                        cmp_c(Compare::Le, x1.clone(), Term::Lit(400)),
                    ),
                ),
                and_c(
                    cmp_c(Compare::Ge, prod_xy.clone(), Term::Lit(-300_000)),
                    cmp_c(Compare::Le, prod_xy, Term::Lit(400_000)),
                ),
            ),
        ));

        // 9. Guarded positive, negative, AND non-zero integral cancellations + Chvátal-Gomory GCD cut (`2 * x0 <= 5 => x0 <= 2`)!
        cases.push((
            "thm_cg_cut_and_pos_cancel",
            ints(2),
            imp_c(
                and_c(
                    and_c(
                        cmp_c(Compare::Ge, x0.clone(), Term::Lit(-100_000)),
                        cmp_c(Compare::Le, x0.clone(), Term::Lit(100_000)),
                    ),
                    and_c(
                        and_c(
                            cmp_c(Compare::Ge, x1.clone(), Term::Lit(-100_000)),
                            cmp_c(Compare::Le, x1.clone(), Term::Lit(100_000)),
                        ),
                        and_c(
                            cmp_c(Compare::Le, mul_t(Term::Lit(2), x0.clone()), Term::Lit(5)),
                            cmp_c(
                                Compare::Lt,
                                mul_t(Term::Lit(4), x0.clone()),
                                mul_t(Term::Lit(4), x1.clone()),
                            ),
                        ),
                    ),
                ),
                and_c(
                    cmp_c(Compare::Le, x0.clone(), Term::Lit(2)),
                    cmp_c(Compare::Lt, x0.clone(), x1.clone()),
                ),
            ),
        ));

        cases.push((
            "thm_neg_and_nz_cancel",
            ints(3),
            imp_c(
                and_c(
                    and_c(
                        cmp_c(Compare::Ge, x0.clone(), Term::Lit(-1000)),
                        cmp_c(Compare::Le, x0.clone(), Term::Lit(1000)),
                    ),
                    and_c(
                        and_c(
                            cmp_c(Compare::Ge, x1.clone(), Term::Lit(-1000)),
                            cmp_c(Compare::Le, x1.clone(), Term::Lit(1000)),
                        ),
                        and_c(
                            and_c(
                                cmp_c(Compare::Ge, x2.clone(), Term::Lit(-1000)),
                                cmp_c(Compare::Le, x2.clone(), Term::Lit(1000)),
                            ),
                            and_c(
                                cmp_c(Compare::Ne, x2.clone(), Term::Lit(0)),
                                cmp_c(
                                    Compare::Eq,
                                    mul_t(x2.clone(), x0.clone()),
                                    mul_t(x2.clone(), x1.clone()),
                                ),
                            ),
                        ),
                    ),
                ),
                cmp_c(Compare::Eq, x0.clone(), x1.clone()),
            ),
        ));

        // 10. Enforced `Kind::Range` (`Percent = Int { range: 0..101; }`) emits BOTH range premises per input!
        let mut pct_dom = InputDomain::int_word();
        pct_dom.kind = Some(Kind::Range);
        pct_dom.range = Some((0, 101));
        cases.push((
            "thm_percent_range",
            vec![pct_dom.clone(), pct_dom],
            and_c(
                cmp_c(Compare::Ge, add_t(x0.clone(), x1.clone()), Term::Lit(0)),
                cmp_c(Compare::Le, add_t(x0.clone(), x1.clone()), Term::Lit(200)),
            ),
        ));

        // 11. Piecewise `If` (`choose`) + `Repeat` (`HaleControl.repeatAdd`) with `CaseSplit` and `DeadBranch`!
        let clamped = Term::If(
            cmp_c(Compare::Lt, x0.clone(), Term::Lit(0)).into(),
            Term::Lit(0).into(),
            Term::If(
                cmp_c(Compare::Gt, x0.clone(), Term::Lit(100)).into(),
                Term::Lit(100).into(),
                x0.clone().into(),
            )
            .into(),
        );
        cases.push((
            "thm_piecewise_clamp",
            ints(1),
            and_c(
                cmp_c(Compare::Ge, clamped.clone(), Term::Lit(0)),
                cmp_c(Compare::Le, clamped, Term::Lit(100)),
            ),
        ));

        let rep = Term::Repeat(x1.clone().into(), x2.clone().into(), x0.clone().into());
        cases.push((
            "thm_repeat_add",
            ints(3),
            imp_c(
                and_c(
                    and_c(
                        cmp_c(Compare::Ge, x0.clone(), Term::Lit(0)),
                        cmp_c(Compare::Le, x0.clone(), Term::Lit(1000)),
                    ),
                    and_c(
                        cmp_c(Compare::Le, x1.clone(), Term::Lit(50)),
                        and_c(
                            cmp_c(Compare::Ge, x2.clone(), Term::Lit(0)),
                            cmp_c(Compare::Le, x2, Term::Lit(20)),
                        ),
                    ),
                ),
                and_c(
                    cmp_c(Compare::Ge, rep.clone(), x0.clone()),
                    cmp_c(Compare::Le, rep, Term::Lit(2000)),
                ),
            ),
        ));

        // 12. Classical disjunction (`ClassicalSplit`): `(x0 <= 0) || (x0 - 1 < x0 && x0 >= 1)`
        cases.push((
            "thm_classical_disj",
            ints(1),
            Condition::Or(
                cmp_c(Compare::Le, x0.clone(), Term::Lit(0)).into(),
                and_c(
                    cmp_c(Compare::Lt, sub_t(x0.clone(), Term::Lit(1)), x0.clone()),
                    cmp_c(Compare::Ge, x0.clone(), Term::Lit(1)),
                )
                .into(),
            ),
        ));

        let repo_root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../..")
            .canonicalize()
            .expect("repo root");
        let control_lean = std::fs::read_to_string(repo_root.join("lean/Verification/Control.lean"))
            .expect("Control.lean");
        let algebra_lean = std::fs::read_to_string(repo_root.join("lean/Verification/Algebra.lean"))
            .expect("Algebra.lean");

        let mut lean_src = String::new();
        lean_src.push_str(&control_lean);
        lean_src.push('\n');
        lean_src.push_str(&algebra_lean);
        lean_src.push('\n');

        for (name, doms, goal) in &cases {
            let proof = prove_typed(doms, goal, Limits::default())
                .unwrap_or_else(|e| panic!("failed to prove `{name}`: {e:?}"));
            let (stmt, body) = emit_lean_statement_and_proof(&proof)
                .unwrap_or_else(|e| panic!("failed to emit Lean for `{name}`: {e}"));
            if *name == "thm_sub_le" {
                assert_eq!(
                    stmt,
                    "(∀ x0 x1 : BitVec 64, ((((0 : BitVec 64)).toInt <= (x1).toInt) → (((x1).toInt <= (x0).toInt) → (((x0 - x1)).toInt <= (x0).toInt))))"
                );
            }
            if *name == "thm_percent_range" {
                assert!(
                    stmt.contains("((0 : Int) ≤ x0.toInt)")
                        && stmt.contains("(x0.toInt ≤ (100 : Int))")
                        && stmt.contains("((0 : Int) ≤ x1.toInt)")
                        && stmt.contains("(x1.toInt ≤ (100 : Int))"),
                    "expected both range bounds per input, got: {stmt}"
                );
            }
            writeln!(lean_src, "theorem {name} : {stmt} := {body}\n").unwrap();
        }

        // Write generated replay and negative-control files for independent Lean / leanchecker verification.
        let out_dir = std::env::temp_dir().join("hale-algebra-replay");
        std::fs::create_dir_all(&out_dir).expect("temp dir");
        let replay_file = out_dir.join("Replay.lean");
        std::fs::write(&replay_file, &lean_src).expect("write Replay.lean");

        // Negative control 1: drop the second premise `(x1 <= x0)` from `thm_sub_le`!
        let missing_premise = lean_src.replacen(
            "(((x1).toInt <= (x0).toInt) → (((x0 - x1)).toInt <= (x0).toInt))",
            "(((x0 - x1)).toInt <= (x0).toInt)",
            1,
        );
        assert_ne!(missing_premise, lean_src);
        let missing_premise_file = out_dir.join("TamperedPremise.lean");
        std::fs::write(&missing_premise_file, &missing_premise).expect("write TamperedPremise.lean");

        // Negative control 2: drop the upper range premise `(x0.toInt ≤ (100 : Int))` from `thm_percent_range`!
        let missing_range = lean_src.replacen("(x0.toInt ≤ (100 : Int)) → ", "", 1);
        assert_ne!(missing_range, lean_src);
        let missing_range_file = out_dir.join("TamperedRange.lean");
        std::fs::write(&missing_range_file, &missing_range).expect("write TamperedRange.lean");

        // If `lake` is runnable in this environment, invoke the Lean 4 kernel directly!
        let lake_ok = Command::new("lake")
            .arg("--version")
            .output()
            .is_ok_and(|o| o.status.success());
        if lake_ok {
            let check = |file: &Path| {
                Command::new("lake")
                    .current_dir(repo_root.join("lean/HaleCore"))
                    .args(["env", "lean", "-DwarningAsError=true"])
                    .arg(file)
                    .output()
                    .expect("run lake env lean")
            };
            let ok_out = check(&replay_file);
            assert!(
                ok_out.status.success(),
                "Lean kernel rejected Replay.lean:\n{}\n{}",
                String::from_utf8_lossy(&ok_out.stdout),
                String::from_utf8_lossy(&ok_out.stderr)
            );
            assert!(
                !check(&missing_premise_file).status.success(),
                "a missing premise in thm_sub_le still replayed!"
            );
            assert!(
                !check(&missing_range_file).status.success(),
                "a missing range bound in thm_percent_range still replayed!"
            );
        }
    }
}
