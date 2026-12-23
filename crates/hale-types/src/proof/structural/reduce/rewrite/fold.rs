//! Rewrite inside a constructor case before applying the tail hypothesis.
//! A candidate helper must itself pass direct induction with no hints.
use super::*;

fn inputs(ir: &Program, f: usize) -> Option<usize> {
    let [Sort::Data(i), ..] = ir.functions[f].inputs.as_slice() else {
        return None;
    };
    Some(*i)
}

// Look at result positions only. Even a known test cannot justify
// an induction hypothesis about the test's own operands.
fn results(term: &Value, heads: &mut BTreeSet<usize>) {
    match term {
        Apply(head, _) => {
            heads.insert(*head);
        }
        Branch(_, _, yes, no) => {
            results(yes, heads);
            results(no, heads);
        }
        _ => {}
    }
}

// Rewrite only the result of a selected branch. Never use a test as
// an extra hypothesis, and never substitute through the test itself.
fn in_arms(
    v: &mut Value,
    hole: usize,
    fuel: &mut usize,
    rewrite: &mut impl FnMut(&Value, usize, &mut usize) -> Checked<Option<Value>>,
) -> Checked<()> {
    if let Branch(_, _, yes, no) = v {
        in_arms(yes, hole, fuel, rewrite)?;
        in_arms(no, hole, fuel, rewrite)?;
    } else if let Some(value) = rewrite(v, hole, fuel)? {
        *v = value;
    }
    Ok(())
}

pub(super) fn search(
    ir: &Program,
    target: usize,
    spec: usize,
    order: &mut Vec<usize>,
    hints: &[(usize, usize)],
) -> Option<Derivation> {
    attempt(ir, target, spec, order, hints, false)
}

pub(super) fn prefixes(
    ir: &Program,
    target: usize,
    spec: usize,
    order: &mut Vec<usize>,
    hints: &[(usize, usize)],
) -> Option<Derivation> {
    if ir.functions[target].inputs.len() != 1 {
        return None;
    }
    attempt(ir, target, spec, order, hints, true)
}

fn attempt(
    ir: &Program,
    target: usize,
    spec: usize,
    order: &mut Vec<usize>,
    hints: &[(usize, usize)],
    grouped: bool,
) -> Option<Derivation> {
    let family = inputs(ir, target)?;
    let mut fuel = 131072;
    let mut outer = normal(ir, target, spec, &mut fuel).ok()?;
    let branches = matches!(outer.left, Branch(..));
    let mut heads = BTreeSet::new();
    results(&outer.left, &mut heads);
    if heads.is_empty() {
        return None;
    }
    // A recursive definition can reveal a consumer only after the
    // induction input takes a constructor. Inspect one layer of
    // checked equations. These heads suggest candidates, never facts.
    let mut in_cases = BTreeSet::new();
    if !grouped {
        for head in &heads {
            if let Ok(Equations::Cases(arms)) = &ir.functions[*head].equations {
                for arm in arms {
                    spend(&mut fuel, size(arm)).ok()?;
                    results(arm, &mut in_cases);
                }
            }
        }
    }
    let mut attempts = 0;
    // Prefer an explicit call of the required function before
    // spending this induction's allowance normalizing wrappers that
    // might reveal it. Keep model order within each class.
    let mut candidates = hints.to_vec();
    if grouped {
        candidates.sort_by_key(|&(i, _)| {
            let head = match &ir.functions[i].equations {
                Ok(Equations::Return(Apply(f, _))) => *f,
                _ => i,
            };
            !heads.contains(&head)
        });
    }
    for (entry, reference) in candidates {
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
        let Apply(head, _) = &helper.left else {
            continue;
        };
        let under_case = !heads.contains(head);
        if (under_case && !in_cases.contains(head)) || helper.left == helper.right {
            continue;
        }
        attempts += 1;
        if attempts > MAX_TRIALS {
            return None;
        }
        let mut applied = false;
        let mut use_equation = |term: &Value, hole: usize, fuel: &mut usize| {
            let Some((matched, args)) =
                site(&helper.left, term, a.inputs.len(), None, false, fuel)?
            else {
                return Ok(None);
            };
            // Only existing slots can appear in the right-hand side.
            // The hole follows every public, parameter and pattern slot.
            let replacement = bind(&helper.right, &args, fuel)?;
            spend(fuel, size(term) + hole)?;
            let mut context = term.clone();
            holes(&mut context, matched, hole, false);
            let mut slots: Vec<_> = (0..hole).map(Slot).collect();
            slots.push(replacement);
            applied = true;
            bind(&context, &slots, fuel).map(Some)
        };
        let mut rewrite = |term: &Value, hole, fuel: &mut usize| {
            if branches || grouped || under_case {
                spend(fuel, size(term))?;
                let mut result = term.clone();
                in_arms(&mut result, hole, fuel, &mut use_equation)?;
                Ok(Some(result))
            } else {
                use_equation(term, hole, fuel)
            }
        };
        let cases = if grouped {
            let Some(cases) = prefix::using(ir, target, spec, &mut rewrite, &mut fuel) else {
                continue;
            };
            Some(cases)
        } else {
            if !induct_using(ir, family, &mut outer, &mut fuel, branches, rewrite).ok()? {
                continue;
            }
            None
        };
        if !applied {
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
        if let Some(cases) = cases {
            let test = if let Some(test) = split::prove(ir, sub_family, &mut helper, &mut fuel) {
                Some(test)
            } else if induct_using(ir, sub_family, &mut helper, &mut fuel, true, |_, _, _| {
                Ok(None)
            })
            .ok()?
            {
                None
            } else {
                continue;
            };
            *order = deps;
            return Some(Derivation::FoldPrefixes {
                family: sub_family,
                helper: Box::new(helper),
                split: test,
                cases,
            });
        }
        if induct_using(
            ir,
            sub_family,
            &mut helper,
            &mut fuel,
            branches,
            |_, _, _| Ok(None),
        )
        .ok()?
        {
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
