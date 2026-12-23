//! Make a shared bit projection explicit in independently masked terms.
//! A successful result carries the equality back to every original test.
use super::*;

/// Replace narrower observations of the same source by observations of
/// `mask`. Existing uses of `mask` are kept intact. The caller must still
/// check its actual goal on the projected expression before using these
/// adjustments. Every adjustment is oriented from projected to original.
pub(super) fn project(
    term: &Value,
    mask: &Value,
    adjustments: &mut Vec<BitLaw>,
    fuel: &mut usize,
) -> Option<Value> {
    let Binary(Op::BitAnd, source, width) = mask else {
        return None;
    };
    if !matches!(**width, Lit(_)) {
        return None;
    }
    let cost = size(mask);
    spend(fuel, cost + size(term)).ok()?;
    let mut projected = term.clone();
    let mut pending = vec![&mut projected];
    let mut checks = vec![];
    while let Some(value) = pending.pop() {
        if value == mask {
            continue;
        }
        match value {
            Binary(Op::BitAnd, input, bits) if input == source && matches!(**bits, Lit(_)) => {
                spend(fuel, cost + 2).ok()?;
                let replacement = Binary(Op::BitAnd, mask.clone().into(), bits.clone());
                if !bit_law(&replacement, value, false, &mut checks) {
                    return None;
                }
                *value = replacement;
            }
            Binary(_, a, b) => {
                pending.push(a);
                pending.push(b);
            }
            Branch(_, tests, a, b) => {
                pending.extend(tests.iter_mut());
                pending.push(a);
                pending.push(b);
            }
            Apply(_, fields) | Construct(_, _, fields) => pending.extend(fields.iter_mut()),
            Slot(_) | Lit(_) => {}
        }
    }
    checks.retain(|law| !adjustments.contains(law));
    if checks.len() + adjustments.len() > 32 {
        return None;
    }
    adjustments.extend(checks);
    Some(projected)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mask(x: Value, n: i64) -> Value {
        Binary(Op::BitAnd, x.into(), Lit(n).into())
    }

    #[test]
    fn retain_arguments_and_require_checked_submasks() {
        let build = |x: Value| {
            Apply(
                3,
                vec![Branch(
                    Compare::Eq,
                    Box::new([mask(x.clone(), 143), Lit(0)]),
                    Construct(2, 0, vec![mask(x, 15), mask(Slot(1), 15)]).into(),
                    mask(Slot(0), 255).into(),
                )],
            )
        };
        let whole = mask(Slot(0), 255);
        let original = build(Slot(0));
        let mut adjustments = vec![];
        let mut fuel = 8192;
        let actual = project(&original, &whole, &mut adjustments, &mut fuel).unwrap();
        assert_eq!(actual, build(whole.clone()));
        assert_eq!(adjustments.len(), 2);
        assert!(8192 - fuel >= size(&original) + 2 * size(&whole));
        // Dropping bit seven changes the condition. No partial rule
        // may survive failure, even if another field was admissible.
        let mut failed = vec![];
        assert!(project(&original, &mask(Slot(0), 15), &mut failed, &mut fuel).is_none());
        assert!(failed.is_empty());
        let mut short = size(&original) + size(&whole);
        assert!(project(&original, &whole, &mut failed, &mut short).is_none());
        assert!(failed.is_empty());
    }
}
