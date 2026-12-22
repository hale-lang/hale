//! Congruence under an application context. Other refines rows supply
//! candidate equations only. Rebuild each selected induction in the
//! current program without using any of those rows as premises.
use super::*;

const MAX_STEPS: usize = 8;
const MAX_TRIALS: usize = 16;

struct Rule {
    entry: usize,
    spec: usize,
    pattern: Value,
}

// Expose wrapper calls before reducing constructor matches. This keeps
// intermediate functions visible even when the producer has a known
// first constructor.
fn expose(ir: &Program, v: Value, fuel: &mut usize, depth: u8) -> Checked<Value> {
    let d = depth.checked_sub(1).ok_or("wrapper depth exceeded")?;
    spend(fuel, 1)?;
    let Apply(i, args) = v else { return Ok(v) };
    if let Ok(Equations::Return(body)) = &ir.functions[i].equations {
        return expose(
            ir,
            bind_with(Reduction::Conversion, body, &args, fuel)?,
            fuel,
            d,
        );
    }
    Ok(Apply(
        i,
        args.into_iter()
            .map(|x| expose(ir, x, fuel, d))
            .collect::<Checked<_>>()?,
    ))
}

// Locate one occurrence. The hole is a fresh slot after all public
// arguments. Repeated formals in a rule must have identical bindings.
fn site(
    ir: &Program,
    pattern: &Value,
    v: &mut Value,
    arity: usize,
    hole: usize,
    fuel: &mut usize,
) -> Checked<Option<Vec<Value>>> {
    spend(fuel, arity + 1)?;
    let mut bindings = vec![None; arity];
    if matches(pattern, v, &mut bindings) {
        if let Some(xs) = bindings.into_iter().collect::<Option<Vec<_>>>() {
            let mut args = Vec::with_capacity(arity);
            for x in xs {
                spend(fuel, size(x))?;
                args.push(x.clone());
            }
            *v = Slot(hole);
            return Ok(Some(args));
        }
    }
    if let Apply(i, xs) = v {
        for (x, sort) in xs.iter_mut().zip(&ir.functions[*i].inputs) {
            if matches!(sort, Sort::Data(_)) {
                if let Some(args) = site(ir, pattern, x, arity, hole, fuel)? {
                    return Ok(Some(args));
                }
            }
        }
    }
    Ok(None)
}

pub(in crate::proof::structural) fn search(
    ir: &Program,
    target: usize,
    spec: usize,
    order: &mut Vec<usize>,
    hints: &[(usize, usize)],
) -> Option<Derivation> {
    let mut fuel = 131072;
    let mut rules = vec![];
    let call = |i: usize| Apply(i, (0..ir.functions[i].inputs.len()).map(Slot).collect());
    for &(entry, reference) in hints {
        if entry == target || entry == reference {
            continue;
        }
        let f = &ir.functions[entry];
        let g = &ir.functions[reference];
        if f.inputs != g.inputs
            || f.result != g.result
            || !matches!(f.inputs.first(), Some(Sort::Data(_)))
        {
            continue;
        }
        let available = 4096.min(fuel);
        let mut local = available;
        let pattern = expose(ir, call(entry), &mut local, 64);
        spend(&mut fuel, available - local).ok()?;
        if let Ok(pattern @ Apply(..)) = pattern {
            rules.push(Rule {
                entry,
                spec: reference,
                pattern,
            });
        }
    }
    if rules.is_empty() {
        return None;
    }
    let mut deps = order.clone();
    let arity = ir.functions[target].inputs.len();
    let mut steps = vec![];
    let mut trials = 0;
    let mut current = expose(ir, call(target), &mut fuel, 64).ok()?;
    let expected = expose(ir, call(spec), &mut fuel, 64).ok()?;
    let mut previous = Vec::new();
    while steps.len() < MAX_STEPS {
        if previous.contains(&current) {
            return None;
        }
        spend(&mut fuel, size(&current)).ok()?;
        previous.push(current.clone());
        let mut found = false;
        for rule in &rules {
            spend(&mut fuel, size(&current)).ok()?;
            let mut context = current.clone();
            let inputs = ir.functions[rule.entry].inputs.len();
            let Some(args) =
                site(ir, &rule.pattern, &mut context, inputs, arity, &mut fuel).ok()?
            else {
                continue;
            };
            trials += 1;
            if trials > MAX_TRIALS {
                return None;
            }
            let mut next = deps.clone();
            let mut active = BTreeSet::new();
            if visit(ir, rule.entry, &mut next, &mut active).is_err()
                || visit(ir, rule.spec, &mut next, &mut active).is_err()
            {
                continue;
            }
            let Ok(proof) = discover(ir, rule.entry, rule.spec, &mut next) else {
                continue;
            };
            let mut replace = (0..arity).map(Slot).collect::<Vec<_>>();
            replace.push(Apply(rule.spec, args.clone()));
            let substituted =
                bind_with(Reduction::Conversion, &context, &replace, &mut fuel).ok()?;
            current = expose(ir, substituted, &mut fuel, 64).ok()?;
            deps = next;
            steps.push(Rewrite {
                entry: rule.entry,
                reference: rule.spec,
                context,
                args,
                proof,
            });
            found = true;
            break;
        }
        if !found {
            // A known constructor can reveal the next intermediate.
            // The kernel must convert the adjacent endpoints too.
            current = reduce_with(Reduction::Conversion, ir, current, None, 96, &mut fuel).ok()?;
        }
        if current == expected && !steps.is_empty() {
            *order = deps;
            return Some(Derivation::Rewrite(steps));
        }
    }
    None
}
