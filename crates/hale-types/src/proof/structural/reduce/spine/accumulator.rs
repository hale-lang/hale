//! A recursion with an immutable accumulator. One function descends
//! the primary input, a second one descends the accumulated value. The
//! query's key must be recoverable at every call, even under word helpers.
use super::*;

pub struct Accumulator {
    pub state: usize,
    pub query: usize,
    /// Original argument index, including both data arguments.
    pub key: usize,
    pub reads: Vec<Step>,
    pub steps: Vec<Step>,
    pub helpers: BTreeSet<usize>,
    pub masks: BTreeSet<u64>,
}

struct Discovery<'a> {
    p: &'a Program,
    member: usize,
    selection: Option<(usize, usize)>,
    fuel: usize,
    helpers: BTreeSet<usize>,
    masks: BTreeSet<u64>,
}

impl Discovery<'_> {
    // Resolve the identities after substitution but retain the original
    // word terms in the step. Replay unfolds the same source definitions.
    fn word(&mut self, v: &Value, reading: bool, depth: u8) -> Option<()> {
        spend(&mut self.fuel, 1).ok()?;
        let depth = depth.checked_sub(1)?;
        match v {
            Slot(_) | Lit(_) => (),
            Binary(op, x, y) if *op != Op::Rem => {
                if let (Op::BitAnd, Lit(k)) = (op, &**y) {
                    if *k > 0 && (*k as u64 + 1).is_power_of_two() {
                        self.masks.insert(*k as u64);
                    }
                }
                self.word(x, reading, depth)?;
                self.word(y, reading, depth)?;
            }
            Branch(_, test, x, y) => {
                for t in test.iter().chain([x.as_ref(), y.as_ref()]) {
                    self.word(t, reading, depth)?;
                }
            }
            Apply(i, args) => {
                let f = &self.p.functions[*i];
                if f.result != Sort::Word {
                    return None;
                }
                match f.equations.as_ref().ok()? {
                    Equations::Return(body) => {
                        self.helpers.insert(*i);
                        let rhs =
                            bind_with(Reduction::Conversion, body, args, &mut self.fuel).ok()?;
                        self.word(&rhs, reading, depth)?;
                    }
                    Equations::Cases(_) if !reading => {
                        let [Slot(1), Slot(j)] = args.as_slice() else {
                            return None;
                        };
                        let outer = &self.p.functions[self.member];
                        if *j < 2
                            || *j >= outer.inputs.len()
                            || f.inputs != [outer.inputs[1], Sort::Word]
                            || self
                                .selection
                                .replace((*i, *j))
                                .is_some_and(|old| old != (*i, *j))
                        {
                            return None;
                        }
                    }
                    _ => return None,
                }
            }
            _ => return None,
        }
        Some(())
    }

    fn step(&mut self, index: usize, v: &Value, child: Option<usize>) -> Option<Step> {
        spend(&mut self.fuel, 1).ok()?;
        let reading = index != self.member;
        if let Branch(op, test, x, y) = v {
            for t in test.iter() {
                self.word(t, reading, DEPTH)?;
            }
            return Some(Step::Test(
                *op,
                *test.clone(),
                self.step(index, x, child)?.into(),
                self.step(index, y, child)?.into(),
            ));
        }
        let mut call = None;
        let output = if reading {
            if let Apply(i, args) = v {
                if *i == index {
                    let [Slot(tail), next] = args.as_slice() else {
                        return None;
                    };
                    if *tail != child? {
                        return None;
                    }
                    self.word(next, true, DEPTH)?;
                    return Some(Step::Return {
                        call: Some(vec![next.clone()]),
                        output: None,
                    });
                }
            }
            self.word(v, true, DEPTH)?;
            (0, vec![Some(v.clone())])
        } else {
            let Construct(k, t, fields) = v else {
                return None;
            };
            let mut result = vec![];
            for (slot, x) in self.p.families[*k].variants[*t].1.iter().zip(fields) {
                if *slot == Sort::Word {
                    self.word(x, false, DEPTH)?;
                    result.push(Some(x.clone()));
                } else {
                    let Apply(i, args) = x else { return None };
                    let [Slot(tail), state @ Construct(_, _, items), words @ ..] = args.as_slice()
                    else {
                        return None;
                    };
                    let [value, Slot(1)] = items.as_slice() else {
                        return None;
                    };
                    if *i != index || *tail != child? {
                        return None;
                    }
                    self.word(value, false, DEPTH)?;
                    for w in words {
                        self.word(w, false, DEPTH)?;
                    }
                    // Keep the new state apart from the forwarded words.
                    call = Some(
                        std::iter::once(state.clone())
                            .chain(words.iter().cloned())
                            .collect(),
                    );
                    result.push(None);
                }
            }
            (*t, result)
        };
        Some(Step::Return {
            call,
            output: Some(output),
        })
    }

    fn arms(&mut self, i: usize) -> Option<Vec<Step>> {
        let f = &self.p.functions[i];
        let Sort::Data(k) = f.inputs[0] else {
            return None;
        };
        let Equations::Cases(cases) = f.equations.as_ref().ok()? else {
            return None;
        };
        let family = &self.p.families[k];
        if cases.len() != family.variants.len() {
            return None;
        }
        cases
            .iter()
            .zip(&family.variants)
            .map(|(v, (_, fields))| {
                let child = match fields.as_slice() {
                    [] => None,
                    [Sort::Data(_)] if i == self.member => Some(f.inputs.len()),
                    [Sort::Word, Sort::Data(_)] if i != self.member => Some(f.inputs.len() + 1),
                    _ => return None,
                };
                self.step(i, v, child)
            })
            .collect()
    }
}

pub fn accumulator(p: &Program, member: usize) -> Option<Accumulator> {
    let f = &p.functions[member];
    let ([Sort::Data(k), Sort::Data(state), words @ ..], Sort::Data(out)) =
        (f.inputs.as_slice(), f.result)
    else {
        return None;
    };
    if words.is_empty()
        || words.len() > 29
        || words.iter().any(|w| *w != Sort::Word)
        || !linear(p, *state)
        || !linear(p, *k)
        || !linear(p, out)
    {
        return None;
    }
    let mut d = Discovery {
        p,
        member,
        selection: None,
        fuel: NORMALIZATION,
        helpers: BTreeSet::new(),
        masks: BTreeSet::new(),
    };
    let steps = d.arms(member)?;
    let (query, key) = d.selection?;
    let reads = d.arms(query)?;
    Some(Accumulator {
        state: *state,
        query,
        key,
        reads,
        steps,
        helpers: d.helpers,
        masks: d.masks,
    })
}
