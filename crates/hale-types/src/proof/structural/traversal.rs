//! Bound a composition of structural traversals by the sequence it
//! consumes. A constructor may discard the input, but every path that
//! emits a cell must recurse on the same direct child.
use super::{Capacity, Equations, Program, Sort, Value};
use Value::*;

#[derive(Debug)]
pub struct Traversal<'a> {
    pub output: usize,
    pub tails: Vec<Option<usize>>,
    /// Outermost first. The input of the last stage is the measured value.
    pub stages: Vec<Stage<'a>>,
    pub prepared: Option<Prepared>,
}

#[derive(Debug)]
pub struct Prepared {
    pub tag: usize,
    pub field: usize,
    pub producer: usize,
}

#[derive(Debug)]
pub struct Stage<'a> {
    pub function: usize,
    pub args: &'a [Value],
    pub input: usize,
    pub tails: Vec<Option<usize>>,
    pub arms: &'a [Value],
}

fn respects(v: &Value, worker: usize, child: Option<usize>, tails: &[Option<usize>]) -> bool {
    let next = |v: &Value| {
        matches!(v, Apply(f, args) if *f == worker
        && matches!(args.first(), Some(Slot(s)) if Some(*s) == child))
    };
    match v {
        Branch(_, _, yes, no) => {
            respects(yes, worker, child, tails) && respects(no, worker, child, tails)
        }
        Construct(_, tag, args) => match tails[*tag] {
            Some(tail) => next(&args[tail]),
            None => true,
        },
        _ => next(v),
    }
}

impl<'a> Traversal<'a> {
    pub(super) fn discover(p: &'a Program, reference: usize) -> Option<Self> {
        let f = &p.functions[reference];
        let Sort::Data(output) = f.result else {
            return None;
        };
        let tails = Capacity::tails(p, output)?;
        if !tails.iter().any(Option::is_some) {
            return None;
        }
        // A tagged input may select one pipeline. All other tags must
        // return a terminal. They receive a zero bound, never a payload.
        let (tag, mut current) = match f.equations.as_ref().ok()? {
            Equations::Return(v) => (None, v),
            Equations::Cases(rows) => {
                let mut body = None;
                for (tag, v) in rows.iter().enumerate() {
                    if !matches!(v, Construct(_, k, _) if tails[*k].is_none()) {
                        if body.replace((Some(tag), v)).is_some() {
                            return None;
                        }
                    }
                }
                body?
            }
        };
        let mut stages = Vec::new();
        let prepared = loop {
            // Stop at the exact expression whose length will be stated.
            // There is no length premise about the producer's own input.
            match (tag, current) {
                (None, Slot(0)) => break None,
                (Some(tag), Apply(producer, args)) if matches!(args.as_slice(), [Slot(_)]) => {
                    let Slot(i) = args[0] else { return None };
                    let field = i.checked_sub(f.inputs.len())?;
                    break Some(Prepared {
                        tag,
                        field,
                        producer: *producer,
                    });
                }
                _ => (),
            }
            let Apply(worker, args) = current else {
                return None;
            };
            let stage = &p.functions[*worker];
            let Sort::Data(input) = *stage.inputs.first()? else {
                return None;
            };
            let Equations::Cases(arms) = stage.equations.as_ref().ok()? else {
                return None;
            };
            let input_tails = Capacity::tails(p, input)?;
            if stage.result != f.result || !input_tails.iter().any(Option::is_some) {
                return None;
            }
            for (row, tail) in arms.iter().zip(&input_tails) {
                if !respects(row, *worker, tail.map(|i| stage.inputs.len() + i), &tails) {
                    return None;
                }
            }
            stages.push(Stage {
                function: *worker,
                args,
                input,
                tails: input_tails,
                arms,
            });
            current = args.first()?;
        };
        (stages.len() >= 2).then_some(Self {
            output,
            tails,
            stages,
            prepared,
        })
    }
}
