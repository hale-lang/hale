//! Infer byte-valued producers and transformations preserving that
//! property. Only the actual reference must produce bytes unconditionally.
//! The proof uses the same constructors, payload slots and decreasing
//! arguments as the already projected structural execution.
use super::{ByteOutput, Equations, Op, Proof, Sort, Value};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug)]
pub struct Summary {
    pub function: usize,
    pub requires_input: bool,
    pub arms: Vec<Step>,
}

#[derive(Debug)]
pub enum Bound {
    Literal,
    MaskLeft,
    MaskRight,
    Head,
}

#[derive(Debug)]
pub enum Step {
    Terminal,
    Emit(Bound, Box<Step>),
    Input,
    Tail,
    Either(Box<Step>, Box<Step>),
    Call {
        hypothesis: Option<usize>,
        premise: Option<Box<Step>>,
    },
}

struct Context<'a> {
    cell: &'a ByteOutput,
    result: usize,
    proved: &'a BTreeMap<usize, (Summary, BTreeSet<usize>)>,
    dependencies: BTreeSet<usize>,
    owner: usize,
    requires_input: bool,
    first_field: usize,
    arm: Option<usize>,
}

impl Context<'_> {
    fn bound(&self, v: &Value) -> Option<Bound> {
        use Value::*;
        match v {
            Lit(0..=255) => Some(Bound::Literal),
            Binary(Op::BitAnd, _, b) if matches!(**b, Lit(0..=255)) => Some(Bound::MaskRight),
            Binary(Op::BitAnd, a, _) if matches!(**a, Lit(0..=255)) => Some(Bound::MaskLeft),
            Slot(i)
                if self.requires_input
                    && self.arm == Some(self.cell.tag)
                    && *i == self.first_field + (1 - self.cell.tail) =>
            {
                Some(Bound::Head)
            }
            _ => None,
        }
    }

    fn step(&mut self, v: &Value) -> Option<Step> {
        use Value::*;
        match v {
            Construct(f, k, _) if *f == self.result && *k != self.cell.tag => Some(Step::Terminal),
            Construct(f, k, xs) if *f == self.result && *k == self.cell.tag => Some(Step::Emit(
                self.bound(&xs[1 - self.cell.tail])?,
                self.step(&xs[self.cell.tail])?.into(),
            )),
            Slot(0) if self.requires_input && self.arm.is_none() => Some(Step::Input),
            Slot(i)
                if self.requires_input
                    && self.arm == Some(self.cell.tag)
                    && *i == self.first_field + self.cell.tail =>
            {
                Some(Step::Tail)
            }
            Branch(_, _, yes, no) => {
                Some(Step::Either(self.step(yes)?.into(), self.step(no)?.into()))
            }
            Apply(i, args) => {
                let (hypothesis, needs) = if *i == self.owner {
                    // Projection and visit have already established structural
                    // descent. Only a bound child has an induction hypothesis.
                    let Slot(slot) = args.first()? else {
                        return None;
                    };
                    if self.arm.is_none() || *slot < self.first_field {
                        return None;
                    }
                    (Some(*slot), self.requires_input)
                } else {
                    self.dependencies.insert(*i);
                    (None, self.proved.get(i)?.0.requires_input)
                };
                let premise = if needs {
                    Some(self.step(args.first()?)?.into())
                } else {
                    None
                };
                Some(Step::Call {
                    hypothesis,
                    premise,
                })
            }
            _ => None,
        }
    }
}

pub(super) fn discover(proof: &Proof<'_>) -> Option<Vec<Summary>> {
    let result = proof.capacity.as_ref()?.result;
    let cell = proof.capacity.as_ref()?.byte_output(proof.program)?;
    let mut proved = BTreeMap::new();
    for &owner in &proof.order {
        let f = &proof.program.functions[owner];
        if f.result != Sort::Data(result) {
            continue;
        }
        for requires_input in [false, true] {
            if requires_input && f.inputs.first() != Some(&f.result) {
                break;
            }
            let mut ctx = Context {
                result,
                cell: &cell,
                proved: &proved,
                owner,
                requires_input,
                first_field: f.inputs.len(),
                dependencies: BTreeSet::new(),
                arm: None,
            };
            let arms = match f.equations.as_ref().ok()? {
                Equations::Return(v) => ctx.step(v).map(|s| vec![s]),
                Equations::Cases(rows) => rows
                    .iter()
                    .enumerate()
                    .map(|(i, v)| {
                        ctx.arm = Some(i);
                        ctx.step(v)
                    })
                    .collect::<Option<_>>(),
            };
            if let Some(arms) = arms {
                let needed = ctx.dependencies;
                proved.insert(
                    owner,
                    (
                        Summary {
                            function: owner,
                            requires_input,
                            arms,
                        },
                        needed,
                    ),
                );
                break;
            }
        }
    }
    let reference = proof.spec.1;
    if proved.get(&reference)?.0.requires_input {
        return None;
    }
    // Emit only summaries actually used by the result. Unrelated
    // helpers and calls buried in guards cannot affect this proof.
    let mut selected = BTreeSet::from([reference]);
    let mut steps = Vec::new();
    for i in proof.order.iter().rev() {
        if !selected.contains(i) {
            continue;
        }
        let (summary, deps) = proved.remove(i)?;
        selected.extend(deps);
        steps.push(summary);
    }
    steps.reverse();
    Some(steps)
}
