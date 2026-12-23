//! Derive a sufficient number of iterations for a fold controlled by a
//! separate sequence. The cursor must strictly shrink, including when
//! it is returned indirectly inside another inductive result.
use super::*;
use std::collections::BTreeMap;

/// For each tag, the field carrying a residual sequence and its type.
/// Count only recursive links of the cursor itself, never wrapper nodes.
pub type Spans = BTreeMap<usize, Vec<Option<(usize, usize)>>>;

#[derive(Debug)]
pub struct Supply {
    pub spine: usize,
    pub empty: usize,
    pub link: usize,
    pub tail: usize,
    pub fold: usize,
    pub extension: usize,
    pub original: Value,
    pub extra: Value,
    pub advance: Value,
    pub exposed: Value,
    pub spans: Spans,
    pub summaries: Vec<(usize, Vec<Limit>)>,
    pub step: Limit,
}

/// Derivation of an upper bound for one result. Every call proves
/// the bound on each relevant argument before reusing the callee's law.
#[derive(Debug)]
pub enum Limit {
    Zero,
    Given(usize),
    Either(Box<Self>, Box<Self>),
    Call(usize, Vec<Self>),
    Child(usize, Vec<Self>),
}

pub fn tracked(spans: &Spans, ty: Sort) -> Option<usize> {
    match ty {
        Sort::Data(k) if spans.contains_key(&k) => Some(k),
        _ => None,
    }
}

// Infer a projection for each type reachable from an advance. Multiple
// possible cursors in the same constructor need a different invariant.
fn projections(ir: &Program, spine: usize, deps: &[usize]) -> Option<Spans> {
    let mut used = families(ir, deps);
    used.insert(spine);
    let mut spans = Spans::new();
    for k in used {
        let rows = &ir.families[k].variants;
        if k != spine
            && !rows
                .iter()
                .any(|(_, fs)| fs.iter().any(|&t| tracked(&spans, t).is_some()))
        {
            continue;
        }
        let mut tags = Vec::new();
        for (_, fields) in rows {
            let mut field = None;
            for (i, &ty) in fields.iter().enumerate() {
                if let Sort::Data(j) = ty {
                    if j == k || spans.contains_key(&j) {
                        if field.replace((i, j)).is_some() {
                            return None;
                        }
                    }
                }
            }
            tags.push(field);
        }
        spans.insert(k, tags);
    }
    Some(spans)
}

struct Bounds<'a> {
    ir: &'a Program,
    spans: &'a Spans,
    spine: usize,
    known: BTreeSet<usize>,
}

impl Bounds<'_> {
    fn limit(&self, v: &Value, current: Option<usize>, child: Option<usize>) -> Option<Limit> {
        let sub = |x| self.limit(x, current, child);
        Some(match v {
            Slot(i) => Limit::Given(*i),
            Construct(k, tag, xs) => match self.spans.get(k)?[*tag] {
                None => Limit::Zero,
                Some((j, _)) if *k != self.spine => return sub(&xs[j]),
                // Returning the matched input reconstructs its outer
                // constructor. Only its own child pays for this link.
                Some((j, _))
                    if self.ir.functions[current?].inputs[0] == Sort::Data(*k)
                        && xs[j] == Slot(child?) =>
                {
                    Limit::Given(0)
                }
                _ => return None,
            },
            Branch(_, _, a, b) => Limit::Either(sub(a)?.into(), sub(b)?.into()),
            Apply(f, args) => {
                let callee = &self.ir.functions[*f];
                let mut proofs = Vec::new();
                for (&ty, x) in callee.inputs.iter().zip(args) {
                    if tracked(self.spans, ty).is_some() {
                        proofs.push(sub(x)?);
                    }
                }
                if current == Some(*f) {
                    let child = child?;
                    if args.first() != Some(&Slot(child)) {
                        return None;
                    }
                    Limit::Child(child, proofs)
                } else if self.known.contains(f) {
                    Limit::Call(*f, proofs)
                } else {
                    return None;
                }
            }
            _ => return None,
        })
    }

    fn summary(&self, id: usize, fuel: &mut usize) -> Option<Vec<Limit>> {
        let f = &self.ir.functions[id];
        match f.equations.as_ref().ok()? {
            Equations::Return(v) => {
                spend(fuel, size(v)).ok()?;
                Some(vec![self.limit(v, None, None)?])
            }
            Equations::Cases(rows) => {
                let Sort::Data(k) = f.inputs[0] else {
                    return None;
                };
                let mut arms = Vec::new();
                for (v, (_, fields)) in rows.iter().zip(&self.ir.families[k].variants) {
                    spend(fuel, size(v)).ok()?;
                    let child = fields
                        .iter()
                        .position(|t| *t == Sort::Data(k))
                        .map(|j| j + f.inputs.len());
                    arms.push(self.limit(v, Some(id), child)?);
                }
                Some(arms)
            }
        }
    }
}

// Compare the entire step context. Nothing may inspect the remaining
// allowance or its payload except the recursive call. Each recursive
// call must use the same cursor expression, depending only on input 1.
fn calls<'a>(v: &'a Value, f: usize, tail: usize, next: &mut Option<&'a Value>) -> bool {
    if let Apply(id, xs) = v {
        if *id == f {
            if xs[0] != Slot(tail) || next.is_some_and(|n| *n != xs[1]) {
                return false;
            }
            let mut names = BTreeSet::new();
            callees(&xs[1], &mut names);
            if names.contains(&f) {
                return false;
            }
            *next = Some(&xs[1]);
            return calls(&xs[1], f, tail, next);
        }
    }
    let mut sub = |x: &'a Value| calls(x, f, tail, next);
    match v {
        Slot(i) => *i == 1,
        Lit(_) => true,
        Binary(_, a, b) => sub(a) && sub(b),
        Branch(_, test, a, b) => test.iter().all(&mut sub) && sub(a) && sub(b),
        Construct(_, _, xs) | Apply(_, xs) => xs.iter().all(sub),
    }
}

// Extension preserves at least one link per input link. It may change
// the payload: the fold is independently proved insensitive to it.
fn extends(ir: &Program, id: usize, k: usize, link: usize, tail: usize) -> Option<()> {
    let f = &ir.functions[id];
    let ty = Sort::Data(k);
    if f.inputs != [ty, ty] || f.result != ty {
        return None;
    }
    let Equations::Cases(rows) = f.equations.as_ref().ok()? else {
        return None;
    };
    let Construct(_, tag, fields) = &rows[link] else {
        return None;
    };
    (*tag == link && fields[tail] == Apply(id, vec![Slot(2 + tail), Slot(1)])).then_some(())
}

pub(super) fn derive(ir: &Program, target: usize, spec: usize) -> Option<Derivation> {
    let mut fuel = NORMALIZATION;
    let eq = normal_with(Reduction::Conversion, ir, target, spec, &mut fuel).ok()?;
    let (Apply(f, left), Apply(g, right)) = (&eq.left, &eq.right) else {
        return None;
    };
    if f != g || left.len() != 2 || left[0] != left[1] || left[1] != right[1] {
        return None;
    }
    let Apply(extend, xs) = &right[0] else {
        return None;
    };
    let decl = &ir.functions[*f];
    let Sort::Data(k) = decl.inputs[0] else {
        return None;
    };
    let rows = &ir.families[k].variants;
    if rows.len() != 2 {
        return None;
    }
    let empty = rows.iter().position(|(_, fields)| fields.is_empty())?;
    let link = 1 - empty;
    let fields = &rows[link].1;
    let tail = fields.iter().position(|t| *t == Sort::Data(k))?;
    if fields
        .iter()
        .enumerate()
        .any(|(j, &t)| j != tail && t != Sort::Word)
    {
        return None;
    }
    extends(ir, *extend, k, link, tail)?;
    if xs[0] != left[0] {
        return None;
    }
    let Equations::Cases(arms) = decl.equations.as_ref().ok()? else {
        return None;
    };
    let mut next = None;
    if !calls(&arms[link], *f, 2 + tail, &mut next) {
        return None;
    }
    let next = next?;
    let nil = Construct(k, empty, vec![]);
    let cons = Construct(k, link, (0..fields.len()).map(|j| Slot(2 + j)).collect());
    let mut normalize = |v| reduce_with(Reduction::Conversion, ir, v, None, DEPTH, &mut fuel).ok();
    // Even on an empty cursor a nonempty allowance must give the
    // identical result, without assuming the fold's own correctness.
    let done = normalize(Apply(*f, vec![nil.clone(), nil.clone()]))?;
    if done != normalize(Apply(*f, vec![cons.clone(), nil]))? {
        return None;
    }
    let advance = bind_with(Reduction::Conversion, next, &[Slot(0), cons], &mut fuel).ok()?;
    let exposed = reduce_with(
        Reduction::Conversion,
        ir,
        advance.clone(),
        None,
        DEPTH,
        &mut fuel,
    )
    .ok()?;
    let mut deps = Vec::new();
    let mut roots = BTreeSet::new();
    callees(&exposed, &mut roots);
    for id in roots {
        visit(ir, id, &mut deps, &mut BTreeSet::new()).ok()?;
    }
    let spans = projections(ir, k, &deps)?;
    let mut bounds = Bounds {
        ir,
        spans: &spans,
        spine: k,
        known: BTreeSet::new(),
    };
    let mut summaries = Vec::new();
    for id in deps {
        if tracked(&spans, ir.functions[id].result).is_some() {
            let arms = bounds.summary(id, &mut fuel)?;
            bounds.known.insert(id);
            summaries.push((id, arms));
        }
    }
    let step = bounds.limit(&exposed, None, None)?;
    Some(Derivation::Supply(Box::new(Supply {
        spine: k,
        empty,
        link,
        tail,
        fold: *f,
        extension: *extend,
        original: left[0].clone(),
        extra: xs[1].clone(),
        advance,
        exposed,
        spans,
        summaries,
        step,
    })))
}
