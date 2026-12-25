//! Derive a finite control graph from an ordinary tail call and exhaustive
//! constructor equations. Only the first fixed argument is
//! specialized. The remaining registers are quantified anew at every step.
use super::*;

pub struct Machine {
    pub worker: usize,
    /// Number of forwarded words before the contiguous block of literals.
    pub control: usize,
    /// Nonconstant selectors and the literal successors to check at replay.
    pub choices: Vec<(Value, Vec<i64>)>,
    /// Total caller-supplied words, in their original order.
    pub forwarded: usize,
    /// Disjoint bit insertions discovered in word helpers.
    pub inserts: BTreeSet<(u64, u32)>,
    pub initial: Vec<i64>,
    pub phases: Vec<(i64, Vec<Step>)>,
    pub helpers: BTreeSet<usize>,
    pub shifts: BTreeSet<(u64, u32)>,
}

pub enum Step {
    Test(Compare, [Value; 2], Box<Step>, Box<Step>),
    // A call without an output node passes the complete result on.
    Return {
        call: Option<Vec<Value>>,
        output: Option<(usize, Vec<Option<Value>>)>,
    },
}

fn literal(x: &Value) -> Option<i64> {
    if let Lit(k) = x {
        Some(*k)
    } else {
        None
    }
}

impl Machine {
    // Enumerate the leaves of a finite control computation. The
    // induction must prove membership for every remaining register.
    fn targets(
        p: &Program,
        x: &Value,
        states: &mut Vec<i64>,
        depth: u8,
        fuel: &mut usize,
    ) -> Option<()> {
        spend(fuel, 1).ok()?;
        let depth = depth.checked_sub(1)?;
        match x {
            Lit(n) => {
                if !states.contains(n) {
                    if states.len() >= CONTEXT {
                        return None;
                    }
                    states.push(*n);
                }
            }
            Apply(i, args) => {
                let Equations::Return(body) = p.functions[*i].equations.as_ref().ok()? else {
                    return None;
                };
                let rhs = bind_with(Reduction::Conversion, body, args, fuel).ok()?;
                Self::targets(p, &rhs, states, depth, fuel)?;
            }
            Branch(_, _, yes, no) => {
                Self::targets(p, yes, states, depth, fuel)?;
                Self::targets(p, no, states, depth, fuel)?;
            }
            _ => return None,
        }
        Some(())
    }

    fn word(&mut self, p: &Program, v: &Value, fuel: &mut usize) -> Option<()> {
        spend(fuel, 1).ok()?;
        match v {
            Slot(_) | Lit(_) => (),
            Branch(_, test, a, b) => {
                for x in test.iter().chain([a.as_ref(), b.as_ref()]) {
                    self.word(p, x, fuel)?;
                }
            }
            Binary(op, a, b) if *op != Op::Rem || literal(b).is_some_and(|k| k != 0) => {
                if let (Op::Shl, Binary(Op::BitAnd, _, mask), Lit(n)) = (op, &**a, &**b) {
                    if let Some(k) = literal(mask) {
                        self.shifts.insert((k as u64, (*n as u32) % 64));
                    }
                }
                if *op == Op::BitXor {
                    for (l, r) in [(&**a, &**b), (&**b, &**a)] {
                        if let (Binary(Op::BitAnd, _, mask), Binary(Op::Shl, _, width)) = (l, r) {
                            let (k, n) = (literal(mask)? as u64, literal(width)? as u32);
                            if n < 64 && k < (1u64 << n) {
                                self.inserts.insert((k, n));
                            }
                        }
                    }
                }
                self.word(p, a, fuel)?;
                self.word(p, b, fuel)?;
            }
            Apply(i, args) => {
                let f = &p.functions[*i];
                let (Sort::Word, Ok(Equations::Return(body))) = (f.result, &f.equations) else {
                    return None;
                };
                if self.helpers.insert(*i) {
                    self.word(p, body, fuel)?;
                }
                for a in args {
                    self.word(p, a, fuel)?;
                }
            }
            _ => return None,
        }
        Some(())
    }

    fn transition(
        &mut self,
        p: &Program,
        v: &Value,
        tail: Option<usize>,
        pending: &mut Vec<i64>,
        fuel: &mut usize,
    ) -> Option<Step> {
        spend(fuel, 1).ok()?;
        if let Branch(op, test, a, b) = v {
            for arg in test.iter() {
                self.word(p, arg, fuel)?;
            }
            return Some(Step::Test(
                *op,
                (**test).clone(),
                Box::new(self.transition(p, a, tail, pending, fuel)?),
                Box::new(self.transition(p, b, tail, pending, fuel)?),
            ));
        }
        let mut recur = None;
        let output = if let Construct(k, j, xs) = v {
            let fields = &p.families[*k].variants[*j].1;
            let mut values = Vec::new();
            for (sort, x) in fields.iter().zip(xs) {
                if *sort == Sort::Word {
                    self.word(p, x, fuel)?;
                    values.push(Some(x.clone()));
                } else {
                    recur = Some(x);
                    values.push(None);
                }
            }
            Some((*j, values))
        } else {
            recur = Some(v);
            None
        };
        let call = if let Some(t) = recur {
            let Apply(i, xs) = t else { return None };
            let [Slot(child), rest @ ..] = xs.as_slice() else {
                return None;
            };
            if *i != self.worker || *child != tail? {
                return None;
            }
            let mut args = rest.to_vec();
            let selector = args.get_mut(self.control)?;
            match selector {
                Binary(Op::Add, a, b) => *selector = Lit(literal(a)?.wrapping_add(literal(b)?)),
                Binary(Op::Sub, a, b) => *selector = Lit(literal(a)?.wrapping_sub(literal(b)?)),
                _ => (),
            }
            let mut states = Vec::new();
            Self::targets(p, selector, &mut states, DEPTH, fuel)?;
            for &next in &states {
                if !pending.contains(&next) {
                    if pending.len() >= CONTEXT {
                        return None;
                    }
                    pending.push(next);
                }
            }
            if !matches!(selector, Lit(_)) && !self.choices.iter().any(|(x, _)| x == selector) {
                self.choices.push((selector.clone(), states));
            }
            for x in rest {
                self.word(p, x, fuel)?;
            }
            Some(args)
        } else {
            None
        };
        Some(Step::Return { call, output })
    }
}

/// The member must definitionally be the retained worker applied
/// to precisely this input and these initial words. A composed call,
/// eliminated parameter or unrelated helper cannot stand in for it.
pub fn machine(p: &Program, member: usize) -> Option<Machine> {
    let f = &p.functions[member];
    let ([Sort::Data(k), words @ ..], Sort::Data(j), Ok(Equations::Return(Apply(i, xs)))) =
        (f.inputs.as_slice(), f.result, &f.equations)
    else {
        return None;
    };
    let forwarded = words.len();
    let control = xs.iter().skip(1).position(|x| matches!(x, Lit(_)))?;
    let count = xs.len().checked_sub(f.inputs.len())?;
    let init = xs.get(1 + control..1 + control + count)?;
    if init.is_empty()
        || control > forwarded
        || words.iter().any(|w| *w != Sort::Word)
        || xs[..=control]
            .iter()
            .chain(&xs[1 + control + count..])
            .enumerate()
            .any(|(i, x)| *x != Slot(i))
    {
        return None;
    }
    let worker = &p.functions[*i];
    let Ok(Equations::Cases(arms)) = &worker.equations else {
        return None;
    };
    let family = &p.families[*k];
    if !linear(p, j)
        || !linear(p, *k)
        || arms.len() != family.variants.len()
        || xs.len() > 31
        || worker.inputs.len() != xs.len()
        || worker.inputs[0] != Sort::Data(*k)
        || worker.inputs[1..].iter().any(|s| *s != Sort::Word)
        || worker.result != f.result
    {
        return None;
    }
    let initial = init.iter().map(literal).collect::<Option<Vec<_>>>()?;
    let mut pending = vec![initial[0]];
    let mut m = Machine {
        worker: *i,
        forwarded,
        control,
        choices: vec![],
        inserts: BTreeSet::new(),
        initial,
        phases: vec![],
        helpers: BTreeSet::new(),
        shifts: BTreeSet::new(),
    };
    let mut fuel = NORMALIZATION;
    let mut slots = (0..xs.len() + 2).map(Slot).collect::<Vec<_>>();
    while let Some(&phase) = pending.get(m.phases.len()) {
        slots[1 + control] = Lit(phase);
        let mut steps = vec![];
        for ((_, fields), arm) in family.variants.iter().zip(arms) {
            let tail = match fields.as_slice() {
                [] => None,
                [Sort::Word, Sort::Data(_)] => Some(xs.len() + 1),
                _ => return None,
            };
            let body = bind_with(Reduction::Conversion, arm, &slots, &mut fuel).ok()?;
            steps.push(m.transition(p, &body, tail, &mut pending, &mut fuel)?);
        }
        m.phases.push((phase, steps));
    }
    Some(m)
}
