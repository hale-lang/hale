//! Discover an inductive interval table indexed by an increasing
//! counter. Only arithmetic demanded by a selected payload participates.
//! Caller entry, each reset and every back edge are separate obligations.
mod arithmetic;
use super::transport::{Fact, Transfer};
pub use arithmetic::{Band, Calculation};
use hale_model::proof::{
    structural::{Op, Program, Value},
    Compare,
};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Clause {
    pub op: Compare,
    pub yes: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Control {
    pub slot: usize,
    pub clause: Clause,
    pub literal: i64,
}

#[derive(Debug)]
pub struct State {
    pub active: Vec<Control>,
    pub counter: usize,
    pub axes: Vec<usize>,
    pub rows: Vec<Vec<Band>>,
}

#[derive(Debug)]
pub enum Evidence {
    Inactive {
        guard: usize,
        actual: i64,
    },
    Reset,
    Split {
        active: Vec<usize>,
        cases: Vec<Case>,
    },
}

#[derive(Debug)]
pub enum Case {
    Impossible {
        depth: usize,
        test: Control,
    },
    Emit(Calculation),
    Advance {
        increment: bool,
        values: Vec<Calculation>,
    },
}

#[derive(Clone, Copy)]
struct Test<'a> {
    args: &'a [Value; 2],
    clause: Clause,
}

impl Test<'_> {
    fn control(&self) -> Option<Control> {
        let [Value::Slot(slot), Value::Lit(literal)] = self.args else {
            return None;
        };
        Some(Control {
            slot: *slot,
            literal: *literal,
            clause: self.clause,
        })
    }
}

impl Control {
    fn holds(&self, k: i64) -> bool {
        self.clause.op.holds(k, self.literal) == self.clause.yes
    }
}

struct Site<'a, 'b> {
    tag: usize,
    expr: &'a Value,
    guards: Vec<Test<'a>>,
    proof: &'b mut Option<Evidence>,
}

fn gather<'a, 'b>(
    tag: usize,
    fact: &'b mut Fact,
    v: &'a Value,
    path: &mut Vec<Test<'a>>,
    out: &mut Vec<Site<'a, 'b>>,
) {
    match (fact, v) {
        (Fact::Either(a, b, _), Value::Branch(op, args, x, y)) => {
            for (yes, f, e) in [(true, a, x), (false, b, y)] {
                path.push(Test {
                    clause: Clause { op: *op, yes },
                    args,
                });
                gather(tag, f, e, path, out);
                path.pop();
            }
        }
        (Fact::Constructor(fields), Value::Construct(_, _, xs)) => {
            for (j, f) in fields {
                gather(tag, f, &xs[*j], path, out);
            }
        }
        (
            Fact::Call {
                premises, entry, ..
            },
            Value::Apply(_, args),
        ) => {
            for (j, f) in premises {
                if let Fact::Start(size) = f {
                    gather(tag, size, &args[0], path, out);
                } else {
                    gather(tag, f, &args[*j], path, out);
                }
            }
            out.push(Site {
                tag,
                expr: v,
                guards: path.clone(),
                proof: entry,
            });
        }
        (Fact::Narrow(_, f), _) => gather(tag, f, v, path, out),
        (Fact::Take(f), Value::Apply(_, args)) => gather(tag, f, &args[1], path, out),
        (Fact::Computed(proof), _) => out.push(Site {
            tag,
            expr: v,
            guards: path.clone(),
            proof,
        }),
        _ => {}
    }
}

pub(super) fn operands(v: &Value) -> Option<BTreeSet<usize>> {
    let mut terms = BTreeSet::new();
    arithmetic::slots(v, &mut terms)?;
    Some(terms)
}

fn next(v: &Value, j: usize) -> bool {
    matches!(v,Value::Binary(Op::Add,a,b) if **a==Value::Slot(j) && **b==Value::Lit(1))
}

impl State {
    fn inactive(&self, args: &[Value]) -> Option<Evidence> {
        self.active.iter().enumerate().find_map(|(guard, test)| {
            let Value::Lit(actual) = args[test.slot] else {
                return None;
            };
            (!test.holds(actual)).then_some(Evidence::Inactive { guard, actual })
        })
    }
    fn seed(&self, args: &[Value]) -> Option<Vec<Band>> {
        if args[self.counter] != Value::Lit(0) {
            return None;
        }
        self.axes
            .iter()
            .map(|&j| {
                let Value::Lit(k) = args[j] else {
                    return None;
                };
                Some(Band::point(k))
            })
            .collect()
    }
    fn entry(&self, args: &[Value]) -> Option<Evidence> {
        if let Some(done) = self.inactive(args) {
            return Some(done);
        }
        self.seed(args)?
            .iter()
            .zip(self.rows.first()?)
            .all(|(v, b)| b.0 <= v.0 && v.1 <= b.1)
            .then_some(Evidence::Reset)
    }

    fn active(&self, s: &Site) -> Option<Vec<usize>> {
        self.active
            .iter()
            .map(|t| s.guards.iter().position(|g| g.control() == Some(*t)))
            .collect()
    }

    fn contradiction(&self, s: &Site, k: usize) -> Option<Case> {
        s.guards.iter().enumerate().find_map(|(depth, g)| {
            let test = g.control()?;
            (test.slot == self.counter && !test.holds(k as i64))
                .then_some(Case::Impossible { depth, test })
        })
    }
}

type Bits = BTreeMap<usize, BTreeSet<usize>>;

fn include(row: &mut Option<Vec<Band>>, values: Vec<Band>) {
    match row {
        Some(before) => {
            for (v, w) in before.iter_mut().zip(values) {
                v.include(w);
            }
        }
        None => *row = Some(values),
    }
}

impl State {
    /// Each continuing edge advances exactly one row. Thus every row
    /// is stable before we use it. Literal resets may come from any row.
    fn infer(
        mut self,
        owner: usize,
        sites: &[Site<'_, '_>],
        bits: &Bits,
    ) -> Option<(Self, Vec<Option<Evidence>>)> {
        let mut proofs = Vec::new();
        let mut incoming = None;
        for s in sites {
            if let Value::Apply(i, args) = s.expr {
                if *i != owner {
                    proofs.push(None);
                    continue;
                }
                if let Some(skip) = self.inactive(args) {
                    proofs.push(Some(skip));
                    continue;
                }
                if let Some(start) = self.seed(args) {
                    include(&mut incoming, start);
                    proofs.push(Some(Evidence::Reset));
                    continue;
                }
            }
            proofs.push(Some(Evidence::Split {
                active: self.active(s)?,
                cases: vec![],
            }));
        }
        let empty = BTreeSet::new();
        for k in 0..32 {
            let row = incoming.take()?;
            for (site, proof) in sites.iter().zip(&mut proofs) {
                let Some(Evidence::Split { cases, .. }) = proof else {
                    continue;
                };
                if let Some(impossible) = self.contradiction(site, k) {
                    cases.push(impossible);
                    continue;
                }
                let frame = arithmetic::Frame {
                    axes: &self.axes,
                    values: &row,
                    bits: bits.get(&site.tag).unwrap_or(&empty),
                    guards: &site.guards,
                };
                if let Value::Apply(_, args) = site.expr {
                    let tick = &args[self.counter];
                    let increment = next(tick, self.counter);
                    if !increment && *tick != Value::Lit(k as i64 + 1) {
                        return None;
                    }
                    let mut values = Vec::new();
                    let mut ranges = Vec::new();
                    for &j in &self.axes {
                        let (interval, calc) = frame.eval(&args[j])?;
                        values.push(calc);
                        ranges.push(interval);
                    }
                    include(&mut incoming, ranges);
                    cases.push(Case::Advance { increment, values });
                } else {
                    let (interval, calc) = frame.eval(site.expr)?;
                    if interval.1 >= 256 {
                        return None;
                    }
                    cases.push(Case::Emit(calc));
                }
            }
            self.rows.push(row);
            if incoming.is_none() {
                return Some((self, proofs));
            }
        }
        None
    }
}

fn infer(owner: usize, n: usize, sites: &mut [Site<'_, '_>]) -> Option<State> {
    let mut common: Option<Vec<Control>> = None;
    let mut bits = Bits::new();
    let mut axes = BTreeSet::new();
    let mut counters = BTreeSet::new();
    for s in sites.iter() {
        if let Value::Apply(i, args) = s.expr {
            if *i == owner {
                for (j, arg) in args.iter().enumerate() {
                    if next(arg, j) {
                        counters.insert(j);
                    }
                }
            }
            continue;
        }
        for j in operands(s.expr)? {
            if j < n {
                axes.insert(j);
            } else {
                bits.entry(s.tag).or_default().insert(j);
            }
        }
        let arms = s
            .guards
            .iter()
            .filter_map(Test::control)
            .filter(|t| t.slot < n && matches!(t.clause.op, Compare::Eq | Compare::Ne))
            .collect::<Vec<_>>();
        if let Some(all) = &mut common {
            all.retain(|t| arms.contains(t));
        } else {
            common = Some(arms);
        }
    }
    let axes = axes.into_iter().collect::<Vec<_>>();
    let common = common?;
    if axes.is_empty() || axes.len() > 8 || counters.len() > 8 || sites.len() > 512 {
        return None;
    }
    for counter in counters {
        if axes.contains(&counter) {
            continue;
        }
        let active = common
            .iter()
            .copied()
            .filter(|t| t.slot != counter && !axes.contains(&t.slot))
            .collect::<Vec<_>>();
        let table = State {
            counter,
            active,
            axes: axes.clone(),
            rows: vec![],
        };
        if let Some((state, proofs)) = table.infer(owner, sites, &bits) {
            for (site, proof) in sites.iter_mut().zip(proofs) {
                if let Some(p) = proof {
                    *site.proof = Some(p);
                }
            }
            return Some(state);
        }
    }
    None
}

pub(super) fn settle(
    ir: &Program,
    spec: usize,
    functions: &mut [Transfer],
) -> Option<BTreeMap<usize, State>> {
    use hale_model::proof::structural::Equations;
    let mut states: BTreeMap<usize, State> = BTreeMap::new();
    for t in functions {
        let owner = t.function;
        let f = &ir.functions[owner];
        let rows: &[Value] = match f.equations.as_ref().ok()? {
            Equations::Return(v) => std::slice::from_ref(v),
            Equations::Cases(fields) => fields,
        };
        let mut sites = vec![];
        for (tag, (v, a)) in rows.iter().zip(&mut t.arms).enumerate() {
            gather(tag, a, v, &mut vec![], &mut sites);
        }
        let mut pending = false;
        for s in sites.iter_mut() {
            if let Value::Apply(i, args) = s.expr {
                if let Some(callee) = states.get(i) {
                    *s.proof = Some(callee.entry(args)?);
                }
            } else {
                pending = true;
            }
        }
        if pending {
            // No publicly assumed arithmetic invariant. Every entry
            // must establish it at the projected call instead.
            if spec == owner {
                return None;
            }
            states.insert(owner, infer(owner, f.inputs.len(), &mut sites)?);
        }
    }
    Some(states)
}
