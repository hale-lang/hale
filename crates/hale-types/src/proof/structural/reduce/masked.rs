//! Make a shared bit projection explicit in independently masked terms.
//! A successful result carries the equality back to every original test.
use super::*;

// A private recursive comparison can be false on an arbitrary
// register but true on every call from these wrappers. Quantify the
// invariant as a masked parameter. Every recursive step must still
// match that parameter, and replay specializes it to the actual seed.
pub(super) fn hypothesis(
    ir: &Program,
    reset: &spine::Remainder<'_>,
    target: usize,
    spec: usize,
    args: &[Value],
) -> Option<Lemma> {
    if target != reset.worker || args != reset.start {
        return None;
    }
    let f = &ir.functions[target];
    let g = &ir.functions[spec];
    let [Sort::Data(_), ..] = f.inputs.as_slice() else {
        return None;
    };
    if f.inputs != g.inputs || f.result != g.result {
        return None;
    }
    let k = reset.register;
    let Lit(seed) = args[k] else { return None };
    // A numeric upper bound is only a proposed mask. Check the
    // specialization bit for bit, including sparse masks.
    let mask = reset.upper;
    if seed & mask != seed {
        return None;
    }
    let mut slots = (0..args.len()).map(Slot).collect::<Vec<_>>();
    slots[k] = Binary(Op::BitAnd, Slot(k).into(), Lit(mask).into());
    Some(Lemma {
        left: Apply(target, slots.clone()),
        right: Apply(spec, slots),
        params: f
            .inputs
            .iter()
            .copied()
            .enumerate()
            .skip(1)
            .map(|(j, t)| (t, Slot(j)))
            .collect(),
        guarded: vec![],
        bits: vec![],
    })
}

pub(super) fn restricted(
    ir: &Program,
    reset: &spine::Remainder<'_>,
    target: usize,
    spec: usize,
    args: &[Value],
    fuel: &mut usize,
) -> Option<Lemma> {
    let mut lemma = hypothesis(ir, reset, target, spec, args)?;
    let Sort::Data(family) = ir.functions[target].inputs[0] else {
        return None;
    };
    induct_using(ir, family, &mut lemma, fuel, true, |_, _, _| Ok(None))
        .ok()?
        .then_some(lemma)
}

pub(super) fn initialized(ir: &Program, target: usize, spec: usize) -> Option<Derivation> {
    let reset = spine::remainder(ir, target)?;
    let mut fuel = NORMALIZATION;
    let normal = normal(ir, target, spec, &mut fuel).ok()?;
    let (Apply(a, args), Apply(b, other)) = (normal.left, normal.right) else {
        return None;
    };
    if args != other || args.first() != Some(&Slot(0)) {
        return None;
    }
    let mut lemma = restricted(ir, &reset, a, b, &args, &mut fuel)?;
    for ((_, argument), value) in lemma.params.iter_mut().zip(args.into_iter().skip(1)) {
        *argument = value;
    }
    Some(Derivation::Direct(lemma))
}

/// A router can branch on several disjoint fields without ever writing
/// their union. Candidate windows must still pass all bit equalities,
/// including every use of the same word in the selected arguments.
pub(super) fn windows(left: &Value, right: &Value, fuel: &mut usize) -> Option<Vec<Value>> {
    use crate::proof::bits::{CANDIDATES, VALUES};
    let mut masks = std::collections::BTreeMap::new();
    let mut pending = vec![left, right];
    while let Some(v) = pending.pop() {
        spend(fuel, 1).ok()?;
        match v {
            Binary(op, a, b) => {
                if let (Op::BitAnd, Lit(bits)) = (op, b.as_ref()) {
                    let field = match a.as_ref() {
                        Slot(i) => Some((*i, 0)),
                        Binary(Op::Shr, source, shift) => match (&**source, &**shift) {
                            (Slot(i), Lit(k @ 0..=63)) => Some((*i, *k)),
                            _ => None,
                        },
                        _ => None,
                    };
                    if let Some((i, k)) = field {
                        *masks.entry(i).or_insert(0u64) |= (*bits as u64) << k;
                    }
                }
                pending.extend([a.as_ref(), b.as_ref()]);
            }
            Branch(_, test, a, b) => {
                pending.extend(test.iter());
                pending.extend([a.as_ref(), b.as_ref()]);
            }
            Apply(_, xs) | Construct(_, _, xs) => pending.extend(xs),
            Slot(_) | Lit(_) => {}
        }
    }
    Some(
        masks
            .into_iter()
            .filter(|(_, m)| *m > 0 && *m < VALUES as u64)
            .take(CANDIDATES)
            .map(|(i, m)| {
                // Cover every bit up to the highest read. Using a sparse
                // mask as the window could erase a test of that same mask
                // while enumerating values with impossible intervening bits.
                let low = u64::MAX >> m.leading_zeros();
                Binary(Op::BitAnd, Slot(i).into(), Lit(low as i64).into())
            })
            .collect(),
    )
}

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
    project_fields(term, mask, adjustments, fuel, false)
}

pub(super) fn project_fields(
    term: &Value,
    mask: &Value,
    adjustments: &mut Vec<BitLaw>,
    fuel: &mut usize,
    shifts: bool,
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
            Binary(Op::BitAnd, input, bits)
                if matches!(**bits, Lit(_))
                    && (input == source
                        || shifts
                            && matches!(&**input,
                        Binary(Op::Shr, x, k) if x == source && matches!(**k, Lit(0..=63)))) =>
            {
                let projected = if input == source {
                    spend(fuel, cost + 2).ok()?;
                    mask.clone()
                } else {
                    let Binary(Op::Shr, _, k) = input.as_ref() else {
                        return None;
                    };
                    spend(fuel, cost + 4).ok()?;
                    Binary(Op::Shr, mask.clone().into(), k.clone())
                };
                let replacement = Binary(Op::BitAnd, projected.into(), bits.clone());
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
    fn sparse_reads_need_a_checked_projection_for_the_shifted_operand() {
        let read = mask(Binary(Op::Shr, Slot(1).into(), Lit(3).into()), 1);
        let low = mask(Slot(1), 1);
        let mut fuel = 2048;
        let full = mask(Slot(1), 15);
        assert_eq!(windows(&read, &low, &mut fuel), Some(vec![full.clone()]));
        let mut laws = vec![];
        assert!(project_fields(&read, &mask(Slot(1), 7), &mut laws, &mut fuel, true).is_none());
        assert!(laws.is_empty());
        assert_eq!(
            project_fields(&read, &full, &mut laws, &mut fuel, true),
            Some(mask(Binary(Op::Shr, full.into(), Lit(3).into()), 1))
        );
        assert_eq!(laws.len(), 1);
        let high = mask(Binary(Op::Shr, Slot(1).into(), Lit(63).into()), 1);
        assert!(windows(&read, &high, &mut fuel).unwrap().is_empty());
        assert!(windows(&read, &low, &mut 0).is_none());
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
