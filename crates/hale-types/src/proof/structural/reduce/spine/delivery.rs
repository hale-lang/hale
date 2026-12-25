//! Determine whether a context around a reader returns a prefix of
//! the reader's payload. Its terminal may change independently.
use super::*;

/// One universal relation, quantified over all auxiliary arguments.
pub struct PrefixStep<'a> {
    pub function: usize,
    pub input: usize,
    pub args: &'a [Value],
    pub arms: Vec<PrefixArm<'a>>,
}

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
        let f = &functions[*i];
        let Equations::Cases(rows) = f.equations.as_ref().ok()? else {
            return None;
        };
        if f.result != Sort::Data(capacity.result) {
            return None;
        }
        // A forwarding arm selects the relevant parameter. A step
        // emitting a cell must descend on the matched input itself.
        let step = f.inputs.iter().enumerate().find_map(|(input, ty)| {
            if ty != &f.result {
                return None;
            }
            let arms = rows
                .iter()
                .enumerate()
                .map(|(tag, row)| {
                    Frame {
                        family: capacity.result,
                        cell: &cell,
                        input,
                        function: *i,
                        first_field: f.inputs.len(),
                        tag,
                    }
                    .arm(row)
                })
                .collect::<Option<Vec<_>>>()?;
            Some(PrefixStep {
                function: *i,
                input,
                args,
                arms,
            })
        })?;
        value = &args[step.input];
        path.push(step);
    }
    (!path.is_empty() && value == &Slot(hole)).then_some(path)
}
