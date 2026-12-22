//! Propose a common intermediate by type. Synthesizing a candidate
//! never establishes a fact about it. Recheck its entire dependency
//! closure, and prove both equations before recording the composition.
use super::*;

fn pipeline(ir: &Program, f: usize) -> Option<(usize, usize)> {
    let fun = &ir.functions[f];
    let Equations::Return(Apply(outer, args)) = fun.equations.as_ref().ok()? else {
        return None;
    };
    let (Apply(inner, xs), rest) = args.split_first()? else {
        return None;
    };
    if xs != &[Slot(0)]
        || rest.len() + 1 != fun.inputs.len()
        || !rest.iter().enumerate().all(|(i, x)| x == &Slot(i + 1))
    {
        return None;
    }
    Some((*outer, *inner))
}

// A shared producer needs no synthesis. Avoid unfolding a large
// parser, for instance, when the two consumers agree universally.
pub(super) fn precompose(
    ir: &Program,
    target: usize,
    spec: usize,
    order: &[usize],
) -> Option<Derivation> {
    let (h, p) = pipeline(ir, target)?;
    let (k, q) = pipeline(ir, spec)?;
    if p != q || !matches!(ir.functions[p].result, Sort::Data(_)) {
        return None;
    }
    let n = ir.functions[h].inputs.len();
    let call = |f| Apply(f, (0..n).map(Slot).collect());
    let outer = equation(ir, h, call(h), call(k), order).ok()?;
    Some(Derivation::Precompose { producer: p, outer })
}

pub(super) fn compose(
    ir: &Program,
    target: usize,
    spec: usize,
    order: &mut Vec<usize>,
) -> Option<Composition> {
    let (h, p) = pipeline(ir, target)?;
    let (k, q) = pipeline(ir, spec)?;
    let from = ir.functions[p].result;
    let to = ir.functions[q].result;
    let Sort::Data(_) = from else { return None };
    let n = ir.functions[h].inputs.len();
    // Check already needed functions first. Bound speculative attempts
    // independently so a failed proposal cannot block direct induction.
    let options = order
        .iter()
        .copied()
        .chain((0..ir.functions.len()).filter(|i| !order.contains(i)))
        .filter(|&i| {
            let f = &ir.functions[i];
            f.inputs == [from] && f.result == to && f.equations.is_ok()
        })
        .take(8)
        .collect::<Vec<_>>();
    for m in options {
        let mut deps = order.clone();
        if visit(ir, m, &mut deps, &mut BTreeSet::new()).is_err() {
            continue;
        }
        let actual = Apply(h, (0..n).map(Slot).collect());
        let mut expected = vec![Apply(m, vec![Slot(0)])];
        expected.extend((1..n).map(Slot));
        let Ok(outer) = equation(ir, h, actual, Apply(k, expected), &deps) else {
            continue;
        };
        let Ok(inner) = equation(
            ir,
            p,
            Apply(m, vec![Apply(p, vec![Slot(0)])]),
            Apply(q, vec![Slot(0)]),
            &deps,
        ) else {
            continue;
        };
        *order = deps;
        return Some(Composition {
            producer: p,
            consumer: h,
            intermediate: m,
            reference_producer: q,
            reference_consumer: k,
            outer,
            inner,
        });
    }
    None
}
