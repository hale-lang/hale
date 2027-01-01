//! Determine whether a context around a reader returns a prefix of
//! the reader's payload. Its terminal may change independently.
use super::*;

/// One universal relation, quantified over all auxiliary arguments.
#[derive(Debug)]
pub struct PrefixStep<'a> {
    pub function: usize,
    pub input: usize,
    pub args: &'a [Value],
    pub arms: Vec<PrefixArm<'a>>,
}

#[derive(Debug)]
pub enum PrefixArm<'a> {
    Empty,
    Identity,
    Next(&'a [Value]),
    Select(Box<Self>, Box<Self>),
}

struct Frame<'a> {
    family: usize,
    cell: &'a ByteOutput,
    input: usize,
    function: usize,
    first_field: usize,
    tag: usize,
}

impl Frame<'_> {
    fn arm<'a>(&self, v: &'a Value) -> Option<PrefixArm<'a>> {
        match v {
            Slot(i) if *i == self.input => Some(PrefixArm::Identity),
            Branch(_, _, yes, no) => Some(PrefixArm::Select(
                Box::new(self.arm(yes)?),
                Box::new(self.arm(no)?),
            )),
            Construct(k, tag, _) if *k == self.family && *tag != self.cell.tag => {
                Some(PrefixArm::Empty)
            }
            Construct(k, tag, fields)
                if *k == self.family
                    && *tag == self.cell.tag
                    && self.input == 0
                    && self.tag == self.cell.tag =>
            {
                // One unchanged head, followed by the result for this
                // very tail. Other registers may evolve at every cell.
                let tail = self.cell.tail;
                let Apply(next, args) = &fields[tail] else {
                    return None;
                };
                (*next == self.function
                    && fields[1 - tail] == Slot(self.first_field + 1 - tail)
                    && args.first() == Some(&Slot(self.first_field + tail)))
                .then_some(PrefixArm::Next(&args[1..]))
            }
            _ => None,
        }
    }
}

fn step<'a>(
    ir: &'a Program,
    result: usize,
    cell: &ByteOutput,
    i: usize,
    args: &'a [Value],
) -> Option<PrefixStep<'a>> {
    let f = &ir.functions[i];
    let Equations::Cases(rows) = f.equations.as_ref().ok()? else {
        return None;
    };
    if f.result != Sort::Data(result) {
        return None;
    }
    // A forwarding arm selects the relevant parameter. A step
    // emitting a cell must descend on the matched input itself.
    f.inputs.iter().enumerate().find_map(|(input, ty)| {
        if ty != &f.result {
            return None;
        }
        let arms = rows
            .iter()
            .enumerate()
            .map(|(tag, row)| {
                Frame {
                    family: result,
                    cell,
                    input,
                    function: i,
                    first_field: f.inputs.len(),
                    tag,
                }
                .arm(row)
            })
            .collect::<Option<Vec<_>>>()?;
        Some(PrefixStep {
            function: i,
            input,
            args,
            arms,
        })
    })
}

/// Follow only the result path, not an arbitrary call in the body.
/// Slots map back to the original public inputs. Computing on a word
/// breaks this mapping, even when both implementations do it identically.
pub(crate) fn delivered(ir: &Program, subject: usize) -> Option<(Capacity, Vec<PrefixStep<'_>>)> {
    let f = &ir.functions[subject];
    let Sort::Data(result) = f.result else {
        return None;
    };
    let Equations::Return(body) = f.equations.as_ref().ok()? else {
        return None;
    };
    let cell = Capacity::cell(ir, result, &Capacity::tails(ir, result)?)?;
    let mut value = body;
    let mut steps = Vec::new();
    let mut slots = (0..f.inputs.len()).map(Some).collect::<Vec<_>>();
    for _ in 0..CONTEXT {
        let Apply(i, args) = value else { return None };
        let original = |v: &Value| match v {
            Slot(k) => slots.get(*k).copied().flatten(),
            _ => None,
        };
        if let Equations::Return(body) = ir.functions[*i].equations.as_ref().ok()? {
            slots = args.iter().map(original).collect();
            value = body;
            continue;
        }
        if !steps.is_empty() {
            if let Some(mut bound) = crate::proof::structural::discover_capacity(ir, *i, true) {
                let n = original(args.get(bound.budget)?)?;
                if !(1..MAX_INPUTS).contains(&n) || f.inputs.get(n) != Some(&Sort::Word) {
                    return None;
                }
                bound.subject = subject;
                bound.budget = n;
                return Some((bound, steps));
            }
        }
        let frame = step(ir, result, &cell, *i, args)?;
        value = args.get(frame.input)?;
        steps.push(frame);
    }
    None
}

/// Return the outside-in chain ending at the unique result hole. The
/// previously checked reader path contains only strict applications.
pub fn payload_prefix<'a>(p: &'a Proof<'_>, site: &'a ReaderUse) -> Option<Vec<PrefixStep<'a>>> {
    let capacity = p.capacity.as_ref()?;
    let cell = capacity.byte_output(p.program)?;
    let functions = &p.program.functions;
    let hole = functions[*site.path.first()?].inputs.len();
    let mut path = vec![];
    let mut value = &site.context;
    while let Apply(i, args) = value {
        if path.len() == CONTEXT {
            return None;
        }
        let step = step(p.program, capacity.result, &cell, *i, args)?;
        value = &args[step.input];
        path.push(step);
    }
    (!path.is_empty() && value == &Slot(hole)).then_some(path)
}

/// One arm invokes a bounded consumer. Every other arm returns a
/// terminal. The argument here belongs to the match, before tracing
/// it back to the public signature.
#[derive(Debug)]
pub struct QuotaCase {
    pub function: usize,
    pub arm: usize,
    pub argument: usize,
}

// Follow complete results, including wrappers which construct the
// scrutinee. Constructor fields are not caller arguments. In particular
// a word stored in a successful result cannot witness a public quota.
pub(crate) fn dispatched(
    ir: &Program,
    subject: usize,
) -> Option<(Capacity, QuotaCase, Vec<PrefixStep<'_>>)> {
    let f = &ir.functions[subject];
    let Sort::Data(result) = f.result else {
        return None;
    };
    let mut slots = (0..f.inputs.len()).map(Some).collect::<Vec<_>>();
    let mut function = subject;
    for _ in 0..CONTEXT {
        let g = &ir.functions[function];
        let rows = match g.equations.as_ref().ok()? {
            Equations::Return(Apply(i, args)) => {
                slots = args
                    .iter()
                    .map(|v| match v {
                        Slot(k) => slots.get(*k).copied().flatten(),
                        _ => None,
                    })
                    .collect();
                function = *i;
                continue;
            }
            Equations::Cases(rows) => rows,
            _ => return None,
        };
        let tails = Capacity::tails(ir, result)?;
        let mut consumer = None;
        for (tag, row) in rows.iter().enumerate() {
            match row {
                Construct(k, t, _) if *k == result && tails.get(*t)?.is_none() => {}
                Apply(i, args) if consumer.is_none() && *i != function => {
                    consumer = Some((tag, *i, args));
                }
                _ => return None,
            }
        }
        let (arm, callee, args) = consumer?;
        let (mut c, steps) = crate::proof::structural::discover_capacity(ir, callee, true)
            .map(|c| (c, vec![]))
            .or_else(|| delivered(ir, callee))?;
        let Slot(argument) = *args.get(c.budget)? else {
            return None;
        };
        let budget = (*slots.get(argument)?)?;
        if !(1..MAX_INPUTS).contains(&budget) || f.inputs[budget] != Sort::Word {
            return None;
        }
        c.subject = subject;
        c.budget = budget;
        let case = QuotaCase {
            function,
            arm,
            argument,
        };
        return Some((c, case, steps));
    }
    None
}
