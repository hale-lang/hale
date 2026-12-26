//! Infer byte-valued producers and transformations preserving that
//! property. Only the actual reference must produce bytes unconditionally.
//! The proof uses the same constructors, payload slots and decreasing
//! arguments as the already projected structural execution.
use super::{ByteOutput, Compare, Equations, Op, Proof, Sort, Value};
use std::collections::{BTreeMap, BTreeSet};

pub mod indexed;
pub mod phase;
mod transport;
pub use transport::{Fact, Transfer, Transport};

type Proved = BTreeMap<usize, (Summary, BTreeSet<usize>)>;

/// A conditional result still exposes each required input in Lean. It
/// cannot discharge the byte precondition of the public buffer contract.
#[derive(Debug)]
pub struct Plan {
    /// Result type and cell read by the range proof, independent of any quota.
    pub output: usize,
    pub cell: ByteOutput,
    pub summaries: Vec<Summary>,
    pub transport: Option<Transport>,
}

impl Plan {
    pub fn unconditional(&self) -> bool {
        self.transport.as_ref().is_none_or(|t| t.inputs.is_empty())
    }
}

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

// Exclusion follows the exact resolved expression, including every
// argument. A check on a neighboring index is not a check on this call.
fn exclusion(guards: &[Option<Guard<'_>>], v: &Value, k: i64) -> Option<Exclusion> {
    guards.iter().enumerate().rev().find_map(|(depth, guard)| {
        let g = guard.as_ref()?;
        (g.excluded == k && g.value == v).then_some(Exclusion {
            depth,
            reversed: g.reversed,
        })
    })
}

pub(super) fn simple(v: &Value) -> Option<Bound> {
    use Value::*;
    match v {
        Lit(0..=255) => Some(Bound::Literal),
        Binary(Op::BitAnd, _, b) if matches!(**b, Lit(0..=255)) => Some(Bound::MaskRight),
        Binary(Op::BitAnd, a, _) if matches!(**a, Lit(0..=255)) => Some(Bound::MaskLeft),
        _ => None,
    }
}

fn primitive(
    v: &Value,
    proved: &Proved,
    dependencies: &mut BTreeSet<usize>,
    guards: &[Option<Guard<'_>>],
) -> Option<Bound> {
    use Value::*;
    match v {
        Apply(i, _) => {
            let Domain::Word { exception } = proved.get(i)?.0.domain else {
                return None;
            };
            let guard = match exception {
                None => None,
                Some(k) => Some(exclusion(guards, v, k)?),
            };
            dependencies.insert(*i);
            Some(Bound::Helper(guard))
        }
        _ => simple(v),
    }
}

struct Context<'a> {
    cell: &'a ByteOutput,
    result: usize,
    proved: &'a Proved,
    dependencies: BTreeSet<usize>,
    owner: usize,
    domain: Domain,
    first_field: usize,
    arm: Option<usize>,
    guards: Vec<Option<Guard<'a>>>,
}

impl<'a> Context<'a> {
    fn bound(&mut self, v: &Value) -> Option<Bound> {
        use Value::*;
        match v {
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
            _ => primitive(v, self.proved, &mut self.dependencies, &self.guards),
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

pub(super) fn discover(proof: &Proof<'_>) -> Option<Plan> {
    let plan = prove(proof, &proof.order, proof.spec.1, None)?;
    // A conditional proof needs the explicit premises of the buffer
    // adapter. Without a budget, emit only unconditional observations.
    (proof.capacity.is_some() || plan.unconditional()).then_some(plan)
}

/// A producer may need a stronger invariant internally. Re-run the same
/// field-demand analysis in its own scope. A result can discharge the
/// reader's premise only when it requires no new inputs.
pub fn producer(proof: &Proof<'_>, order: &[usize], entry: usize) -> Option<Plan> {
    use indexed::Requirement;
    let bytes = proof.bytes.as_ref()?;
    let consumer = bytes.transport.as_ref()?;
    let reference = proof.spec.1;
    if consumer.inputs != [0]
        || consumer.contracts.inputs.get(&(reference, 0)) != Some(&Requirement::Selected)
        || !order.contains(&entry)
        || proof.program.functions.get(entry)?.result != Sort::Data(proof.family)
    {
        return None;
    }
    let family = proof.family;
    let exact = bytes.output == family;
    if !exact {
        // Only project recursive children and scalar fields. A nested
        // consumer predicate would need its own implication proof.
        for &(tag, j) in consumer.fields.get(&family)? {
            let ty = proof.program.families[family].variants[tag].1[j];
            if matches!(ty,Sort::Data(k) if k != family) {
                return None;
            }
        }
    }
    let result = prove(proof, order, entry, Some(consumer))?;
    if !result.unconditional() {
        return None;
    }
    if !exact {
        let supplied = result.transport.as_ref()?;
        // Extra fields are harmless. Do not silently change an existing
        // field from a byte to a bit or a signed range (or vice versa).
        for &(tag, j) in consumer.fields.get(&family)? {
            let key = (family, tag, j);
            if supplied.bits.contains(&key) != consumer.bits.contains(&key)
                || supplied.contracts.fields.get(&key) != consumer.contracts.fields.get(&key)
            {
                return None;
            }
        }
    }
    Some(result)
}

fn prove(
    proof: &Proof<'_>,
    order: &[usize],
    reference: usize,
    seed: Option<&Transport>,
) -> Option<Plan> {
    let ir = proof.program;
    let Sort::Data(result) = ir.functions[proof.spec.1].result else {
        return None;
    };
    let cell = super::Capacity::cell(ir, result, &super::Capacity::tails(ir, result)?)?;
    let mut proved = BTreeMap::new();
    for &owner in order {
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
    let (transport, mut selected) = if matches!(
        proved.get(&reference).map(|(summary, _)| summary.domain),
        Some(Domain::Stream {
            requires_input: false
        })
    ) {
        (None, BTreeSet::from([reference]))
    } else {
        let (transfer, scalars) =
            transport::discover(proof, &proved, order, reference, seed, result, &cell)?;
        (Some(transfer), scalars)
    };
    // Emit only summaries actually used by the result. Unrelated
    // helpers and calls buried in guards cannot affect this proof.
    let mut steps = Vec::new();
    for i in order.iter().rev() {
        if !selected.contains(i) {
            continue;
        }
        let (summary, deps) = proved.remove(i)?;
        selected.extend(deps);
        steps.push(summary);
    }
    steps.reverse();
    Some(Plan {
        output: result,
        cell,
        summaries: steps,
        transport,
    })
}
