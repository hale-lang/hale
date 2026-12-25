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

pub struct Stream {
    pub worker: usize,
    pub state: usize,
    pub empty: usize,
    pub update: usize,
    pub query: Scalar,
    pub helper: usize,
    pub initial: Vec<i64>,
    pub arms: Vec<StreamArm>,
    pub helpers: BTreeSet<usize>,
    pub masks: BTreeSet<u64>,
}

struct Projection<'p> {
    p: &'p Program,
    guard: &'p StateGuard,
    update: usize,
    query: Option<usize>,
    helper: usize,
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
                        if *h != self.guard.state || self.query.replace(*i).is_some_and(|j| j != *i)
                        {
                            return None;
                        }
                        for w in words {
                            self.word(w, d)?;
                        }
                        agree(&mut self.calls.query, words)?;
                    }
                    Equations::Return(_) if *i == self.helper => {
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
        if Sort::Data(*k) != self.p.functions[self.guard.worker].result {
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
        let [value, Slot(state), control] = xs.as_slice() else {
            return None;
        };
        if *worker != self.guard.worker
            || *child != tail?
            || *update != self.update
            || *state != self.guard.state
            || args.len() != self.p.functions[*worker].inputs.len()
        {
            return None;
        }
        self.word(head, d)?;
        self.word(value, d)?;
        self.word(control, d)?;
        agree(&mut self.calls.update, &[value.clone(), control.clone()])?;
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
        let f = p.functions.get(member)?;
        let [Sort::Data(input), words @ ..] = f.inputs.as_slice() else {
            return None;
        };
        let Ok(Equations::Return(Apply(worker, args))) = &f.equations else {
            return None;
        };
        let g = p.functions.get(*worker)?;
        let Sort::Data(output) = g.result else {
            return None;
        };
        let Ok(Equations::Cases(cases)) = &g.equations else {
            return None;
        };
        if self.state != 2
            || self.worker != *worker
            || self.updates.len() != 1
            || !linear(p, output)
            || words.is_empty()
            || words.iter().any(|s| *s != Sort::Word)
            || args.len() != g.inputs.len()
            || !(3..=31).contains(&args.len())
            || args.first() != Some(&Slot(0))
            || args.get(1) != Some(&Slot(1))
            || args.get(2) != Some(&Construct(self.family, self.empty, vec![]))
            || !self.word_helpers(p).iter().any(|(i, _)| *i == helper)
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
        let update = *self.updates.first()?;
        self.prepend(p, update)?;
        let mut plan = Projection {
            p,
            guard: self,
            update,
            helper,
            query: None,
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
                [Sort::Word, Sort::Data(j)] if j == input => Some(args.len() + 1),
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
        if !arms.iter().any(|a| a.helper.is_some()) {
            return None;
        }
        let query = accumulator::scalar(p, self.worker, plan.query?)?;
        if query.state != self.family {
            return None;
        }
        Some(Stream {
            worker: *worker,
            state: self.family,
            empty: self.empty,
            update,
            query,
            helper,
            initial,
            arms,
            helpers: plan.helpers,
            masks: plan.masks,
        })
    }
}
