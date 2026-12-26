//! Recover bitwise observations from sums of separately masked fields.
//! Keep the original grouping of word operations for kernel replay.
use super::*;
use std::collections::BTreeMap;

fn bin(op: Op, x: Value, y: Value) -> Value {
    Binary(op, x.into(), y.into())
}

// The expression and local output mask follow the original operations.
// Only the map of input bits uses the total enclosing shift. Even bits
// lost in a later shift must be disjoint at the addition that uses them.
fn layout(
    v: &Value,
    nested: bool,
    shift: u32,
    masks: &mut BTreeMap<(usize, i64), u64>,
) -> Option<(Value, u64)> {
    if let Binary(Op::Add, a, b) = v {
        let (x, first) = layout(a, nested, shift, masks)?;
        let (y, second) = layout(b, nested, shift, masks)?;
        if first & second != 0 {
            return None;
        }
        return Some((bin(Op::BitOr, x, y), first | second));
    }
    if let Binary(Op::Mul, x, y) = v {
        if !nested && !matches!(&**x, Binary(Op::BitAnd, ..)) {
            return None;
        }
        // Keep the original multiplication in Packing::sum. Only the
        // disjointness and bit-routing calculation uses this orientation.
        let (x, n) = match (&**x, &**y) {
            (x, Lit(n)) => (x, *n),
            (Lit(n), x) if nested => (x, *n),
            _ => return None,
        };
        if !(n as u64).is_power_of_two() || shift + n.trailing_zeros() >= 64 {
            return None;
        }
        let k = n.trailing_zeros();
        let (bits, used) = layout(x, nested, shift + k, masks)?;
        return Some((bin(Op::Shl, bits, Lit(i64::from(k))), used << k));
    }
    if nested && v == &Lit(0) {
        return Some((Lit(0), 0));
    }
    let Binary(Op::BitAnd, x, m) = v else {
        return None;
    };
    let Lit(mask) = **m else { return None };
    let (slot, start) = match &**x {
        Slot(i) => (*i, 0),
        Binary(Op::Shr, a, b) => {
            let (Slot(i), Lit(k @ 0..=63)) = (&**a, &**b) else {
                return None;
            };
            (*i, *k)
        }
        _ => return None,
    };
    if (mask as u64) << shift == 0 {
        return None;
    }
    *masks.entry((slot, i64::from(shift) - start)).or_default() |= (mask as u64) << start;
    Some((v.clone(), mask as u64))
}

fn pack(v: &Value, nested: bool, first: usize) -> Option<(Value, Packing)> {
    let mut masks = BTreeMap::new();
    let (joined, _) = layout(v, nested, 0, &mut masks)?;
    if !masks.keys().any(|&(slot, _)| slot >= first) {
        return None;
    }
    let compact = masks
        .into_iter()
        .map(|((id, delta), mask)| {
            // Widen only over discarded low positions, so the same low
            // mask can be used by the field and its proper prefixes.
            let mask = if nested && delta < 0 {
                mask | ((1u64 << -delta) - 1)
            } else {
                mask
            };
            let t = bin(Op::BitAnd, Slot(id), Lit(mask as i64));
            if delta == 0 {
                t
            } else {
                bin(
                    if delta < 0 { Op::Shr } else { Op::Shl },
                    t,
                    Lit(delta.abs()),
                )
            }
        })
        .reduce(|x, y| bin(Op::BitOr, x, y))?;
    if size(&compact) >= size(v) {
        return None;
    }
    let mut slots = vec![];
    let sum = word(v, &mut slots)?;
    let left = word(&joined, &mut slots)?;
    let right = word(&compact, &mut slots)?;
    if !crate::proof::bits::agrees(&left, &right) {
        return None;
    }
    Some((
        compact,
        Packing {
            sum,
            bits: BitLaw {
                left,
                right,
                inputs: slots.len(),
                different_at: None,
            },
        },
    ))
}

pub(super) fn project(v: &Value, steps: &mut Vec<Packing>, fuel: &mut usize) -> Option<Value> {
    project_with(v, steps, fuel, false, 0)
}

pub(super) fn assemble(
    v: &Value,
    first: usize,
    steps: &mut Vec<Packing>,
    fuel: &mut usize,
) -> Option<Value> {
    project_with(v, steps, fuel, true, first)
}

fn project_with(
    v: &Value,
    steps: &mut Vec<Packing>,
    fuel: &mut usize,
    nested: bool,
    first: usize,
) -> Option<Value> {
    spend(fuel, size(v)).ok()?;
    let mut result = v.clone();
    // Multiple tests can read the same assembled word. Reuse only an
    // identical expression within this one reduction, before abstracting
    // its slot numbers. The initial walk and each replacement still count.
    let mut packed: Vec<(Value, Value)> = Vec::new();
    let mut pending = vec![&mut result];
    while let Some(t) = pending.pop() {
        if matches!(t, Binary(Op::Add, _, _)) {
            let n = size(t);
            if n <= 512 {
                if let Some((_, compact)) = packed.iter().find(|(original, _)| original == t) {
                    spend(fuel, n).ok()?;
                    *t = compact.clone();
                    continue;
                }
                spend(fuel, 3 * n).ok()?;
                if let Some((compact, step)) = pack(t, nested, first) {
                    if nested && packed.len() < 8 {
                        packed.push((t.clone(), compact.clone()));
                    }
                    if !steps.contains(&step) {
                        if steps.len() >= 8 {
                            return None;
                        }
                        steps.push(step);
                    }
                    *t = compact;
                    continue;
                }
            }
        }
        match t {
            Binary(_, a, b) => pending.extend([a.as_mut(), b.as_mut()]),
            Construct(_, _, xs) | Apply(_, xs) => pending.extend(xs),
            Branch(_, test, a, b) => {
                pending.extend(test.iter_mut());
                pending.extend([a.as_mut(), b.as_mut()]);
            }
            _ => {}
        }
    }
    Some(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn field(slot: usize, bits: i64) -> Value {
        bin(Op::BitAnd, Slot(slot), Lit(bits))
    }

    #[test]
    fn repeated_packs_share_work_but_never_borrow_another_slots_value() {
        let sum = |i| bin(Op::Add, field(i, 1), field(i, 2));
        let input = Apply(0, vec![sum(1), sum(2), sum(1)]);
        // Two distinct recoveries at three walks each and one charged
        // replacement. Their abstract packing theorem is identical.
        let budget = size(&input) + 7 * size(&sum(1));
        let mut steps = vec![];
        let mut fuel = budget;
        assert_eq!(
            assemble(&input, 1, &mut steps, &mut fuel),
            Some(Apply(0, vec![field(1, 3), field(2, 3), field(1, 3)]))
        );
        assert_eq!(steps.len(), 1);
        assert_eq!(fuel, 0);
        let mut short = budget - 1;
        assert!(assemble(&input, 1, &mut vec![], &mut short).is_none());
        let mut fuel = NORMALIZATION;
        assert_eq!(
            assemble(&input, 2, &mut vec![], &mut fuel),
            Some(Apply(0, vec![sum(1), field(2, 3), sum(1)]))
        );
    }

    #[test]
    fn a_left_scale_needs_a_disjoint_power_of_two_and_preserves_the_operand_order() {
        let high = |n| bin(Op::Mul, Lit(n), field(2, 3));
        let sum = |n| bin(Op::Add, field(1, 3), high(n));
        let mut masks = BTreeMap::new();
        assert_eq!(layout(&sum(4), true, 0, &mut masks).unwrap().1, 15);
        for n in [0, 2, 5] {
            assert!(layout(&sum(n), true, 0, &mut BTreeMap::new()).is_none());
        }
        let low = bin(Op::Add, field(1, 1), field(1, 2));
        let (_, proof) = pack(&bin(Op::Add, low, high(4)), true, 1).unwrap();
        let Term::Add(_, rhs) = proof.sum else {
            panic!()
        };
        assert!(matches!(*rhs, Term::Mul(x, _) if *x == Term::Lit(4)));
    }

    #[test]
    fn additions_must_be_disjoint_before_an_enclosing_shift() {
        // Both masks include the top bit. A later doubling hides the
        // overlap in the final output positions, but the sum itself
        // still lacks the premise required by Packed.sum.
        let a = field(1, i64::MIN | 1);
        let b = field(2, i64::MIN | 2);
        let sum = bin(Op::Add, a, b);
        let hidden = bin(Op::Mul, sum, Lit(2));
        assert!(layout(&hidden, true, 0, &mut BTreeMap::new()).is_none());
    }

    #[test]
    fn accumulated_shifts_stop_at_the_word_boundary() {
        let scale = bin(Op::Mul, field(1, 1), Lit(1 << 62));
        let high = bin(Op::Mul, scale.clone(), Lit(2));
        let (_, mask) = layout(&high, true, 0, &mut BTreeMap::new()).unwrap();
        assert_eq!(mask, 1 << 63);
        for k in [0, 3, 4] {
            let bad = bin(Op::Mul, scale.clone(), Lit(k));
            assert!(layout(&bad, true, 0, &mut BTreeMap::new()).is_none());
        }
    }
}
