//! Reduce a shifted equality or low-mask membership test to a guard on
//! the original word. This is only an aid to discovery. Replay checks
//! the complete original indicator, including both sides of each test.
use super::*;

pub(super) fn derive(ir: &Program, implementation: usize, reference: usize) -> Option<Derivation> {
    let inputs = &ir.functions[implementation].inputs;
    let [Sort::Data(family), ..] = inputs.as_slice() else {
        return None;
    };
    let call = |i| Apply(i, (0..inputs.len()).map(Slot).collect());
    let params: Vec<_> = inputs
        .iter()
        .copied()
        .enumerate()
        .skip(1)
        .map(|(i, t)| (t, Slot(i)))
        .collect();
    let mut fuel = 131072;
    let check = |lemma: &mut Lemma, fuel: &mut usize| -> Option<bool> {
        Some(
            induct_using(ir, *family, lemma, fuel, true, |_, _, _| Ok(None)).ok()?
                && lemma.guarded.iter().any(|g| {
                    !g.offsets.is_empty()
                        || g.structure.uses_alignment()
                        || matches!(g.recovery, Some(Recovery::Fields(..)))
                }),
        )
    };
    let mut lemma = Lemma {
        left: call(implementation),
        right: call(reference),
        params: params.clone(),
        guarded: vec![],
        bits: vec![],
    };
    if check(&mut lemma, &mut fuel)? {
        return Some(Derivation::Direct(lemma));
    }
    let mut unfolded = normal(ir, implementation, reference, &mut fuel).ok()?;
    if (unfolded.left != lemma.left || unfolded.right != lemma.right)
        && check(&mut unfolded, &mut fuel)?
    {
        return Some(Derivation::Direct(unfolded));
    }
    None
}

fn shifted(test: &Condition<usize>) -> Option<Offset> {
    use hale_model::proof::Word::{Arg, BitAnd, Lit, Sub};
    let Condition::Compare(Compare::Eq, left, right) = test else {
        return None;
    };
    match (left, right) {
        (Sub(..), Lit(0)) => Some(Offset::Zero),
        (BitAnd(word, mask), Sub(x, base)) if word.as_ref() == right => {
            let (Arg(slot), Lit(lo), Lit(m)) = (&**x, &**base, &**mask) else {
                return None;
            };
            // The membership characterization is for a power-of-two
            // window that fits *entirely* in the nonnegative signed half.
            if *lo < 0 || *m < 0 || !(*m as u64 + 1).is_power_of_two() {
                return None;
            }
            Some(Offset::Window {
                slot: *slot,
                lo: *lo,
                mask: *m,
                hi: lo.checked_add(*m)?,
            })
        }
        _ => None,
    }
}

fn normalize_condition(
    cond: &mut Condition<usize>,
    used: &mut Vec<Offset>,
    fuel: &mut usize,
) -> Option<()> {
    match cond {
        Condition::Bool(_) => Some(()),
        Condition::Compare(_, a, b) => {
            normalize(a, used, fuel)?;
            normalize(b, used, fuel)
        }
        Condition::Not(p) => normalize_condition(p, used, fuel),
        Condition::And(a, b) | Condition::Or(a, b) | Condition::Implies(a, b) => {
            normalize_condition(a, used, fuel)?;
            normalize_condition(b, used, fuel)
        }
    }
}

fn normalize(value: &mut Term, used: &mut Vec<Offset>, fuel: &mut usize) -> Option<()> {
    let Term::If(test, yes, no) = value else {
        return Some(());
    };
    normalize_condition(test, used, fuel)?;
    normalize(yes, used, fuel)?;
    normalize(no, used, fuel)?;
    let Some(step) = shifted(test) else {
        return Some(());
    };
    if !used.contains(&step) {
        if used.len() >= 32 {
            return None;
        }
        used.push(step);
    }
    match step {
        Offset::Zero => {
            let Condition::Compare(_, Term::Sub(x, y), _) = &**test else {
                return None;
            };
            spend(fuel, x.nodes() + y.nodes()).ok()?;
            **test = Condition::Compare(Compare::Eq, (**x).clone(), (**y).clone());
        }
        Offset::Window { slot, lo, hi, .. } => {
            // Charge the extra test and duplicated branch before copying.
            spend(fuel, no.nodes() + 4).ok()?;
            let inside = std::mem::replace(&mut **yes, Term::Lit(0));
            **test = Condition::Compare(Compare::Ge, Term::Arg(slot), Term::Lit(lo));
            **yes = Term::If(
                Condition::Compare(Compare::Le, Term::Arg(slot), Term::Lit(hi)).into(),
                inside.into(),
                no.clone(),
            );
        }
    }
    Some(())
}

pub(super) fn prove(signal: &Term, n: usize, fuel: &mut usize) -> Option<Vec<Offset>> {
    let mut used = vec![];
    spend(fuel, signal.nodes()).ok()?;
    let mut reduced = signal.clone();
    normalize(&mut reduced, &mut used, fuel)?;
    if used.is_empty() || reduced.nodes() > crate::proof::diagnostic::NODES {
        return None;
    }
    let goal = Condition::Compare(Compare::Eq, reduced, Term::Lit(1));
    crate::proof::decide::follows(&goal, &[], n).then_some(used)
}
