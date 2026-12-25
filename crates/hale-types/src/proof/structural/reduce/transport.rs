//! Prove a consumer commutes with acyclic prefix builders, without
//! expanding a shared term once for every occurrence in the output.
use super::*;

pub(super) fn independent(v: &Value, slot: usize) -> bool {
    let free = |x: &Value| independent(x, slot);
    match v {
        Slot(i) => *i != slot,
        Lit(_) => true,
        Apply(_, xs) | Construct(_, _, xs) => xs.iter().all(free),
        Branch(_, test, a, b) => test.iter().all(free) && free(a) && free(b),
        Binary(_, x, y) => free(x) && free(y),
    }
}

// Only a single continuation moves. Every guard and every other
// argument must be independent of that continuation.
fn builder(v: &Value, tail: usize, tags: &[Option<usize>], helpers: &[(usize, usize)]) -> bool {
    let nested = |x: &Value| builder(x, tail, tags, helpers);
    let free = |x: &Value| independent(x, tail);
    let passes = |xs: &[Value], hole: usize| {
        xs.get(hole).is_some_and(nested) && xs.iter().enumerate().all(|(i, x)| i == hole || free(x))
    };
    match v {
        Slot(i) => *i == tail,
        Branch(_, test, a, b) => test.iter().all(free) && nested(a) && nested(b),
        Construct(_, tag, xs) => tags[*tag].is_some_and(|j| passes(xs, j)),
        Apply(f, xs) => helpers.iter().any(|(i, j)| i == f && passes(xs, *j)),
        _ => false,
    }
}

// Check the *consumer's* constructor equation: preserve the tag and
// each payload, recur on just the tail with all parameters unchanged.
fn preserving(
    arm: &Value,
    family: usize,
    tag: usize,
    fields: &[Sort],
    consumer: usize,
    arity: usize,
) -> Option<usize> {
    let child = fields.iter().position(|t| *t == Sort::Data(family))?;
    let mut xs = (arity..arity + fields.len()).map(Slot).collect::<Vec<_>>();
    let mut args = (0..arity).map(Slot).collect::<Vec<_>>();
    args[0] = xs[child].clone();
    xs[child] = Apply(consumer, args);
    (*arm == Construct(family, tag, xs)).then_some(child)
}

pub(super) fn derive(ir: &Program, target: usize, spec: usize) -> Option<Derivation> {
    let mut fuel = NORMALIZATION;
    // The final specialization uses definitional equality only.
    let mut lemma = normal_with(Reduction::Conversion, ir, target, spec, &mut fuel).ok()?;
    let (Apply(producer, _), Apply(consumer, args)) = (&lemma.left, &lemma.right) else {
        return None;
    };
    let (producer, consumer) = (*producer, *consumer);
    if producer == consumer || !matches!(args.first(), Some(Apply(i, _)) if *i == producer) {
        return None;
    }
    let Sort::Data(input) = ir.functions[target].inputs[0] else {
        return None;
    };
    let c = &ir.functions[consumer];
    let Sort::Data(output) = c.result else {
        return None;
    };
    let Ok(Equations::Cases(arms)) = &c.equations else {
        return None;
    };
    if c.inputs.first() != Some(&c.result)
        || !matches!(ir.functions[producer].equations, Ok(Equations::Cases(_)))
    {
        return None;
    }
    let tags = ir.families[output]
        .variants
        .iter()
        .enumerate()
        .map(|(i, (_, fields))| preserving(&arms[i], output, i, fields, consumer, c.inputs.len()))
        .collect::<Vec<_>>();
    let mut deps = Vec::new();
    visit(ir, producer, &mut deps, &mut BTreeSet::new()).ok()?;
    let mut helpers = Vec::new();
    for id in deps {
        let f = &ir.functions[id];
        let Ok(Equations::Return(body)) = &f.equations else {
            continue;
        };
        if f.result != c.result {
            continue;
        }
        let Some(tail) = f.inputs.iter().position(|t| *t == c.result) else {
            continue;
        };
        spend(&mut fuel, size(body)).ok()?;
        if builder(body, tail, &tags, &helpers) {
            helpers.push((id, tail));
        }
    }
    if helpers.is_empty() {
        return None;
    }
    let mode = Reduction::Transport {
        producer,
        consumer,
        helpers: &helpers,
    };
    let failed = induct_case(ir, input, &mut lemma, &mut fuel, false, mode, |_, _, _| {
        Ok(None)
    })
    .ok()?;
    if failed.is_some() {
        return None;
    }
    Some(Derivation::Transport(Box::new(Transport {
        producer,
        consumer,
        helpers,
        lemma,
    })))
}
