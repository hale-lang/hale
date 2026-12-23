//! Independent certificate replay for algebraic proofs.
//!
//! Validates input domains, carrier overflow modes, strict `(stage, kind, index)`
//! stratification acyclicity, `Z/2^64Z` polynomial ideal identities, `SignedFits`
//! bounds and Farkas / Chvátal-Gomory refutation DAGs without running search.
use super::{
    linear::verify_lin_refute,
    ring::{
        cond_is_total_wrapping_i64, pair_is_wrapping_i64, poly_add, poly_mul, poly_sub,
        term_is_total_wrapping_i64, Fuel,
    },
    signed::common_carrier,
};
use hale_model::proof::{
    algebra::{
        BaseFact, CancelKind, Derivation, DomainError, InputDomain, Limits, LinIneq, Proof,
        RingAtom, RingCert, RingPoly, SignedConclusion, SignedNode, SignedProof, WellDefined,
    },
    meaning::{Carrier, Overflow},
    Compare, Condition, Term,
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ReplayError {
    Domain(DomainError),
    Message(String),
}

impl std::fmt::Display for ReplayError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Domain(e) => write!(f, "domain error: {e}"),
            Self::Message(s) => write!(f, "{s}"),
        }
    }
}

fn err(msg: impl Into<String>) -> ReplayError {
    ReplayError::Message(msg.into())
}

fn check_term_bounds(t: &Term, n: usize) -> Result<(), ReplayError> {
    match t {
        Term::Lit(_) => Ok(()),
        Term::Arg(i) => (*i < n)
            .then_some(())
            .ok_or_else(|| err(format!("out-of-scope input x{i} (arity {n})"))),
        Term::Neg(x) | Term::BitNot(x) => check_term_bounds(x, n),
        Term::Shl(x, k) | Term::Shr(x, k) => {
            if *k >= 64 {
                return Err(err(format!("out-of-range shift {k}")));
            }
            check_term_bounds(x, n)
        }
        Term::Add(x, y)
        | Term::Sub(x, y)
        | Term::Mul(x, y)
        | Term::BitAnd(x, y)
        | Term::BitOr(x, y)
        | Term::BitXor(x, y) => {
            check_term_bounds(x, n)?;
            check_term_bounds(y, n)
        }
        Term::Repeat(c, x, s) => {
            check_term_bounds(c, n)?;
            check_term_bounds(x, n)?;
            check_term_bounds(s, n)
        }
        Term::If(p, x, y) => {
            check_cond_bounds(p, n)?;
            check_term_bounds(x, n)?;
            check_term_bounds(y, n)
        }
    }
}

fn check_cond_bounds(c: &Condition<usize>, n: usize) -> Result<(), ReplayError> {
    match c {
        Condition::Bool(_) => Ok(()),
        Condition::Compare(_, a, b) => {
            check_term_bounds(a, n)?;
            check_term_bounds(b, n)
        }
        Condition::Not(p) => check_cond_bounds(p, n),
        Condition::And(a, b) | Condition::Or(a, b) | Condition::Implies(a, b) => {
            check_cond_bounds(a, n)?;
            check_cond_bounds(b, n)
        }
    }
}

/// Evaluate a `Term` into a `RingPoly` over a fixed `RingCert.atoms` table,
/// rejecting any new or missing atom, unsorted monomial or zero coefficient.
fn eval_term_over_atoms(
    t: &Term,
    atoms: &[RingAtom],
    fuel: &mut Fuel<'_>,
) -> Result<RingPoly, ReplayError> {
    fuel.spend().ok_or_else(|| err("replay ring fuel exhausted"))?;
    let mut p = RingPoly::new();
    match t {
        Term::Lit(x) => {
            let v = *x as u64;
            if v != 0 {
                p.insert(vec![], v);
            }
        }
        Term::Arg(i) => {
            let pos = atoms
                .iter()
                .position(|a| a == &RingAtom::Input(*i))
                .ok_or_else(|| err(format!("missing Input({i}) in RingCert.atoms")))?;
            p.insert(vec![pos], 1);
        }
        Term::Neg(x) => {
            p = eval_term_over_atoms(x, atoms, fuel)?;
            for v in p.values_mut() {
                *v = v.wrapping_neg();
            }
        }
        Term::Add(x, y) => {
            let l = eval_term_over_atoms(x, atoms, fuel)?;
            let r = eval_term_over_atoms(y, atoms, fuel)?;
            p = poly_add(fuel, l, &r).ok_or_else(|| err("replay poly_add exceeded limit"))?;
        }
        Term::Sub(x, y) => {
            let l = eval_term_over_atoms(x, atoms, fuel)?;
            let r = eval_term_over_atoms(y, atoms, fuel)?;
            p = poly_sub(fuel, l, &r).ok_or_else(|| err("replay poly_sub exceeded limit"))?;
        }
        Term::Mul(x, y) => {
            let l = eval_term_over_atoms(x, atoms, fuel)?;
            let r = eval_term_over_atoms(y, atoms, fuel)?;
            p = poly_mul(fuel, &l, &r).ok_or_else(|| err("replay poly_mul exceeded limit"))?;
        }
        Term::If(..)
        | Term::Repeat(..)
        | Term::BitNot(..)
        | Term::Shl(..)
        | Term::Shr(..)
        | Term::BitAnd(..)
        | Term::BitOr(..)
        | Term::BitXor(..) => {
            if let Some(pos) = atoms.iter().position(|a| a == &RingAtom::Opaque(t.clone())) {
                p.insert(vec![pos], 1);
            } else {
                return Err(err("missing Opaque subterm in RingCert.atoms"));
            }
        }
    }
    Ok(p)
}

fn validate_poly(p: &RingPoly, num_atoms: usize) -> Result<(), ReplayError> {
    for (m, &c) in p {
        if c == 0 {
            return Err(err("non-canonical zero coefficient in RingPoly"));
        }
        if m.windows(2).any(|w| w[0] > w[1]) {
            return Err(err("unsorted monomial in RingPoly"));
        }
        if m.iter().any(|&idx| idx >= num_atoms) {
            return Err(err("out-of-bounds atom index in RingPoly"));
        }
    }
    Ok(())
}

/// Verify `lhs - rhs - constant == sum_k q_k * (u_k - v_k)` in `Z/2^64Z`,
/// enforcing `Carrier::INT` on all participating inputs and hypotheses.
pub(crate) fn verify_ring_cert(
    lhs: &Term,
    rhs: &Term,
    constant: u64,
    cert: &RingCert,
    domains: &[InputDomain],
    result_domain: Option<&InputDomain>,
    facts: &[(Condition<usize>, bool)],
) -> Result<(), ReplayError> {
    if !pair_is_wrapping_i64(lhs, rhs, domains, result_domain) {
        return Err(err(
            "wrapping ring certificate requires 64-bit signed wrapping Carrier::INT",
        ));
    }
    for atom in &cert.atoms {
        match atom {
            RingAtom::Input(i) => {
                let dom = domains
                    .get(*i)
                    .ok_or_else(|| err(format!("out-of-scope atom Input({i})")))?;
                if !dom.is_wrapping_i64() {
                    return Err(err("non-wrapping carrier in RingCert.atoms"));
                }
            }
            RingAtom::Opaque(t) => {
                check_term_bounds(t, domains.len())?;
                if !common_carrier(domains, result_domain, &[t])
                    .is_some_and(|(c, _, _)| c == Carrier::INT)
                    || !term_is_total_wrapping_i64(t, domains, result_domain)
                {
                    return Err(err("non-wrapping input inside opaque RingAtom"));
                }
            }
        }
    }
    let replay_limits = Limits {
        max_steps: 65_536,
        max_degree: 32,
        max_monomials: 1024,
        ..Limits::default()
    };
    let mut budgets = Vec::new();
    let mut fuel = Fuel::new(&replay_limits, &mut budgets);

    let pl = eval_term_over_atoms(lhs, &cert.atoms, &mut fuel)?;
    let pr = eval_term_over_atoms(rhs, &cert.atoms, &mut fuel)?;
    let mut target_diff =
        poly_sub(&mut fuel, pl, &pr).ok_or_else(|| err("replay diff limit"))?;
    if constant != 0 {
        let mut cpoly = RingPoly::new();
        cpoly.insert(vec![], constant);
        target_diff =
            poly_sub(&mut fuel, target_diff, &cpoly).ok_or_else(|| err("replay const limit"))?;
    }

    let mut ideal_sum = RingPoly::new();
    for factor in &cert.factors {
        validate_poly(&factor.multiplier, cert.atoms.len())?;
        let (cond, pos) = facts
            .get(factor.hypothesis)
            .ok_or_else(|| err(format!("out-of-scope ring hypothesis #{}", factor.hypothesis)))?;
        let Condition::Compare(cop, u, v) = cond else {
            return Err(err("ring hypothesis is not a comparison"));
        };
        let eff = if *pos { *cop } else { cop.negate() };
        if eff != Compare::Eq {
            return Err(err("ring ideal factor references non-equality assumption"));
        }
        if !pair_is_wrapping_i64(u, v, domains, result_domain) {
            return Err(err("ring hypothesis references non-wrapping carrier"));
        }
        let pu = eval_term_over_atoms(u, &cert.atoms, &mut fuel)?;
        let pv = eval_term_over_atoms(v, &cert.atoms, &mut fuel)?;
        let duv = poly_sub(&mut fuel, pu, &pv).ok_or_else(|| err("replay hyp diff limit"))?;
        let prod = poly_mul(&mut fuel, &factor.multiplier, &duv)
            .ok_or_else(|| err("replay ideal mul limit"))?;
        ideal_sum =
            poly_add(&mut fuel, ideal_sum, &prod).ok_or_else(|| err("replay ideal sum limit"))?;
    }

    if target_diff != ideal_sum {
        return Err(err("ring polynomial certificate mismatch"));
    }
    Ok(())
}

/// Reconstruct the `Term` certified by `nodes[idx]`, verifying child indices `< idx`.
pub(crate) fn node_term(nodes: &[SignedNode], idx: usize) -> Result<Term, ReplayError> {
    let node = nodes
        .get(idx)
        .ok_or_else(|| err(format!("missing SignedNode #{idx}")))?;
    Ok(match node {
        SignedNode::Input(i) => Term::Arg(*i),
        SignedNode::Literal(k) => Term::Lit(*k),
        SignedNode::Neg { operand, .. } => {
            if *operand >= idx {
                return Err(err("cyclic SignedNode::Neg"));
            }
            Term::Neg(node_term(nodes, *operand)?.into())
        }
        SignedNode::Add { left, right, .. } => {
            if *left >= idx || *right >= idx {
                return Err(err("cyclic SignedNode::Add"));
            }
            Term::Add(node_term(nodes, *left)?.into(), node_term(nodes, *right)?.into())
        }
        SignedNode::Sub { left, right, .. } => {
            if *left >= idx || *right >= idx {
                return Err(err("cyclic SignedNode::Sub"));
            }
            Term::Sub(node_term(nodes, *left)?.into(), node_term(nodes, *right)?.into())
        }
        SignedNode::Scale {
            factor,
            scale_on_left,
            operand,
            ..
        } => {
            if *operand >= idx {
                return Err(err("cyclic SignedNode::Scale"));
            }
            let op_t = node_term(nodes, *operand)?;
            if *scale_on_left {
                Term::Mul(Term::Lit(*factor).into(), op_t.into())
            } else {
                Term::Mul(op_t.into(), Term::Lit(*factor).into())
            }
        }
        SignedNode::Square { left, right, .. } | SignedNode::MulBounded { left, right, .. } => {
            if *left >= idx || *right >= idx {
                return Err(err("cyclic SignedNode::Mul"));
            }
            Term::Mul(node_term(nodes, *left)?.into(), node_term(nodes, *right)?.into())
        }
        SignedNode::Rewrite {
            original,
            simplified,
            ..
        } => {
            if *simplified >= idx {
                return Err(err("cyclic SignedNode::Rewrite"));
            }
            original.clone()
        }
    })
}

/// Check whether `nodes[mul_idx]` represents the exact integer product `z_{fc} * z_{arg}`.
fn check_product_shape(
    nodes: &[SignedNode],
    mul_idx: usize,
    fc_idx: usize,
    arg_idx: usize,
) -> Result<(), ReplayError> {
    match nodes.get(mul_idx) {
        Some(SignedNode::Scale {
            factor, operand, ..
        }) if *operand == arg_idx && matches!(nodes.get(fc_idx), Some(SignedNode::Literal(k)) if k == factor) => {
            Ok(())
        }
        Some(SignedNode::Square { left, right, .. })
            if (*left == fc_idx && *right == arg_idx) || (*right == fc_idx && *left == arg_idx) =>
        {
            Ok(())
        }
        Some(SignedNode::MulBounded { left, right, .. })
            if (*left == fc_idx && *right == arg_idx) || (*right == fc_idx && *left == arg_idx) =>
        {
            Ok(())
        }
        _ => Err(err(format!(
            "SignedNode #{mul_idx} is not the certified product of #{fc_idx} and #{arg_idx}"
        ))),
    }
}

#[derive(Clone, Copy)]
enum SignedTarget<'a> {
    Proposition(Option<(Compare, &'a Term, &'a Term)>),
    Defined {
        lhs: &'a Term,
        rhs: &'a Term,
        carrier: (Carrier, i128, i128),
    },
}

fn verify_signed_proof(
    target: SignedTarget<'_>,
    sp: &SignedProof,
    domains: &[InputDomain],
    result_domain: Option<&InputDomain>,
    facts: &[(Condition<usize>, bool)],
) -> Result<(), ReplayError> {
    let mut node_terms = Vec::with_capacity(sp.nodes.len());
    for i in 0..sp.nodes.len() {
        let t = node_term(&sp.nodes, i)?;
        check_term_bounds(&t, domains.len())?;
        node_terms.push(t);
    }
    let (carrier, cmin, cmax) = match target {
        SignedTarget::Defined { carrier, .. } => carrier,
        SignedTarget::Proposition(expected_op) => {
            if matches!(sp.conclusion, SignedConclusion::Contradiction(_)) {
                let mut term_refs: Vec<&Term> = node_terms.iter().collect();
                for (_, fact) in &sp.base_facts {
                    match fact {
                        BaseFact::Assumption { hypothesis, .. }
                        | BaseFact::IntegralCancel {
                            kind:
                                CancelKind::NonZeroEq {
                                    nz_hypothesis: hypothesis,
                                    ..
                                },
                            ..
                        } => {
                            let (cond, _) = facts
                                .get(*hypothesis)
                                .ok_or_else(|| err("out-of-scope assumption index"))?;
                            if let Condition::Compare(_, u, v) = cond {
                                term_refs.push(u);
                                term_refs.push(v);
                            }
                        }
                        _ => {}
                    }
                }
                common_carrier(domains, result_domain, &term_refs)
                    .ok_or_else(|| err("incompatible or invalid carriers in SignedProof"))?
            } else {
                let Some((_, l, r)) = expected_op else {
                    return Err(err(
                        "non-contradiction SignedProof requires a comparison goal",
                    ));
                };
                common_carrier(domains, result_domain, &[l, r])
                    .ok_or_else(|| err("incompatible or invalid carriers in comparison goal"))?
            }
        }
    };

    // Check monotonic `admitted_at_nodes` schedule and step through stages `0..=nodes.len()`.
    for w in sp.base_facts.windows(2) {
        if w[0].0 > w[1].0 {
            return Err(err("non-monotonic base_facts stage schedule"));
        }
    }
    if sp.base_facts.last().is_some_and(|(s, _)| *s > sp.nodes.len()) {
        return Err(err("base_fact admitted after final SignedNode"));
    }

    let mut admitted_ineqs: Vec<LinIneq> = Vec::with_capacity(sp.base_facts.len());
    let mut bf_cursor = 0usize;

    for stage in 0..=sp.nodes.len() {
        // 1. Admit all `base_facts` scheduled at `stage` (requiring referenced nodes `< stage`
        //    and referenced `used_facts` `< admitted_ineqs.len()`!).
        while bf_cursor < sp.base_facts.len() && sp.base_facts[bf_cursor].0 == stage {
            let (_, fact) = &sp.base_facts[bf_cursor];
            let ineq = verify_base_fact(
                fact,
                stage,
                &sp.nodes,
                &node_terms,
                &admitted_ineqs,
                domains,
                result_domain,
                facts,
                carrier,
                cmin,
                cmax,
            )?;
            admitted_ineqs.push(ineq);
            bf_cursor += 1;
        }

        // 2. If `stage < sp.nodes.len()`, verify `sp.nodes[stage]` against `admitted_ineqs`!
        if stage < sp.nodes.len() {
            verify_signed_node(
                stage,
                &sp.nodes,
                &node_terms,
                &admitted_ineqs,
                domains,
                result_domain,
                facts,
                carrier,
                cmin,
                cmax,
            )?;
        }
    }

    // 3. Verify terminal `conclusion`!
    match &sp.conclusion {
        SignedConclusion::Contradiction(cert) => {
            verify_lin_refute(&admitted_ineqs, None, cert).map_err(err)?;
        }
        SignedConclusion::Defined {
            left_node,
            right_node,
        } => {
            let SignedTarget::Defined { lhs, rhs, .. } = target else {
                return Err(err(
                    "SignedConclusion::Defined cannot discharge a propositional obligation",
                ));
            };
            if node_terms.get(*left_node) != Some(lhs) || node_terms.get(*right_node) != Some(rhs)
            {
                return Err(err("SignedConclusion::Defined endpoints mismatch"));
            }
        }
        SignedConclusion::Order {
            op,
            left_node,
            right_node,
            cert,
        } => {
            let SignedTarget::Proposition(Some((exp_op, exp_l, exp_r))) = target else {
                return Err(err("SignedConclusion::Order cannot discharge non-comparison"));
            };
            if *op != exp_op
                || node_terms.get(*left_node) != Some(exp_l)
                || node_terms.get(*right_node) != Some(exp_r)
            {
                return Err(err("SignedConclusion::Order does not match goal"));
            }
            let target_ineq = match op {
                Compare::Le => LinIneq::from_terms(&[(*right_node, 1), (*left_node, -1)], 0),
                Compare::Lt => LinIneq::from_terms(&[(*right_node, 1), (*left_node, -1)], -1),
                Compare::Ge => LinIneq::from_terms(&[(*left_node, 1), (*right_node, -1)], 0),
                Compare::Gt => LinIneq::from_terms(&[(*left_node, 1), (*right_node, -1)], -1),
                _ => return Err(err("invalid operator in SignedConclusion::Order")),
            }
            .ok_or_else(|| err("overflow forming order target"))?;
            verify_lin_refute(&admitted_ineqs, Some(&target_ineq), cert).map_err(err)?;
        }
        SignedConclusion::Equal {
            left_node,
            right_node,
            le_cert,
            ge_cert,
        } => {
            let SignedTarget::Proposition(Some((Compare::Eq, exp_l, exp_r))) = target else {
                return Err(err("SignedConclusion::Equal requires Compare::Eq goal"));
            };
            if node_terms.get(*left_node) != Some(exp_l)
                || node_terms.get(*right_node) != Some(exp_r)
            {
                return Err(err("SignedConclusion::Equal endpoints mismatch"));
            }
            let le_t = LinIneq::from_terms(&[(*right_node, 1), (*left_node, -1)], 0)
                .ok_or_else(|| err("overflow"))?;
            let ge_t = LinIneq::from_terms(&[(*left_node, 1), (*right_node, -1)], 0)
                .ok_or_else(|| err("overflow"))?;
            verify_lin_refute(&admitted_ineqs, Some(&le_t), le_cert).map_err(err)?;
            verify_lin_refute(&admitted_ineqs, Some(&ge_t), ge_cert).map_err(err)?;
        }
        SignedConclusion::NotEqual {
            left_node,
            right_node,
            greater,
            cert,
        } => {
            let SignedTarget::Proposition(Some((Compare::Ne, exp_l, exp_r))) = target else {
                return Err(err("SignedConclusion::NotEqual requires Compare::Ne goal"));
            };
            if node_terms.get(*left_node) != Some(exp_l)
                || node_terms.get(*right_node) != Some(exp_r)
            {
                return Err(err("SignedConclusion::NotEqual endpoints mismatch"));
            }
            let target_ineq = if *greater {
                LinIneq::from_terms(&[(*left_node, 1), (*right_node, -1)], -1)
            } else {
                LinIneq::from_terms(&[(*right_node, 1), (*left_node, -1)], -1)
            }
            .ok_or_else(|| err("overflow"))?;
            verify_lin_refute(&admitted_ineqs, Some(&target_ineq), cert).map_err(err)?;
        }
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn verify_signed_node(
    idx: usize,
    nodes: &[SignedNode],
    node_terms: &[Term],
    admitted: &[LinIneq],
    domains: &[InputDomain],
    result_domain: Option<&InputDomain>,
    facts: &[(Condition<usize>, bool)],
    carrier: Carrier,
    cmin: i128,
    cmax: i128,
) -> Result<(), ReplayError> {
    match &nodes[idx] {
        SignedNode::Input(i) => {
            let dom = domains
                .get(*i)
                .ok_or_else(|| err(format!("missing domain for Input({i})")))?;
            if dom.carrier != carrier {
                return Err(err("SignedNode::Input carrier mismatch"));
            }
        }
        SignedNode::Literal(k) => {
            let kz = i128::from(*k);
            if kz < cmin || kz > cmax {
                return Err(err("SignedNode::Literal outside carrier bounds"));
            }
        }
        SignedNode::Neg {
            operand,
            no_overflow,
        } => {
            if !carrier.signed || *operand >= idx {
                return Err(err("invalid SignedNode::Neg"));
            }
            let target = LinIneq::from_terms(&[(*operand, 1)], cmax)
                .ok_or_else(|| err("neg target overflow"))?;
            verify_lin_refute(admitted, Some(&target), no_overflow).map_err(err)?;
        }
        SignedNode::Add {
            left,
            right,
            lo,
            hi,
        } => {
            if *left >= idx || *right >= idx {
                return Err(err("cyclic SignedNode::Add"));
            }
            let lo_t =
                LinIneq::from_terms(&[(*left, 1), (*right, 1)], -cmin).ok_or_else(|| err("ovf"))?;
            let hi_t = LinIneq::from_terms(&[(*left, -1), (*right, -1)], cmax)
                .ok_or_else(|| err("ovf"))?;
            verify_lin_refute(admitted, Some(&lo_t), lo).map_err(err)?;
            verify_lin_refute(admitted, Some(&hi_t), hi).map_err(err)?;
        }
        SignedNode::Sub {
            left,
            right,
            lo,
            hi,
        } => {
            if *left >= idx || *right >= idx {
                return Err(err("cyclic SignedNode::Sub"));
            }
            let lo_t = LinIneq::from_terms(&[(*left, 1), (*right, -1)], -cmin)
                .ok_or_else(|| err("ovf"))?;
            let hi_t =
                LinIneq::from_terms(&[(*left, -1), (*right, 1)], cmax).ok_or_else(|| err("ovf"))?;
            verify_lin_refute(admitted, Some(&lo_t), lo).map_err(err)?;
            verify_lin_refute(admitted, Some(&hi_t), hi).map_err(err)?;
        }
        SignedNode::Scale {
            factor,
            operand,
            lo,
            hi,
            ..
        } => {
            if *operand >= idx {
                return Err(err("cyclic SignedNode::Scale"));
            }
            let kz = i128::from(*factor);
            if kz < cmin || kz > cmax {
                return Err(err("scale factor outside carrier bounds"));
            }
            let lo_t = LinIneq::from_terms(&[(*operand, kz)], -cmin).ok_or_else(|| err("ovf"))?;
            let hi_t = LinIneq::from_terms(&[(*operand, -kz)], cmax).ok_or_else(|| err("ovf"))?;
            verify_lin_refute(admitted, Some(&lo_t), lo).map_err(err)?;
            verify_lin_refute(admitted, Some(&hi_t), hi).map_err(err)?;
        }
        SignedNode::Square {
            left,
            right,
            bound,
            lo,
            hi,
        } => {
            if *left >= idx || *right >= idx || left != right {
                return Err(err("SignedNode::Square requires identical certified operand"));
            }
            let m = i128::from(*bound);
            if m < 0 || m.checked_mul(m).is_none_or(|sq| sq > cmax) {
                return Err(err("SignedNode::Square bound overflows carrier"));
            }
            let lo_t = LinIneq::from_terms(&[(*left, 1)], m).ok_or_else(|| err("ovf"))?;
            let hi_t = LinIneq::from_terms(&[(*left, -1)], m).ok_or_else(|| err("ovf"))?;
            verify_lin_refute(admitted, Some(&lo_t), lo).map_err(err)?;
            verify_lin_refute(admitted, Some(&hi_t), hi).map_err(err)?;
        }
        SignedNode::MulBounded {
            left,
            right,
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
        } => {
            if *left >= idx || *right >= idx || lx > ux || ly > uy {
                return Err(err("invalid SignedNode::MulBounded intervals"));
            }
            let corners = [
                i128::from(*lx) * i128::from(*ly),
                i128::from(*lx) * i128::from(*uy),
                i128::from(*ux) * i128::from(*ly),
                i128::from(*ux) * i128::from(*uy),
            ];
            let pmin128 = i128::from(*pmin);
            let pmax128 = i128::from(*pmax);
            if pmin128 < cmin
                || pmax128 > cmax
                || corners.iter().any(|&c| c < pmin128 || c > pmax128)
            {
                return Err(err("SignedNode::MulBounded corners exceed [pmin, pmax] or carrier"));
            }
            let l_lo =
                LinIneq::from_terms(&[(*left, 1)], -i128::from(*lx)).ok_or_else(|| err("ovf"))?;
            let l_hi =
                LinIneq::from_terms(&[(*left, -1)], i128::from(*ux)).ok_or_else(|| err("ovf"))?;
            let r_lo =
                LinIneq::from_terms(&[(*right, 1)], -i128::from(*ly)).ok_or_else(|| err("ovf"))?;
            let r_hi =
                LinIneq::from_terms(&[(*right, -1)], i128::from(*uy)).ok_or_else(|| err("ovf"))?;
            verify_lin_refute(admitted, Some(&l_lo), left_lo).map_err(err)?;
            verify_lin_refute(admitted, Some(&l_hi), left_hi).map_err(err)?;
            verify_lin_refute(admitted, Some(&r_lo), right_lo).map_err(err)?;
            verify_lin_refute(admitted, Some(&r_hi), right_hi).map_err(err)?;
        }
        SignedNode::Rewrite {
            original,
            simplified,
            ring_eq,
        } => {
            if carrier != Carrier::INT || *simplified >= idx {
                return Err(err(
                    "SignedNode::Rewrite requires Carrier::INT and earlier simplified node",
                ));
            }
            verify_ring_cert(
                original,
                &node_terms[*simplified],
                0,
                ring_eq,
                domains,
                result_domain,
                facts,
            )?;
        }
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn verify_base_fact(
    fact: &BaseFact,
    stage: usize,
    nodes: &[SignedNode],
    node_terms: &[Term],
    admitted: &[LinIneq],
    domains: &[InputDomain],
    result_domain: Option<&InputDomain>,
    facts: &[(Condition<usize>, bool)],
    carrier: Carrier,
    cmin: i128,
    cmax: i128,
) -> Result<LinIneq, ReplayError> {
    let check_stage = |n: usize| -> Result<(), ReplayError> {
        (n < stage)
            .then_some(())
            .ok_or_else(|| err(format!("base_fact references uncertified SignedNode #{n} at stage {stage}")))
    };
    let ineq = match fact {
        BaseFact::CarrierLower { node } => {
            check_stage(*node)?;
            if !matches!(nodes[*node], SignedNode::Input(_)) {
                return Err(err("CarrierLower requires SignedNode::Input"));
            }
            LinIneq::from_terms(&[(*node, 1)], -cmin)
        }
        BaseFact::CarrierUpper { node } => {
            check_stage(*node)?;
            if !matches!(nodes[*node], SignedNode::Input(_)) {
                return Err(err("CarrierUpper requires SignedNode::Input"));
            }
            LinIneq::from_terms(&[(*node, -1)], cmax)
        }
        BaseFact::TypeRangeLower { node } => {
            check_stage(*node)?;
            let SignedNode::Input(i) = nodes[*node] else {
                return Err(err("TypeRangeLower requires SignedNode::Input"));
            };
            let (lo, _) = domains[i]
                .range
                .ok_or_else(|| err("TypeRangeLower without enforced domain range"))?;
            LinIneq::from_terms(&[(*node, 1)], -lo)
        }
        BaseFact::TypeRangeUpper { node } => {
            check_stage(*node)?;
            let SignedNode::Input(i) = nodes[*node] else {
                return Err(err("TypeRangeUpper requires SignedNode::Input"));
            };
            let (_, hi) = domains[i]
                .range
                .ok_or_else(|| err("TypeRangeUpper without enforced domain range"))?;
            LinIneq::from_terms(&[(*node, -1)], hi - 1)
        }
        BaseFact::LiteralExact { node, upper } => {
            check_stage(*node)?;
            let SignedNode::Literal(k) = nodes[*node] else {
                return Err(err("LiteralExact requires SignedNode::Literal"));
            };
            let kz = i128::from(k);
            if *upper {
                LinIneq::from_terms(&[(*node, -1)], kz)
            } else {
                LinIneq::from_terms(&[(*node, 1)], -kz)
            }
        }
        BaseFact::DefAdd { node, upper } => {
            check_stage(*node)?;
            let SignedNode::Add { left, right, .. } = nodes[*node] else {
                return Err(err("DefAdd requires SignedNode::Add"));
            };
            if *upper {
                LinIneq::from_terms(&[(*node, -1), (left, 1), (right, 1)], 0)
            } else {
                LinIneq::from_terms(&[(*node, 1), (left, -1), (right, -1)], 0)
            }
        }
        BaseFact::DefSub { node, upper } => {
            check_stage(*node)?;
            let SignedNode::Sub { left, right, .. } = nodes[*node] else {
                return Err(err("DefSub requires SignedNode::Sub"));
            };
            if *upper {
                LinIneq::from_terms(&[(*node, -1), (left, 1), (right, -1)], 0)
            } else {
                LinIneq::from_terms(&[(*node, 1), (left, -1), (right, 1)], 0)
            }
        }
        BaseFact::DefNeg { node, upper } => {
            check_stage(*node)?;
            let SignedNode::Neg { operand, .. } = nodes[*node] else {
                return Err(err("DefNeg requires SignedNode::Neg"));
            };
            if *upper {
                LinIneq::from_terms(&[(*node, -1), (operand, -1)], 0)
            } else {
                LinIneq::from_terms(&[(*node, 1), (operand, 1)], 0)
            }
        }
        BaseFact::DefScale { node, upper } => {
            check_stage(*node)?;
            let (kz, op) = match nodes[*node] {
                SignedNode::Scale {
                    factor, operand, ..
                } => (i128::from(factor), operand),
                SignedNode::Rewrite { simplified, .. } => (1_i128, simplified),
                _ => return Err(err("DefScale requires SignedNode::Scale or Rewrite")),
            };
            if *upper {
                LinIneq::from_terms(&[(*node, -1), (op, kz)], 0)
            } else {
                LinIneq::from_terms(&[(*node, 1), (op, -kz)], 0)
            }
        }
        BaseFact::SquareLower { node } => {
            check_stage(*node)?;
            if !matches!(nodes[*node], SignedNode::Square { .. }) {
                return Err(err("SquareLower requires SignedNode::Square"));
            }
            LinIneq::from_terms(&[(*node, 1)], 0)
        }
        BaseFact::SquareUpper { node } => {
            check_stage(*node)?;
            let SignedNode::Square { bound, .. } = nodes[*node] else {
                return Err(err("SquareUpper requires SignedNode::Square"));
            };
            let m = i128::from(bound);
            LinIneq::from_terms(&[(*node, -1)], m * m)
        }
        BaseFact::MulLower { node } => {
            check_stage(*node)?;
            let SignedNode::MulBounded { pmin, .. } = nodes[*node] else {
                return Err(err("MulLower requires SignedNode::MulBounded"));
            };
            LinIneq::from_terms(&[(*node, 1)], -i128::from(pmin))
        }
        BaseFact::MulUpper { node } => {
            check_stage(*node)?;
            let SignedNode::MulBounded { pmax, .. } = nodes[*node] else {
                return Err(err("MulUpper requires SignedNode::MulBounded"));
            };
            LinIneq::from_terms(&[(*node, -1)], i128::from(pmax))
        }
        BaseFact::Assumption {
            hypothesis,
            left_node,
            right_node,
            eq_upper,
        } => {
            check_stage(*left_node)?;
            check_stage(*right_node)?;
            let (cond, pos) = facts
                .get(*hypothesis)
                .ok_or_else(|| err("out-of-scope assumption index"))?;
            let Condition::Compare(op, u, v) = cond else {
                return Err(err("BaseFact::Assumption references non-comparison"));
            };
            if common_carrier(domains, result_domain, &[u, v]) != Some((carrier, cmin, cmax)) {
                return Err(err("BaseFact::Assumption carrier mismatch"));
            }
            if &node_terms[*left_node] != u || &node_terms[*right_node] != v {
                return Err(err("BaseFact::Assumption terms do not match certified nodes"));
            }
            let eff = if *pos { *op } else { op.negate() };
            match eff {
                Compare::Le => LinIneq::from_terms(&[(*right_node, 1), (*left_node, -1)], 0),
                Compare::Lt => LinIneq::from_terms(&[(*right_node, 1), (*left_node, -1)], -1),
                Compare::Ge => LinIneq::from_terms(&[(*left_node, 1), (*right_node, -1)], 0),
                Compare::Gt => LinIneq::from_terms(&[(*left_node, 1), (*right_node, -1)], -1),
                Compare::Eq => {
                    if *eq_upper {
                        LinIneq::from_terms(&[(*left_node, 1), (*right_node, -1)], 0)
                    } else {
                        LinIneq::from_terms(&[(*right_node, 1), (*left_node, -1)], 0)
                    }
                }
                Compare::Ne => return Err(err("Compare::Ne cannot supply a linear inequality")),
            }
        }
        BaseFact::IntegralCancel {
            factor_node,
            left_node,
            right_node,
            mul_left_node,
            mul_right_node,
            kind,
        } => {
            for &n in &[
                *factor_node,
                *left_node,
                *right_node,
                *mul_left_node,
                *mul_right_node,
            ] {
                check_stage(n)?;
            }
            check_product_shape(nodes, *mul_left_node, *factor_node, *left_node)?;
            check_product_shape(nodes, *mul_right_node, *factor_node, *right_node)?;
            match kind {
                CancelKind::Positive {
                    strict,
                    factor_pos,
                    prod_cmp,
                } => {
                    let fc_t = LinIneq::from_terms(&[(*factor_node, 1)], -1)
                        .ok_or_else(|| err("ovf"))?;
                    let pr_t = LinIneq::from_terms(
                        &[(*mul_right_node, 1), (*mul_left_node, -1)],
                        if *strict { -1 } else { 0 },
                    )
                    .ok_or_else(|| err("ovf"))?;
                    verify_lin_refute(admitted, Some(&fc_t), factor_pos).map_err(err)?;
                    verify_lin_refute(admitted, Some(&pr_t), prod_cmp).map_err(err)?;
                    LinIneq::from_terms(
                        &[(*right_node, 1), (*left_node, -1)],
                        if *strict { -1 } else { 0 },
                    )
                }
                CancelKind::Negative {
                    strict,
                    factor_neg,
                    prod_cmp,
                } => {
                    let fc_t = LinIneq::from_terms(&[(*factor_node, -1)], -1)
                        .ok_or_else(|| err("ovf"))?;
                    let pr_t = LinIneq::from_terms(
                        &[(*mul_right_node, 1), (*mul_left_node, -1)],
                        if *strict { -1 } else { 0 },
                    )
                    .ok_or_else(|| err("ovf"))?;
                    verify_lin_refute(admitted, Some(&fc_t), factor_neg).map_err(err)?;
                    verify_lin_refute(admitted, Some(&pr_t), prod_cmp).map_err(err)?;
                    LinIneq::from_terms(
                        &[(*left_node, 1), (*right_node, -1)],
                        if *strict { -1 } else { 0 },
                    )
                }
                CancelKind::NonZeroEq {
                    upper,
                    nz_hypothesis,
                    factor_on_left_in_hyp,
                    prod_le,
                    prod_ge,
                } => {
                    let (cond, pos) = facts
                        .get(*nz_hypothesis)
                        .ok_or_else(|| err("missing nonzero hypothesis"))?;
                    let Condition::Compare(cop, u, v) = cond else {
                        return Err(err("nonzero hypothesis is not a comparison"));
                    };
                    if common_carrier(domains, result_domain, &[u, v]) != Some((carrier, cmin, cmax))
                    {
                        return Err(err("nonzero hypothesis carrier mismatch"));
                    }
                    if (if *pos { *cop } else { cop.negate() }) != Compare::Ne {
                        return Err(err("nonzero hypothesis is not Compare::Ne"));
                    }
                    let fc_term = &node_terms[*factor_node];
                    let valid_endpoints = if *factor_on_left_in_hyp {
                        u == fc_term && v == &Term::Lit(0)
                    } else {
                        u == &Term::Lit(0) && v == fc_term
                    };
                    if !valid_endpoints {
                        return Err(err("nonzero hypothesis endpoints do not match factor_node != 0"));
                    }
                    let le_t =
                        LinIneq::from_terms(&[(*mul_right_node, 1), (*mul_left_node, -1)], 0)
                            .ok_or_else(|| err("ovf"))?;
                    let ge_t =
                        LinIneq::from_terms(&[(*mul_left_node, 1), (*mul_right_node, -1)], 0)
                            .ok_or_else(|| err("ovf"))?;
                    verify_lin_refute(admitted, Some(&le_t), prod_le).map_err(err)?;
                    verify_lin_refute(admitted, Some(&ge_t), prod_ge).map_err(err)?;
                    if *upper {
                        LinIneq::from_terms(&[(*left_node, 1), (*right_node, -1)], 0)
                    } else {
                        LinIneq::from_terms(&[(*right_node, 1), (*left_node, -1)], 0)
                    }
                }
            }
        }
    };
    ineq.ok_or_else(|| err("overflow building base linear inequality"))
}

pub(crate) fn assume_push(facts: &mut Vec<(Condition<usize>, bool)>, p: &Condition<usize>, yes: bool) {
    facts.push((p.clone(), yes));
    match p {
        Condition::And(a, b) if yes => {
            assume_push(facts, a, true);
            assume_push(facts, b, true);
        }
        Condition::Or(a, b) if !yes => {
            assume_push(facts, a, false);
            assume_push(facts, b, false);
        }
        Condition::Not(a) => assume_push(facts, a, !yes),
        _ => {}
    }
}

pub(crate) fn select_branch(t: &Term, guard: &Condition<usize>, yes: bool) -> Term {
    let sub = |x| Box::new(select_branch(x, guard, yes));
    match t {
        Term::If(p, x, y) if p.as_ref() == guard => {
            select_branch(if yes { x } else { y }, guard, yes)
        }
        Term::If(p, x, y) => Term::If(
            Box::new(select_cond_branch(p, guard, yes)),
            sub(x),
            sub(y),
        ),
        Term::Repeat(n, x, start)
            if matches!(guard, Condition::Compare(Compare::Gt, a, Term::Lit(0)) if a == n.as_ref()) =>
        {
            if yes {
                Term::Add(start.clone(), Term::Mul(n.clone(), x.clone()).into())
            } else {
                *start.clone()
            }
        }
        Term::Repeat(n, x, start) => Term::Repeat(sub(n), sub(x), sub(start)),
        Term::Neg(x) => Term::Neg(sub(x)),
        Term::BitNot(x) => Term::BitNot(sub(x)),
        Term::Shl(x, k) => Term::Shl(sub(x), *k),
        Term::Shr(x, k) => Term::Shr(sub(x), *k),
        Term::BitAnd(x, y) => Term::BitAnd(sub(x), sub(y)),
        Term::BitOr(x, y) => Term::BitOr(sub(x), sub(y)),
        Term::BitXor(x, y) => Term::BitXor(sub(x), sub(y)),
        Term::Add(x, y) => Term::Add(sub(x), sub(y)),
        Term::Sub(x, y) => Term::Sub(sub(x), sub(y)),
        Term::Mul(x, y) => Term::Mul(sub(x), sub(y)),
        Term::Lit(_) | Term::Arg(_) => t.clone(),
    }
}

pub(crate) fn select_cond_branch(
    c: &Condition<usize>,
    guard: &Condition<usize>,
    yes: bool,
) -> Condition<usize> {
    match c {
        Condition::Bool(b) => Condition::Bool(*b),
        Condition::Compare(op, a, b) => Condition::Compare(
            *op,
            select_branch(a, guard, yes),
            select_branch(b, guard, yes),
        ),
        Condition::Not(p) => Condition::Not(select_cond_branch(p, guard, yes).into()),
        Condition::And(a, b) => Condition::And(
            select_cond_branch(a, guard, yes).into(),
            select_cond_branch(b, guard, yes).into(),
        ),
        Condition::Or(a, b) => Condition::Or(
            select_cond_branch(a, guard, yes).into(),
            select_cond_branch(b, guard, yes).into(),
        ),
        Condition::Implies(a, b) => Condition::Implies(
            select_cond_branch(a, guard, yes).into(),
            select_cond_branch(b, guard, yes).into(),
        ),
    }
}

pub(crate) fn collect_erased_repeats_in_cond(
    cond: &Condition<usize>,
    guard: &Condition<usize>,
    domains: &[InputDomain],
    result_domain: Option<&InputDomain>,
    out: &mut Vec<((Carrier, i128, i128), Term)>,
) -> Result<(), ReplayError> {
    fn walk_term(
        t: &Term,
        guard: &Condition<usize>,
        domains: &[InputDomain],
        result_domain: Option<&InputDomain>,
        c_spec: (Carrier, i128, i128),
        out: &mut Vec<((Carrier, i128, i128), Term)>,
    ) -> Result<(), ReplayError> {
        match t {
            Term::Lit(_) | Term::Arg(_) => Ok(()),
            Term::Neg(x) | Term::BitNot(x) | Term::Shl(x, _) | Term::Shr(x, _) => {
                walk_term(x, guard, domains, result_domain, c_spec, out)
            }
            Term::Add(x, y)
            | Term::Sub(x, y)
            | Term::Mul(x, y)
            | Term::BitAnd(x, y)
            | Term::BitOr(x, y)
            | Term::BitXor(x, y) => {
                walk_term(x, guard, domains, result_domain, c_spec, out)?;
                walk_term(y, guard, domains, result_domain, c_spec, out)
            }
            Term::If(p, _, eb) if p.as_ref() == guard => {
                walk_term(eb, guard, domains, result_domain, c_spec, out)
            }
            Term::If(p, tb, eb) => {
                collect_erased_repeats_in_cond(p, guard, domains, result_domain, out)?;
                walk_term(tb, guard, domains, result_domain, c_spec, out)?;
                walk_term(eb, guard, domains, result_domain, c_spec, out)
            }
            Term::Repeat(n, x, s)
                if matches!(guard, Condition::Compare(Compare::Gt, a, Term::Lit(0)) if a == n.as_ref()) =>
            {
                walk_term(x, guard, domains, result_domain, c_spec, out)?;
                out.push((c_spec, select_branch(x, guard, false)));
                walk_term(s, guard, domains, result_domain, c_spec, out)
            }
            Term::Repeat(n, x, s) => {
                walk_term(n, guard, domains, result_domain, c_spec, out)?;
                walk_term(x, guard, domains, result_domain, c_spec, out)?;
                walk_term(s, guard, domains, result_domain, c_spec, out)
            }
        }
    }

    match cond {
        Condition::Bool(_) => Ok(()),
        Condition::Compare(_, lhs, rhs) => {
            let c_spec = common_carrier(domains, result_domain, &[lhs, rhs])
                .ok_or_else(|| err("incompatible or ambiguous carrier in comparison"))?;
            if c_spec.0.overflow == Overflow::Violate {
                walk_term(lhs, guard, domains, result_domain, c_spec, out)?;
                walk_term(rhs, guard, domains, result_domain, c_spec, out)?;
            }
            Ok(())
        }
        Condition::Not(p) => collect_erased_repeats_in_cond(p, guard, domains, result_domain, out),
        Condition::And(a, b) | Condition::Or(a, b) | Condition::Implies(a, b) => {
            collect_erased_repeats_in_cond(a, guard, domains, result_domain, out)?;
            collect_erased_repeats_in_cond(b, guard, domains, result_domain, out)
        }
    }
}

fn verify_erased_repeats(
    cond: &Condition<usize>,
    guard: &Condition<usize>,
    erased_defined: &[SignedProof],
    domains: &[InputDomain],
    result_domain: Option<&InputDomain>,
    facts: &[(Condition<usize>, bool)],
) -> Result<(), ReplayError> {
    let mut erased = Vec::new();
    collect_erased_repeats_in_cond(cond, guard, domains, result_domain, &mut erased)?;
    if erased_defined.len() != erased.len() {
        return Err(err("erased Repeat step definedness count mismatch"));
    }
    for ((c_spec, x_term), sp) in erased.iter().zip(erased_defined) {
        verify_signed_proof(
            SignedTarget::Defined {
                lhs: x_term,
                rhs: x_term,
                carrier: *c_spec,
            },
            sp,
            domains,
            result_domain,
            facts,
        )?;
    }
    Ok(())
}

fn verify_well_defined(
    wd: &WellDefined,
    cond: &Condition<usize>,
    domains: &[InputDomain],
    result_domain: Option<&InputDomain>,
    facts: &mut Vec<(Condition<usize>, bool)>,
) -> Result<(), ReplayError> {
    check_cond_bounds(cond, domains.len())?;
    match wd {
        WellDefined::Total => {
            if cond_is_total_wrapping_i64(cond, domains, result_domain) {
                Ok(())
            } else {
                Err(err(
                    "WellDefined::Total invalid for condition over non-wrapping carrier",
                ))
            }
        }
        WellDefined::Unreachable(deriv) => verify_derivation(
            deriv,
            &Condition::Bool(false),
            true,
            domains,
            result_domain,
            facts,
        ),
        WellDefined::Compare(sp) => {
            let Condition::Compare(_, lhs, rhs) = cond else {
                return Err(err("WellDefined::Compare requires Condition::Compare"));
            };
            let c_spec = common_carrier(domains, result_domain, &[lhs, rhs])
                .ok_or_else(|| err("incompatible or invalid carriers in WellDefined::Compare"))?;
            verify_signed_proof(
                SignedTarget::Defined {
                    lhs,
                    rhs,
                    carrier: c_spec,
                },
                sp,
                domains,
                result_domain,
                facts,
            )
        }
        WellDefined::Not(inner) => {
            let Condition::Not(p) = cond else {
                return Err(err("WellDefined::Not requires Condition::Not"));
            };
            verify_well_defined(inner, p, domains, result_domain, facts)
        }
        WellDefined::AlwaysShortCircuits(deriv) => match cond {
            Condition::And(a, _) | Condition::Implies(a, _) => {
                verify_derivation(deriv, a, false, domains, result_domain, facts)
            }
            Condition::Or(a, _) => verify_derivation(deriv, a, true, domains, result_domain, facts),
            _ => Err(err(
                "WellDefined::AlwaysShortCircuits requires And, Or or Implies",
            )),
        },
        WellDefined::ShortCircuit { left, right } => match cond {
            Condition::And(a, b) | Condition::Implies(a, b) => {
                verify_well_defined(left, a, domains, result_domain, facts)?;
                let saved = facts.len();
                assume_push(facts, a, true);
                let res = verify_well_defined(right, b, domains, result_domain, facts);
                facts.truncate(saved);
                res
            }
            Condition::Or(a, b) => {
                verify_well_defined(left, a, domains, result_domain, facts)?;
                let saved = facts.len();
                assume_push(facts, a, false);
                let res = verify_well_defined(right, b, domains, result_domain, facts);
                facts.truncate(saved);
                res
            }
            _ => Err(err(
                "WellDefined::ShortCircuit requires And, Or or Implies",
            )),
        },
        WellDefined::Branch {
            guard,
            guard_defined,
            erased_defined,
            when_true,
            when_false,
        } => {
            check_cond_bounds(guard, domains.len())?;
            verify_well_defined(guard_defined, guard, domains, result_domain, facts)?;

            let sub_true = select_cond_branch(cond, guard, true);
            let saved = facts.len();
            assume_push(facts, guard, true);
            verify_well_defined(when_true, &sub_true, domains, result_domain, facts)?;
            facts.truncate(saved);

            let sub_false = select_cond_branch(cond, guard, false);
            assume_push(facts, guard, false);
            let res = verify_erased_repeats(
                cond,
                guard,
                erased_defined,
                domains,
                result_domain,
                facts,
            )
            .and_then(|()| {
                verify_well_defined(when_false, &sub_false, domains, result_domain, facts)
            });
            facts.truncate(saved);
            res
        }
    }
}

fn verify_derivation(
    d: &Derivation,
    goal: &Condition<usize>,
    positive: bool,
    domains: &[InputDomain],
    result_domain: Option<&InputDomain>,
    facts: &mut Vec<(Condition<usize>, bool)>,
) -> Result<(), ReplayError> {
    match d {
        Derivation::BoolLiteral => match goal {
            Condition::Bool(b) if *b == positive => Ok(()),
            _ => Err(err("BoolLiteral derivation does not match goal")),
        },
        Derivation::ExactAssumption(idx) => {
            let Some((f, p)) = facts.get(*idx) else {
                return Err(err("out-of-scope ExactAssumption"));
            };
            if f == goal && *p == positive {
                Ok(())
            } else {
                Err(err("ExactAssumption mismatch"))
            }
        }
        Derivation::Not(inner) => {
            let Condition::Not(p) = goal else {
                return Err(err("Derivation::Not requires Condition::Not"));
            };
            verify_derivation(inner, p, !positive, domains, result_domain, facts)
        }
        Derivation::Both(l, r) => match (goal, positive) {
            (Condition::And(a, b), true) | (Condition::Or(a, b), false) => {
                verify_derivation(l, a, positive, domains, result_domain, facts)?;
                verify_derivation(r, b, positive, domains, result_domain, facts)
            }
            (Condition::Implies(a, b), false) => {
                verify_derivation(l, a, true, domains, result_domain, facts)?;
                verify_derivation(r, b, false, domains, result_domain, facts)
            }
            _ => Err(err("Derivation::Both invalid for goal polarity")),
        },
        Derivation::Either {
            left,
            left_defined,
            proof,
        } => match (goal, positive) {
            (Condition::Or(a, b), true) | (Condition::And(a, b), false) => {
                if *left {
                    if left_defined.is_some() {
                        return Err(err(
                            "Derivation::Either with left == true must not carry left_defined",
                        ));
                    }
                    verify_derivation(proof, a, positive, domains, result_domain, facts)
                } else {
                    let Some(wd) = left_defined else {
                        return Err(err(
                            "Derivation::Either with left == false requires left_defined",
                        ));
                    };
                    verify_well_defined(wd, a, domains, result_domain, facts)?;
                    verify_derivation(proof, b, positive, domains, result_domain, facts)
                }
            }
            _ => Err(err("Derivation::Either invalid for goal polarity")),
        },
        Derivation::VacuousImplies(refute_lhs) => {
            let (Condition::Implies(a, _), true) = (goal, positive) else {
                return Err(err("VacuousImplies requires positive Implies"));
            };
            verify_derivation(refute_lhs, a, false, domains, result_domain, facts)
        }
        Derivation::Implies {
            premise_defined,
            body,
        } => {
            let (Condition::Implies(a, b), true) = (goal, positive) else {
                return Err(err("Derivation::Implies requires positive Implies"));
            };
            verify_well_defined(premise_defined, a, domains, result_domain, facts)?;
            let saved = facts.len();
            assume_push(facts, a, true);
            let res = verify_derivation(body, b, true, domains, result_domain, facts);
            facts.truncate(saved);
            res
        }
        Derivation::ClassicalSplit {
            hypothesis,
            defined,
            when_true,
            when_false,
        } => {
            check_cond_bounds(hypothesis, domains.len())?;
            verify_well_defined(defined, hypothesis, domains, result_domain, facts)?;
            let saved = facts.len();
            assume_push(facts, hypothesis, true);
            verify_derivation(when_true, goal, positive, domains, result_domain, facts)?;
            facts.truncate(saved);

            assume_push(facts, hypothesis, false);
            let res = verify_derivation(when_false, goal, positive, domains, result_domain, facts);
            facts.truncate(saved);
            res
        }
        Derivation::CaseSplit {
            guard,
            guard_defined,
            erased_defined,
            when_true,
            when_false,
        } => {
            check_cond_bounds(guard, domains.len())?;
            verify_well_defined(guard_defined, guard, domains, result_domain, facts)?;
            let sub_true = select_cond_branch(goal, guard, true);
            let saved = facts.len();
            assume_push(facts, guard, true);
            verify_derivation(when_true, &sub_true, positive, domains, result_domain, facts)?;
            facts.truncate(saved);

            let sub_false = select_cond_branch(goal, guard, false);
            assume_push(facts, guard, false);
            let res = verify_erased_repeats(
                goal,
                guard,
                erased_defined,
                domains,
                result_domain,
                facts,
            )
            .and_then(|()| {
                verify_derivation(
                    when_false,
                    &sub_false,
                    positive,
                    domains,
                    result_domain,
                    facts,
                )
            });
            facts.truncate(saved);
            res
        }
        Derivation::DeadBranch {
            guard,
            live_polarity,
            erased_defined,
            dead_proof,
            live_proof,
        } => {
            check_cond_bounds(guard, domains.len())?;
            // To eliminate `!live_polarity`, we must prove `guard` holds with `live_polarity`!
            verify_derivation(
                dead_proof,
                guard,
                *live_polarity,
                domains,
                result_domain,
                facts,
            )?;
            let sub_live = select_cond_branch(goal, guard, *live_polarity);
            let saved = facts.len();
            assume_push(facts, guard, *live_polarity);
            let check_erased = if *live_polarity {
                if !erased_defined.is_empty() {
                    Err(err("DeadBranch with live_polarity == true cannot erase Repeat steps"))
                } else {
                    Ok(())
                }
            } else {
                verify_erased_repeats(goal, guard, erased_defined, domains, result_domain, facts)
            };
            let res = check_erased.and_then(|()| {
                verify_derivation(live_proof, &sub_live, positive, domains, result_domain, facts)
            });
            facts.truncate(saved);
            res
        }
        Derivation::RingEq(cert) => {
            let Condition::Compare(op, a, b) = goal else {
                return Err(err("RingEq requires Condition::Compare"));
            };
            let eff = if positive { *op } else { op.negate() };
            if !eff.holds(0, 0) {
                return Err(err("RingEq cannot discharge strict inequality or disequality"));
            }
            verify_ring_cert(a, b, 0, cert, domains, result_domain, facts)
        }
        Derivation::RingNeConst { cert, constant } => {
            if *constant == 0 {
                return Err(err("RingNeConst requires nonzero constant"));
            }
            let Condition::Compare(op, a, b) = goal else {
                return Err(err("RingNeConst requires Condition::Compare"));
            };
            let eff = if positive { *op } else { op.negate() };
            if eff != Compare::Ne {
                return Err(err("RingNeConst requires effective Compare::Ne"));
            }
            verify_ring_cert(a, b, *constant, cert, domains, result_domain, facts)
        }
        Derivation::RingContradiction {
            hypothesis,
            cert,
            constant,
        } => {
            if *constant == 0 {
                return Err(err("RingContradiction requires nonzero constant"));
            }
            let (cond, pos) = facts
                .get(*hypothesis)
                .ok_or_else(|| err("out-of-scope RingContradiction hypothesis"))?;
            let Condition::Compare(cop, u, v) = cond else {
                return Err(err("RingContradiction hypothesis is not a comparison"));
            };
            if (if *pos { *cop } else { cop.negate() }) != Compare::Eq {
                return Err(err("RingContradiction hypothesis is not an equality"));
            }
            verify_ring_cert(u, v, *constant, cert, domains, result_domain, facts)
        }
        Derivation::Signed(sp) => {
            let expected = match goal {
                Condition::Compare(op, a, b) => {
                    let eff = if positive { *op } else { op.negate() };
                    Some((eff, a, b))
                }
                _ => None,
            };
            verify_signed_proof(
                SignedTarget::Proposition(expected),
                sp,
                domains,
                result_domain,
                facts,
            )
        }
    }
}

/// Independently verify a complete `Proof` certificate from scratch.
pub fn replay(proof: &Proof) -> Result<(), ReplayError> {
    if let Some(rd) = &proof.result_domain {
        for dom in &proof.domains {
            if dom.carrier != rd.carrier {
                return Err(ReplayError::Domain(DomainError::IncompatibleCarrier {
                    left: rd.carrier,
                    right: dom.carrier,
                }));
            }
        }
    }
    for dom in proof.domains.iter().chain(&proof.result_domain) {
        let (cmin, cmax) = dom.carrier_bounds().map_err(ReplayError::Domain)?;
        if let Some((lo, hi)) = dom.range {
            if lo >= hi || lo < cmin || hi - 1 > cmax {
                return Err(ReplayError::Domain(DomainError::InvalidRange {
                    name: format!("{:?}", dom.meaning),
                    lo,
                    hi,
                }));
            }
        }
    }
    check_cond_bounds(&proof.goal, proof.domains.len())?;
    let mut facts = Vec::new();
    verify_derivation(
        &proof.root,
        &proof.goal,
        true,
        &proof.domains,
        proof.result_domain.as_ref(),
        &mut facts,
    )
}
