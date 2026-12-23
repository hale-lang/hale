//! Stratified `SignedFits` builder for guarded signed inequalities, bounded
//! products/squares, wrapping ring cancellation transport and integral cancellation.
use super::{
    linear::{find_tight_bounds, prove_contradiction, prove_linear},
    ring::simplify_wrapping_term,
};
use hale_model::proof::{
    algebra::{
        BaseFact, CancelKind, InputDomain, Limits, LinIneq, SignedConclusion, SignedNode,
        SignedProof,
    },
    meaning::Carrier,
    Compare, Condition, Term,
};
use hale_syntax::error::ProofBudget;
use std::collections::BTreeSet;

const MAX_SQ_BOUND_I64: i64 = 3_037_000_499;

pub(crate) fn common_carrier(
    domains: &[InputDomain],
    result_domain: Option<&InputDomain>,
    terms: &[&Term],
) -> Option<(Carrier, i128, i128)> {
    fn collect_args(t: &Term, out: &mut BTreeSet<usize>) {
        match t {
            Term::Lit(_) => {}
            Term::Arg(i) => {
                out.insert(*i);
            }
            Term::Neg(x) | Term::BitNot(x) | Term::Shl(x, _) | Term::Shr(x, _) => {
                collect_args(x, out)
            }
            Term::Add(x, y)
            | Term::Sub(x, y)
            | Term::Mul(x, y)
            | Term::BitAnd(x, y)
            | Term::BitOr(x, y)
            | Term::BitXor(x, y) => {
                collect_args(x, out);
                collect_args(y, out);
            }
            Term::Repeat(n, x, s) => {
                collect_args(n, out);
                collect_args(x, out);
                collect_args(s, out);
            }
            Term::If(p, x, y) => {
                collect_cond_args(p, out);
                collect_args(x, out);
                collect_args(y, out);
            }
        }
    }
    fn collect_cond_args(c: &Condition<usize>, out: &mut BTreeSet<usize>) {
        match c {
            Condition::Bool(_) => {}
            Condition::Compare(_, a, b) => {
                collect_args(a, out);
                collect_args(b, out);
            }
            Condition::Not(p) => collect_cond_args(p, out),
            Condition::And(a, b) | Condition::Or(a, b) | Condition::Implies(a, b) => {
                collect_cond_args(a, out);
                collect_cond_args(b, out);
            }
        }
    }

    let mut args = BTreeSet::new();
    for t in terms {
        collect_args(t, &mut args);
    }
    let mut carrier: Option<Carrier> = None;
    let mut bounds: Option<(i128, i128)> = None;
    for i in args {
        let dom = domains.get(i)?;
        let b = dom.carrier_bounds().ok()?;
        match carrier {
            None => {
                carrier = Some(dom.carrier);
                bounds = Some(b);
            }
            Some(c) if c == dom.carrier => {}
            Some(_) => return None,
        }
    }
    if let Some(rd) = result_domain {
        let b = rd.carrier_bounds().ok()?;
        match carrier {
            None => {
                carrier = Some(rd.carrier);
                bounds = Some(b);
            }
            Some(c) if c == rd.carrier => {}
            Some(_) => return None,
        }
    }
    match (carrier, bounds) {
        (Some(c), Some((lo, hi))) => Some((c, lo, hi)),
        _ => {
            let mut iter = domains.iter().chain(result_domain);
            if let Some(first) = iter.next() {
                if iter.any(|d| d.carrier != first.carrier) {
                    return None;
                }
                let (lo, hi) = first.carrier_bounds().ok()?;
                Some((first.carrier, lo, hi))
            } else {
                Some((Carrier::INT, i128::from(i64::MIN), i128::from(i64::MAX)))
            }
        }
    }
}

struct Builder<'a> {
    domains: &'a [InputDomain],
    result_domain: Option<&'a InputDomain>,
    facts: &'a [(Condition<usize>, bool)],
    cfg: &'a Limits,
    carrier: Carrier,
    cmin: i128,
    cmax: i128,
    nodes: Vec<SignedNode>,
    node_of_term: Vec<(Term, usize)>,
    /// For each `node` that represents a product `(factor_node, arg_node)`, remember the factorization
    /// to detect guarded integral multiplicative cancellation (`c * a` vs `c * b`).
    products: Vec<(usize, usize, usize)>, // (mul_node, factor_node, arg_node)
    base_facts: Vec<(usize, BaseFact)>,
    ineqs: Vec<LinIneq>,
    unlocked_hyps: BTreeSet<usize>,
    tried_cancels: BTreeSet<(usize, usize)>,
}

impl<'a> Builder<'a> {
    fn new(
        domains: &'a [InputDomain],
        result_domain: Option<&'a InputDomain>,
        facts: &'a [(Condition<usize>, bool)],
        cfg: &'a Limits,
        carrier: Carrier,
        cmin: i128,
        cmax: i128,
    ) -> Self {
        Self {
            domains,
            result_domain,
            facts,
            cfg,
            carrier,
            cmin,
            cmax,
            nodes: Vec::new(),
            node_of_term: Vec::new(),
            products: Vec::new(),
            base_facts: Vec::new(),
            ineqs: Vec::new(),
            unlocked_hyps: BTreeSet::new(),
            tried_cancels: BTreeSet::new(),
        }
    }

    fn lookup_node(&self, term: &Term) -> Option<usize> {
        self.node_of_term
            .iter()
            .find_map(|(t, idx)| (t == term).then_some(*idx))
    }

    fn record_node(&mut self, term: Term, node: usize) {
        if self.lookup_node(&term).is_none() {
            self.node_of_term.push((term, node));
        }
    }

    fn push_fact(&mut self, fact: BaseFact, ineq: LinIneq) {
        self.base_facts.push((self.nodes.len(), fact));
        self.ineqs.push(ineq);
    }

    fn seed_inputs(&mut self) {
        for (i, dom) in self.domains.iter().enumerate() {
            if dom.carrier != self.carrier {
                continue;
            }
            let node = self.nodes.len();
            self.nodes.push(SignedNode::Input(i));
            self.record_node(Term::Arg(i), node);
            if let Some(lo) = LinIneq::from_terms(&[(node, 1)], -self.cmin) {
                self.push_fact(BaseFact::CarrierLower { node }, lo);
            }
            if let Some(hi) = LinIneq::from_terms(&[(node, -1)], self.cmax) {
                self.push_fact(BaseFact::CarrierUpper { node }, hi);
            }
            if let Some((rlo, rhi)) = dom.range {
                if let Some(lo) = LinIneq::from_terms(&[(node, 1)], -rlo) {
                    self.push_fact(BaseFact::TypeRangeLower { node }, lo);
                }
                if let Some(hi) = LinIneq::from_terms(&[(node, -1)], rhi - 1) {
                    self.push_fact(BaseFact::TypeRangeUpper { node }, hi);
                }
            }
        }
    }

    fn try_certify_term(&mut self, term: &Term, limits: &mut Vec<ProofBudget>) -> Option<usize> {
        if let Some(existing) = self.lookup_node(term) {
            return Some(existing);
        }
        if self.nodes.len() >= self.cfg.max_terms {
            return None;
        }
        match term {
            Term::Arg(i) => {
                let dom = self.domains.get(*i)?;
                if dom.carrier != self.carrier {
                    return None;
                }
                let node = self.nodes.len();
                self.nodes.push(SignedNode::Input(*i));
                self.record_node(term.clone(), node);
                self.push_fact(
                    BaseFact::CarrierLower { node },
                    LinIneq::from_terms(&[(node, 1)], -self.cmin)?,
                );
                self.push_fact(
                    BaseFact::CarrierUpper { node },
                    LinIneq::from_terms(&[(node, -1)], self.cmax)?,
                );
                if let Some((rlo, rhi)) = dom.range {
                    self.push_fact(
                        BaseFact::TypeRangeLower { node },
                        LinIneq::from_terms(&[(node, 1)], -rlo)?,
                    );
                    self.push_fact(
                        BaseFact::TypeRangeUpper { node },
                        LinIneq::from_terms(&[(node, -1)], rhi - 1)?,
                    );
                }
                Some(node)
            }
            Term::Lit(k) => {
                let kz = i128::from(*k);
                if kz < self.cmin || kz > self.cmax {
                    return None;
                }
                let node = self.nodes.len();
                self.nodes.push(SignedNode::Literal(*k));
                self.record_node(term.clone(), node);
                self.push_fact(
                    BaseFact::LiteralExact { node, upper: false },
                    LinIneq::from_terms(&[(node, 1)], -kz)?,
                );
                self.push_fact(
                    BaseFact::LiteralExact { node, upper: true },
                    LinIneq::from_terms(&[(node, -1)], kz)?,
                );
                Some(node)
            }
            Term::Neg(x) => {
                if !self.carrier.signed {
                    return None;
                }
                if let Some(op_node) = self.try_certify_term(x, limits) {
                    // `-z <= cmax` <=> `z + cmax >= 0`. (Note `-z >= cmin` already holds since `z <= cmax == -cmin - 1`!)
                    let target = LinIneq::from_terms(&[(op_node, 1)], self.cmax)?;
                    if let Some(no_overflow) = prove_linear(
                        &self.ineqs,
                        &target,
                        self.cfg.max_linear_steps,
                        Some(limits),
                    ) {
                        let node = self.nodes.len();
                        self.nodes.push(SignedNode::Neg {
                            operand: op_node,
                            no_overflow,
                        });
                        self.record_node(term.clone(), node);
                        self.push_fact(
                            BaseFact::DefNeg { node, upper: false },
                            LinIneq::from_terms(&[(node, 1), (op_node, 1)], 0)?,
                        );
                        self.push_fact(
                            BaseFact::DefNeg { node, upper: true },
                            LinIneq::from_terms(&[(node, -1), (op_node, -1)], 0)?,
                        );
                        return Some(node);
                    }
                }
                self.try_ring_rewrite(term, limits)
            }
            Term::Add(x, y) => {
                if let (Some(l), Some(r)) = (
                    self.try_certify_term(x, limits),
                    self.try_certify_term(y, limits),
                ) {
                    let lo_t = LinIneq::from_terms(&[(l, 1), (r, 1)], -self.cmin)?;
                    let hi_t = LinIneq::from_terms(&[(l, -1), (r, -1)], self.cmax)?;
                    if let (Some(lo), Some(hi)) = (
                        prove_linear(&self.ineqs, &lo_t, self.cfg.max_linear_steps, Some(limits)),
                        prove_linear(&self.ineqs, &hi_t, self.cfg.max_linear_steps, Some(limits)),
                    ) {
                        let node = self.nodes.len();
                        self.nodes.push(SignedNode::Add {
                            left: l,
                            right: r,
                            lo,
                            hi,
                        });
                        self.record_node(term.clone(), node);
                        self.push_fact(
                            BaseFact::DefAdd { node, upper: false },
                            LinIneq::from_terms(&[(node, 1), (l, -1), (r, -1)], 0)?,
                        );
                        self.push_fact(
                            BaseFact::DefAdd { node, upper: true },
                            LinIneq::from_terms(&[(node, -1), (l, 1), (r, 1)], 0)?,
                        );
                        return Some(node);
                    }
                }
                self.try_ring_rewrite(term, limits)
            }
            Term::Sub(x, y) => {
                if let (Some(l), Some(r)) = (
                    self.try_certify_term(x, limits),
                    self.try_certify_term(y, limits),
                ) {
                    let lo_t = LinIneq::from_terms(&[(l, 1), (r, -1)], -self.cmin)?;
                    let hi_t = LinIneq::from_terms(&[(l, -1), (r, 1)], self.cmax)?;
                    if let (Some(lo), Some(hi)) = (
                        prove_linear(&self.ineqs, &lo_t, self.cfg.max_linear_steps, Some(limits)),
                        prove_linear(&self.ineqs, &hi_t, self.cfg.max_linear_steps, Some(limits)),
                    ) {
                        let node = self.nodes.len();
                        self.nodes.push(SignedNode::Sub {
                            left: l,
                            right: r,
                            lo,
                            hi,
                        });
                        self.record_node(term.clone(), node);
                        self.push_fact(
                            BaseFact::DefSub { node, upper: false },
                            LinIneq::from_terms(&[(node, 1), (l, -1), (r, 1)], 0)?,
                        );
                        self.push_fact(
                            BaseFact::DefSub { node, upper: true },
                            LinIneq::from_terms(&[(node, -1), (l, 1), (r, -1)], 0)?,
                        );
                        return Some(node);
                    }
                }
                self.try_ring_rewrite(term, limits)
            }
            Term::Mul(x, y) => {
                // Case 1: Constant scaling `k * y` or `x * k`.
                if let Some((k, scale_on_left, other)) = match (x.as_ref(), y.as_ref()) {
                    (Term::Lit(k), rest) => Some((*k, true, rest)),
                    (rest, Term::Lit(k)) => Some((*k, false, rest)),
                    _ => None,
                } {
                    let kz = i128::from(k);
                    if kz >= self.cmin && kz <= self.cmax {
                        let k_node = self.try_certify_term(&Term::Lit(k), limits);
                        if let Some(op) = self.try_certify_term(other, limits) {
                            let lo_t = LinIneq::from_terms(&[(op, kz)], -self.cmin)?;
                            let hi_t = LinIneq::from_terms(&[(op, -kz)], self.cmax)?;
                            if let (Some(lo), Some(hi)) = (
                                prove_linear(
                                    &self.ineqs,
                                    &lo_t,
                                    self.cfg.max_linear_steps,
                                    Some(limits),
                                ),
                                prove_linear(
                                    &self.ineqs,
                                    &hi_t,
                                    self.cfg.max_linear_steps,
                                    Some(limits),
                                ),
                            ) {
                                let node = self.nodes.len();
                                self.nodes.push(SignedNode::Scale {
                                    factor: k,
                                    scale_on_left,
                                    operand: op,
                                    lo,
                                    hi,
                                });
                                self.record_node(term.clone(), node);
                                self.push_fact(
                                    BaseFact::DefScale { node, upper: false },
                                    LinIneq::from_terms(&[(node, 1), (op, -kz)], 0)?,
                                );
                                self.push_fact(
                                    BaseFact::DefScale { node, upper: true },
                                    LinIneq::from_terms(&[(node, -1), (op, kz)], 0)?,
                                );
                                if let Some(kn) = k_node {
                                    self.products.push((node, kn, op));
                                }
                                return Some(node);
                            }
                        }
                    }
                }

                // Case 2: Bounded square (`x == y` or equal shadow node) or general bounded product!
                if let (Some(l), Some(r)) = (
                    self.try_certify_term(x, limits),
                    self.try_certify_term(y, limits),
                ) {
                    if l == r {
                        if let Some((lx, ux, _, _)) = find_tight_bounds(
                            &self.ineqs,
                            l,
                            self.cmin,
                            self.cmax,
                            self.cfg.max_linear_steps,
                        ) {
                            let m_u = lx.unsigned_abs().max(ux.unsigned_abs());
                            if let Ok(m) = i64::try_from(m_u) {
                                let m128 = i128::from(m);
                                if m <= MAX_SQ_BOUND_I64 && m128 * m128 <= self.cmax {
                                    let lo_t = LinIneq::from_terms(&[(l, 1)], m128)?;
                                    let hi_t = LinIneq::from_terms(&[(l, -1)], m128)?;
                                    if let (Some(lo), Some(hi)) = (
                                        prove_linear(
                                            &self.ineqs,
                                            &lo_t,
                                            self.cfg.max_linear_steps,
                                            None,
                                        ),
                                        prove_linear(
                                            &self.ineqs,
                                            &hi_t,
                                            self.cfg.max_linear_steps,
                                            None,
                                        ),
                                    ) {
                                        let node = self.nodes.len();
                                        self.nodes.push(SignedNode::Square {
                                            left: l,
                                            right: r,
                                            bound: m,
                                            lo,
                                            hi,
                                        });
                                        self.record_node(term.clone(), node);
                                        self.push_fact(
                                            BaseFact::SquareLower { node },
                                            LinIneq::from_terms(&[(node, 1)], 0)?,
                                        );
                                        self.push_fact(
                                            BaseFact::SquareUpper { node },
                                            LinIneq::from_terms(&[(node, -1)], m128 * m128)?,
                                        );
                                        self.products.push((node, l, r));
                                        return Some(node);
                                    }
                                }
                            }
                        }
                    }

                    // General bilinear interval bounds `[lx, ux] * [ly, uy]`.
                    if let (
                        Some((lx, ux, left_lo, left_hi)),
                        Some((ly, uy, right_lo, right_hi)),
                    ) = (
                        find_tight_bounds(
                            &self.ineqs,
                            l,
                            self.cmin,
                            self.cmax,
                            self.cfg.max_linear_steps,
                        ),
                        find_tight_bounds(
                            &self.ineqs,
                            r,
                            self.cmin,
                            self.cmax,
                            self.cfg.max_linear_steps,
                        ),
                    ) {
                        let corners = [
                            i128::from(lx) * i128::from(ly),
                            i128::from(lx) * i128::from(uy),
                            i128::from(ux) * i128::from(ly),
                            i128::from(ux) * i128::from(uy),
                        ];
                        let pmin128 = *corners.iter().min().unwrap();
                        let pmax128 = *corners.iter().max().unwrap();
                        if pmin128 >= self.cmin && pmax128 <= self.cmax {
                            if let (Ok(pmin), Ok(pmax)) =
                                (i64::try_from(pmin128), i64::try_from(pmax128))
                            {
                                let node = self.nodes.len();
                                self.nodes.push(SignedNode::MulBounded {
                                    left: l,
                                    right: r,
                                    lx,
                                    ux,
                                    ly,
                                    uy,
                                    pmin,
                                    pmax,
                                    left_lo,
                                    left_hi,
                                    right_lo,
                                    right_hi,
                                });
                                self.record_node(term.clone(), node);
                                self.push_fact(
                                    BaseFact::MulLower { node },
                                    LinIneq::from_terms(&[(node, 1)], -i128::from(pmin))?,
                                );
                                self.push_fact(
                                    BaseFact::MulUpper { node },
                                    LinIneq::from_terms(&[(node, -1)], i128::from(pmax))?,
                                );
                                self.products.push((node, l, r));
                                if l != r {
                                    self.products.push((node, r, l));
                                }
                                return Some(node);
                            }
                        }
                    }
                }
                self.try_ring_rewrite(term, limits)
            }
            Term::If(..)
            | Term::Repeat(..)
            | Term::BitNot(..)
            | Term::Shl(..)
            | Term::Shr(..)
            | Term::BitAnd(..)
            | Term::BitOr(..)
            | Term::BitXor(..) => self.try_ring_rewrite(term, limits),
        }
    }

    fn try_ring_rewrite(&mut self, term: &Term, limits: &mut Vec<ProofBudget>) -> Option<usize> {
        if self.carrier != Carrier::INT {
            return None;
        }
        let (simplified, ring_eq) = simplify_wrapping_term(
            term,
            self.domains,
            self.result_domain,
            self.facts,
            self.cfg,
            limits,
        )?;
        if &simplified == term || simplified.nodes() > term.nodes() + 4 {
            return None;
        }
        // Prevent recursive rewrite loops by only certifying the simplified form directly without further rewrites if already seen.
        let simp_node = self.try_certify_no_rewrite(&simplified, limits)?;
        let node = self.nodes.len();
        self.nodes.push(SignedNode::Rewrite {
            original: term.clone(),
            simplified: simp_node,
            ring_eq,
        });
        self.record_node(term.clone(), node);
        // `z_node == z_simp_node` by exact equality! Add both linear directions so `node` inherits all bounds of `simp_node`.
        // Wait: in Lean, `Rewrite` shares the EXACT same `Int` shadow slot or `z_node := z_simp` (`rfl`!), so `exactLoLin`/`defAdd` isn't even needed if we emit `exact` equality `(node, 1), (simp_node, -1)`!
        // Even better: in `SignedNode::Rewrite`, `z_node` in `zenv` IS `z_simp`, so `z_node - z_simp == 0` is `defScaleLoLin ... (k := 1) rfl`!
        self.push_fact(
            BaseFact::DefScale { node, upper: false },
            LinIneq::from_terms(&[(node, 1), (simp_node, -1)], 0)?,
        );
        self.push_fact(
            BaseFact::DefScale { node, upper: true },
            LinIneq::from_terms(&[(node, -1), (simp_node, 1)], 0)?,
        );
        Some(node)
    }

    fn try_certify_no_rewrite(
        &mut self,
        term: &Term,
        limits: &mut Vec<ProofBudget>,
    ) -> Option<usize> {
        if let Some(existing) = self.lookup_node(term) {
            return Some(existing);
        }
        match term {
            Term::Arg(_) | Term::Lit(_) => self.try_certify_term(term, limits),
            Term::Neg(x) => {
                if !self.carrier.signed {
                    return None;
                }
                let op = self.try_certify_no_rewrite(x, limits)?;
                let target = LinIneq::from_terms(&[(op, 1)], self.cmax)?;
                let no_overflow = prove_linear(
                    &self.ineqs,
                    &target,
                    self.cfg.max_linear_steps,
                    Some(limits),
                )?;
                let node = self.nodes.len();
                self.nodes.push(SignedNode::Neg {
                    operand: op,
                    no_overflow,
                });
                self.record_node(term.clone(), node);
                self.push_fact(
                    BaseFact::DefNeg { node, upper: false },
                    LinIneq::from_terms(&[(node, 1), (op, 1)], 0)?,
                );
                self.push_fact(
                    BaseFact::DefNeg { node, upper: true },
                    LinIneq::from_terms(&[(node, -1), (op, -1)], 0)?,
                );
                Some(node)
            }
            Term::Add(x, y) => {
                let l = self.try_certify_no_rewrite(x, limits)?;
                let r = self.try_certify_no_rewrite(y, limits)?;
                let lo = prove_linear(
                    &self.ineqs,
                    &LinIneq::from_terms(&[(l, 1), (r, 1)], -self.cmin)?,
                    self.cfg.max_linear_steps,
                    Some(limits),
                )?;
                let hi = prove_linear(
                    &self.ineqs,
                    &LinIneq::from_terms(&[(l, -1), (r, -1)], self.cmax)?,
                    self.cfg.max_linear_steps,
                    Some(limits),
                )?;
                let node = self.nodes.len();
                self.nodes.push(SignedNode::Add {
                    left: l,
                    right: r,
                    lo,
                    hi,
                });
                self.record_node(term.clone(), node);
                self.push_fact(
                    BaseFact::DefAdd { node, upper: false },
                    LinIneq::from_terms(&[(node, 1), (l, -1), (r, -1)], 0)?,
                );
                self.push_fact(
                    BaseFact::DefAdd { node, upper: true },
                    LinIneq::from_terms(&[(node, -1), (l, 1), (r, 1)], 0)?,
                );
                Some(node)
            }
            Term::Sub(x, y) => {
                let l = self.try_certify_no_rewrite(x, limits)?;
                let r = self.try_certify_no_rewrite(y, limits)?;
                let lo = prove_linear(
                    &self.ineqs,
                    &LinIneq::from_terms(&[(l, 1), (r, -1)], -self.cmin)?,
                    self.cfg.max_linear_steps,
                    Some(limits),
                )?;
                let hi = prove_linear(
                    &self.ineqs,
                    &LinIneq::from_terms(&[(l, -1), (r, 1)], self.cmax)?,
                    self.cfg.max_linear_steps,
                    Some(limits),
                )?;
                let node = self.nodes.len();
                self.nodes.push(SignedNode::Sub {
                    left: l,
                    right: r,
                    lo,
                    hi,
                });
                self.record_node(term.clone(), node);
                self.push_fact(
                    BaseFact::DefSub { node, upper: false },
                    LinIneq::from_terms(&[(node, 1), (l, -1), (r, 1)], 0)?,
                );
                self.push_fact(
                    BaseFact::DefSub { node, upper: true },
                    LinIneq::from_terms(&[(node, -1), (l, 1), (r, -1)], 0)?,
                );
                Some(node)
            }
            Term::Mul(_, _) => self.try_certify_term(term, limits),
            Term::If(..)
            | Term::Repeat(..)
            | Term::BitNot(..)
            | Term::Shl(..)
            | Term::Shr(..)
            | Term::BitAnd(..)
            | Term::BitOr(..)
            | Term::BitXor(..) => None,
        }
    }

    /// Unlock any active comparison assumptions whose endpoints now have certified `SignedFits`!
    fn unlock_assumptions(&mut self, limits: &mut Vec<ProofBudget>) -> bool {
        let mut grew = false;
        for (idx, (cond, positive)) in self.facts.iter().enumerate() {
            if self.unlocked_hyps.contains(&idx) {
                continue;
            }
            let Condition::Compare(op, u, v) = cond else {
                continue;
            };
            if common_carrier(self.domains, self.result_domain, &[u, v])
                != Some((self.carrier, self.cmin, self.cmax))
            {
                continue;
            }
            let eff = if *positive { *op } else { op.negate() };
            if eff == Compare::Ne {
                // `Ne` is non-convex (used directly by `NonZeroEq` cancellation), though we still try certifying its endpoints.
                let _ = self.try_certify_term(u, limits);
                let _ = self.try_certify_term(v, limits);
                continue;
            }
            let (Some(l), Some(r)) = (
                self.try_certify_term(u, limits),
                self.try_certify_term(v, limits),
            ) else {
                continue;
            };
            self.unlocked_hyps.insert(idx);
            match eff {
                Compare::Le => {
                    if let Some(in1) = LinIneq::from_terms(&[(r, 1), (l, -1)], 0) {
                        self.push_fact(
                            BaseFact::Assumption {
                                hypothesis: idx,
                                left_node: l,
                                right_node: r,
                                eq_upper: false,
                            },
                            in1,
                        );
                        grew = true;
                    }
                }
                Compare::Lt => {
                    if let Some(in1) = LinIneq::from_terms(&[(r, 1), (l, -1)], -1) {
                        self.push_fact(
                            BaseFact::Assumption {
                                hypothesis: idx,
                                left_node: l,
                                right_node: r,
                                eq_upper: false,
                            },
                            in1,
                        );
                        grew = true;
                    }
                }
                Compare::Ge => {
                    if let Some(in1) = LinIneq::from_terms(&[(l, 1), (r, -1)], 0) {
                        self.push_fact(
                            BaseFact::Assumption {
                                hypothesis: idx,
                                left_node: l,
                                right_node: r,
                                eq_upper: false,
                            },
                            in1,
                        );
                        grew = true;
                    }
                }
                Compare::Gt => {
                    if let Some(in1) = LinIneq::from_terms(&[(l, 1), (r, -1)], -1) {
                        self.push_fact(
                            BaseFact::Assumption {
                                hypothesis: idx,
                                left_node: l,
                                right_node: r,
                                eq_upper: false,
                            },
                            in1,
                        );
                        grew = true;
                    }
                }
                Compare::Eq => {
                    if let Some(lo) = LinIneq::from_terms(&[(r, 1), (l, -1)], 0) {
                        self.push_fact(
                            BaseFact::Assumption {
                                hypothesis: idx,
                                left_node: l,
                                right_node: r,
                                eq_upper: false,
                            },
                            lo,
                        );
                        grew = true;
                    }
                    if let Some(hi) = LinIneq::from_terms(&[(l, 1), (r, -1)], 0) {
                        self.push_fact(
                            BaseFact::Assumption {
                                hypothesis: idx,
                                left_node: l,
                                right_node: r,
                                eq_upper: true,
                            },
                            hi,
                        );
                        grew = true;
                    }
                }
                Compare::Ne => {}
            }
        }
        grew
    }

    /// Discover guarded integral multiplicative cancellations across certified product pairs
    /// `(mul_a = c * a, mul_b = c * b)` when `c > 0`, `c < 0`, or `c != 0`!
    fn unlock_integral_cancellations(&mut self) -> bool {
        let mut grew = false;
        let snapshot = self.products.clone();
        for &(mla, fc1, a) in &snapshot {
            for &(mrb, fc2, b) in &snapshot {
                if fc1 != fc2 || a == b || mla == mrb {
                    continue;
                }
                if !self.tried_cancels.insert((mla, mrb)) {
                    continue;
                }
                let fc = fc1;
                // Check `c >= 1` (`c > 0`).
                if let Some(pos_t) = LinIneq::from_terms(&[(fc, 1)], -1) {
                    if let Some(factor_pos) =
                        prove_linear(&self.ineqs, &pos_t, self.cfg.max_linear_steps, None)
                    {
                        // Strict `c * a < c * b => a < b`
                        if let Some(strict_t) = LinIneq::from_terms(&[(mrb, 1), (mla, -1)], -1) {
                            if let Some(prod_cmp) = prove_linear(
                                &self.ineqs,
                                &strict_t,
                                self.cfg.max_linear_steps,
                                None,
                            ) {
                                if let Some(out) = LinIneq::from_terms(&[(b, 1), (a, -1)], -1) {
                                    self.push_fact(
                                        BaseFact::IntegralCancel {
                                            factor_node: fc,
                                            left_node: a,
                                            right_node: b,
                                            mul_left_node: mla,
                                            mul_right_node: mrb,
                                            kind: CancelKind::Positive {
                                                strict: true,
                                                factor_pos,
                                                prod_cmp,
                                            },
                                        },
                                        out,
                                    );
                                    grew = true;
                                    continue;
                                }
                            }
                        }
                        // Non-strict `c * a <= c * b => a <= b`
                        if let Some(le_t) = LinIneq::from_terms(&[(mrb, 1), (mla, -1)], 0) {
                            if let Some(prod_cmp) =
                                prove_linear(&self.ineqs, &le_t, self.cfg.max_linear_steps, None)
                            {
                                if let Some(out) = LinIneq::from_terms(&[(b, 1), (a, -1)], 0) {
                                    self.push_fact(
                                        BaseFact::IntegralCancel {
                                            factor_node: fc,
                                            left_node: a,
                                            right_node: b,
                                            mul_left_node: mla,
                                            mul_right_node: mrb,
                                            kind: CancelKind::Positive {
                                                strict: false,
                                                factor_pos,
                                                prod_cmp,
                                            },
                                        },
                                        out,
                                    );
                                    grew = true;
                                    continue;
                                }
                            }
                        }
                    }
                }
                // Check `c <= -1` (`c < 0`).
                if let Some(neg_t) = LinIneq::from_terms(&[(fc, -1)], -1) {
                    if let Some(factor_neg) =
                        prove_linear(&self.ineqs, &neg_t, self.cfg.max_linear_steps, None)
                    {
                        if let Some(strict_t) = LinIneq::from_terms(&[(mrb, 1), (mla, -1)], -1) {
                            if let Some(prod_cmp) = prove_linear(
                                &self.ineqs,
                                &strict_t,
                                self.cfg.max_linear_steps,
                                None,
                            ) {
                                if let Some(out) = LinIneq::from_terms(&[(a, 1), (b, -1)], -1) {
                                    self.push_fact(
                                        BaseFact::IntegralCancel {
                                            factor_node: fc,
                                            left_node: a,
                                            right_node: b,
                                            mul_left_node: mla,
                                            mul_right_node: mrb,
                                            kind: CancelKind::Negative {
                                                strict: true,
                                                factor_neg,
                                                prod_cmp,
                                            },
                                        },
                                        out,
                                    );
                                    grew = true;
                                    continue;
                                }
                            }
                        }
                        if let Some(le_t) = LinIneq::from_terms(&[(mrb, 1), (mla, -1)], 0) {
                            if let Some(prod_cmp) =
                                prove_linear(&self.ineqs, &le_t, self.cfg.max_linear_steps, None)
                            {
                                if let Some(out) = LinIneq::from_terms(&[(a, 1), (b, -1)], 0) {
                                    self.push_fact(
                                        BaseFact::IntegralCancel {
                                            factor_node: fc,
                                            left_node: a,
                                            right_node: b,
                                            mul_left_node: mla,
                                            mul_right_node: mrb,
                                            kind: CancelKind::Negative {
                                                strict: false,
                                                factor_neg,
                                                prod_cmp,
                                            },
                                        },
                                        out,
                                    );
                                    grew = true;
                                    continue;
                                }
                            }
                        }
                    }
                }
                // Check explicit `wc != 0` assumption when `c * a == c * b`!
                for (h_idx, (cond, pos)) in self.facts.iter().enumerate() {
                    let Condition::Compare(cop, u, v) = cond else {
                        continue;
                    };
                    if common_carrier(self.domains, self.result_domain, &[u, v])
                        != Some((self.carrier, self.cmin, self.cmax))
                    {
                        continue;
                    }
                    let eff = if *pos { *cop } else { cop.negate() };
                    if eff != Compare::Ne {
                        continue;
                    }
                    let on_left = match (u, v) {
                        (t, Term::Lit(0)) if self.lookup_node(t) == Some(fc) => Some(true),
                        (Term::Lit(0), t) if self.lookup_node(t) == Some(fc) => Some(false),
                        _ => None,
                    };
                    let Some(factor_on_left_in_hyp) = on_left else {
                        continue;
                    };
                    let (Some(le_t), Some(ge_t)) = (
                        LinIneq::from_terms(&[(mrb, 1), (mla, -1)], 0),
                        LinIneq::from_terms(&[(mla, 1), (mrb, -1)], 0),
                    ) else {
                        continue;
                    };
                    if let (Some(prod_le), Some(prod_ge)) = (
                        prove_linear(&self.ineqs, &le_t, self.cfg.max_linear_steps, None),
                        prove_linear(&self.ineqs, &ge_t, self.cfg.max_linear_steps, None),
                    ) {
                        if let Some(lo_out) = LinIneq::from_terms(&[(b, 1), (a, -1)], 0) {
                            self.push_fact(
                                BaseFact::IntegralCancel {
                                    factor_node: fc,
                                    left_node: a,
                                    right_node: b,
                                    mul_left_node: mla,
                                    mul_right_node: mrb,
                                    kind: CancelKind::NonZeroEq {
                                        upper: false,
                                        nz_hypothesis: h_idx,
                                        factor_on_left_in_hyp,
                                        prod_le: prod_le.clone(),
                                        prod_ge: prod_ge.clone(),
                                    },
                                },
                                lo_out,
                            );
                        }
                        if let Some(hi_out) = LinIneq::from_terms(&[(a, 1), (b, -1)], 0) {
                            self.push_fact(
                                BaseFact::IntegralCancel {
                                    factor_node: fc,
                                    left_node: a,
                                    right_node: b,
                                    mul_left_node: mla,
                                    mul_right_node: mrb,
                                    kind: CancelKind::NonZeroEq {
                                        upper: true,
                                        nz_hypothesis: h_idx,
                                        factor_on_left_in_hyp,
                                        prod_le,
                                        prod_ge,
                                    },
                                },
                                hi_out,
                            );
                        }
                        grew = true;
                        break;
                    }
                }
            }
        }
        grew
    }
}

pub(crate) fn decide_signed_contradiction(
    domains: &[InputDomain],
    result_domain: Option<&InputDomain>,
    facts: &[(Condition<usize>, bool)],
    cfg: &Limits,
    limits: &mut Vec<ProofBudget>,
) -> Option<SignedProof> {
    if facts.len() > cfg.max_facts {
        return None;
    }
    let mut carriers: Vec<(Carrier, i128, i128)> = Vec::new();
    for (cond, _) in facts {
        if let Condition::Compare(_, u, v) = cond {
            if let Some(spec) = common_carrier(domains, result_domain, &[u, v]) {
                if !carriers.contains(&spec) {
                    carriers.push(spec);
                }
            }
        }
    }
    for (carrier, cmin, cmax) in carriers {
        let mut b = Builder::new(domains, result_domain, facts, cfg, carrier, cmin, cmax);
        b.seed_inputs();
        for _ in 0..4 {
            let mut changed = b.unlock_assumptions(limits);
            if let Some(contra) = prove_contradiction(&b.ineqs, cfg.max_linear_steps, None) {
                return Some(SignedProof {
                    nodes: b.nodes,
                    base_facts: b.base_facts,
                    conclusion: SignedConclusion::Contradiction(contra),
                });
            }
            if b.unlock_integral_cancellations() {
                changed = true;
            }
            if !changed {
                break;
            }
        }
        if let Some(contra) = prove_contradiction(&b.ineqs, cfg.max_linear_steps, None) {
            return Some(SignedProof {
                nodes: b.nodes,
                base_facts: b.base_facts,
                conclusion: SignedConclusion::Contradiction(contra),
            });
        }
    }
    None
}

pub(crate) fn certify_compare_defined(
    lhs: &Term,
    rhs: &Term,
    carrier_override: Option<(Carrier, i128, i128)>,
    domains: &[InputDomain],
    result_domain: Option<&InputDomain>,
    facts: &[(Condition<usize>, bool)],
    cfg: &Limits,
    limits: &mut Vec<ProofBudget>,
) -> Option<SignedProof> {
    if facts.len() > cfg.max_facts {
        return None;
    }
    let (carrier, cmin, cmax) =
        carrier_override.or_else(|| common_carrier(domains, result_domain, &[lhs, rhs]))?;
    let mut b = Builder::new(domains, result_domain, facts, cfg, carrier, cmin, cmax);
    b.seed_inputs();
    for _ in 0..4 {
        let mut changed = b.unlock_assumptions(limits);
        if let Some(contra) = prove_contradiction(&b.ineqs, cfg.max_linear_steps, None) {
            return Some(SignedProof {
                nodes: b.nodes,
                base_facts: b.base_facts,
                conclusion: SignedConclusion::Contradiction(contra),
            });
        }
        let l_before = b.lookup_node(lhs).is_some();
        let r_before = b.lookup_node(rhs).is_some();
        let _ = b.try_certify_term(lhs, limits);
        let _ = b.try_certify_term(rhs, limits);
        if (!l_before && b.lookup_node(lhs).is_some())
            || (!r_before && b.lookup_node(rhs).is_some())
        {
            changed = true;
        }
        if b.unlock_integral_cancellations() {
            changed = true;
        }
        if b.lookup_node(lhs).is_some() && b.lookup_node(rhs).is_some() {
            break;
        }
        if !changed {
            break;
        }
    }
    if let Some(contra) = prove_contradiction(&b.ineqs, cfg.max_linear_steps, None) {
        return Some(SignedProof {
            nodes: b.nodes,
            base_facts: b.base_facts,
            conclusion: SignedConclusion::Contradiction(contra),
        });
    }
    let left_node = b.lookup_node(lhs)?;
    let right_node = b.lookup_node(rhs)?;
    Some(SignedProof {
        nodes: b.nodes,
        base_facts: b.base_facts,
        conclusion: SignedConclusion::Defined {
            left_node,
            right_node,
        },
    })
}

pub(crate) fn decide_signed(
    op: Compare,
    lhs: &Term,
    rhs: &Term,
    domains: &[InputDomain],
    result_domain: Option<&InputDomain>,
    facts: &[(Condition<usize>, bool)],
    cfg: &Limits,
    limits: &mut Vec<ProofBudget>,
) -> Option<SignedProof> {
    if facts.len() > cfg.max_facts {
        if !limits.iter().any(|b| b.name == "comparison_facts") {
            limits.push(crate::proof::diagnostic::limit(
                "comparison_facts",
                cfg.max_facts,
                facts.len(),
            ));
        }
        return None;
    }

    let (carrier, cmin, cmax) = match common_carrier(domains, result_domain, &[lhs, rhs]) {
        Some(spec) => spec,
        None => return decide_signed_contradiction(domains, result_domain, facts, cfg, limits),
    };
    let mut b = Builder::new(domains, result_domain, facts, cfg, carrier, cmin, cmax);
    b.seed_inputs();

    // Stratified fixed-point bootstrap (at most 4 rounds): unlock assumptions,
    // certify goal endpoints, discover integral cancellations.
    for _ in 0..4 {
        let mut changed = b.unlock_assumptions(limits);
        if let Some(contra) = prove_contradiction(&b.ineqs, cfg.max_linear_steps, None) {
            return Some(SignedProof {
                nodes: b.nodes,
                base_facts: b.base_facts,
                conclusion: SignedConclusion::Contradiction(contra),
            });
        }
        let l_before = b.lookup_node(lhs).is_some();
        let r_before = b.lookup_node(rhs).is_some();
        let _ = b.try_certify_term(lhs, limits);
        let _ = b.try_certify_term(rhs, limits);
        if (!l_before && b.lookup_node(lhs).is_some())
            || (!r_before && b.lookup_node(rhs).is_some())
        {
            changed = true;
        }
        if b.unlock_integral_cancellations() {
            changed = true;
        }
        if !changed {
            break;
        }
    }

    if let Some(contra) = prove_contradiction(&b.ineqs, cfg.max_linear_steps, Some(limits)) {
        return Some(SignedProof {
            nodes: b.nodes,
            base_facts: b.base_facts,
            conclusion: SignedConclusion::Contradiction(contra),
        });
    }

    let (Some(l), Some(r)) = (b.lookup_node(lhs), b.lookup_node(rhs)) else {
        return decide_signed_contradiction(domains, result_domain, facts, cfg, limits);
    };

    let conclusion = match op {
        Compare::Le => {
            let target = LinIneq::from_terms(&[(r, 1), (l, -1)], 0)?;
            let cert = prove_linear(&b.ineqs, &target, cfg.max_linear_steps, Some(limits))?;
            SignedConclusion::Order {
                op,
                left_node: l,
                right_node: r,
                cert,
            }
        }
        Compare::Lt => {
            let target = LinIneq::from_terms(&[(r, 1), (l, -1)], -1)?;
            let cert = prove_linear(&b.ineqs, &target, cfg.max_linear_steps, Some(limits))?;
            SignedConclusion::Order {
                op,
                left_node: l,
                right_node: r,
                cert,
            }
        }
        Compare::Ge => {
            let target = LinIneq::from_terms(&[(l, 1), (r, -1)], 0)?;
            let cert = prove_linear(&b.ineqs, &target, cfg.max_linear_steps, Some(limits))?;
            SignedConclusion::Order {
                op,
                left_node: l,
                right_node: r,
                cert,
            }
        }
        Compare::Gt => {
            let target = LinIneq::from_terms(&[(l, 1), (r, -1)], -1)?;
            let cert = prove_linear(&b.ineqs, &target, cfg.max_linear_steps, Some(limits))?;
            SignedConclusion::Order {
                op,
                left_node: l,
                right_node: r,
                cert,
            }
        }
        Compare::Eq => {
            let le_t = LinIneq::from_terms(&[(r, 1), (l, -1)], 0)?;
            let ge_t = LinIneq::from_terms(&[(l, 1), (r, -1)], 0)?;
            let le_cert = prove_linear(&b.ineqs, &le_t, cfg.max_linear_steps, Some(limits))?;
            let ge_cert = prove_linear(&b.ineqs, &ge_t, cfg.max_linear_steps, Some(limits))?;
            SignedConclusion::Equal {
                left_node: l,
                right_node: r,
                le_cert,
                ge_cert,
            }
        }
        Compare::Ne => {
            let lt_t = LinIneq::from_terms(&[(r, 1), (l, -1)], -1)?;
            if let Some(cert) = prove_linear(&b.ineqs, &lt_t, cfg.max_linear_steps, None) {
                SignedConclusion::NotEqual {
                    left_node: l,
                    right_node: r,
                    greater: false,
                    cert,
                }
            } else {
                let gt_t = LinIneq::from_terms(&[(l, 1), (r, -1)], -1)?;
                let cert = prove_linear(&b.ineqs, &gt_t, cfg.max_linear_steps, Some(limits))?;
                SignedConclusion::NotEqual {
                    left_node: l,
                    right_node: r,
                    greater: true,
                    cert,
                }
            }
        }
    };

    Some(SignedProof {
        nodes: b.nodes,
        base_facts: b.base_facts,
        conclusion,
    })
}
