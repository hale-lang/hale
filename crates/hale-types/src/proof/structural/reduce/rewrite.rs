//! Congruence through applications and constructor fields. Other
//! refines rows supply candidate equations only. Rebuild each selected
//! induction in the current program without using those rows as premises.
use super::*;

mod fold;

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
pub(in crate::proof::structural) fn expose(
    ir: &Program,
    v: Value,
    fuel: &mut usize,
    depth: u8,
) -> Checked<Value> {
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
    let args = args
        .into_iter()
        .map(|x| expose(ir, x, fuel, d))
        .collect::<Checked<Vec<_>>>()?;
    // A projection from a known constructor need not evaluate its
    // other fields. Keep their producers intact for later equations.
    if let (Ok(Equations::Cases(arms)), Some(Construct(_, tag, fields))) =
        (&ir.functions[i].equations, args.first())
    {
        if let Some(Slot(k)) = arms.get(*tag) {
            let value = args
                .iter()
                .chain(fields)
                .nth(*k)
                .ok_or("missing projection argument")?;
            spend(fuel, size(value))?;
            return expose(ir, value.clone(), fuel, d);
        }
    }
    Ok(Apply(i, args))
}

// The context can mention its argument several times. Substitute
// exactly the same typed expression at every use, including words
// projected out of a shared aggregate.
fn holes(v: &mut Value, needle: &Value, hole: usize) {
    if v == needle {
        *v = Slot(hole)
    } else if let Apply(_, xs) | Construct(_, _, xs) = v {
        for x in xs {
            holes(x, needle, hole)
        }
    }
}

// An already shared application need not move on just one side of
// the goal. Compare the whole application, including every argument.
// Only look under the same contexts that holes can rewrite.
fn shared(expected: &Value, needle: &Value, fuel: &mut usize) -> Checked<bool> {
    spend(fuel, 1)?;
    let (Apply(_, xs) | Construct(_, _, xs)) = expected else {
        return Ok(false);
    };
    if matches!((expected, needle), (Apply(i, _), Apply(j, _)) if i == j) {
        spend(fuel, size(needle))?;
        if expected == needle {
            return Ok(true);
        }
    }
    for arg in xs {
        if shared(arg, needle, fuel)? {
            return Ok(true);
        }
    }
    Ok(false)
}

fn site<'a>(
    pattern: &Value,
    v: &'a Value,
    arity: usize,
    protected: Option<&Value>,
    fuel: &mut usize,
) -> Checked<Option<(&'a Value, Vec<Value>)>> {
    spend(fuel, arity + 1)?;
    if let Some(goal) = protected {
        if shared(goal, v, fuel)? {
            return Ok(None);
        }
    }
    let mut bindings = vec![None; arity];
    if matches(pattern, v, &mut bindings) {
        if let Some(xs) = bindings.into_iter().collect::<Option<Vec<_>>>() {
            let mut args = Vec::with_capacity(arity);
            for x in xs {
                spend(fuel, size(x))?;
                args.push(x.clone());
            }
            return Ok(Some((v, args)));
        }
    }
    if let Apply(_, xs) | Construct(_, _, xs) = v {
        for x in xs {
            if let Some(found) = site(pattern, x, arity, protected, fuel)? {
                return Ok(Some(found));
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
    attempt(ir, target, spec, order, hints, false)
}

// Only the opt-in worklist retries a failed seed. The regular search
// always runs first, so an existing derivation remains unchanged.
pub(in crate::proof::structural) fn seed(
    ir: &Program,
    target: usize,
    spec: usize,
    order: &mut Vec<usize>,
    hints: &[(usize, usize)],
) -> Option<Derivation> {
    search(ir, target, spec, order, hints)
        .or_else(|| attempt(ir, target, spec, order, hints, true))
        .or_else(|| fold::search(ir, target, spec, order, hints))
        .or_else(|| offset::derive(ir, target, spec))
        .or_else(|| prefix::guarded_cases(ir, target, spec))
}

pub(in crate::proof::structural) fn conditional(
    ir: &Program,
    target: usize,
    spec: usize,
    order: &mut Vec<usize>,
    hints: &[(usize, usize)],
) -> Option<Derivation> {
    offset::derive(ir, target, spec)
        .or_else(|| fold::search(ir, target, spec, order, hints))
        .or_else(|| prefix::guarded_cases(ir, target, spec))
}

fn attempt(
    ir: &Program,
    target: usize,
    spec: usize,
    order: &mut Vec<usize>,
    hints: &[(usize, usize)],
    preserve: bool,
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
    // Try a case equation only after direct equations and conversion
    // have stalled. Rewriting a producer too early can destroy a shared
    // argument of a larger equation. The auxiliary induction has no
    // access to this worklist.
    let mut allow_fold = false;
    while steps.len() < MAX_STEPS {
        if !allow_fold && previous.contains(&current) {
            return None;
        }
        spend(&mut fuel, size(&current)).ok()?;
        previous.push(current.clone());
        let mut found = false;
        for rule in &rules {
            spend(&mut fuel, size(&current)).ok()?;
            let inputs = ir.functions[rule.entry].inputs.len();
            let Some((matched, args)) = site(
                &rule.pattern,
                &current,
                inputs,
                preserve.then_some(&expected),
                &mut fuel,
            )
            .ok()?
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
            let proof = if allow_fold {
                fold::search(ir, rule.entry, rule.spec, &mut next, hints)
            } else {
                discover(ir, rule.entry, rule.spec, &mut next).ok()
            };
            let Some(proof) = proof else {
                continue;
            };
            let mut context = current.clone();
            holes(&mut context, matched, arity);
            let mut replace = (0..arity).map(Slot).collect::<Vec<_>>();
            replace.push(Apply(rule.spec, args.clone()));
            let substituted =
                bind_with(Reduction::Conversion, &context, &replace, &mut fuel).ok()?;
            current = expose(ir, substituted, &mut fuel, 64).ok()?;
            deps = next;
            steps.push(Rewrite {
                entry: rule.entry,
                reverse: false,
                reference: rule.spec,
                context,
                args,
                proof,
            });
            allow_fold = false;
            found = true;
            break;
        }
        if !found {
            // A known constructor can reveal the next intermediate.
            // The kernel must convert the adjacent endpoints too.
            if allow_fold {
                return None;
            }
            current = reduce_with(Reduction::Conversion, ir, current, None, 96, &mut fuel).ok()?;
            allow_fold = preserve && previous.last() == Some(&current);
        }
        if current == expected && !steps.is_empty() {
            *order = deps;
            return Some(Derivation::Rewrite(steps));
        }
    }
    None
}
