//! Use checked denomination and operation rows to admit an existing
//! word obligation. Equal layouts alone never enable substitution.
use super::{decide, execute::Evaluator, Evidence, Refusal};
use hale_model::{
    proof::{meaning::*, Body, Condition, Facts, Formula, Measured, MeasuredBody, Word},
    EntityRef, FunctionId,
};
use hale_syntax::ast::{BinOp, Expr, FnDecl, Stmt, UnaryOp};
use num_bigint::BigUint;
use Refusal::{Invalid, Missing};

fn quantity<'a>(types: &'a Meanings, slot: &Slot) -> Option<&'a Scalar> {
    let domain = types.arithmetic(slot)?;
    let scalar = domain.scalar?;
    let scale = scalar.scale.as_ref()?;
    if domain.carrier != Carrier::INT
        || scalar.kind != Kind::Quantity
        || scalar.frame.is_some()
        || scalar.origin.is_some()
        || scalar.dimension.is_none()
        || scalar.unit.is_none()
        || scale.numerator.parse::<BigUint>().ok()? == BigUint::default()
        || scale.denominator.parse::<BigUint>().ok()? == BigUint::default()
    {
        return None;
    }
    Some(scalar)
}

// Only actual resolved word operations whose result is in the same
// denomination. An implicit conversion or intermediate in another
// dimension needs its own transport rule, even at identical width.
fn additive(types: &Meanings, id: FunctionId, ty: &Meaning, e: &Expr, depth: u8) -> bool {
    let Some(next) = depth.checked_sub(1) else {
        return false;
    };
    let span = e.span();
    if types.expression(id, span.start.0, span.end.0) != Some(ty) {
        return false;
    }
    match e {
        Expr::Ident(_) => true,
        Expr::Unary {
            op: UnaryOp::Neg,
            operand,
            ..
        } => additive(types, id, ty, operand, next),
        Expr::Binary {
            op: BinOp::Add | BinOp::Sub,
            left,
            right,
            ..
        } => additive(types, id, ty, left, next) && additive(types, id, ty, right, next),
        _ => false,
    }
}

fn operation(
    types: &Meanings,
    id: FunctionId,
    sig: &Signature,
    f: &FnDecl,
    evaluator: &mut Evaluator<'_>,
) -> Option<Measured> {
    if f.ffi.is_some()
        || f.rpc.is_some()
        || !f.generics.is_empty()
        || !f.decorators.is_empty()
        || f.fallible.is_some()
        || sig.error.is_some()
        || sig.params.is_empty()
        || !sig
            .params
            .iter()
            .map(|p| &p.name)
            .eq(f.params.iter().map(|p| &p.name.name))
        || f.params.iter().any(|p| p.default.is_some())
    {
        return None;
    }
    quantity(types, &sig.result)?;
    let e = match (&f.body.stmts[..], f.body.tail.as_deref()) {
        ([Stmt::Return(Some(e), _)], None) | ([], Some(e)) => e,
        _ => return None,
    };
    let rows = types
        .conversions
        .get(&id)
        .map(Vec::as_slice)
        .unwrap_or_default();
    if sig.params.iter().all(|p| p.ty == sig.result.ty)
        && rows.iter().all(|op| {
            op.site == Site::Operator
                && op.from == sig.result.ty
                && op.to == sig.result.ty
                && op.path.is_empty()
                && op.policy.is_none()
                && op.kind == ConversionKind::Total
                && op.scale.is_none()
                && op.offset == 0
                && op.count.is_none()
                && op.split.is_none()
        })
        && additive(types, id, &sig.result.ty, e, 128)
    {
        let scope = sig
            .params
            .iter()
            .enumerate()
            .map(|(i, p)| (p.name.clone(), Word::Arg(i)))
            .collect();
        return evaluator.expression(e, &scope).ok().map(Measured::Additive);
    }
    let [input] = sig.params.as_slice() else {
        return None;
    };
    quantity(types, input)?;

    let call = match e {
        Expr::Or { inner, .. } => &**inner,
        _ => e,
    };
    let Expr::Call {
        callee,
        args,
        id: site,
        ..
    } = call
    else {
        return None;
    };
    let pos = rows.iter().position(|c| c.site == Site::Cast(site.0))?;
    let c = &rows[pos];
    let span = (call.span().start.0, call.span().end.0);
    if (c.start, c.end) != span
        || !c.path.is_empty()
        || c.from != input.ty
        || c.kind != ConversionKind::Narrowing
        || c.count.is_some()
        || c.split.is_some()
        || c.printed.is_some()
        || c.range.is_some()
        || c.offset != 0
    {
        return None;
    }
    let value = match (&**callee, &args[..]) {
        (Expr::Field { receiver, name, .. }, [Expr::Ident(_) | Expr::Path(_)])
            if name.name == "in" =>
        {
            &**receiver
        }
        (Expr::Ident(_) | Expr::Path(_), [v]) => v,
        _ => return None,
    };
    if !matches!(value, Expr::Ident(x) if x.name == input.name) {
        return None;
    }
    // A synthesized denomination can be widened to the declared
    // result. Require the actual checked, count-preserving coercion.
    if c.to == sig.result.ty {
        if rows.len() != 1 {
            return None;
        }
    } else {
        if rows.len() != 2 {
            return None;
        }
        let a = &rows[1 - pos];
        let intermediate = types.scalar(&c.to)?;
        let target = types.scalar(&sig.result.ty)?;
        if a.site != Site::Value
            || !a.path.is_empty()
            || (a.start, a.end) != (e.span().start.0, e.span().end.0)
            || a.kind != ConversionKind::Widening
            || a.from != c.to
            || a.to != sig.result.ty
            || a.policy.is_some()
            || a.offset != 0
            || a.range.is_some()
            || a.count.is_some()
            || a.split.is_some()
            || !matches!(&a.scale,Some(r) if r.numerator == "1" && r.denominator == "1")
            || intermediate.carrier != Carrier::INT
            || intermediate.kind != Kind::Quantity
            || intermediate.dimension != target.dimension
            || intermediate.scale != target.scale
            || intermediate.origin != target.origin
        {
            return None;
        }
    }
    Some(Measured::Conversion { site: pos })
}

pub(super) fn project(facts: &mut Facts, evaluator: &mut Evaluator<'_>) {
    let types = &facts.meanings;
    for (&id, sig) in &types.functions {
        let Some(&f) = evaluator.functions.get(sig.name.as_str()) else {
            continue;
        };
        if let Some(op) = operation(types, id, sig, f, evaluator) {
            // Capture dependencies only for successfully admitted bodies.
            // Neighboring unsupported operations do not contribute premises.
            let conversions = types.conversions.get(&id).cloned().unwrap_or_default();
            let expressions: Vec<_> = types
                .expressions
                .range((id, 0, 0)..=(id, u32::MAX, u32::MAX))
                .filter(|(_, ty)| !matches!(ty, Meaning::Unknown))
                .map(|((_, a, b), ty)| (*a, *b, ty.clone()))
                .collect();
            let domains = sig
                .params
                .iter()
                .map(|p| &p.ty)
                .chain([&sig.result.ty])
                .chain(conversions.iter().flat_map(|c| [&c.from, &c.to]))
                .filter_map(|ty| {
                    let Meaning::Scalar(name) = ty else {
                        return None;
                    };
                    Some((name.clone(), types.scalar(ty)?.clone()))
                })
                .collect();
            facts.measured.insert(
                id,
                MeasuredBody {
                    operation: op,
                    signature: sig.clone(),
                    expressions,
                    conversions,
                    domains,
                },
            );
        }
    }
}

fn valid_contract(spec: &Formula) -> bool {
    // Unannotated outer binders denote Int. A zero is the additive
    // identity in every unit. Do not coerce other raw counts.
    fn quantity<V>(word: &Word<V>) -> bool {
        match word {
            Word::Arg(_) | Word::Lit(0) => true,
            Word::Neg(x) => quantity(x),
            Word::Add(a, b) | Word::Sub(a, b) => quantity(a) && quantity(b),
            _ => false,
        }
    }
    fn valid<V>(c: &Condition<V>) -> bool {
        match c {
            Condition::Bool(_) => true,
            Condition::Compare(_, x, y) => quantity(x) && quantity(y),
            Condition::Not(p) => valid(p),
            Condition::And(p, q) | Condition::Or(p, q) | Condition::Implies(p, q) => {
                valid(p) && valid(q)
            }
        }
    }
    spec.binders.is_empty() && valid(&spec.body)
}

pub(super) fn contract<'a>(
    facts: &'a Facts,
    id: FunctionId,
    name: &str,
    body: &Body,
    spec: &Formula,
) -> Result<Evidence<'a>, Refusal> {
    let types = &facts.meanings;
    let sig = types
        .functions
        .get(&id)
        .ok_or_else(|| Missing("missing checked quantity signature".into()))?;
    let domain = quantity(types, &sig.result)
        .ok_or_else(|| Missing("unsupported additive domain".into()))?;
    if !sig.params.iter().map(|p| &p.name).eq(&body.inputs)
        || sig.params.iter().any(|p| p.ty != sig.result.ty)
    {
        return Err(Missing("inconsistent additive parameter domains".into()));
    }
    let Some(Measured::Additive(term)) = facts.measured.get(&id).and_then(|m| m.checked(types, id))
    else {
        return Err(Missing(
            "quantity contract requires an additive body in one denomination".into(),
        ));
    };
    if !valid_contract(spec) {
        return Err(Missing(
            "quantity contract needs same-unit comparisons and additive operations".into(),
        ));
    }
    match decide::projected(name, body, term, spec, false)? {
        Evidence::Universal { goal, inputs, interval: None } => Ok(Evidence::Measured {
            domain,
            goal,
            inputs,
        }),
        _ => Err(Missing(
            "a typed lifting of this word certificate is unavailable".into(),
        )),
    }
}

fn denominator(types: &Meanings, id: FunctionId, site: usize) -> Option<(u64, Rounding)> {
    let row = types.conversions.get(&id)?.get(site)?;
    let Policy::Round { policy, .. } = row.policy? else {
        return None;
    };
    let ratio = row.scale.as_ref()?;
    let d: u64 = ratio.denominator.parse().ok()?;
    if ratio.numerator != "1" || d < 2 || d > i64::MAX as u64 || row.offset != 0 {
        return None;
    }
    Some((d, policy))
}

pub(super) fn conversion<'a>(
    facts: &'a Facts,
    reference: FunctionId,
    members: &[EntityRef],
) -> Result<Evidence<'a>, Refusal> {
    let types = &facts.meanings;
    let unsupported =
        || Missing("need one signed half-even conversion with zero offset and factor 1/d".into());
    let sig = types.functions.get(&reference).ok_or_else(unsupported)?;
    let [input] = sig.params.as_slice() else {
        return Err(unsupported());
    };
    let source = quantity(types, input).ok_or_else(unsupported)?;
    let target = quantity(types, &sig.result).ok_or_else(unsupported)?;
    let Some(Measured::Conversion { site }) = facts
        .measured
        .get(&reference)
        .and_then(|m| m.checked(types, reference))
    else {
        return Err(unsupported());
    };
    let (d, policy) = denominator(types, reference, *site).ok_or_else(unsupported)?;
    let mut implementations = Vec::new();
    for &member in members {
        let EntityRef::Function(id) = member else {
            return Err(unsupported());
        };
        let member_sig = types.functions.get(&id).ok_or_else(unsupported)?;
        if !matches!(&member_sig.params[..], [arg] if arg.ty == input.ty)
            || member_sig.result.ty != sig.result.ty
        {
            return Err(Invalid(
                "reference and implementation have different quantity domains".into(),
            ));
        }
        let Some(Measured::Conversion { site }) =
            facts.measured.get(&id).and_then(|m| m.checked(types, id))
        else {
            return Err(unsupported());
        };
        let (factor, method) = denominator(types, id, *site).ok_or_else(unsupported)?;
        if factor != d {
            return Err(unsupported());
        }
        if matches!(
            (policy, method),
            (Rounding::HalfEven, Rounding::Trunc) | (Rounding::Trunc, Rounding::HalfEven)
        ) {
            // A positive word with quotient zero and remainder strictly
            // above half, or the tie 3/2 whose odd quotient rounds up.
            let witness = if d == 2 { 3 } else { d - 1 };
            let lower = witness / d;
            return Err(Refusal::Violated(format!(
                "{} and {} disagree at {witness} counts: trunc gives {lower}, half_even gives {}",
                member_sig.name,
                sig.name,
                lower + 1
            )));
        }
        if policy != Rounding::HalfEven || method != policy {
            return Err(unsupported());
        }
        implementations.push(id);
    }
    let scale = |unit: &Scalar| -> Option<(BigUint, BigUint)> {
        let r = unit.scale.as_ref()?;
        Some((r.numerator.parse().ok()?, r.denominator.parse().ok()?))
    };
    let (sn, sd) = scale(source).ok_or_else(unsupported)?;
    let (tn, td) = scale(target).ok_or_else(unsupported)?;
    if implementations.is_empty() || target.dimension != source.dimension || tn * sd != sn * td * d
    {
        return Err(unsupported());
    }
    Ok(Evidence::Conversion {
        source,
        target,
        d,
        reference,
        implementations,
    })
}
