//! Candidate state invariants of a recursive call. The caller must start
//! with the empty constructor. Every self call must use the same control
//! word, and construct its state with a helper that resets at that word.
//! This is discovery only. The execution proof checks the calls again.
use super::*;

#[derive(Debug, PartialEq, Eq)]
pub struct StateGuard {
    pub worker: usize,
    pub state: usize,
    pub family: usize,
    pub empty: usize,
    /// The worker forwards this register from the member's input.
    pub control: usize,
    pub input: usize,
    /// All callees reachable from this member, in dependency order.
    pub order: Vec<usize>,
    pub stop: i64,
    pub updates: BTreeSet<usize>,
}

struct Calls<'a> {
    p: &'a Program,
    worker: usize,
    state: usize,
    family: usize,
    empty: usize,
    rule: Option<(usize, i64)>,
    updates: BTreeSet<usize>,
    fuel: usize,
}

impl Calls<'_> {
    fn update(&mut self, args: &[Value]) -> Option<()> {
        let Apply(i, xs) = args.get(self.state)? else {
            return None;
        };
        let helper = self.p.functions.get(*i)?;
        let Ok(Equations::Return(Branch(Compare::Eq, test, yes, _))) = &helper.equations else {
            return None;
        };
        let [Slot(index), Lit(n)] = &**test else {
            return None;
        };
        let Slot(control) = xs.get(*index)? else {
            return None;
        };
        if helper.result != Sort::Data(self.family)
            || **yes != Construct(self.family, self.empty, vec![])
            || self.p.functions[self.worker].inputs.get(*control) != Some(&Sort::Word)
            || args.get(*control) != Some(&Slot(*control))
            || self
                .rule
                .replace((*control, *n))
                .is_some_and(|old| old != (*control, *n))
        {
            return None;
        }
        self.updates.insert(*i);
        Some(())
    }

    fn visit(&mut self, v: &Value, depth: u8) -> Option<()> {
        spend(&mut self.fuel, 1).ok()?;
        let depth = depth.checked_sub(1)?;
        match v {
            Apply(i, args) | Construct(i, _, args) => {
                if matches!(v, Apply(..)) && *i == self.worker {
                    self.update(args)?;
                }
                for x in args {
                    self.visit(x, depth)?;
                }
            }
            Branch(_, test, x, y) => {
                for t in test.iter().chain([x.as_ref(), y.as_ref()]) {
                    self.visit(t, depth)?;
                }
            }
            Binary(_, x, y) => {
                self.visit(x, depth)?;
                self.visit(y, depth)?;
            }
            Slot(_) | Lit(_) => (),
        }
        Some(())
    }
}

pub fn state_guard(p: &Program, member: usize) -> Option<StateGuard> {
    let f = p.functions.get(member)?;
    let Ok(Equations::Return(Apply(worker, args))) = &f.equations else {
        return None;
    };
    let body = p.functions.get(*worker)?;
    let Ok(Equations::Cases(cases)) = &body.equations else {
        return None;
    };
    if args.first() != Some(&Slot(0)) || body.inputs.len() != args.len() || body.result != f.result
    {
        return None;
    }
    let mut data = args
        .iter()
        .enumerate()
        .skip(1)
        .filter(|(i, _)| body.inputs[*i] != Sort::Word);
    let (state, Construct(family, empty, xs)) = data.next()? else {
        return None;
    };
    if data.next().is_some()
        || !xs.is_empty()
        || body.inputs[state] != Sort::Data(*family)
        || args
            .iter()
            .enumerate()
            .any(|(i, a)| i != state && !matches!(a, Slot(_) | Lit(_)))
    {
        return None;
    }
    let mut calls = Calls {
        p,
        worker: *worker,
        state,
        family: *family,
        empty: *empty,
        rule: None,
        updates: BTreeSet::new(),
        fuel: NORMALIZATION,
    };
    for arm in cases {
        calls.visit(arm, DEPTH)?;
    }
    let (control, stop) = calls.rule?;
    let Slot(input) = args.get(control)? else {
        return None;
    };
    if f.inputs.get(*input) != Some(&Sort::Word) {
        return None;
    }
    let mut order = Vec::new();
    // The usual dependency check rules out any mutual recursion. Only
    // the member and the worker can reach the worker directly.
    crate::proof::structural::visit(p, member, &mut order, &mut BTreeSet::new()).ok()?;
    Some(StateGuard {
        worker: *worker,
        state,
        family: *family,
        empty: *empty,
        control,
        input: *input,
        order,
        stop,
        updates: calls.updates,
    })
}

// Word-only helpers reached from the worker. Keep the original argument
// order and every signed remainder. Substitution is left to Lean.
impl StateGuard {
    pub fn word_helpers(&self, p: &Program) -> Vec<(usize, Vec<usize>)> {
        use crate::proof::structural::callees;
        let mut direct = BTreeSet::new();
        let Ok(Equations::Cases(cases)) = &p.functions[self.worker].equations else {
            return Vec::new();
        };
        for case in cases {
            callees(case, &mut direct);
        }
        direct
            .into_iter()
            .filter_map(|i| {
                let mut order = Vec::new();
                crate::proof::structural::visit(p, i, &mut order, &mut BTreeSet::new()).ok()?;
                for &j in &order {
                    let f = &p.functions[j];
                    let Ok(Equations::Return(body)) = &f.equations else {
                        return None;
                    };
                    if f.result != Sort::Word
                        || f.inputs.iter().any(|s| *s != Sort::Word)
                        || !straight_word(body)
                    {
                        return None;
                    }
                }
                Some((i, order))
            })
            .collect()
    }
}

fn straight_word(v: &Value) -> bool {
    match v {
        Lit(_) | Slot(_) => true,
        Apply(_, args) => args.iter().all(straight_word),
        Binary(Op::Rem, x, k) => matches!(**k, Lit(n) if n > 0) && straight_word(x),
        Binary(Op::Add | Op::BitAnd | Op::Mul | Op::Sub, x, y) => {
            straight_word(x) && straight_word(y)
        }
        _ => false,
    }
}
