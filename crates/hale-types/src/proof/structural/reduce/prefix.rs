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
    let mut residual = |i| reduce(ir, Apply(i, vec![Slot(0)]), None, 96, fuel).ok();
    let lemma = Lemma {
        left: residual(target)?,
        right: residual(spec)?,
        params: vec![],
        bits: vec![],
        guarded: vec![],
    };
    let mut cases = vec![];
    let mut tags = vec![];
    for _ in 0..MAX_DEPTH {
        if cases.len() + stops.len() + 1 > MAX_CASES {
            return None;
        }
        for &end in &stops {
            tags.push(end);
            let mut fields = vec![];
            let input = pattern(ir, family, &tags, &mut fields);
            tags.pop();
            cases.push(check(ir, &lemma, input, fields, None, extended, rewrite, fuel).ok()??);
        }
        tags.push(step);
        let mut fields = vec![];
        let input = pattern(ir, family, &tags, &mut fields);
        let tail = fields.iter().position(|s| *s == Sort::Data(family))? + 1;
        if let Some(last) = check(
            ir,
            &lemma,
            input,
            fields,
            Some(tail),
            extended,
            rewrite,
            fuel,
        )
        .ok()?
        {
            cases.push(last);
            return Some(cases);
        }
    }
    None
}
