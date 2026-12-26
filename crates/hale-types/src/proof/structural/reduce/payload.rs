//! Bounds for a sequence returned inside a tagged result. Absence is
//! distinct from success with an empty sequence. For a fold from the
//! right, first find the shortest input that can return a payload, then
//! check every transition on an arbitrary accumulator.
use super::*;

#[derive(Debug)]
pub struct Payload {
    pub output: usize,
    pub tag: usize,
    pub field: usize,
    pub tails: Vec<Option<usize>>,
    pub proof: PayloadProof,
}

#[derive(Debug)]
pub enum PayloadProof {
    Identity,
    Parse {
        fold: usize,
        advance: usize,
        delay: usize,
        steps: Vec<Value>,
        /// The advance argument that prepends the unmodified input word.
        /// Only present when the first successful payload is empty.
        copied: Option<usize>,
    },
}

fn words(p: &Program, i: usize, first: usize) -> Option<&[Value]> {
    let f = &p.functions[i];
    let Equations::Cases(arms) = f.equations.as_ref().ok()? else {
        return None;
    };
    (f.inputs.first() == Some(&Sort::Data(first)) && f.inputs[1..].iter().all(|t| *t == Sort::Word))
        .then_some(arms)
}

// Each successful parser leaf consumes one input and either resumes or
// invokes the same fold on that very child. Test both sides of a branch.
fn leaves(v: &Value, f: &mut impl FnMut(&Value) -> Option<()>) -> Option<()> {
    if let Branch(_, _, a, b) = v {
        leaves(a, f)?;
        leaves(b, f)
    } else {
        f(v)
    }
}

impl Payload {
    pub(in super::super) fn discover(p: &Program, reference: usize) -> Option<Self> {
        let f = &p.functions[reference];
        let ([Sort::Data(input), ..], Sort::Data(output)) = (f.inputs.as_slice(), f.result) else {
            return None;
        };
        let input = *input;
        if input == output {
            return None;
        }
        // Only a unique nested sequence has an unambiguous observation.
        let variants = &p.families[output].variants;
        let mut selected = None;
        for (tag, (_, types)) in variants.iter().enumerate() {
            for (field, ty) in types.iter().enumerate() {
                if let Sort::Data(k) = ty {
                    if *k != input || selected.replace((tag, field)).is_some() {
                        return None;
                    }
                }
            }
        }
        let (tag, field) = selected?;
        let tails = Capacity::tails(p, input)?;
        let cell = Capacity::cell(p, input, &tails)?;
        let mut proof = Self {
            output,
            tag,
            field,
            tails,
            proof: PayloadProof::Identity,
        };
        if let Equations::Return(Construct(_, t, xs)) = f.equations.as_ref().ok()? {
            return (*t == tag && xs[field] == Slot(0)).then_some(proof);
        }
        // One nullary end and one nonterminal make the bounded prefix
        // check exhaustive on shape. All words remain universally bound.
        let end = proof.tails.iter().position(Option::is_none)?;
        if proof.tails.len() != 2 || !p.families[input].variants[end].1.is_empty() {
            return None;
        }
        let arms = words(p, reference, input)?;
        let empty = |v: &Value| matches!(v, Construct(k,t,_) if *k==output && *t!=tag);
        if !empty(&arms[end]) {
            return None;
        }
        let mut fold = None;
        leaves(&arms[cell.tag], &mut |arm| {
            if empty(arm) {
                return Some(());
            }
            let Apply(i, args) = arm else { return None };
            if args.first() != Some(&Slot(f.inputs.len() + cell.tail)) {
                return None;
            }
            if *i != reference && fold.replace(*i).is_some_and(|j| j != *i) {
                return None;
            }
            Some(())
        })?;
        let fold = fold?;
        let rows = words(p, fold, input)?;
        let Apply(advance, step_args) = &rows[cell.tag] else {
            return None;
        };
        let Some(Apply(i, call)) = step_args.first() else {
            return None;
        };
        let arity = p.functions[fold].inputs.len();
        if *i != fold || call.first() != Some(&Slot(arity + cell.tail)) || !empty(&rows[end]) {
            return None;
        }
        let mut fuel = NORMALIZATION;
        let mut convert = |v| reduce_with(Reduction::Conversion, p, v, None, DEPTH, &mut fuel).ok();
        let step_arms = words(p, *advance, output)?;
        let mut steps = Vec::new();
        // A nonempty payload can grow only by one constructor around
        // the previous payload. A fresh payload must start empty.
        for (t, arm) in step_arms.iter().enumerate() {
            let step = convert(arm.clone())?;
            leaves(&step, &mut |v| {
                if empty(v) {
                    return Some(());
                }
                let Construct(_, _, fields) = v else {
                    return None;
                };
                match &fields[field] {
                    Construct(_, e, _) if *e == end => Some(()),
                    Construct(_, c, xs)
                        if *c == cell.tag
                            && t == tag
                            && xs[cell.tail]
                                == Slot(p.functions[*advance].inputs.len() + field) =>
                    {
                        Some(())
                    }
                    _ => None,
                }
            })?;
            steps.push(step);
        }
        let mut xs = Construct(input, end, vec![]);
        for delay in 1..=CONTEXT {
            let mut more = vec![Slot(arity + delay), Slot(arity + delay)];
            more[cell.tail] = xs;
            xs = Construct(input, cell.tag, more);
            let mut args = vec![xs.clone()];
            args.extend((1..arity).map(Slot));
            let Construct(_, result, fields) = convert(Apply(fold, args))? else {
                return None;
            };
            if result == tag {
                // The count also permits replacing words or resetting the
                // accumulator. A slice needs an exact copy on every success
                // step and the current cell as the source of that word.
                let copied = (|| {
                    let Construct(_, initial, _) = &fields[field] else {
                        return None;
                    };
                    let Construct(_, next, values) = &steps[tag] else {
                        return None;
                    };
                    if *initial != end || *next != tag {
                        return None;
                    }
                    let Construct(_, more, output) = &values[field] else {
                        return None;
                    };
                    let word = 1 - cell.tail;
                    if *more != cell.tag {
                        return None;
                    }
                    let Slot(j) = output[word] else { return None };
                    (step_args.get(j) == Some(&Slot(arity + word))).then_some(j)
                })();
                proof.proof = PayloadProof::Parse {
                    fold,
                    advance: *advance,
                    delay,
                    steps,
                    copied,
                };
                return Some(proof);
            }
        }
        None
    }
}
