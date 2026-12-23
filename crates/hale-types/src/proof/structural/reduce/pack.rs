//! Recover bitwise observations from sums of separately masked fields.
//! Keep the original right-associated word operations for kernel replay.
use super::*;
use std::collections::BTreeMap;

fn bin(op: Op, x: Value, y: Value) -> Value {
    Binary(op, x.into(), y.into())
}

fn layout(v: &Value, used: &mut u64, masks: &mut BTreeMap<(usize, i64), u64>) -> Option<Value> {
    if let Binary(Op::Add, a, b) = v {
        let x = layout(a, used, masks)?;
        let y = layout(b, used, masks)?;
        return Some(bin(Op::BitOr, x, y));
    }
    let (field, shift) = match v {
        Binary(Op::Mul, x, y) => {
            let Lit(n) = **y else { return None };
            if !(n as u64).is_power_of_two() {
                return None;
            }
            (&**x, n.trailing_zeros())
        }
        _ => (v, 0),
    };
    let Binary(Op::BitAnd, x, m) = field else {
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
    // Check disjoint output positions before merging any input masks.
    // A zero position may be dropped by either shift. The bit checker
    // must still agree on all positions of the regrouped expression.
    let out = (mask as u64) << shift;
    if out == 0 || out & *used != 0 {
        return None;
    }
    *used |= out;
    *masks.entry((slot, i64::from(shift) - start)).or_default() |= (mask as u64) << start;
    Some(if shift == 0 {
        field.clone()
    } else {
        bin(Op::Shl, field.clone(), Lit(i64::from(shift)))
    })
}

fn pack(v: &Value) -> Option<(Value, Packing)> {
    let mut masks = BTreeMap::new();
    let mut used = 0;
    let joined = layout(v, &mut used, &mut masks)?;
    let compact = masks
        .into_iter()
        .map(|((id, delta), mask)| {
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
    spend(fuel, size(v)).ok()?;
    let mut result = v.clone();
    let mut pending = vec![&mut result];
    while let Some(t) = pending.pop() {
        if matches!(t, Binary(Op::Add, _, _)) {
            let n = size(t);
            if n <= 512 {
                spend(fuel, 3 * n).ok()?;
                if let Some((compact, step)) = pack(t) {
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
