//! Read the state, word calls and emitted constructor at a recursive
//! worker boundary. Keep every operand ordered. The linked plan must
//! establish each call and cannot take a result from the source model.
use super::*;

/// A single input arm may read the same immutable state more than once.
/// Sharing a result requires identical argument terms for all such reads.
pub struct StreamArm {
    pub step: Step,
    pub query: Option<Vec<Value>>,
    pub helper: Option<Vec<Value>>,
    pub update: Option<Vec<Value>>,
}

/// A strict pass on the caller's history precedes the worker.
/// Each subsequent prepend uses a different, guarded pass.
pub struct Trimmed {
    pub prepare: RegisterPass,
    pub control: usize,
    pub prepend: Prepend,
}

pub struct Stream {
    pub trimmed: Option<Trimmed>,
    pub worker: usize,
    pub state: usize,
    /// None means the caller supplies history in its third argument.
    /// A retained preparation pass may transform it before the first read.
    pub empty: Option<usize>,
    pub update: usize,
    pub query: Scalar,
    pub helper: Option<usize>,
    pub initial: Vec<i64>,
    pub arms: Vec<StreamArm>,
    pub helpers: BTreeSet<usize>,
    pub masks: BTreeSet<u64>,
}

struct Projection<'p> {
    p: &'p Program,
    worker: usize,
    update: Option<usize>,
    query: Option<usize>,
    helper: Option<usize>,
    controls: usize,
    calls: Calls,
    helpers: BTreeSet<usize>,
    masks: BTreeSet<u64>,
    fuel: usize,
}

#[derive(Default)]
struct Calls {
    query: Option<Vec<Value>>,
    helper: Option<Vec<Value>>,
    update: Option<Vec<Value>>,
}

fn agree(slot: &mut Option<Vec<Value>>, xs: &[Value]) -> Option<()> {
    match slot {
        Some(old) if old != xs => None,
        Some(_) => Some(()),
        None => {
            *slot = Some(xs.to_vec());
            Some(())
        }
    }
}

impl Projection<'_> {
    fn word(&mut self, v: &Value, depth: u8) -> Option<()> {
        spend(&mut self.fuel, 1).ok()?;
        let d = depth.checked_sub(1)?;
        match v {
            Lit(_) | Slot(_) => (),
            Binary(op, x, y) => {
                if *op == Op::Rem && !matches!(**y, Lit(k) if k > 0) {
                    return None;
                }
                if let (Op::BitAnd, Lit(k)) = (op, &**y) {
                    if *k > 0 && (*k as u64 + 1).is_power_of_two() {
                        self.masks.insert(*k as u64);
                    }
                }
                self.word(x, d)?;
                self.word(y, d)?;
            }
            Branch(_, test, yes, no) => {
                for x in test.iter() {
                    self.word(x, d)?;
                }
                self.word(yes, d)?;
                self.word(no, d)?;
            }
            Apply(i, args) => {
                let f = self.p.functions.get(*i)?;
                if f.result != Sort::Word || f.inputs.len() != args.len() {
                    return None;
                }
                match f.equations.as_ref().ok()? {
                    Equations::Cases(_) => {
                        let [Slot(h), words @ ..] = args.as_slice() else {
                            return None;
                        };
                        if *h != 2 || self.query.replace(*i).is_some_and(|j| j != *i) {
                            return None;
                        }
                        for w in words {
                            self.word(w, d)?;
                        }
                        agree(&mut self.calls.query, words)?;
                    }
                    Equations::Return(_) if Some(*i) == self.helper => {
                        for x in args {
                            self.word(x, d)?;
                        }
                        agree(&mut self.calls.helper, args)?;
                    }
                    Equations::Return(body) => {
                        self.helpers.insert(*i);
                        let rhs =
                            bind_with(Reduction::Conversion, body, args, &mut self.fuel).ok()?;
                        self.word(&rhs, d)?;
                    }
                }
            }
            _ => return None,
        }
        Some(())
    }

    fn step(&mut self, v: &Value, tail: Option<usize>, depth: u8) -> Option<Step> {
        spend(&mut self.fuel, 1).ok()?;
        let d = depth.checked_sub(1)?;
        if let Branch(op, test, left, right) = v {
            for x in test.iter() {
                self.word(x, d)?;
            }
            return Some(Step::Test(
                *op,
                *test.clone(),
                Box::new(self.step(left, tail, d)?),
                Box::new(self.step(right, tail, d)?),
            ));
        }
        let Construct(k, tag, fields) = v else {
            return None;
        };
        if Sort::Data(*k) != self.p.functions[self.worker].result {
            return None;
        }
        if fields.is_empty() {
            return Some(Step::Return {
                call: None,
                output: Some((*tag, vec![])),
            });
        }
        let [head, Apply(worker, args)] = fields.as_slice() else {
            return None;
        };
        let [Slot(child), room, Apply(update, xs), rest @ ..] = args.as_slice() else {
            return None;
        };
        let [value, Slot(state), controls @ ..] = xs.as_slice() else {
            return None;
        };
        if *worker != self.worker
            || *child != tail?
            || self
                .update
                .replace(*update)
                .is_some_and(|old| old != *update)
            || controls.len() != self.controls
            || *state != 2
            || args.len() != self.p.functions[*worker].inputs.len()
        {
            return None;
        }
        self.word(head, d)?;
        self.word(value, d)?;
        for x in controls {
            self.word(x, d)?;
        }
        let words = std::iter::once(value)
            .chain(controls)
            .cloned()
            .collect::<Vec<_>>();
        agree(&mut self.calls.update, &words)?;
        let words = std::iter::once(room)
            .chain(rest)
            .cloned()
            .collect::<Vec<_>>();
        for x in &words {
            self.word(x, d)?;
        }
        Some(Step::Return {
            call: Some(words),
            output: Some((*tag, vec![Some(head.clone()), None])),
        })
    }
}

impl StateGuard {
    /// The retained frame receives the primary input, one word, the
    /// carried image, then the remaining words. Entry initializes only
    /// the empty state and an optional suffix of literal registers.
    pub fn stream(&self, p: &Program, member: usize, helper: usize) -> Option<Stream> {
        if self.state != 2
            || self.updates.len() != 1
            || !self.word_helpers(p).iter().any(|(i, _)| *i == helper)
        {
            return None;
        }
        let update = *self.updates.first()?;
        self.prepend(p, update)?;
        let flow = Stream::discover(p, member, Some(helper), 1)?;
        (flow.worker == self.worker
            && flow.update == update
            && flow.state == self.family
            && flow.empty == Some(self.empty))
        .then_some(flow)
    }
}

impl Stream {
    /// A direct prepend keeps the entire old history, so it needs
    /// neither a reset invariant nor an auxiliary arithmetic entry.
    pub fn direct(p: &Program, member: usize) -> Option<Self> {
        let flow = Self::discover(p, member, None, 0)?;
        flow.direct_head(p)?;
        Some(flow)
    }

    /// Check both the head expression and identity of the incoming tail.
    pub fn direct_head<'a>(&self, p: &'a Program) -> Option<(usize, &'a Value)> {
        let f = p.functions.get(self.update)?;
        let sort = Sort::Data(self.state);
        let Ok(Equations::Return(Construct(k, tag, fields))) = &f.equations else {
            return None;
        };
        let [head, Slot(1)] = fields.as_slice() else {
            return None;
        };
        if self.helper.is_some()
            || f.inputs != [Sort::Word, sort]
            || f.result != sort
            || *k != self.state
            || p.families[*k].variants.get(*tag)?.1 != [Sort::Word, sort]
            || !straight(head, 0)
        {
            return None;
        }
        Some((*tag, head))
    }

    /// The wrapper prepares only the history. Every word has the
    /// same source slot in the wrapper and in the recursive worker.
    pub fn trimmed(p: &Program, member: usize) -> Option<Self> {
        let f = p.functions.get(member)?;
        let Ok(Equations::Return(Apply(worker, args))) = &f.equations else {
            return None;
        };
        let g = p.functions.get(*worker)?;
        let Apply(first, xs) = args.get(2)? else {
            return None;
        };
        let [Slot(2), Slot(control)] = xs.as_slice() else {
            return None;
        };
        if f.inputs != g.inputs
            || f.result != g.result
            || args.len() != f.inputs.len()
            || *control < 3
            || f.inputs.get(*control) != Some(&Sort::Word)
            || args
                .iter()
                .enumerate()
                .any(|(i, v)| i != 2 && v != &Slot(i))
            || !matches!(g.equations, Ok(Equations::Cases(_)))
        {
            return None;
        }
        let mut flow = Self::discover(p, *worker, None, 1)?;
        let state = Sort::Data(flow.state);
        let prior = p.functions.get(*first)?;
        if prior.inputs != [state, Sort::Word]
            || prior.result != state
            || flow
                .arms
                .iter()
                .filter_map(|arm| arm.update.as_ref())
                .any(|args| args.get(1) != Some(&Slot(*control)))
        {
            return None;
        }
        let Ok(Equations::Return(Branch(_, _, reset, _))) =
            &p.functions.get(flow.update)?.equations
        else {
            return None;
        };
        let Construct(_, empty, _) = &**reset else {
            return None;
        };
        let prepend = Prepend::guarded(p, flow.update, flow.state, *empty, 0)?;
        let prepare = register_pass(p, *first)?;
        flow.trimmed = Some(Trimmed {
            prepare,
            control: *control,
            prepend,
        });
        Some(flow)
    }

    fn discover(
        p: &Program,
        member: usize,
        helper: Option<usize>,
        controls: usize,
    ) -> Option<Self> {
        let f = p.functions.get(member)?;
        let (worker, empty, initial) = match f.equations.as_ref().ok()? {
            Equations::Cases(_) if helper.is_none() => (member, None, vec![]),
            Equations::Return(Apply(worker, args)) => {
                let [Sort::Data(_), words @ ..] = f.inputs.as_slice() else {
                    return None;
                };
                let g = p.functions.get(*worker)?;
                let Construct(state, empty, fields) = args.get(2)? else {
                    return None;
                };
                if !fields.is_empty()
                    || g.inputs.get(2)? != &Sort::Data(*state)
                    || g.inputs.first()? != f.inputs.first()?
                    || f.result != g.result
                    || words.is_empty()
                    || words.iter().any(|s| *s != Sort::Word)
                    || args.len() != g.inputs.len()
                    || args.first() != Some(&Slot(0))
                    || args.get(1) != Some(&Slot(1))
                {
                    return None;
                }
                for slot in 2..f.inputs.len() {
                    if args.get(slot + 1) != Some(&Slot(slot)) {
                        return None;
                    }
                }
                let initial = args
                    .get(f.inputs.len() + 1..)?
                    .iter()
                    .map(|x| if let Lit(k) = x { Some(*k) } else { None })
                    .collect::<Option<Vec<_>>>()?;
                (*worker, Some(*empty), initial)
            }
            _ => return None,
        };
        let g = p.functions.get(worker)?;
        let [Sort::Data(input), Sort::Word, Sort::Data(state), rest @ ..] = g.inputs.as_slice()
        else {
            return None;
        };
        let Sort::Data(output) = g.result else {
            return None;
        };
        let Ok(Equations::Cases(cases)) = &g.equations else {
            return None;
        };
        let arity = g.inputs.len();
        if !linear(p, output) || arity > 31 || rest.iter().any(|s| *s != Sort::Word) {
            return None;
        }
        let mut plan = Projection {
            p,
            worker,
            update: None,
            helper,
            query: None,
            controls,
            calls: Calls::default(),
            fuel: NORMALIZATION,
            helpers: BTreeSet::new(),
            masks: BTreeSet::new(),
        };
        let variants = &p.families[*input].variants;
        if cases.len() != variants.len() {
            return None;
        }
        let mut arms = Vec::new();
        for ((_, fields), rhs) in variants.iter().zip(cases) {
            let tail = match fields.as_slice() {
                [] => None,
                [Sort::Data(j)] if j != input && linear(p, *j) => None,
                [Sort::Data(j)] if j == input => Some(arity),
                [Sort::Word, Sort::Data(j)] if j == input => Some(arity + 1),
                _ => return None,
            };
            let step = plan.step(rhs, tail, DEPTH)?;
            let Calls {
                query,
                helper,
                update,
            } = std::mem::take(&mut plan.calls);
            arms.push(StreamArm {
                step,
                query,
                helper,
                update,
            });
        }
        if helper.is_some() && !arms.iter().any(|a| a.helper.is_some()) {
            return None;
        }
        let query = accumulator::scalar(p, worker, plan.query?)?;
        if query.state != *state {
            return None;
        }
        Some(Stream {
            trimmed: None,
            worker,
            state: *state,
            empty,
            update: plan.update?,
            query,
            helper,
            initial,
            arms,
            helpers: plan.helpers,
            masks: plan.masks,
        })
    }
}
