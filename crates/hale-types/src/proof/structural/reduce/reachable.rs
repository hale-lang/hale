//! Induct over the possible *results* of a pair of right folds.
//! A step need only agree on values that a suffix can return. Keep
//! partial results symbolic until a whole constructor is closed under
//! both steps, with no restrictions on its fields or the input length.
use super::*;

#[derive(Debug)]
pub struct FoldResults {
    pub cell: ByteOutput,
    pub steps: [Value; 2],
    pub states: Vec<ResultState>,
}

#[derive(Debug)]
pub struct ResultState {
    pub parameters: Vec<Sort>,
    pub result: Value,
    pub equality: Option<Guarded>,
    pub witnesses: Vec<Value>,
}

// Slots 1..n are the free arguments and current word, in that order.
// Slot zero is the result of the recursive call. Require both folds
// to recurse on the same child with the same actual parameters.
fn transition(ir: &Program, f: usize, cell: &ByteOutput) -> Option<Value> {
    let fun = &ir.functions[f];
    let n = fun.inputs.len();
    let Equations::Cases(rows) = fun.equations.as_ref().ok()? else {
        return None;
    };
    let Apply(step, args) = &rows[cell.tag] else {
        return None;
    };
    let Apply(child, xs) = args.first()? else {
        return None;
    };
    if *child != f
        || xs.len() != n
        || xs.first() != Some(&Slot(n + cell.tail))
        || xs[1..].iter().enumerate().any(|(j, v)| *v != Slot(j + 1))
    {
        return None;
    }
    let mut actual = vec![Slot(0)];
    for arg in &args[1..] {
        let Slot(j) = *arg else { return None };
        actual.push(if j == n + 1 - cell.tail {
            Slot(n)
        } else if (1..n).contains(&j) {
            Slot(j)
        } else {
            return None;
        });
    }
    Some(Apply(*step, actual))
}

struct Search<'a> {
    ir: &'a Program,
    steps: [Value; 2],
    inputs: Vec<Sort>,
    fuel: usize,
}

impl Search<'_> {
    fn advance(&mut self, value: &Value, parameters: &[Sort]) -> Option<(Value, Option<Guarded>)> {
        let mut vars = vec![value.clone()];
        vars.extend((1..=self.inputs.len()).map(Slot));
        let mut eval = |step: &Value| {
            let call = bind_with(Reduction::Conversion, step, &vars, &mut self.fuel).ok()?;
            reduce_with(
                Reduction::Conversion,
                self.ir,
                call,
                None,
                DEPTH,
                &mut self.fuel,
            )
            .ok()
        };
        let a = eval(&self.steps[0])?;
        if !matches!(a, Construct(..)) {
            return None;
        }
        let b = eval(&self.steps[1])?;
        let equality = if a == b {
            None
        } else {
            let mut slots = self.inputs.clone();
            slots.extend_from_slice(parameters);
            Some(guarded::guarded(
                a.clone(),
                b,
                &[],
                &slots,
                &mut self.fuel,
                true,
            )?)
        };
        Some((a, equality))
    }

    // Widen only if an arbitrary value of the proposed constructor
    // steps back to that constructor and both complete results agree.
    fn closed(&mut self, output: usize, tag: usize) -> Option<ResultState> {
        let parameters = self.ir.families[output].variants[tag].1.clone();
        let fresh = self.inputs.len() + 1;
        let result = Construct(
            output,
            tag,
            (fresh..fresh + parameters.len()).map(Slot).collect(),
        );
        let (next, equality) = self.advance(&result, &parameters)?;
        let Construct(_, t, witnesses) = next else {
            return None;
        };
        (t == tag).then_some(ResultState {
            parameters,
            result,
            equality,
            witnesses,
        })
    }
}

pub(in super::super) fn discover(ir: &Program, f: usize, g: usize) -> Option<FoldResults> {
    let decl = &ir.functions[f];
    let ([Sort::Data(k), rest @ ..], Sort::Data(output)) = (&decl.inputs[..], decl.result) else {
        return None;
    };
    let tails = Capacity::tails(ir, *k)?;
    let cell = Capacity::cell(ir, *k, &tails)?;
    if tails.len() != 2
        || !ir.families[*k].variants[1 - cell.tag].1.is_empty()
        || rest.iter().any(|t| *t != Sort::Word)
    {
        return None;
    }
    let mut search = Search {
        ir,
        steps: [transition(ir, f, &cell)?, transition(ir, g, &cell)?],
        inputs: vec![Sort::Word; decl.inputs.len()],
        fuel: NORMALIZATION,
    };
    let mut initial = |i| {
        let mut args = vec![Construct(*k, 1 - cell.tag, vec![])];
        args.extend((1..decl.inputs.len()).map(Slot));
        reduce_with(
            Reduction::Conversion,
            ir,
            Apply(i, args),
            None,
            DEPTH,
            &mut search.fuel,
        )
        .ok()
    };
    let mut result = initial(f)?;
    if !matches!(&result, Construct(_, _, xs) if xs.is_empty()) || result != initial(g)? {
        return None;
    }
    let mut parameters = vec![];
    let mut states = vec![];
    let n = search.inputs.len();
    for _ in 0..CONTEXT {
        let (next, equality) = search.advance(&result, &parameters)?;
        let Construct(_, tag, fields) = &next else {
            return None;
        };
        if let Some(closed) = search.closed(output, *tag) {
            states.push(ResultState {
                parameters,
                result,
                equality,
                witnesses: fields.clone(),
            });
            states.push(closed);
            return Some(FoldResults {
                cell,
                steps: search.steps,
                states,
            });
        }
        // Each earlier step introduces new universally quantified
        // words. No register or input value is sampled or identified.
        let arity = n + parameters.len();
        let witnesses = (1..=arity).map(Slot).collect();
        states.push(ResultState {
            parameters,
            result,
            equality,
            witnesses,
        });
        let fresh = (n..=n + arity).map(Slot).collect::<Vec<_>>();
        result = bind_with(Reduction::Conversion, &next, &fresh, &mut search.fuel).ok()?;
        parameters = vec![Sort::Word; arity];
    }
    None
}
