//! Derive a finite control graph from an ordinary tail call and exhaustive
//! constructor equations. Only the first fixed argument is
//! specialized. The remaining registers are quantified anew at every step.
use super::*;

#[derive(Debug)]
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

#[derive(Debug)]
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
        // A constructor can be behind a nonrecursive pure wrapper.
        // Substitute its checked body without changing a recursive call.
        if self.initial.is_empty() {
            if let Apply(i, xs) = v {
                if *i != self.worker {
                    let Equations::Return(body) = p.functions[*i].equations.as_ref().ok()? else {
                        return None;
                    };
                    let expanded = bind_with(Reduction::Conversion, body, xs, fuel).ok()?;
                    if !matches!(expanded, Construct(..)) {
                        return None;
                    }
                    return self.transition(p, &expanded, tail, pending, fuel);
                }
            }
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
            if self.initial.is_empty() {
                if rest.len() != self.forwarded {
                    return None;
                }
                for x in rest {
                    self.word(p, x, fuel)?;
                }
                return Some(Step::Return {
                    call: Some(rest.to_vec()),
                    output,
                });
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

// Direct calls have no literal phase. The same register vector is
// forwarded to both workers, including the word tested for termination.
pub struct Forward {
    pub machine: Machine,
    pub steps: Vec<Step>,
    pub terminal: usize,
    pub empty: usize,
    pub slot: usize,
    pub value: i64,
}

fn returns_tag(step: &Step) -> Option<usize> {
    match step {
        Step::Return {
            call: None,
            output: Some((tag, xs)),
        } if xs.is_empty() => Some(*tag),
        _ => None,
    }
}

// Each recursive call of the consumer must retain the excluded-value
// invariant. Find the dominating source test. Lean rechecks the implication
// in the corresponding branch of the induction.
fn preserved(step: &Step, slot: usize, value: i64, excluded: &mut Vec<Value>) -> bool {
    match step {
        Step::Test(op, [x, y], yes, no) => {
            if !preserved(yes, slot, value, excluded) {
                return false;
            }
            if *op == Compare::Eq && y == &Lit(value) {
                excluded.push(x.clone());
                let ok = preserved(no, slot, value, excluded);
                excluded.pop();
                ok
            } else {
                preserved(no, slot, value, excluded)
            }
        }
        Step::Return {
            call: Some(args), ..
        } => args.get(slot - 1).is_some_and(|arg| excluded.contains(arg)),
        Step::Return { call: None, .. } => true,
    }
}

/// A direct structural pass with arbitrary word registers. A terminal
/// tag has no payload. Only a constructor carrying a word and the
/// matched child can make a recursive call.
pub struct RegisterPass {
    pub machine: Machine,
    pub steps: Vec<Step>,
}

pub fn register_pass(p: &Program, i: usize) -> Option<RegisterPass> {
    let f = &p.functions[i];
    let ([Sort::Data(k), words @ ..], Sort::Data(j), Ok(Equations::Cases(arms))) =
        (f.inputs.as_slice(), f.result, &f.equations)
    else {
        return None;
    };
    if !linear(p, *k) || !linear(p, j) || words.is_empty() || words.iter().any(|s| *s != Sort::Word)
    {
        return None;
    }
    let mut m = Machine {
        worker: i,
        control: words.len(),
        forwarded: words.len(),
        choices: vec![],
        inserts: BTreeSet::new(),
        initial: vec![],
        phases: vec![],
        helpers: BTreeSet::new(),
        shifts: BTreeSet::new(),
    };
    let mut fuel = NORMALIZATION;
    let mut steps = vec![];
    let variants = &p.families[*k].variants;
    if variants.len() != arms.len() {
        return None;
    }
    for ((_, fields), arm) in variants.iter().zip(arms) {
        let tail = match fields.as_slice() {
            [] => None,
            [Sort::Word, Sort::Data(_)] => Some(f.inputs.len() + 1),
            _ => return None,
        };
        steps.push(m.transition(p, arm, tail, &mut vec![], &mut fuel)?);
    }
    Some(RegisterPass { machine: m, steps })
}

/// Two passes can consume disjoint parts of the caller's word vector.
/// Require the actual nested call and the complete tuple in slot order.
/// No selector, argument or initialization is supplied by the proof.
pub fn register_pair(p: &Program, member: usize) -> Option<(RegisterPass, RegisterPass)> {
    let f = &p.functions[member];
    let Ok(Equations::Return(Apply(outer, xs))) = &f.equations else {
        return None;
    };
    let [Apply(inner, ys), rest @ ..] = xs.as_slice() else {
        return None;
    };
    let input = &p.functions[*inner];
    let output = &p.functions[*outer];
    if ys.len() != input.inputs.len()
        || xs.len() != output.inputs.len()
        || ys.len() + rest.len() != f.inputs.len()
        || input.inputs != f.inputs[..ys.len()]
        || output.inputs[0] != input.result
        || output.inputs[1..] != f.inputs[ys.len()..]
        || output.result != f.result
        || ys
            .iter()
            .chain(rest)
            .enumerate()
            .any(|(slot, v)| *v != Slot(slot))
    {
        return None;
    }
    Some((register_pass(p, *inner)?, register_pass(p, *outer)?))
}

pub(super) fn forward(
    p: &Program,
    i: usize,
    prior: Option<(usize, i64, usize)>,
) -> Option<Forward> {
    let RegisterPass { machine: m, steps } = register_pass(p, i)?;
    // The guarded two-pass proof needs a *unique* terminal and a
    // common guard, even though a general direct pass needs neither.
    let Sort::Data(k) = p.functions[i].inputs[0] else {
        return None;
    };
    let mut terminal = None;
    let mut guard = None;
    for (tag, ((_, fields), step)) in p.families[k].variants.iter().zip(&steps).enumerate() {
        if fields.is_empty() {
            if terminal.replace(tag).is_some() {
                return None;
            }
        } else {
            let Step::Test(Compare::Eq, [Slot(slot), Lit(value)], yes, _) = step else {
                return None;
            };
            let test = (*slot, *value, returns_tag(yes)?);
            if !(1..=m.forwarded).contains(slot)
                || guard.replace(test).is_some_and(|prev| prev != test)
            {
                return None;
            }
            if prior.is_some() && !preserved(step, *slot, *value, &mut vec![]) {
                return None;
            }
        }
    }
    let (slot, value, empty) = guard?;
    let terminal = terminal?;
    if returns_tag(&steps[terminal]) != Some(empty)
        || prior.is_some_and(|a| a != (slot, value, terminal))
    {
        return None;
    }
    Some(Forward {
        machine: m,
        steps,
        terminal,
        empty,
        slot,
        value,
    })
}
