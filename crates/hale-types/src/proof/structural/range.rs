//! Infer byte-valued producers and transformations preserving that
//! property. Only the actual reference must produce bytes unconditionally.
//! The proof uses the same constructors, payload slots and decreasing
//! arguments as the already projected structural execution.
use super::{ByteOutput, Compare, Equations, Op, Proof, Sort, Value};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug)]
pub struct Summary {
    pub function: usize,
    pub domain: Domain,
    pub arms: Vec<Step>,
}

#[derive(Clone, Copy, Debug)]
pub enum Domain {
    Stream {
        requires_input: bool,
    },
    /// The only result outside the byte range may be a fixed error word.
    Word {
        exception: Option<i64>,
    },
}

#[derive(Debug)]
pub enum Bound {
    Literal,
    MaskLeft,
    MaskRight,
    Head,
    Helper(Option<Exclusion>),
}

#[derive(Debug)]
pub struct Exclusion {
    pub depth: usize,
    pub reversed: bool,
}

#[derive(Debug)]
pub enum Step {
    Byte(Bound),
    Exception,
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

struct Guard<'a> {
    value: &'a Value,
    excluded: i64,
    reversed: bool,
}

impl<'a> Guard<'a> {
    fn new(op: Compare, test: &'a [Value; 2], yes: bool) -> Option<Self> {
        match (op, yes) {
            (Compare::Ne, true) | (Compare::Eq, false) => {}
            _ => return None,
        }
        let (value, excluded, reversed) = match test {
            [value, Value::Lit(k)] => (value, *k, false),
            [Value::Lit(k), value] => (value, *k, true),
            _ => return None,
        };
        Some(Self {
            value,
            excluded,
            reversed,
        })
    }
}

struct Context<'a> {
    cell: &'a ByteOutput,
    result: usize,
    proved: &'a BTreeMap<usize, (Summary, BTreeSet<usize>)>,
    dependencies: BTreeSet<usize>,
    owner: usize,
    domain: Domain,
    first_field: usize,
    arm: Option<usize>,
    guards: Vec<Option<Guard<'a>>>,
}

impl<'a> Context<'a> {
    // Exclusion follows the exact resolved expression, including every
    // argument. A check on a neighboring index is not a check on this call.
    fn exclusion(&self, v: &Value, k: i64) -> Option<Exclusion> {
        self.guards
            .iter()
            .enumerate()
            .rev()
            .find_map(|(depth, guard)| {
                let g = guard.as_ref()?;
                (g.excluded == k && g.value == v).then_some(Exclusion {
                    depth,
                    reversed: g.reversed,
                })
            })
    }

    fn bound(&mut self, v: &Value) -> Option<Bound> {
        use Value::*;
        match v {
            Lit(0..=255) => Some(Bound::Literal),
            Binary(Op::BitAnd, _, b) if matches!(**b, Lit(0..=255)) => Some(Bound::MaskRight),
            Binary(Op::BitAnd, a, _) if matches!(**a, Lit(0..=255)) => Some(Bound::MaskLeft),
            Slot(i)
                if matches!(
                    self.domain,
                    Domain::Stream {
                        requires_input: true
                    }
                ) && self.arm == Some(self.cell.tag)
                    && *i == self.first_field + (1 - self.cell.tail) =>
            {
                Some(Bound::Head)
            }
            Apply(i, _) => {
                let Domain::Word { exception } = self.proved.get(i)?.0.domain else {
                    return None;
                };
                let guard = match exception {
                    None => None,
                    Some(k) => Some(self.exclusion(v, k)?),
                };
                self.dependencies.insert(*i);
                Some(Bound::Helper(guard))
            }
            _ => None,
        }
    }

    fn register(&mut self, k: i64) -> Option<()> {
        let Domain::Word { exception } = &mut self.domain else {
            return None;
        };
        // Recursive calls use the final uniform summary. Two distinct
        // unhandled wide words defeat the proposed postcondition.
        (*exception.get_or_insert(k) == k).then_some(())
    }

    fn step(&mut self, v: &'a Value) -> Option<Step> {
        use Value::*;
        let needs = matches!(
            self.domain,
            Domain::Stream {
                requires_input: true
            }
        );
        match v {
            Branch(op, test, yes, no) => {
                let mut arm = |flag, body| {
                    self.guards.push(Guard::new(*op, test, flag));
                    let result = self.step(body);
                    self.guards.pop();
                    result.map(Box::new)
                };
                Some(Step::Either(arm(true, yes)?, arm(false, no)?))
            }
            Construct(f, k, _) if *f == self.result && *k != self.cell.tag => Some(Step::Terminal),
            Construct(f, k, xs) if *f == self.result && *k == self.cell.tag => Some(Step::Emit(
                self.bound(&xs[1 - self.cell.tail])?,
                self.step(&xs[self.cell.tail])?.into(),
            )),
            Slot(0) if needs && self.arm.is_none() => Some(Step::Input),
            Slot(i)
                if needs
                    && self.arm == Some(self.cell.tag)
                    && *i == self.first_field + self.cell.tail =>
            {
                Some(Step::Tail)
            }
            Apply(i, args) => {
                let (hypothesis, requires_input) = if *i == self.owner {
                    // Projection and visit have established structural descent.
                    let Slot(slot) = args.first()? else {
                        return None;
                    };
                    if self.arm.is_none() || *slot < self.first_field {
                        return None;
                    }
                    (Some(*slot), needs)
                } else {
                    self.dependencies.insert(*i);
                    match self.proved.get(i)?.0.domain {
                        Domain::Stream { requires_input } => (None, requires_input),
                        Domain::Word { exception } => {
                            if let Some(b) = self.bound(v) {
                                return Some(Step::Byte(b));
                            }
                            self.register(exception?)?;
                            (None, false)
                        }
                    }
                };
                let premise = if requires_input {
                    Some(self.step(args.first()?)?.into())
                } else {
                    None
                };
                Some(Step::Call {
                    hypothesis,
                    premise,
                })
            }
            _ if matches!(self.domain, Domain::Word { .. }) => {
                if let Some(b) = self.bound(v) {
                    return Some(Step::Byte(b));
                }
                let Lit(k) = v else { return None };
                self.register(*k)?;
                Some(Step::Exception)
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
        if f.result != Sort::Data(result) && f.result != Sort::Word {
            continue;
        }
        for requires_input in [false, true] {
            if requires_input && (f.result == Sort::Word || f.inputs.first() != Some(&f.result)) {
                break;
            }
            let mut ctx = Context {
                result,
                cell: &cell,
                proved: &proved,
                owner,
                domain: if f.result == Sort::Word {
                    Domain::Word { exception: None }
                } else {
                    Domain::Stream { requires_input }
                },
                guards: Vec::new(),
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
                            domain: ctx.domain,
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
    if !matches!(
        proved.get(&reference)?.0.domain,
        Domain::Stream {
            requires_input: false
        }
    ) {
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
