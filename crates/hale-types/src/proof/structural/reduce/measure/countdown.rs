//! Paths through an ordinary recursive reader that consumes exactly
//! one constructor when the residual count is nonzero.
use super::*;

// Only the prefix changes. Each constructor must select precisely the
// recursive call on its tail, preserve all parameters and decrement by one.
// A non-matching payload must not be silently replaced with the request.
pub(super) fn advance(
    ir: &Program,
    observer: usize,
    family: usize,
    tag: usize,
    fields: &[Value],
    query: &[Value],
    fuel: &mut usize,
) -> Option<usize> {
    let slots = &ir.families[family].variants[tag].1;
    let tail = slots.iter().position(|t| *t == Sort::Data(family))?;
    if fields
        .iter()
        .enumerate()
        .any(|(i, x)| i != tail && !plain(x))
    {
        return None;
    }
    let Equations::Cases(rows) = ir.functions[observer].equations.as_ref().ok()? else {
        return None;
    };
    let Branch(op, test, yes, no) = &rows[tag] else {
        return None;
    };
    if !matches!(**test, [Slot(1), Lit(0)] | [Lit(0), Slot(1)]) {
        return None;
    }
    let body = match op {
        Compare::Eq => no,
        Compare::Ne => yes,
        _ => return None,
    };
    // A fresh variable distinct from every builder parameter.
    let n = Slot(usize::MAX);
    let mut args = vec![Construct(family, tag, fields.to_vec()), n.clone()];
    args.extend_from_slice(query);
    args.extend_from_slice(fields);
    let mut next = vec![
        fields[tail].clone(),
        Binary(Op::Sub, n.into(), Lit(1).into()),
    ];
    next.extend_from_slice(query);
    (bind(body, &args, fuel).ok()? == Apply(observer, next)).then_some(tail)
}

// Discharge the zero residual against the actual reference for every
// possible original constructor. The suffix may itself be nonempty.
pub(super) fn stops(
    ir: &Program,
    observer: usize,
    family: usize,
    query: &[Value],
    arity: usize,
    expected: &Value,
    fuel: &mut usize,
) -> Option<()> {
    let Equations::Cases(rows) = ir.functions[observer].equations.as_ref().ok()? else {
        return None;
    };
    for (tag, (_, fields)) in ir.families[family].variants.iter().enumerate() {
        let vals = (arity..arity + fields.len()).map(Slot).collect::<Vec<_>>();
        let input = Construct(family, tag, vals.clone());
        let mut args = vec![input.clone(), Lit(0)];
        args.extend_from_slice(query);
        args.extend(vals);
        let mut original = vec![input];
        original.extend((1..arity).map(Slot));
        if bind(&rows[tag], &args, fuel).ok()? != bind(expected, &original, fuel).ok()? {
            return None;
        }
    }
    Some(())
}

// Never justify a natural count by the wrapping sum of two machine
// words. Every summand here originated in a unit step or a choice.
pub(super) fn bound(delta: &Value) -> Option<u64> {
    match delta {
        Lit(n) => Some(*n as u64),
        Branch(_, _, a, b) => Some(bound(a)?.max(bound(b)?)),
        Binary(Op::Add, a, b) => bound(a)?.checked_add(bound(b)?),
        _ => None,
    }
}

pub(super) fn combine(previous: Value, extra: Value) -> Option<Value> {
    // Check before folding adjacent literals into a word.
    bound(&previous)?.checked_add(bound(&extra)?)?;
    Some(plus(previous, extra))
}

// A count may be computed from independent projections of the same
// input. Factor the requested projection through each of them, but
// only if bit routing proves this leaves every decision unchanged.
// The resulting shared expression can use ordinary window discovery.
pub(super) fn factor(
    actual: &Value,
    expected: &Value,
    laws: &mut Vec<BitLaw>,
    fuel: &mut usize,
) -> Option<(Value, Value)> {
    let Binary(Op::BitAnd, _, bits) = expected else {
        return None;
    };
    let mut adjustments = vec![];
    let left = masked::project(actual, expected, &mut adjustments, fuel)?;
    if adjustments.is_empty() {
        return None;
    }
    // A sparse mask's unsigned interval contains values outside its
    // image. Reapply the mask on the reference side and explicitly
    // certify this idempotence before checking the interval.
    spend(fuel, size(expected) + 2).ok()?;
    let right = Binary(Op::BitAnd, expected.clone().into(), bits.clone());
    if !bit_law(&right, expected, false, &mut adjustments)
        || adjustments.len() >= 32
        || !bit_law(&left, &right, false, laws)
    {
        return None;
    }
    laws.extend(adjustments);
    Some((left, right))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reject_count_wrap_before_constant_folding_or_branch_selection() {
        let maximal = Lit(-1);
        assert_eq!(bound(&maximal), Some(u64::MAX));
        assert!(combine(maximal.clone(), Lit(1)).is_none());
        let choice = Branch(
            Compare::Eq,
            Box::new([Slot(1), Lit(0)]),
            Lit(2).into(),
            maximal.into(),
        );
        assert_eq!(bound(&choice), Some(u64::MAX));
        assert!(combine(choice, Lit(1)).is_none());
        let signed = combine(Lit(i64::MAX), Lit(1)).unwrap();
        assert_eq!(bound(&signed), Some(1u64 << 63));
    }
}
