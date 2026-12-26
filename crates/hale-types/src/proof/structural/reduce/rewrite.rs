//! Congruence through applications, constructor fields and word operands. Other
//! refines rows supply candidate equations only. Rebuild each selected
//! induction in the current program without using those rows as premises.
use super::*;

mod fold;

const MAX_STEPS: usize = 8;
const MAX_TRIALS: usize = 16;
const MAX_REVEALS: usize = 32;

#[derive(Clone, Copy, PartialEq)]
enum Pass {
    Ordinary,
    PreserveShared,
    // A helper of a case equation may itself substitute a fold.
    // Never re-enter the enclosing multiple-step search here.
    Nested,
    ThroughCases,
    Initialized,
}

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
    expose_at(ir, v, fuel, depth, false)
}

// The opt-in pass can keep a call whose guard is still open.
// Rewriting its arguments keeps the original test and both outcomes
// inside the same checked definition. No branch is assumed reachable.
pub(in crate::proof::structural) fn expose_at(
    ir: &Program,
    v: Value,
    fuel: &mut usize,
    depth: u8,
    opaque: bool,
) -> Checked<Value> {
    let d = depth.checked_sub(1).ok_or("wrapper depth exceeded")?;
    spend(fuel, 1)?;
    let Apply(i, args) = v else { return Ok(v) };
    if let Ok(Equations::Return(body)) = &ir.functions[i].equations {
        let value = bind_with(Reduction::Conversion, body, &args, fuel)?;
        if !opaque || !matches!(value, Branch(..)) {
            return expose_at(ir, value, fuel, d, opaque);
        }
    }
    let args = args
        .into_iter()
        .map(|x| expose_at(ir, x, fuel, d, opaque))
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
            return expose_at(ir, value.clone(), fuel, d, opaque);
        }
    }
    Ok(Apply(i, args))
}

// The context can mention its argument several times. Substitute
// exactly the same typed expression at every use, including words
// projected out of a shared aggregate.
fn holes(v: &mut Value, needle: &Value, hole: usize, words: bool) {
    if v == needle {
        *v = Slot(hole)
    } else if let Apply(_, xs) | Construct(_, _, xs) = v {
        for x in xs {
            holes(x, needle, hole, words)
        }
    } else if let Binary(_, x, y) = v {
        if words {
            holes(x, needle, hole, true);
            holes(y, needle, hole, true);
        }
    }
}

// An already shared application need not move on just one side of
// the goal. Compare the whole application, including every argument.
// Only look under the same contexts that holes can rewrite.
fn shared(expected: &Value, needle: &Value, words: bool, fuel: &mut usize) -> Checked<bool> {
    spend(fuel, 1)?;
    if words {
        if let Binary(_, x, y) = expected {
            return Ok(shared(x, needle, words, fuel)? || shared(y, needle, words, fuel)?);
        }
    }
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
        if shared(arg, needle, words, fuel)? {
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
    words: bool,
    fuel: &mut usize,
) -> Checked<Option<(&'a Value, Vec<Value>)>> {
    spend(fuel, arity + 1)?;
    if let Some(goal) = protected {
        if shared(goal, v, words, fuel)? {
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
            if let Some(found) = site(pattern, x, arity, protected, words, fuel)? {
                return Ok(Some(found));
            }
        }
    }
    if words {
        if let Binary(_, x, y) = v {
            for a in [x, y] {
                if let Some(found) = site(pattern, a, arity, protected, true, fuel)? {
                    return Ok(Some(found));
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
    attempt(ir, target, spec, order, hints, Pass::Ordinary)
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
        .or_else(|| attempt(ir, target, spec, order, hints, Pass::PreserveShared))
        .or_else(|| fold::search(ir, target, spec, order, hints))
        .or_else(|| offset::derive(ir, target, spec))
        .or_else(|| prefix::guarded_cases(ir, target, spec))
        .or_else(|| attempt(ir, target, spec, order, hints, Pass::ThroughCases))
        .or_else(|| split::derive(ir, target, spec))
        .or_else(|| fold::prefixes(ir, target, spec, order, hints))
        .or_else(|| guarded::entry(ir, target, spec))
        .or_else(|| transport::derive(ir, target, spec))
        .or_else(|| supply::derive(ir, target, spec))
        .or_else(|| fold::multi(ir, target, spec, order, hints))
        .or_else(|| masked::initialized(ir, target, spec))
        .or_else(|| attempt(ir, target, spec, order, hints, Pass::Initialized))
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
        .or_else(|| attempt(ir, target, spec, order, hints, Pass::ThroughCases))
        .or_else(|| split::derive(ir, target, spec))
        .or_else(|| fold::prefixes(ir, target, spec, order, hints))
        .or_else(|| guarded::entry(ir, target, spec))
        .or_else(|| transport::derive(ir, target, spec))
        .or_else(|| supply::derive(ir, target, spec))
        .or_else(|| fold::multi(ir, target, spec, order, hints))
}

fn attempt(
    ir: &Program,
    target: usize,
    spec: usize,
    order: &mut Vec<usize>,
    hints: &[(usize, usize)],
    pass: Pass,
) -> Option<Derivation> {
    let preserve = pass != Pass::Ordinary;
    let words = matches!(pass, Pass::ThroughCases | Pass::Initialized);
    let reset = std::cell::OnceCell::new();
    let remainder = || reset.get_or_init(|| spine::remainder(ir, target)).as_ref();
    if pass == Pass::Initialized {
        remainder()?;
    }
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
    let mut current = expose_at(ir, call(target), &mut fuel, 64, words).ok()?;
    let expected = expose_at(ir, call(spec), &mut fuel, 64, words).ok()?;
    // A producer can have a different, universally valid rewrite.
    // On the last pass prefer the actual callee in the specification
    // at the initialized site. Keep earlier proofs and rule order intact.
    let mut destination = BTreeSet::new();
    if pass == Pass::Initialized {
        let worker = remainder()?.worker;
        callees(&expected, &mut destination);
        let wanted = |rule: &Rule| rule.entry == worker && destination.contains(&rule.spec);
        if !rules.iter().any(wanted) {
            return None;
        }
        rules.sort_by_key(|rule| !wanted(rule));
    }
    let mut previous = Vec::new();
    // Try a case equation only after direct equations and conversion
    // have stalled. Rewriting a producer too early can destroy a shared
    // argument of a larger equation. The auxiliary induction has no
    // access to this worklist.
    let helpers = std::cell::OnceCell::new();
    let candidates = || {
        helpers.get_or_init(|| {
            hints
                .iter()
                .copied()
                .filter(|&(a, b)| (a, b) != (target, spec) && (b, a) != (target, spec))
                .collect::<Vec<_>>()
        })
    };
    let mut allow_fold = false;
    let mut reveals = 0;
    while steps.len() < MAX_STEPS {
        if !allow_fold && previous.contains(&current) {
            return None;
        }
        spend(&mut fuel, size(&current)).ok()?;
        previous.push(current.clone());
        let mut found = false;
        let mut present = BTreeSet::new();
        if words {
            callees(&current, &mut present);
        }
        for rule in &rules {
            // Only exposed applications can be rules. Avoid rescanning
            // the whole context for symbols it does not contain.
            if words && matches!(&rule.pattern, Apply(i, _) if !present.contains(i)) {
                continue;
            }
            spend(&mut fuel, size(&current)).ok()?;
            let inputs = ir.functions[rule.entry].inputs.len();
            let Some((matched, args)) = site(
                &rule.pattern,
                &current,
                inputs,
                preserve.then_some(&expected),
                words,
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
                fold::search(ir, rule.entry, rule.spec, &mut next, candidates()).or_else(|| {
                    if pass == Pass::Nested {
                        return None;
                    }
                    fold::multi(ir, rule.entry, rule.spec, &mut next, candidates())
                })
            } else {
                discover(ir, rule.entry, rule.spec, &mut next).ok()
            };
            let proof = proof.map(RewriteProof::Universal).or_else(|| {
                if !preserve || allow_fold {
                    return None;
                }
                let reset = remainder()?;
                if let Some(lemma) =
                    masked::restricted(ir, reset, rule.entry, rule.spec, &args, &mut fuel)
                {
                    return Some(RewriteProof::Restricted {
                        lemma,
                        steps: vec![],
                    });
                }
                if !destination.contains(&rule.spec) {
                    return None;
                }
                let hypothesis = masked::hypothesis(ir, reset, rule.entry, rule.spec, &args)?;
                fold::restricted(
                    ir,
                    rule.entry,
                    rule.spec,
                    &mut next,
                    candidates(),
                    hypothesis,
                )
            });
            let Some(proof) = proof else {
                continue;
            };
            let mut context = current.clone();
            holes(&mut context, matched, arity, words);
            let mut replace = (0..arity).map(Slot).collect::<Vec<_>>();
            replace.push(Apply(rule.spec, args.clone()));
            let substituted =
                bind_with(Reduction::Conversion, &context, &replace, &mut fuel).ok()?;
            current = expose_at(ir, substituted, &mut fuel, 64, words).ok()?;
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
            let next = if words && reveals < MAX_REVEALS {
                front(ir, &current, &mut fuel)
                    .ok()?
                    .filter(|v| v != &current)
            } else {
                None
            };
            if let Some(candidate) = next {
                current = candidate;
                reveals += 1;
            } else {
                current =
                    reduce_with(Reduction::Conversion, ir, current, None, 96, &mut fuel).ok()?;
                allow_fold = preserve && previous.last() == Some(&current);
            }
        }
        if current == expected && !steps.is_empty() {
            *order = deps;
            return Some(Derivation::Rewrite {
                steps,
                through_cases: words,
            });
        }
    }
    None
}

// First normalize the arguments, then expose only one known constructor
// at the root. Revisit the rewrite sites before another unfolding.
fn front(ir: &Program, value: &Value, fuel: &mut usize) -> Checked<Option<Value>> {
    front_at(ir, value, fuel, 64)
}

fn front_at(ir: &Program, value: &Value, fuel: &mut usize, depth: u8) -> Checked<Option<Value>> {
    let Apply(i, xs) = value else { return Ok(None) };
    let d = depth.checked_sub(1).ok_or("wrapper depth exceeded")?;
    spend(fuel, size(value))?;
    // Reveal one constructor in a conditional consumer's argument
    // before reducing the entire call. Revisit its rewrite sites first.
    if matches!(
        ir.functions[*i].equations,
        Ok(Equations::Return(Branch(..)))
    ) {
        for (j, x) in xs.iter().enumerate() {
            if let Some(y) = front_at(ir, x, fuel, d)? {
                if y != *x {
                    let mut args = xs.clone();
                    args[j] = y;
                    return Ok(Some(Apply(*i, args)));
                }
            }
        }
    }
    let args = xs
        .iter()
        .map(|x| reduce_with(Reduction::Conversion, ir, x.clone(), None, 96, fuel))
        .collect::<Checked<Vec<_>>>()?;
    if &args != xs {
        return Ok(Some(Apply(*i, args)));
    }
    let (Ok(Equations::Cases(arms)), Some(Construct(_, tag, fields))) =
        (&ir.functions[*i].equations, xs.first())
    else {
        return Ok(None);
    };
    let mut slots = args;
    slots.extend_from_slice(fields);
    let arm = arms.get(*tag).ok_or("missing constructor equation")?;
    let next = bind_with(Reduction::Conversion, arm, &slots, fuel)?;
    expose_at(ir, next, fuel, 64, true).map(Some)
}
