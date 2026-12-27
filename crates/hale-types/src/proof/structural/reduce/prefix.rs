//! Sequence induction with a discovered number of constructors per
//! step. Check every shorter terminating prefix and one arbitrary tail.
//! This changes the induction principle, never the length of the input.
use super::*;

const MAX_DEPTH: usize = 16;
const MAX_CASES: usize = 32;

type RewriteResult<'a> = dyn FnMut(&Value, usize, &mut usize) -> Checked<Option<Value>> + 'a;

fn check(
    ir: &Program,
    lemma: &Lemma,
    input: Value,
    fields: Vec<Sort>,
    tail: Option<usize>,
    extended: bool,
    rewrite: &mut RewriteResult<'_>,
    fuel: &mut usize,
) -> Checked<Option<Prefix>> {
    let h = Hypothesis::induction(lemma, tail.into_iter().collect());
    let mut eval = |v| {
        reduce(
            ir,
            bind(v, std::slice::from_ref(&input), fuel)?,
            Some(&h),
            96,
            fuel,
        )
    };
    let (mut left, right) = (eval(&lemma.left)?, eval(&lemma.right)?);
    if left != right {
        if let Some(replaced) = rewrite(&left, fields.len() + 1, fuel)? {
            left = reduce(ir, replaced, Some(&h), 96, fuel)?;
        }
    }
    let mut laws = vec![];
    let guard = if equal(&left, &right, &mut laws) {
        None
    } else if extended {
        laws.clear();
        let Some(proof) = guarded::guarded(left, right, &[], &fields, fuel, true) else {
            return Ok(None);
        };
        Some(Box::new(proof))
    } else {
        return Ok(None);
    };
    Ok(Some(Prefix {
        input,
        fields,
        tail,
        laws,
        guard,
    }))
}

// Assign distinct positions to all pattern variables, even when the
// two components have the same sort or the same starting value.
fn pattern(ir: &Program, family: usize, tags: &[usize], fields: &mut Vec<Sort>) -> Value {
    let Some((&tag, rest)) = tags.split_first() else {
        fields.push(Sort::Data(family));
        return Slot(fields.len());
    };
    let args = ir.families[family].variants[tag]
        .1
        .iter()
        .map(|t| {
            if *t == Sort::Data(family) {
                pattern(ir, family, rest, fields)
            } else {
                fields.push(*t);
                Slot(fields.len())
            }
        })
        .collect();
    Construct(family, tag, args)
}

pub(super) fn search(ir: &Program, target: usize, spec: usize) -> Option<Vec<Prefix>> {
    let mut fuel = 131072;
    discover(ir, target, spec, false, &mut |_, _, _| Ok(None), &mut fuel)
}

pub(super) fn guarded_cases(ir: &Program, target: usize, spec: usize) -> Option<Derivation> {
    let mut fuel = 131072;
    let cases = discover(ir, target, spec, true, &mut |_, _, _| Ok(None), &mut fuel)?;
    cases
        .iter()
        .any(|case| case.guard.is_some())
        .then_some(Derivation::Prefixes(cases))
}

pub(super) fn using(
    ir: &Program,
    target: usize,
    spec: usize,
    rewrite: &mut RewriteResult<'_>,
    fuel: &mut usize,
) -> Option<Vec<Prefix>> {
    discover(ir, target, spec, true, rewrite, fuel)
}

fn discover(
    ir: &Program,
    target: usize,
    spec: usize,
    extended: bool,
    rewrite: &mut RewriteResult<'_>,
    fuel: &mut usize,
) -> Option<Vec<Prefix>> {
    let [Sort::Data(family)] = ir.functions[target].inputs[..] else {
        return None;
    };
    let mut residual = |i| reduce(ir, Apply(i, vec![Slot(0)]), None, 96, fuel).ok();
    let lemma = Lemma {
        left: residual(target)?,
        right: residual(spec)?,
        params: vec![],
        bits: vec![],
        guarded: vec![],
    };
    enumerate(ir, family, &[], |input, fields, tail| {
        check(ir, &lemma, input, fields, tail, extended, rewrite, fuel)
    })
}

// A concrete suffix could cause the kernel to enter the next stage
// on both sides of a conversion. Generalize only when symbolic reduction
// still reaches the very same equation on an arbitrary replacement.
fn conversion(
    ir: &Program,
    mode: Reduction<'_>,
    left: Value,
    right: &Value,
    hole: usize,
    fuel: &mut usize,
) -> Checked<Conversion> {
    let mut pending = vec![right];
    while let Some(v) = pending.pop() {
        spend(fuel, 1)?;
        match v {
            Branch(_, _, a, b) => pending.extend([a.as_ref(), b.as_ref()]),
            Apply(_, xs) => {
                if let Some(t @ Construct(family, ..)) = xs.first() {
                    spend(fuel, 2 * size(&left) + size(right) + size(t))?;
                    let mut x = left.clone();
                    staged::replace(&mut x, t, hole);
                    if x != left {
                        let mut y = right.clone();
                        staged::replace(&mut y, t, hole);
                        if reduce_with(mode, ir, x.clone(), None, DEPTH, fuel)? == y {
                            return Ok(Conversion::Reduce {
                                left: x,
                                right: y,
                                suffix: Some((Sort::Data(*family), t.clone())),
                            });
                        }
                    }
                }
                pending.extend(xs);
            }
            _ => {}
        }
    }
    spend(fuel, size(right))?;
    Ok(Conversion::Reduce {
        left,
        right: right.clone(),
        suffix: None,
    })
}

// Two readers can inspect different numbers of constructors before
// invoking the same downstream computation. Check its arguments without
// expanding it on the residual input. All shorter endings must agree too.
pub(super) fn inspect(ir: &Program, target: usize, spec: usize) -> Option<Derivation> {
    let f = &ir.functions[target];
    let (&Sort::Data(family), params) = f.inputs.split_first()? else {
        return None;
    };
    let output @ Sort::Data(_) = f.result else {
        return None;
    };
    let dependencies = |id| {
        let mut deps = vec![];
        visit(ir, id, &mut deps, &mut BTreeSet::new()).ok()?;
        Some(
            deps.into_iter()
                .filter(|&i| ir.functions[i].result == output)
                .collect::<BTreeSet<_>>(),
        )
    };
    let mut shared = dependencies(target)?;
    let other = dependencies(spec)?;
    shared.retain(|&i| i != target && i != spec && other.contains(&i));
    if shared.is_empty() {
        return None;
    }
    let mut fuel = NORMALIZATION;
    let cases = enumerate(ir, family, params, |input, fields, _| {
        let mut eval = |i| {
            let args = std::iter::once(input.clone())
                .chain((1..f.inputs.len()).map(Slot))
                .collect();
            let mut path = vec![];
            let mut old = Apply(i, args);
            // Expand the producer before taking a bounded number of
            // consumer steps. Each path starts with the actual call.
            for count in std::iter::once(0).chain(std::iter::repeat_n(2, MAX_CASES)) {
                let mode = Reduction::Retain(&shared, output, count);
                spend(&mut fuel, size(&old))?;
                let next = reduce_with(mode, ir, old.clone(), None, DEPTH, &mut fuel)?;
                if next == old {
                    if count == 0 {
                        continue;
                    }
                    break;
                }
                path.push(conversion(
                    ir,
                    mode,
                    old,
                    &next,
                    fields.len() + 1,
                    &mut fuel,
                )?);
                old = next;
            }
            Ok::<_, Failure>((path, old))
        };
        let (lhs, left) = eval(target)?;
        let (rhs, right) = eval(spec)?;
        let mut paths = [lhs, rhs];
        let guard = if left == right {
            None
        } else {
            // Keep the ordinary comparison and its budget first. Hold
            // the operands for a retry only when the reader has a
            // strict prefix and the copy fits the remaining allowance.
            let cost = size(&left) + size(&right);
            let retry = alignment(ir, &left, &right)
                .filter(|_| cost <= fuel)
                .map(|hint| (hint, [left.clone(), right.clone()]));
            let mut proof = guarded::guarded(left, right, &[], &fields, &mut fuel, true);
            if let (None, Some((hint, ends))) = (&proof, retry) {
                spend(&mut fuel, cost)?;
                proof = advance(ir, hint, ends, &mut paths, &fields, &mut fuel)?;
            }
            let Some(proof) = proof else { return Ok(None) };
            Some(proof)
        };
        Ok(Some(Inspection {
            input,
            fields,
            paths,
            guard,
        }))
    })?;
    Some(Derivation::Inspect(cases))
}

// Reserve the caller parameters before allocating the constructor fields.
fn enumerate<T>(
    ir: &Program,
    family: usize,
    params: &[Sort],
    mut try_case: impl FnMut(Value, Vec<Sort>, Option<usize>) -> Checked<Option<T>>,
) -> Option<Vec<T>> {
    let mut step = None;
    let mut stops = vec![];
    for (i, (_, args)) in ir.families[family].variants.iter().enumerate() {
        match args.iter().filter(|t| **t == Sort::Data(family)).count() {
            0 => stops.push(i),
            1 if step.is_none() => step = Some(i),
            _ => return None,
        }
    }
    let step = step?;
    if stops.is_empty() {
        return None;
    }
    let mut cases = vec![];
    let mut tags = vec![];
    for _ in 0..MAX_DEPTH {
        if cases.len() + stops.len() + 1 > MAX_CASES {
            return None;
        }
        for &end in &stops {
            tags.push(end);
            let mut fields = params.to_vec();
            let input = pattern(ir, family, &tags, &mut fields);
            tags.pop();
            cases.push(try_case(input, fields, None).ok()??);
        }
        tags.push(step);
        let mut fields = params.to_vec();
        let input = pattern(ir, family, &tags, &mut fields);
        let tail = fields
            .iter()
            .enumerate()
            .skip(params.len())
            .find(|(_, s)| **s == Sort::Data(family))?
            .0
            + 1;
        if let Some(last) = try_case(input, fields, Some(tail)).ok()? {
            cases.push(last);
            return Some(cases);
        }
    }
    None
}

// Two calls of the same reader may begin at different positions in
// a concrete prefix. Advance the earlier call only as far as the exact
// suffix found on the other side. This proposes a conversion, not an
// assumption about how many steps actually run.
struct Alignment {
    side: usize,
    worker: usize,
    steps: usize,
    changed_test: bool,
}

fn alignment(ir: &Program, mut a: &Value, mut b: &Value) -> Option<Alignment> {
    let mut changed_test = false;
    while let (Branch(c, x, yes, no), Branch(d, y, t, e)) = (a, b) {
        if c != d {
            return None;
        }
        changed_test |= x != y;
        (a, b) = if yes == t {
            (no, e)
        } else if no == e {
            (yes, t)
        } else {
            return None;
        };
    }
    let (Apply(i, xs), Apply(j, ys)) = (a, b) else {
        return None;
    };
    if i != j || !matches!(ir.functions[*i].equations, Ok(Equations::Cases(_))) {
        return None;
    }
    let Sort::Data(k) = *ir.functions[*i].inputs.first()? else {
        return None;
    };
    let count = |mut longer: &Value, shorter: &Value| {
        for n in 1..=MAX_DEPTH {
            let Construct(family, tag, fields) = longer else {
                return None;
            };
            if *family != k {
                return None;
            }
            let mut tails = ir.families[k].variants[*tag]
                .1
                .iter()
                .enumerate()
                .filter(|(_, s)| **s == Sort::Data(k));
            let (pos, _) = tails.next()?;
            if tails.next().is_some() {
                return None;
            }
            longer = fields.get(pos)?;
            if longer == shorter {
                return Some(n);
            }
        }
        None
    };
    let (x, y) = (xs.first()?, ys.first()?);
    [(x, y), (y, x)]
        .into_iter()
        .enumerate()
        .find_map(|(side, (long, short))| {
            Some(Alignment {
                side,
                worker: *i,
                steps: count(long, short)?,
                changed_test,
            })
        })
}

// Check each constructor separately. A single definitional equality
// can force evaluation past the common suffix on concrete inputs.
// No induction hypothesis or unchecked lower bound enters the chain.
fn advance(
    ir: &Program,
    Alignment {
        side,
        worker,
        steps,
        changed_test,
    }: Alignment,
    mut ends: [Value; 2],
    paths: &mut [Vec<Conversion>; 2],
    fields: &[Sort],
    fuel: &mut usize,
) -> Checked<Option<Guarded>> {
    if changed_test {
        // An unequal branch test is only a hint. Prove a word equation
        // without taking either branch as a hypothesis, then recheck
        // the entire guard path before consuming any constructors.
        let Some((from, to)) = guard_words(&ends[side], &ends[1 - side]) else {
            return Ok(None);
        };
        if size(from) <= size(to) {
            return Ok(None);
        }
        spend(fuel, size(&ends[side]) + size(from) + size(to))?;
        let Some(equation) = guarded::guarded(from.clone(), to.clone(), &[], fields, fuel, true)
        else {
            return Ok(None);
        };
        let mut context = ends[side].clone();
        let hole = fields.len() + 1;
        abstract_word(&mut context, from, hole, fuel)?;
        let mut args = (0..hole).map(Slot).collect::<Vec<_>>();
        args.push(to.clone());
        ends[side] = bind_with(Reduction::Conversion, &context, &args, fuel)?;
        if !alignment(ir, &ends[0], &ends[1]).is_some_and(|a| {
            !a.changed_test && a.side == side && a.worker == worker && a.steps == steps
        }) {
            return Ok(None);
        }
        paths[side].push(Conversion::Word {
            context,
            equation: Box::new(equation),
        });
    }
    let mode = Reduction::Advance(worker, 1);
    for _ in 0..steps {
        let old = &ends[side];
        spend(fuel, size(old))?;
        let next = reduce_with(mode, ir, old.clone(), None, DEPTH, fuel)?;
        if old == &next {
            return Ok(None);
        }
        let prev = std::mem::replace(&mut ends[side], next);
        paths[side].push(conversion(
            ir,
            mode,
            prev,
            &ends[side],
            fields.len() + 1,
            fuel,
        )?);
    }
    let [x, y] = ends;
    Ok(guarded::aligned(x, y, fields, fuel))
}

// Seek one pair of word expressions under matching comparisons and
// operators. A disagreement outside this pair must disappear under
// the very same substitution or the caller will reject the candidate.
fn word_pair<'a>(x: &'a Value, y: &'a Value) -> Option<(&'a Value, &'a Value)> {
    if x == y {
        return None;
    }
    match (x, y) {
        (Branch(op, t, a, b), Branch(other, u, c, d)) if op == other => word_pair(&t[0], &u[0])
            .or_else(|| word_pair(&t[1], &u[1]))
            .or_else(|| word_pair(a, c))
            .or_else(|| word_pair(b, d)),
        (Binary(op, a, b), Binary(other, c, d)) if op == other => {
            word_pair(a, c).or_else(|| word_pair(b, d))
        }
        (Binary(..), Binary(..)) => Some((x, y)),
        _ => None,
    }
}

fn guard_words<'a>(mut x: &'a Value, mut y: &'a Value) -> Option<(&'a Value, &'a Value)> {
    while let (Branch(_, a, t, f), Branch(_, b, u, g)) = (x, y) {
        if a != b {
            return word_pair(&a[0], &b[0]).or_else(|| word_pair(&a[1], &b[1]));
        }
        (x, y) = if t == u { (f, g) } else { (t, u) };
    }
    None
}

// Unlike suffix abstraction, include arithmetic operands and tests.
fn abstract_word(v: &mut Value, from: &Value, hole: usize, fuel: &mut usize) -> Checked<()> {
    spend(fuel, 1)?;
    if v == from {
        *v = Slot(hole);
        return Ok(());
    }
    let mut visit = |v: &mut Value| abstract_word(v, from, hole, fuel);
    match v {
        Slot(_) | Lit(_) => (),
        Apply(_, xs) | Construct(_, _, xs) => {
            for x in xs {
                visit(x)?;
            }
        }
        Binary(_, x, y) => {
            visit(x)?;
            visit(y)?;
        }
        Branch(_, args, t, f) => {
            for a in args.iter_mut() {
                visit(a)?;
            }
            visit(t)?;
            visit(f)?;
        }
    }
    Ok(())
}
