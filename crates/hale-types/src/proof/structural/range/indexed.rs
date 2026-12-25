//! Distinguish an unsigned byte bound from a signed upper test.
//! A lookup can discharge the missing lower bound through the
//! enumerator's position and the extent of its actual source.
use super::super::Capacity;
use super::{Compare, Equations, Op, Sort, Value};
use hale_model::proof::structural::Program;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Requirement {
    Selected,
    Nonnegative,
    Length,
    Position,
}

#[derive(Default, Debug)]
pub struct Contracts {
    /// The same call argument is checked at every use.
    pub inputs: BTreeMap<(usize, usize), Requirement>,
    pub fields: BTreeMap<(usize, usize, usize), Requirement>,
    pub counts: BTreeMap<usize, Vec<Option<usize>>>,
    pub limits: BTreeMap<usize, (usize, BTreeSet<usize>)>,
    pub signed: bool,
}

pub(super) fn record<K: Ord>(
    map: &mut BTreeMap<K, Requirement>,
    key: K,
    kind: Requirement,
) -> Option<()> {
    // Never silently replace one required premise with another.
    if map.insert(key, kind).is_some_and(|prev| prev != kind) {
        return None;
    }
    Some(())
}

pub(super) fn upper(op: Compare, test: &[Value; 2], yes: bool) -> Option<&Value> {
    match (op, test, yes) {
        // Keep arithmetic payloads on the interval path even when
        // their own signed comparison appears in an enclosing arm.
        (Compare::Lt, [v @ Value::Apply(..), Value::Lit(1..=256)], true)
        | (Compare::Gt, [Value::Lit(1..=256), v @ Value::Apply(..)], true) => Some(v),
        _ => None,
    }
}

// An upper bound on a static initializer. The emitter proves each
// operation and the final nonnegative range on the same word terms.
pub(super) fn upper_bound(v: &Value) -> Option<u64> {
    match v {
        Value::Lit(k) => u64::try_from(*k).ok(),
        Value::Binary(Op::BitAnd, _, b) => {
            let Value::Lit(k) = **b else {
                return None;
            };
            u64::try_from(k).ok()
        }
        Value::Binary(Op::Add, x, y) => upper_bound(x)?.checked_add(upper_bound(y)?),
        _ => None,
    }
}

pub(super) fn increment(v: &Value, j: usize) -> bool {
    matches!(v,Value::Binary(Op::Add,a,b) if **a == Value::Slot(j) && **b == Value::Lit(1))
}

fn advances(v: &Value, owner: usize, j: usize) -> bool {
    let sub = |v: &Value| advances(v, owner, j);
    match v {
        Value::Apply(i, args) => (*i == owner && increment(&args[j], j)) || args.iter().any(sub),
        Value::Construct(_, _, args) => args.iter().any(sub),
        Value::Branch(_, _, x, y) => sub(x) || sub(y),
        _ => false,
    }
}

impl Contracts {
    pub(super) fn cursor(
        &mut self,
        ir: &Program,
        owner: usize,
        index: usize,
        tag: Option<usize>,
    ) -> Option<bool> {
        let f = &ir.functions[owner];
        let Equations::Cases(rows) = f.equations.as_ref().ok()? else {
            return Some(false);
        };
        if !rows.iter().any(|v| advances(v, owner, index)) {
            return Some(false);
        }
        let Sort::Data(k) = f.inputs[0] else {
            return None;
        };
        self.count(ir, k)?[tag?]?;
        Some(true)
    }

    fn count(&mut self, ir: &Program, k: usize) -> Option<&[Option<usize>]> {
        if let std::collections::btree_map::Entry::Vacant(entry) = self.counts.entry(k) {
            let mut tails = Vec::new();
            for (_, fields) in &ir.families[k].variants {
                let mut children = fields
                    .iter()
                    .enumerate()
                    .filter(|(_, t)| **t == Sort::Data(k));
                tails.push(children.next().map(|(j, _)| j));
                if children.next().is_some() {
                    return None;
                }
            }
            entry.insert(tails);
        }
        Some(&self.counts[&k])
    }

    pub(super) fn limit(&mut self, ir: &Program, i: usize) -> Option<()> {
        if self.limits.contains_key(&i) {
            return Some(());
        }
        let f = &ir.functions[i];
        let [Sort::Data(input), Sort::Word] = f.inputs[..] else {
            return None;
        };
        let Sort::Data(result) = f.result else {
            return None;
        };
        let Equations::Cases(rows) = f.equations.as_ref().ok()? else {
            return None;
        };
        let c = Capacity {
            subject: i,
            limiter: i,
            budget: 1,
            input,
            result,
            tails: self.count(ir, result)?.to_vec(),
        };
        let mut constructors = BTreeSet::new();
        let mut spends = false;
        for v in rows {
            let exposed = expose(ir, i, v, &mut constructors)?;
            if !c.bound(&exposed, false, &mut spends) {
                return None;
            }
        }
        if !spends {
            return None;
        }
        self.limits.insert(i, (input, constructors));
        Some(())
    }
}

// Expose only a direct constructor with positional fields. Replay
// unfolds the corresponding definition in the capacity induction.
fn expose(ir: &Program, i: usize, v: &Value, names: &mut BTreeSet<usize>) -> Option<Value> {
    match v {
        Value::Branch(op, test, x, y) => Some(Value::Branch(
            *op,
            test.clone(),
            expose(ir, i, x, names)?.into(),
            expose(ir, i, y, names)?.into(),
        )),
        Value::Apply(j, xs) if *j != i => {
            let Equations::Return(Value::Construct(k, tag, fields)) =
                ir.functions[*j].equations.as_ref().ok()?
            else {
                return None;
            };
            let actual = fields
                .iter()
                .map(|field| {
                    let Value::Slot(pos) = field else {
                        return None;
                    };
                    xs.get(*pos).cloned()
                })
                .collect::<Option<_>>()?;
            names.insert(*j);
            Some(Value::Construct(*k, *tag, actual))
        }
        _ => Some(v.clone()),
    }
}
