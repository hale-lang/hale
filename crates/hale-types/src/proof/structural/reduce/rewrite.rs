//! Congruence through applications, constructor fields and word operands. Other
//! refines rows supply candidate equations only. Rebuild each selected
//! induction in the current program without using those rows as premises.
use super::*;

mod fold;
mod inline;

const MAX_STEPS: usize = 8;
const MAX_TRIALS: usize = 16;
const MAX_REVEALS: usize = 32;

#[derive(Clone, Copy, PartialEq)]
enum Pass {
    Ordinary,
    PreserveShared,
    // A helper of a case equation may itself substitute a fold.
    // Only recursive inputs can use multiple equations at this
    // depth. Their proof cannot ask for another nested pass.
    Nested,
    ThroughCases,
    Initialized,
    DirectedInitialization,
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

// A forwarding call has an independently proved result. Look for a
// nested equation in that result at the actual operands, without
// requiring a second declaration of the specialized reference.
pub(in crate::proof::structural) fn after_call(
    ir: &Program,
    target: usize,
    spec: usize,
    next: usize,
    hints: &[(usize, usize)],
) -> Checked<Option<(usize, usize, Value, Vec<Value>)>> {
    let body = |i: usize| match &ir.functions[i].equations {
        Ok(Equations::Return(v)) => Some(v),
        _ => None,
    };
    let (Some(Apply(_, actual)), Some(candidate), Some(expected)) =
        (body(target), body(next), body(spec))
    else {
        return Ok(None);
    };
    let mut fuel = NORMALIZATION;
    let current = bind_with(Reduction::Conversion, candidate, actual, &mut fuel)?;
    let hole = ir.functions[target].inputs.len();
    for &(entry, reference) in hints {
        let Some(pattern @ Apply(..)) = body(entry) else {
            continue;
        };
        let n = ir.functions[entry].inputs.len();
        let Some((matched, args)) = site(pattern, &current, n, Some(expected), false, &mut fuel)?
        else {
            continue;
        };
        spend(&mut fuel, size(&current))?;
        let mut context = current.clone();
        holes(&mut context, matched, hole, false);
        let mut slots: Vec<_> = (0..hole).map(Slot).collect();
        if let Some(result) = body(reference) {
            slots.push(bind_with(Reduction::Conversion, result, &args, &mut fuel)?);
            if bind_with(Reduction::Conversion, &context, &slots, &mut fuel)? == *expected {
                return Ok(Some((entry, reference, context, args)));
            }
            slots.pop();
        }
        // The enclosing reference can call the function directly.
        // Keep the head, every actual argument and the entire context.
        // This also works when that function matches on a constructor.
        slots.push(Apply(reference, args.clone()));
        if bind_with(Reduction::Conversion, &context, &slots, &mut fuel)? == *expected {
            return Ok(Some((entry, reference, context, args)));
        }
    }
    Ok(None)
}

// Compose unconditional transitivity steps at the caller's actual
// operands. Each leaf, including repeated uses of the same equation,
// is still checked and counted separately. Keep restricted applications
// and proofs that depend on a case split at their original scope.
pub(in crate::proof::structural) fn compose_at(
    ir: &Program,
    arity: usize,
    proof: Derivation,
) -> Option<Derivation> {
    let Derivation::Rewrite {
        steps,
        through_cases: false,
    } = proof
    else {
        return None;
    };
    let mut fuel = NORMALIZATION;
    let result = flatten(arity, steps, &mut fuel)?;
    let mut proof = Derivation::Rewrite {
        steps: result,
        through_cases: false,
    };
    if 1 + proof.extra_inductions() > super::super::closure::MAX_USES {
        inline::shorten(ir, &mut proof, &mut fuel)?;
        if 1 + proof.extra_inductions() > super::super::closure::MAX_USES {
            let Derivation::Rewrite { steps, .. } = &mut proof else {
                return None;
            };
            for step in steps.iter_mut() {
                if let RewriteProof::Universal(child) = &mut step.proof {
                    compact(ir, step.entry, child, &mut fuel)?;
                }
            }
            if 1 + proof.extra_inductions() > super::super::closure::MAX_USES {
                let Derivation::Rewrite { steps, .. } = &mut proof else {
                    return None;
                };
                cancel(ir, steps, &mut fuel)?;
            }
        }
    }
    Some(proof)
}

fn flatten(arity: usize, steps: Vec<Rewrite>, fuel: &mut usize) -> Option<Vec<Rewrite>> {
    let mut pending = steps;
    pending.reverse();
    let mut result = vec![];
    while let Some(step) = pending.pop() {
        let mut inner = match step.proof {
            RewriteProof::Universal(
                Derivation::Rewrite {
                    steps,
                    through_cases: false,
                }
                | Derivation::Closure { steps, .. },
            ) if !steps.is_empty()
                && steps
                    .iter()
                    .all(|s| matches!(s.proof, RewriteProof::Universal(_))) =>
            {
                steps
            }
            _ => {
                result.push(step);
                continue;
            }
        };
        // The stack already reverses the order of a symmetric chain.
        if !step.reverse {
            inner.reverse();
        }
        let mut args = step.args;
        let n = args.len();
        args.push(Slot(arity));
        for mut child in inner {
            for arg in &mut child.args {
                *arg = bind_with(Reduction::Conversion, arg, &args[..n], fuel).ok()?;
            }
            // Slots before n are callee parameters. The hole at n
            // becomes a fresh hole after all the caller parameters.
            let context = bind_with(Reduction::Conversion, &child.context, &args, fuel).ok()?;
            let mut slots: Vec<_> = (0..arity).map(Slot).collect();
            slots.push(context);
            child.context = bind_with(Reduction::Conversion, &step.context, &slots, fuel).ok()?;
            child.reverse ^= step.reverse;
            pending.push(child);
        }
    }
    Some(result)
}

// A constructor proof can depend on an entire transitive calculation.
// Compose only inside that universal equation, in its own slot space.
// Neither the induction hypothesis nor any branch fact crosses the cut.
fn compact(ir: &Program, entry: usize, proof: &mut Derivation, fuel: &mut usize) -> Option<()> {
    spend(fuel, 1).ok()?;
    match proof {
        Derivation::Rewrite {
            steps,
            through_cases: false,
        }
        | Derivation::Closure { steps, .. } => {
            *steps = flatten(
                ir.functions[entry].inputs.len(),
                std::mem::take(steps),
                fuel,
            )?;
            for step in steps {
                if let RewriteProof::Universal(child) = &mut step.proof {
                    compact(ir, step.entry, child, fuel)?;
                }
            }
        }
        Derivation::Aligned(steps) | Derivation::Inline { steps, .. } => {
            for step in steps {
                compact(ir, step.entry, &mut step.proof, fuel)?;
            }
        }
        Derivation::Staged(plan) => staged::share(ir, entry, plan, fuel)?,
        _ => {}
    }
    Some(())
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
        .or_else(|| prefix::inspect(ir, target, spec, hints, order))
        .or_else(|| prefix::with_parameters(ir, target, spec))
        .or_else(|| fold::lifted(ir, target, spec))
        .or_else(|| fold::nested(ir, target, spec, order, hints))
}

pub(in crate::proof::structural) fn directed(
    ir: &Program,
    target: usize,
    spec: usize,
    order: &mut Vec<usize>,
    hints: &[(usize, usize)],
) -> Option<Derivation> {
    attempt(ir, target, spec, order, hints, Pass::DirectedInitialization)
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
        .or_else(|| prefix::inspect(ir, target, spec, hints, order))
        .or_else(|| fold::lifted(ir, target, spec))
}

// A valid inner rewrite can destroy the input pattern of a larger
// equation. After the ordinary initialized search fails, work back
// from the calls in the requested result. A right-hand head can be
// useful if it occurs there or in the pattern of another useful rule.
// Keep the original order and helper pool. This is only a filter on
// substitutions, never a reason to accept one.
fn toward(
    ir: &Program,
    rules: Vec<Rule>,
    destination: &BTreeSet<usize>,
    call: impl Fn(usize) -> Value,
    fuel: &mut usize,
) -> Option<Vec<Rule>> {
    let mut edges = Vec::with_capacity(rules.len());
    for rule in rules {
        let head = match expose_at(ir, call(rule.spec), fuel, 64, true).ok()? {
            Apply(i, _) => i,
            _ => rule.spec,
        };
        edges.push((head, rule));
    }
    let mut needed = destination.clone();
    for _ in 0..MAX_STEPS {
        let mut next = BTreeSet::new();
        for (head, rule) in &edges {
            if needed.contains(head) {
                spend(fuel, size(&rule.pattern)).ok()?;
                callees(&rule.pattern, &mut next);
            }
        }
        let before = needed.len();
        needed.extend(next);
        if needed.len() == before {
            break;
        }
    }
    let selected: Vec<_> = edges
        .into_iter()
        .filter_map(|(head, rule)| needed.contains(&head).then_some(rule))
        .collect();
    Some(selected)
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
    let initialized = matches!(pass, Pass::Initialized | Pass::DirectedInitialization);
    let words = initialized || pass == Pass::ThroughCases;
    let reset = std::cell::OnceCell::new();
    let remainder = || reset.get_or_init(|| spine::remainder(ir, target)).as_ref();
    if initialized {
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
    if rules.is_empty() && pass != Pass::DirectedInitialization {
        return None;
    }
    let mut deps = order.clone();
    let arity = ir.functions[target].inputs.len();
    let mut steps = vec![];
    let mut trials = 0;
    let mut current = expose_at(ir, call(target), &mut fuel, 64, words).ok()?;
    let expected = expose_at(ir, call(spec), &mut fuel, 64, words).ok()?;
    // A producer can have a different, universally valid rewrite.
    // In the initialized passes prefer the actual callee in the specification
    // at the initialized site. Keep earlier proofs and rule order intact.
    let mut destination = BTreeSet::new();
    if initialized {
        let worker = remainder()?.worker;
        callees(&expected, &mut destination);
        let wanted = |rule: &Rule| rule.entry == worker && destination.contains(&rule.spec);
        if !rules.iter().any(wanted) {
            if pass != Pass::DirectedInitialization || worker == target {
                return None;
            }
            // A caller need not declare an unrestricted equality that
            // can be false. Match the actual typed call on the other
            // side, then prove the comparison at the initialized site.
            let start = &remainder()?.start;
            let f = &ir.functions[worker];
            spend(&mut fuel, size(&expected)).ok()?;
            let mut pending = vec![&expected];
            let mut candidate = None;
            while let Some(v) = pending.pop() {
                if let Apply(i, args) = v {
                    let g = &ir.functions[*i];
                    if *i != worker && args == start && g.inputs == f.inputs && g.result == f.result
                    {
                        if candidate.replace(*i).is_some_and(|j| j != *i) {
                            return None;
                        }
                    }
                    pending.extend(args);
                }
            }
            rules.push(Rule {
                entry: worker,
                spec: candidate?,
                pattern: call(worker),
            });
        }
        rules.sort_by_key(|rule| !wanted(rule));
    }
    if pass == Pass::DirectedInitialization {
        rules = toward(ir, rules, &destination, call, &mut fuel)?;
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
                    if pass == Pass::Nested && !fold::recursive(ir, rule.entry) {
                        return None;
                    }
                    fold::multi(ir, rule.entry, rule.spec, &mut next, candidates())
                })
            } else {
                discover(ir, rule.entry, rule.spec, &mut next)
                    .ok()
                    .or_else(|| {
                        if pass == Pass::ThroughCases {
                            cursor::discover(ir, rule.entry, rule.spec)
                        } else {
                            None
                        }
                    })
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
                // The current term is stable under conversion. A
                // constructor on the other side can still hide a
                // wrapper in one of its fields. Check that endpoint
                // once, without rewriting it or assuming any equation.
                let same_constructor = matches!(
                    (&current, &expected),
                    (Construct(t, k, _), Construct(u, j, _)) if t == u && k == j
                );
                if !words || steps.is_empty() || !same_constructor {
                    return None;
                }
                let rhs =
                    reduce_with(Reduction::Conversion, ir, expected, None, 96, &mut fuel).ok()?;
                if current != rhs {
                    return None;
                }
                *order = deps;
                return Some(Derivation::Rewrite {
                    steps,
                    through_cases: true,
                });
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

// Find a whole call under an unresolved test. The callee is only a
// candidate. Its replacement has to recover the *entire* other side by
// conversion, including the guards, the other arm and every operand.
pub(in crate::proof::structural) fn guarded_site(
    ir: &Program,
    target: usize,
    spec: usize,
    hints: impl FnOnce(&BTreeSet<usize>) -> Vec<(usize, usize)>,
) -> Checked<Option<(usize, usize, Value, Vec<Value>)>> {
    let mut fuel = NORMALIZATION;
    let n = ir.functions[target].inputs.len();
    let slots: Vec<_> = (0..n).map(Slot).collect();
    let current = expose(ir, Apply(target, slots.clone()), &mut fuel, DEPTH)?;
    let Branch(..) = current else { return Ok(None) };
    let mut callees_in_body = BTreeSet::new();
    callees(&current, &mut callees_in_body);
    let candidates = hints(&callees_in_body);
    if candidates.is_empty() {
        return Ok(None);
    }
    let rhs = reduce_with(
        Reduction::Conversion,
        ir,
        Apply(spec, slots.clone()),
        None,
        DEPTH,
        &mut fuel,
    )?;
    let mut pending = vec![&current];
    while let Some(value) = pending.pop() {
        spend(&mut fuel, 1)?;
        match value {
            Branch(_, _, a, b) => pending.extend([a.as_ref(), b.as_ref()]),
            Construct(_, _, xs) => pending.extend(xs),
            Apply(i, args) => {
                pending.extend(args);
                for &(f, g) in &candidates {
                    if *i != f {
                        continue;
                    }
                    spend(&mut fuel, size(&current))?;
                    let mut context = current.clone();
                    prefix::abstract_value(&mut context, value, n, &mut fuel)?;
                    let mut actual = slots.clone();
                    actual.push(Apply(g, args.clone()));
                    let term = bind_with(Reduction::Conversion, &context, &actual, &mut fuel)?;
                    if reduce_with(Reduction::Conversion, ir, term, None, DEPTH, &mut fuel)? == rhs
                    {
                        return Ok(Some((f, g, context, args.clone())));
                    }
                }
            }
            _ => {}
        }
    }
    Ok(None)
}

// A declaration about functions can apply after unwrapping different
// numbers of forwarding calls on the two sides. Retain the original
// operands for Lean. Only definitional conversion can align them.
pub(in crate::proof::structural) fn forwarded(
    ir: &Program,
    target: usize,
    spec: usize,
    hints: impl FnOnce(&BTreeSet<usize>, &BTreeSet<usize>) -> Vec<(usize, usize)>,
) -> Checked<Option<(usize, usize, Vec<Value>)>> {
    let mut fuel = NORMALIZATION;
    let mut path = |root: usize| -> Checked<Vec<(usize, Vec<Value>)>> {
        let mut calls = vec![(
            root,
            (0..ir.functions[root].inputs.len())
                .map(Slot)
                .collect::<Vec<_>>(),
        )];
        while let Some((i, xs)) = calls.last() {
            let Ok(Equations::Return(body @ Apply(..))) = &ir.functions[*i].equations else {
                break;
            };
            let Apply(j, ys) = bind_with(Reduction::Conversion, body, xs, &mut fuel)? else {
                break;
            };
            if j == target || j == spec || calls.iter().any(|(k, _)| *k == j) {
                break;
            }
            calls.push((j, ys));
        }
        Ok(calls)
    };
    let lhs = path(target)?;
    let rhs = path(spec)?;
    if lhs.len() == 1 || rhs.len() == 1 {
        return Ok(None);
    }
    let a = lhs.iter().skip(1).map(|(i, _)| *i).collect();
    let b = rhs.iter().skip(1).map(|(i, _)| *i).collect();
    let pairs = hints(&a, &b);
    for (f, xs) in lhs.into_iter().skip(1) {
        for (g, ys) in rhs.iter().skip(1) {
            if !pairs.contains(&(f, *g)) && !pairs.contains(&(*g, f)) {
                continue;
            }
            if xs.len() == ys.len() && same_terms(ir, xs.iter().zip(ys), &mut fuel)? {
                return Ok(Some((f, *g, xs)));
            }
        }
    }
    Ok(None)
}

pub(in crate::proof::structural) fn instantiate(
    term: &Value,
    args: &[Value],
    fuel: &mut usize,
) -> Checked<Value> {
    bind_with(Reduction::Conversion, term, args, fuel)
}

// Align the complete actual tuple by definitional conversion. In a
// chain the final pair can be the two contexts with the same free hole.
pub(in crate::proof::structural) fn same_terms<'a>(
    ir: &Program,
    pairs: impl Iterator<Item = (&'a Value, &'a Value)>,
    fuel: &mut usize,
) -> Checked<bool> {
    for (x, y) in pairs {
        spend(fuel, size(x) + size(y))?;
        if x != y
            && reduce_with(Reduction::Conversion, ir, x.clone(), None, DEPTH, fuel)?
                != reduce_with(Reduction::Conversion, ir, y.clone(), None, DEPTH, fuel)?
        {
            return Ok(false);
        }
    }
    Ok(true)
}

// Two complete comparisons may meet through a third implementation
// in opposite directions. Remove adjacent inverse applications only
// when their outside endpoints agree in the original slot space.
fn cancel(ir: &Program, steps: &mut Vec<Rewrite>, fuel: &mut usize) -> Option<()> {
    let mut result: Vec<Rewrite> = Vec::new();
    for step in std::mem::take(steps) {
        if let Some(prev) = result.last() {
            if prev.entry == step.entry
                && prev.reference == step.reference
                && prev.reverse != step.reverse
                && matches!(prev.proof, RewriteProof::Universal(_))
                && matches!(step.proof, RewriteProof::Universal(_))
                && prev.args.len() == step.args.len()
                && same_terms(
                    ir,
                    prev.args
                        .iter()
                        .zip(&step.args)
                        .chain([(&prev.context, &step.context)]),
                    fuel,
                )
                .ok()?
            {
                result.pop();
                continue;
            }
        }
        result.push(step);
    }
    *steps = result;
    (!steps.is_empty()).then_some(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use hale_model::proof::structural::Function;

    #[test]
    fn inverse_uses_keep_actuals_orientation_and_context() {
        let mut ir = Program::default();
        for name in ["entry", "reference", "identity"] {
            ir.functions.push(Function {
                name: name.into(),
                inputs: vec![Sort::Word],
                result: Sort::Word,
                equations: Ok(Equations::Return(Slot(0))),
            });
        }
        let identity = |x| Apply(2, vec![x]);
        let step = |reverse, arg, charge| Rewrite {
            entry: 0,
            reference: 1,
            args: vec![arg],
            reverse,
            context: Binary(Op::Add, Box::new(Slot(2)), Box::new(charge)),
            proof: RewriteProof::Universal(Derivation::Aligned(vec![])),
        };
        let count = |mut middle: Rewrite, restricted: bool| {
            if restricted {
                middle.proof = RewriteProof::Restricted {
                    lemma: Lemma {
                        params: vec![],
                        left: Slot(0),
                        right: Slot(0),
                        bits: vec![],
                        guarded: vec![],
                    },
                    steps: vec![],
                };
            }
            let mut steps = vec![
                step(false, Slot(0), Slot(1)),
                middle,
                step(false, Lit(1), Lit(0)),
            ];
            let mut fuel = NORMALIZATION;
            cancel(&ir, &mut steps, &mut fuel).unwrap();
            steps.len()
        };
        assert_eq!(
            count(step(true, identity(Slot(0)), identity(Slot(1))), false),
            1
        );
        assert_eq!(count(step(true, Slot(1), Slot(1)), false), 3);
        assert_eq!(count(step(true, Slot(0), Slot(0)), false), 3);
        assert_eq!(count(step(false, Slot(0), Slot(1)), false), 3);
        assert_eq!(count(step(true, Slot(0), Slot(1)), true), 3);
        let mut other = step(true, Slot(0), Slot(1));
        other.reference = 2;
        assert_eq!(count(other, false), 3);
    }
}
