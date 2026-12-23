//! Proof-producing commutative-ring normalization and ideal reduction
//! over wrapping 64-bit words (`Z/2^64Z`, `Carrier::INT`).
use super::signed::common_carrier;
use crate::proof::diagnostic::limit;
use hale_model::proof::{
    algebra::{IdealFactor, InputDomain, Limits, Monomial, RingAtom, RingCert, RingPoly},
    meaning::Carrier,
    Compare, Condition, Term,
};
use hale_syntax::error::ProofBudget;
use std::collections::BTreeMap;

pub(crate) struct Fuel<'a> {
    pub remaining: usize,
    pub configured: usize,
    pub limits: &'a mut Vec<ProofBudget>,
    pub max_degree: usize,
    pub max_monomials: usize,
}

impl<'a> Fuel<'a> {
    pub fn new(cfg: &Limits, limits: &'a mut Vec<ProofBudget>) -> Self {
        Self {
            remaining: cfg.max_steps,
            configured: cfg.max_steps,
            limits,
            max_degree: cfg.max_degree,
            max_monomials: cfg.max_monomials,
        }
    }

    pub fn spend(&mut self) -> Option<()> {
        if self.remaining == 0 {
            self.record("polynomial_steps", self.configured, self.configured + 1);
            return None;
        }
        self.remaining -= 1;
        Some(())
    }

    pub fn record(&mut self, name: &'static str, budget: usize, requested: usize) {
        if !self.limits.iter().any(|b| b.name == name) {
            self.limits.push(limit(name, budget, requested));
        }
    }
}

/// Modular multiplicative inverse in `Z/2^64Z` via Newton-Hensel lifting.
/// Exists if and only if `c` is odd (`gcd(c, 2^64) == 1`).
pub fn mod_inv_u64(c: u64) -> Option<u64> {
    if c & 1 == 0 {
        return None;
    }
    let mut inv = 1u64;
    for _ in 0..6 {
        inv = inv.wrapping_mul(2u64.wrapping_sub(c.wrapping_mul(inv)));
    }
    debug_assert_eq!(c.wrapping_mul(inv), 1);
    Some(inv)
}

pub(crate) fn poly_add_term(
    fuel: &mut Fuel<'_>,
    p: &mut RingPoly,
    key: Monomial,
    delta: u64,
) -> Option<()> {
    if delta == 0 {
        return Some(());
    }
    let n = p.get(&key).copied().unwrap_or(0).wrapping_add(delta);
    if n == 0 {
        p.remove(&key);
    } else {
        p.insert(key, n);
    }
    if p.len() > fuel.max_monomials {
        fuel.record("monomials", fuel.max_monomials, p.len());
        return None;
    }
    Some(())
}

pub(crate) fn poly_add(fuel: &mut Fuel<'_>, mut a: RingPoly, b: &RingPoly) -> Option<RingPoly> {
    for (k, &v) in b {
        fuel.spend()?;
        poly_add_term(fuel, &mut a, k.clone(), v)?;
    }
    Some(a)
}

pub(crate) fn poly_sub(fuel: &mut Fuel<'_>, mut a: RingPoly, b: &RingPoly) -> Option<RingPoly> {
    for (k, &v) in b {
        fuel.spend()?;
        poly_add_term(fuel, &mut a, k.clone(), v.wrapping_neg())?;
    }
    Some(a)
}

pub(crate) fn poly_neg(mut a: RingPoly) -> RingPoly {
    for v in a.values_mut() {
        *v = v.wrapping_neg();
    }
    a
}

pub(crate) fn poly_scale(mut a: RingPoly, factor: u64) -> RingPoly {
    if factor == 0 {
        return RingPoly::new();
    }
    a.retain(|_, v| {
        *v = v.wrapping_mul(factor);
        *v != 0
    });
    a
}

pub(crate) fn poly_mul(fuel: &mut Fuel<'_>, lhs: &RingPoly, rhs: &RingPoly) -> Option<RingPoly> {
    let mut out = RingPoly::new();
    for (a, &u) in lhs {
        for (b, &v) in rhs {
            fuel.spend()?;
            if a.len() + b.len() > fuel.max_degree {
                fuel.record("polynomial_degree", fuel.max_degree, a.len() + b.len());
                return None;
            }
            let prod = u.wrapping_mul(v);
            if prod == 0 {
                continue;
            }
            let mut key = Vec::with_capacity(a.len() + b.len());
            key.extend_from_slice(a);
            key.extend_from_slice(b);
            key.sort_unstable();
            poly_add_term(fuel, &mut out, key, prod)?;
        }
    }
    Some(out)
}

/// Every input referenced by `t` and every nested `Term::If` comparison must
/// resolve to wrapping 64-bit `Carrier::INT` so evaluation is total.
pub(crate) fn term_is_total_wrapping_i64(
    t: &Term,
    domains: &[InputDomain],
    result_domain: Option<&InputDomain>,
) -> bool {
    if result_domain.is_some_and(|rd| !rd.is_wrapping_i64()) {
        return false;
    }
    match t {
        Term::Lit(_) => true,
        Term::Arg(i) => domains.get(*i).is_some_and(InputDomain::is_wrapping_i64),
        Term::Neg(x) | Term::BitNot(x) => term_is_total_wrapping_i64(x, domains, result_domain),
        Term::Shl(x, k) | Term::Shr(x, k) => {
            *k < 64 && term_is_total_wrapping_i64(x, domains, result_domain)
        }
        Term::Add(x, y)
        | Term::Sub(x, y)
        | Term::Mul(x, y)
        | Term::BitAnd(x, y)
        | Term::BitOr(x, y)
        | Term::BitXor(x, y) => {
            term_is_total_wrapping_i64(x, domains, result_domain)
                && term_is_total_wrapping_i64(y, domains, result_domain)
        }
        Term::Repeat(n, x, s) => {
            term_is_total_wrapping_i64(n, domains, result_domain)
                && term_is_total_wrapping_i64(x, domains, result_domain)
                && term_is_total_wrapping_i64(s, domains, result_domain)
        }
        Term::If(p, x, y) => {
            cond_is_total_wrapping_i64(p, domains, result_domain)
                && term_is_total_wrapping_i64(x, domains, result_domain)
                && term_is_total_wrapping_i64(y, domains, result_domain)
        }
    }
}

/// Every comparison inside `c` (including constant-only comparisons) resolves via
/// `common_carrier` to wrapping 64-bit `Carrier::INT`, so evaluating `c` cannot trap.
pub(crate) fn cond_is_total_wrapping_i64(
    c: &Condition<usize>,
    domains: &[InputDomain],
    result_domain: Option<&InputDomain>,
) -> bool {
    match c {
        Condition::Bool(_) => true,
        Condition::Compare(_, a, b) => {
            common_carrier(domains, result_domain, &[a, b])
                .is_some_and(|(car, _, _)| car == Carrier::INT)
                && term_is_total_wrapping_i64(a, domains, result_domain)
                && term_is_total_wrapping_i64(b, domains, result_domain)
        }
        Condition::Not(p) => cond_is_total_wrapping_i64(p, domains, result_domain),
        Condition::And(a, b) | Condition::Or(a, b) | Condition::Implies(a, b) => {
            cond_is_total_wrapping_i64(a, domains, result_domain)
                && cond_is_total_wrapping_i64(b, domains, result_domain)
        }
    }
}

pub(crate) fn pair_is_wrapping_i64(
    a: &Term,
    b: &Term,
    domains: &[InputDomain],
    result_domain: Option<&InputDomain>,
) -> bool {
    common_carrier(domains, result_domain, &[a, b]).is_some_and(|(car, _, _)| car == Carrier::INT)
        && term_is_total_wrapping_i64(a, domains, result_domain)
        && term_is_total_wrapping_i64(b, domains, result_domain)
}

pub(crate) struct AtomTable {
    pub atoms: Vec<RingAtom>,
}

impl AtomTable {
    pub fn new() -> Self {
        Self { atoms: Vec::new() }
    }

    pub fn intern(&mut self, atom: RingAtom) -> usize {
        if let Some(pos) = self.atoms.iter().position(|a| a == &atom) {
            pos
        } else {
            self.atoms.push(atom);
            self.atoms.len() - 1
        }
    }

    pub fn term_to_poly(&mut self, t: &Term, fuel: &mut Fuel<'_>) -> Option<RingPoly> {
        fuel.spend()?;
        let mut p = RingPoly::new();
        match t {
            Term::Lit(x) => poly_add_term(fuel, &mut p, vec![], *x as u64)?,
            Term::Arg(i) => {
                let id = self.intern(RingAtom::Input(*i));
                poly_add_term(fuel, &mut p, vec![id], 1)?;
            }
            Term::Neg(x) => {
                p = poly_neg(self.term_to_poly(x, fuel)?);
            }
            Term::Add(x, y) => {
                let lhs = self.term_to_poly(x, fuel)?;
                let rhs = self.term_to_poly(y, fuel)?;
                p = poly_add(fuel, lhs, &rhs)?;
            }
            Term::Sub(x, y) => {
                let lhs = self.term_to_poly(x, fuel)?;
                let rhs = self.term_to_poly(y, fuel)?;
                p = poly_sub(fuel, lhs, &rhs)?;
            }
            Term::Mul(x, y) => {
                let lhs = self.term_to_poly(x, fuel)?;
                let rhs = self.term_to_poly(y, fuel)?;
                p = poly_mul(fuel, &lhs, &rhs)?;
            }
            Term::If(..)
            | Term::Repeat(..)
            | Term::BitNot(..)
            | Term::Shl(..)
            | Term::Shr(..)
            | Term::BitAnd(..)
            | Term::BitOr(..)
            | Term::BitXor(..) => {
                let id = self.intern(RingAtom::Opaque(t.clone()));
                poly_add_term(fuel, &mut p, vec![id], 1)?;
            }
        }
        Some(p)
    }

    /// Reconstruct a compact `Term` from a normalized `RingPoly` (used to simplify
    /// wrapping intermediate terms such as `((x + mask) - y) - mask` -> `x - y`
    /// before checking signed no-overflow bounds).
    pub fn poly_to_term(&self, p: &RingPoly) -> Option<Term> {
        let atom_term = |idx: usize| match self.atoms.get(idx)? {
            RingAtom::Input(i) => Some(Term::Arg(*i)),
            RingAtom::Opaque(t) => Some(t.clone()),
        };
        let mono_term = |m: &Monomial| -> Option<Term> {
            let mut iter = m.iter().copied();
            let first = atom_term(iter.next()?)?;
            iter.try_fold(first, |acc, idx| {
                Some(Term::Mul(acc.into(), atom_term(idx)?.into()))
            })
        };
        let mut positive: Vec<Term> = Vec::new();
        let mut negative: Vec<Term> = Vec::new();
        for (m, &coeff) in p {
            let signed = coeff as i64;
            if m.is_empty() {
                if signed >= 0 {
                    positive.push(Term::Lit(signed));
                } else if signed != i64::MIN {
                    negative.push(Term::Lit(-signed));
                } else {
                    positive.push(Term::Lit(signed));
                }
                continue;
            }
            let mt = mono_term(m)?;
            if signed == 1 {
                positive.push(mt);
            } else if signed == -1 {
                negative.push(mt);
            } else if signed > 1 {
                positive.push(Term::Mul(Term::Lit(signed).into(), mt.into()));
            } else if signed > i64::MIN {
                negative.push(Term::Mul(Term::Lit(-signed).into(), mt.into()));
            } else {
                positive.push(Term::Mul(Term::Lit(signed).into(), mt.into()));
            }
        }
        let sum = |mut terms: Vec<Term>| -> Option<Term> {
            if terms.is_empty() {
                return None;
            }
            let first = terms.remove(0);
            Some(
                terms
                    .into_iter()
                    .fold(first, |acc, t| Term::Add(acc.into(), t.into())),
            )
        };
        match (sum(positive), sum(negative)) {
            (None, None) => Some(Term::Lit(0)),
            (Some(pos), None) => Some(pos),
            (None, Some(neg)) => Some(Term::Neg(neg.into())),
            (Some(pos), Some(neg)) => Some(Term::Sub(pos.into(), neg.into())),
        }
    }
}

/// Graded-lexicographic comparison: higher total degree first, then lexicographically smaller atom index first.
fn grlex_cmp(a: &Monomial, b: &Monomial) -> std::cmp::Ordering {
    a.len().cmp(&b.len()).then_with(|| b.cmp(a))
}

/// Check if monomial `divisor` divides `target` (both sorted), returning `target / divisor`.
fn monomial_div(target: &Monomial, divisor: &Monomial) -> Option<Monomial> {
    if divisor.len() > target.len() {
        return None;
    }
    let mut quo = Vec::with_capacity(target.len() - divisor.len());
    let mut ti = 0;
    let mut di = 0;
    while di < divisor.len() {
        if ti >= target.len() {
            return None;
        }
        match target[ti].cmp(&divisor[di]) {
            std::cmp::Ordering::Less => {
                quo.push(target[ti]);
                ti += 1;
            }
            std::cmp::Ordering::Equal => {
                ti += 1;
                di += 1;
            }
            std::cmp::Ordering::Greater => return None,
        }
    }
    quo.extend_from_slice(&target[ti..]);
    Some(quo)
}

type Combo = BTreeMap<usize, RingPoly>;

fn combo_scale(combo: &Combo, factor: u64) -> Combo {
    let mut out = Combo::new();
    for (&h, q) in combo {
        let sq = poly_scale(q.clone(), factor);
        if !sq.is_empty() {
            out.insert(h, sq);
        }
    }
    out
}

fn combo_add_mul(
    fuel: &mut Fuel<'_>,
    target: &mut Combo,
    source: &Combo,
    mult: &RingPoly,
) -> Option<()> {
    if mult.is_empty() {
        return Some(());
    }
    for (&h, q) in source {
        let prod = poly_mul(fuel, mult, q)?;
        if prod.is_empty() {
            continue;
        }
        let next = match target.remove(&h) {
            Some(existing) => poly_add(fuel, existing, &prod)?,
            None => prod,
        };
        if !next.is_empty() {
            target.insert(h, next);
        }
    }
    Some(())
}

struct BasisRule {
    lead: Monomial,
    poly: RingPoly, // monic at `lead` (coeff == 1)
    combo: Combo,
}

impl BasisRule {
    fn from_element(poly: RingPoly, combo: Combo) -> Option<Self> {
        // Prefer a degree-1 odd-unit pivot if one exists (exact variable elimination!),
        // otherwise pick the graded-lexicographic maximum monomial with an odd coefficient.
        let linear_odd = poly
            .iter()
            .filter(|(m, c)| m.len() == 1 && (**c & 1 == 1))
            // Only pick a linear variable that doesn't appear nonlinearly in the same polynomial!
            .find(|(m, _)| {
                let v = m[0];
                poly.keys()
                    .all(|other| other.as_slice() == m.as_slice() || !other.contains(&v))
            })
            .map(|(m, &c)| (m.clone(), c));

        let (lead, coeff) = match linear_odd {
            Some(pair) => pair,
            None => poly
                .iter()
                .filter(|(m, c)| !m.is_empty() && (**c & 1 == 1))
                .max_by(|(m1, _), (m2, _)| grlex_cmp(m1, m2))
                .map(|(m, &c)| (m.clone(), c))?,
        };
        let inv = mod_inv_u64(coeff)?;
        Some(Self {
            lead,
            poly: poly_scale(poly, inv),
            combo: combo_scale(&combo, inv),
        })
    }
}

/// Reduce `poly` against `rules`, accumulating exact ideal multipliers into `combo`.
/// We invariant: `original_poly - current_poly == sum_{(h, q) in combo} q * (u_h - v_h)`.
fn reduce_by_rules(
    fuel: &mut Fuel<'_>,
    mut poly: RingPoly,
    rules: &[BasisRule],
    combo: &mut Combo,
) -> Option<RingPoly> {
    let mut steps = 0usize;
    while steps < 128 {
        let mut hit: Option<(usize, Monomial, u64)> = None;
        for (ri, rule) in rules.iter().enumerate() {
            if let Some((quo, coeff)) = poly
                .iter()
                .filter_map(|(m, &c)| Some((m, monomial_div(m, &rule.lead)?, c)))
                .max_by(|(m1, _, _), (m2, _, _)| grlex_cmp(m1, m2))
                .map(|(_, q, c)| (q, c))
            {
                hit = Some((ri, quo, coeff));
                break;
            }
        }
        let Some((ri, quo, coeff)) = hit else {
            break;
        };
        steps += 1;
        fuel.spend()?;
        let mut mult = RingPoly::new();
        poly_add_term(fuel, &mut mult, quo, coeff)?;
        let sub = poly_mul(fuel, &mult, &rules[ri].poly)?;
        poly = poly_sub(fuel, poly, &sub)?;
        combo_add_mul(fuel, combo, &rules[ri].combo, &mult)?;
    }
    Some(poly)
}

fn factors_from_combo(combo: Combo) -> Vec<IdealFactor> {
    combo
        .into_iter()
        .filter(|(_, q)| !q.is_empty())
        .map(|(hypothesis, multiplier)| IdealFactor {
            hypothesis,
            multiplier,
        })
        .collect()
}

pub(crate) enum RingOutcome {
    /// Active equality hypotheses contradict in `Z/2^64Z`: hypothesis `h` (`u == v`)
    /// reduces to a nonzero constant `k` modulo earlier hypotheses.
    Contradiction {
        hypothesis: usize,
        cert: RingCert,
        constant: u64,
    },
    /// `lhs == rhs` holds in `Z/2^64Z`.
    Equal(RingCert),
    /// `lhs - rhs` reduces modulo equality hypotheses to a nonzero constant `k`,
    /// proving `lhs != rhs` unconditionally in `Z/2^64Z`.
    NotEqualConst { cert: RingCert, constant: u64 },
}

/// Build an inter-reduced monic ideal basis from active positive equality assumptions
/// over `Carrier::INT` and test `lhs` vs `rhs` (as well as checking for ring contradiction).
pub(crate) fn decide_ring(
    op: Compare,
    lhs: &Term,
    rhs: &Term,
    domains: &[InputDomain],
    result_domain: Option<&InputDomain>,
    facts: &[(Condition<usize>, bool)],
    cfg: &Limits,
    limits: &mut Vec<ProofBudget>,
) -> Option<RingOutcome> {
    let mut fuel = Fuel::new(cfg, limits);
    let mut table = AtomTable::new();
    let mut rules: Vec<BasisRule> = Vec::new();

    // Collect positive equality facts whose inputs are all `Carrier::INT`.
    for (idx, (cond, positive)) in facts.iter().enumerate() {
        let Condition::Compare(c, u, v) = cond else {
            continue;
        };
        let eff = if *positive { *c } else { c.negate() };
        if eff != Compare::Eq {
            continue;
        }
        if !pair_is_wrapping_i64(u, v, domains, result_domain) {
            continue;
        }
        let pu = table.term_to_poly(u, &mut fuel)?;
        let pv = table.term_to_poly(v, &mut fuel)?;
        let diff = poly_sub(&mut fuel, pu, &pv)?;
        let mut reduction_combo = Combo::new();
        let rem = reduce_by_rules(&mut fuel, diff, &rules, &mut reduction_combo)?;
        if rem.is_empty() {
            continue;
        }
        // `diff - rem == sum reduction_combo`, so `rem == diff - sum reduction_combo`.
        // If `rem` is a nonzero constant `k`, then `(u - v) - k == sum reduction_combo`!
        if rem.len() == 1 {
            if let Some(&k) = rem.get(&vec![]) {
                if k != 0 {
                    return Some(RingOutcome::Contradiction {
                        hypothesis: idx,
                        cert: RingCert {
                            atoms: table.atoms,
                            factors: factors_from_combo(reduction_combo),
                        },
                        constant: k,
                    });
                }
            }
        }
        // Total representation of `rem`: `+1 * hyp_idx - reduction_combo`.
        let mut total_combo = Combo::new();
        let mut one = RingPoly::new();
        one.insert(vec![], 1);
        total_combo.insert(idx, one);
        for (h, q) in reduction_combo {
            let neg_q = poly_neg(q);
            let next = match total_combo.remove(&h) {
                Some(ex) => poly_add(&mut fuel, ex, &neg_q)?,
                None => neg_q,
            };
            if !next.is_empty() {
                total_combo.insert(h, next);
            }
        }
        if let Some(new_rule) = BasisRule::from_element(rem, total_combo) {
            // Back-reduce existing rules by `new_rule` to keep the basis triangular.
            let single = std::slice::from_ref(&new_rule);
            let mut updated = Vec::with_capacity(rules.len() + 1);
            for mut old in rules {
                let mut delta = Combo::new();
                let r = reduce_by_rules(&mut fuel, old.poly, single, &mut delta)?;
                for (h, q) in delta {
                    let neg_q = poly_neg(q);
                    let next = match old.combo.remove(&h) {
                        Some(ex) => poly_add(&mut fuel, ex, &neg_q)?,
                        None => neg_q,
                    };
                    if !next.is_empty() {
                        old.combo.insert(h, next);
                    }
                }
                if r.len() == 1 {
                    if let Some(&k) = r.get(&vec![]) {
                        if k != 0 {
                            // One of the hypotheses in `old.combo` can witness the contradiction,
                            // or simplify directly below; keep `old` skipped if degenerate.
                        }
                    }
                }
                if let Some(rebuilt) = BasisRule::from_element(r, old.combo) {
                    updated.push(rebuilt);
                }
            }
            updated.push(new_rule);
            rules = updated;
        }
    }

    if !pair_is_wrapping_i64(lhs, rhs, domains, result_domain) {
        return None;
    }
    let pl = table.term_to_poly(lhs, &mut fuel)?;
    let pr = table.term_to_poly(rhs, &mut fuel)?;
    let diff = poly_sub(&mut fuel, pl, &pr)?;
    let mut combo = Combo::new();
    let rem = reduce_by_rules(&mut fuel, diff, &rules, &mut combo)?;

    if rem.is_empty() && op.holds(0, 0) {
        return Some(RingOutcome::Equal(RingCert {
            atoms: table.atoms,
            factors: factors_from_combo(combo),
        }));
    }
    if op == Compare::Ne && rem.len() == 1 {
        if let Some(&k) = rem.get(&vec![]) {
            if k != 0 {
                return Some(RingOutcome::NotEqualConst {
                    cert: RingCert {
                        atoms: table.atoms,
                        factors: factors_from_combo(combo),
                    },
                    constant: k,
                });
            }
        }
    }
    None
}

/// Normalize a `Carrier::INT` term modulo active equality hypotheses, returning
/// `(simplified_term, RingCert)` whenever the simplified term differs from `term`
/// (e.g. `((revenue + mask) - fee) - mask` -> `revenue - fee`).
pub(crate) fn simplify_wrapping_term(
    term: &Term,
    domains: &[InputDomain],
    result_domain: Option<&InputDomain>,
    facts: &[(Condition<usize>, bool)],
    cfg: &Limits,
    limits: &mut Vec<ProofBudget>,
) -> Option<(Term, RingCert)> {
    if !common_carrier(domains, result_domain, &[term]).is_some_and(|(c, _, _)| c == Carrier::INT)
        || !term_is_total_wrapping_i64(term, domains, result_domain)
    {
        return None;
    }
    let mut fuel = Fuel::new(cfg, limits);
    let mut table = AtomTable::new();
    let mut rules: Vec<BasisRule> = Vec::new();
    for (idx, (cond, positive)) in facts.iter().enumerate() {
        let Condition::Compare(c, u, v) = cond else {
            continue;
        };
        let eff = if *positive { *c } else { c.negate() };
        if eff != Compare::Eq || !pair_is_wrapping_i64(u, v, domains, result_domain) {
            continue;
        }
        let pu = table.term_to_poly(u, &mut fuel)?;
        let pv = table.term_to_poly(v, &mut fuel)?;
        let diff = poly_sub(&mut fuel, pu, &pv)?;
        let mut reduction_combo = Combo::new();
        let rem = reduce_by_rules(&mut fuel, diff, &rules, &mut reduction_combo)?;
        if rem.is_empty() {
            continue;
        }
        let mut total_combo = Combo::new();
        let mut one = RingPoly::new();
        one.insert(vec![], 1);
        total_combo.insert(idx, one);
        for (h, q) in reduction_combo {
            let neg_q = poly_neg(q);
            let next = match total_combo.remove(&h) {
                Some(ex) => poly_add(&mut fuel, ex, &neg_q)?,
                None => neg_q,
            };
            if !next.is_empty() {
                total_combo.insert(h, next);
            }
        }
        if let Some(rule) = BasisRule::from_element(rem, total_combo) {
            rules.push(rule);
        }
    }
    let poly = table.term_to_poly(term, &mut fuel)?;
    let mut combo = Combo::new();
    let rem = reduce_by_rules(&mut fuel, poly, &rules, &mut combo)?;
    let simplified = table.poly_to_term(&rem)?;
    if &simplified == term {
        return None;
    }
    // Verify `term - simplified == sum combo` cleanly before returning!
    let ps = table.term_to_poly(&simplified, &mut fuel)?;
    let pt = table.term_to_poly(term, &mut fuel)?;
    let check_diff = poly_sub(&mut fuel, pt, &ps)?;
    let mut expected = RingPoly::new();
    for (&h, q) in &combo {
        let (Condition::Compare(c, u, v), pos) = &facts[h] else {
            return None;
        };
        if (if *pos { *c } else { c.negate() }) != Compare::Eq {
            return None;
        }
        let pu = table.term_to_poly(u, &mut fuel)?;
        let pv = table.term_to_poly(v, &mut fuel)?;
        let duv = poly_sub(&mut fuel, pu, &pv)?;
        let prod = poly_mul(&mut fuel, q, &duv)?;
        expected = poly_add(&mut fuel, expected, &prod)?;
    }
    if check_diff != expected {
        return None;
    }
    Some((
        simplified,
        RingCert {
            atoms: table.atoms,
            factors: factors_from_combo(combo),
        },
    ))
}
