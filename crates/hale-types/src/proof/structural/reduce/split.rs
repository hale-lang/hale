//! Split on a tested public word before unfolding a recursive consumer.
//! Reuse the decision only for the identical test, in this case only.
use super::*;

const MAX_TESTS: usize = 8;

fn pivots(
    ir: &Program,
    v: &Value,
    candidates: &mut Vec<(usize, i64)>,
    fuel: &mut usize,
) -> Option<()> {
    let Apply(i, xs) = v else { return Some(()) };
    let Ok(Equations::Cases(arms)) = &ir.functions[*i].equations else {
        return Some(());
    };
    for arm in arms {
        if candidates.len() >= MAX_TESTS {
            break;
        }
        let mut node = arm;
        while let Branch(op, test, yes, no) = node {
            spend(fuel, 1).ok()?;
            let mut arg = |t: &Value| match t {
                Slot(k) => xs
                    .get(*k)
                    .filter(|v| matches!(v, Slot(_) | Lit(_)))
                    .cloned(),
                Lit(n) => Some(Lit(*n)),
                // Negative literals are word subtractions from zero.
                // Fold constant operands with the regular word rules.
                Binary(_, a, b) if matches!((&**a, &**b), (Lit(_), Lit(_))) => {
                    reduce(ir, t.clone(), None, 4, fuel).ok()
                }
                _ => None,
            };
            let (Some(x), Some(y)) = (arg(&test[0]), arg(&test[1])) else {
                break;
            };
            if let Some(take) = Reduction::Induction.decision(*op, &x, &y) {
                node = if take { yes } else { no };
                continue;
            }
            if *op == Compare::Eq {
                if let (Slot(slot), Lit(value)) | (Lit(value), Slot(slot)) = (x, y) {
                    let key = (slot, value);
                    if !candidates.contains(&key) {
                        candidates.push(key);
                    }
                }
            }
            break;
        }
    }
    Some(())
}

pub(super) fn derive(ir: &Program, entry: usize, reference: usize) -> Option<Derivation> {
    let inputs = &ir.functions[entry].inputs;
    let [Sort::Data(family), ..] = inputs.as_slice() else {
        return None;
    };
    if !inputs.contains(&Sort::Word) {
        return None;
    }
    let mut fuel = 131072;
    let mut lemma = normal(ir, entry, reference, &mut fuel).ok()?;
    let (slot, value) = prove(ir, *family, &mut lemma, &mut fuel)?;
    Some(Derivation::Split { lemma, slot, value })
}

pub(super) fn prove(
    ir: &Program,
    family: usize,
    lemma: &mut Lemma,
    fuel: &mut usize,
) -> Option<(usize, i64)> {
    let mut candidates = vec![];
    pivots(ir, &lemma.left, &mut candidates, fuel)?;
    pivots(ir, &lemma.right, &mut candidates, fuel)?;
    for (slot, value) in candidates {
        if slot == 0
            || !matches!(lemma.params.get(slot - 1), Some((Sort::Word, Slot(i))) if *i == slot)
        {
            continue;
        }
        let mut check = |lemma: &mut Lemma, equal| {
            induct_case(
                ir,
                family,
                lemma,
                fuel,
                true,
                Reduction::Case { slot, value, equal },
                |_, _, _| Ok(None),
            )
            .ok()
            .map(|open| open.is_none())
        };
        if !check(lemma, true)? {
            continue;
        }
        let bits = std::mem::take(&mut lemma.bits);
        let guards = std::mem::take(&mut lemma.guarded);
        if !check(lemma, false)? {
            continue;
        }
        lemma.bits.extend(bits);
        lemma.guarded.extend(guards);
        return Some((slot, value));
    }
    None
}
