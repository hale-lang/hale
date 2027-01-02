//! Candidate state invariants of a recursive call. The caller must start
//! with the empty constructor. Every self call must use the same control
//! word, and construct its state with a helper that resets at that word.
//! This is discovery only. The execution proof checks the calls again.
use super::*;
use crate::proof::structural::Capacity;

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

pub struct Prepend {
    pub tag: usize,
    pub head: Value,
    pub pass: Forward,
}

impl StateGuard {
    /// A full reset at zero and a single prepend over a pass reserving
    /// one slot imply a bound on every new history, even for an arbitrary
    /// prior history. A nonzero pause mark only supplies the reset fact.
    pub fn retained_bound(&self, p: &Program) -> Option<(usize, Capacity)> {
        if self.stop != 0 || self.updates.len() != 1 {
            return None;
        }
        let update = *self.updates.first()?;
        let pass = self.prepend(p, update)?.pass.machine.worker;
        let c = crate::proof::structural::discover_capacity(p, pass, true)?;
        if c.limiter != pass || c.input != self.family || c.result != self.family {
            return None;
        }
        Some((update, crate::proof::structural::reserve_one(c, p)?))
    }

    /// An update either returns the reset state, or emits a head above the
    /// result of a recursive pass on the original history. The non-reset
    /// branch supplies the same premise as a preceding bounded pass.
    pub fn prepend(&self, p: &Program, i: usize) -> Option<Prepend> {
        if !self.updates.contains(&i) {
            return None;
        }
        Prepend::guarded(p, i, self.family, self.empty, self.stop)
    }
}

impl Prepend {
    // A caller may supply a nonempty history. Only the update and
    // its own pass are used here, never an entry invariant.
    pub(super) fn guarded(
        p: &Program,
        i: usize,
        family: usize,
        empty: usize,
        stop: i64,
    ) -> Option<Self> {
        let state = Sort::Data(family);
        let f = p.functions.get(i)?;
        if f.inputs != [Sort::Word, state, Sort::Word] || f.result != state {
            return None;
        }
        let Ok(Equations::Return(Branch(Compare::Eq, test, reset, keep))) = &f.equations else {
            return None;
        };
        if **test != [Slot(2), Lit(stop)] || **reset != Construct(family, empty, vec![]) {
            return None;
        }
        // Use the actual constructor slots, including any permutation in
        // a nonrecursive wrapper. Never infer the head from its word type.
        let expanded;
        let body = match &**keep {
            Apply(j, args) => {
                let Ok(Equations::Return(body)) = &p.functions.get(*j)?.equations else {
                    return None;
                };
                let mut fuel = NORMALIZATION;
                expanded = bind_with(Reduction::Conversion, body, args, &mut fuel).ok()?;
                &expanded
            }
            body => body,
        };
        let Construct(k, tag, fields) = body else {
            return None;
        };
        let [head, Apply(worker, args)] = fields.as_slice() else {
            return None;
        };
        if *k != family
            || !straight(head, 0)
            || args != &[Slot(1), Slot(2)]
            || p.functions.get(*worker)?.inputs != [state, Sort::Word]
            || p.functions[*worker].result != state
            || p.families[*k].variants.get(*tag)?.1 != [Sort::Word, state]
        {
            return None;
        }
        let flow = machine::forward(p, *worker, Some((1, stop, empty)))?;
        Some(Prepend {
            tag: *tag,
            head: head.clone(),
            pass: flow,
        })
    }
}
