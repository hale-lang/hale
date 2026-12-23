//! Rewrite inside a constructor case before applying the tail hypothesis.
//! A candidate helper must itself pass direct induction with no hints.
use super::*;

fn inputs(ir: &Program, f: usize) -> Option<usize> {
    let [Sort::Data(i), ..] = ir.functions[f].inputs.as_slice() else {
        return None;
    };
    Some(*i)
}

fn normal(ir: &Program, f: usize, g: usize, fuel: &mut usize) -> Checked<Lemma> {
    let types = &ir.functions[f].inputs;
    let call = |k| Apply(k, (0..types.len()).map(Slot).collect());
    Ok(Lemma {
        params: types
            .iter()
            .enumerate()
            .skip(1)
            .map(|(i, &t)| (t, Slot(i)))
            .collect(),
        left: reduce(ir, call(f), None, 96, fuel)?,
        right: reduce(ir, call(g), None, 96, fuel)?,
        guarded: vec![],
        bits: vec![],
    })
}

pub(super) fn search(
    ir: &Program,
    target: usize,
    spec: usize,
    order: &mut Vec<usize>,
    hints: &[(usize, usize)],
) -> Option<Derivation> {
    let family = inputs(ir, target)?;
    let mut fuel = 131072;
    let mut outer = normal(ir, target, spec, &mut fuel).ok()?;
    let Apply(head, _) = outer.left else {
        return None;
    };
    let mut attempts = 0;
    for &(entry, reference) in hints {
        if entry == target || entry == reference {
            continue;
        }
        let a = &ir.functions[entry];
        let b = &ir.functions[reference];
        if a.inputs != b.inputs || a.result != b.result {
            continue;
        }
        let Some(sub_family) = inputs(ir, entry) else {
            continue;
        };
        let room = fuel.min(4096);
        let mut local = room;
        let candidate = normal(ir, entry, reference, &mut local);
        spend(&mut fuel, room - local).ok()?;
        let Ok(helper) = candidate else { continue };
        if !matches!(&helper.left, Apply(f, _) if *f == head) || helper.left == helper.right {
            continue;
        }
        attempts += 1;
        if attempts > MAX_TRIALS {
            return None;
        }
        let mut applied = false;
        let use_equation = |term: &Value, hole: usize, fuel: &mut usize| {
            let Some((matched, args)) = site(&helper.left, term, a.inputs.len(), None, fuel)?
            else {
                return Ok(None);
            };
            // Only existing slots can appear in the right-hand side.
            // The hole follows every public, parameter and pattern slot.
            let replacement = bind(&helper.right, &args, fuel)?;
            spend(fuel, size(term) + hole)?;
            let mut context = term.clone();
            holes(&mut context, matched, hole);
            let mut slots: Vec<_> = (0..hole).map(Slot).collect();
            slots.push(replacement);
            applied = true;
            bind(&context, &slots, fuel).map(Some)
        };
        if !induct_using(ir, family, &mut outer, &mut fuel, use_equation).ok()? || !applied {
            continue;
        }
        let mut deps = order.clone();
        let mut active = BTreeSet::new();
        if visit(ir, entry, &mut deps, &mut active).is_err()
            || visit(ir, reference, &mut deps, &mut active).is_err()
        {
            continue;
        }
        let mut helper = helper;
        if induct(ir, sub_family, &mut helper, &mut fuel).ok()? {
            *order = deps;
            return Some(Derivation::Fold {
                family: sub_family,
                helper: Box::new(helper),
                outer: Box::new(outer),
            });
        }
    }
    None
}
