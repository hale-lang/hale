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

pub(super) struct Floor<'a> {
    value: &'a Value,
    minimum: u64,
    negated: bool,
}

pub(super) fn floor(op: Compare, test: &[Value; 2], yes: bool) -> Option<Floor<'_>> {
    let (value, k) = match (op, test, yes) {
        (Compare::Ge, [v, Value::Lit(k)], true)
        | (Compare::Le, [Value::Lit(k), v], true)
        | (Compare::Lt, [v, Value::Lit(k)], false)
        | (Compare::Gt, [Value::Lit(k), v], false) => (v, *k),
        _ => return None,
    };
    Some(Floor {
        value,
        minimum: k.try_into().ok()?,
        negated: !yes,
    })
}

// The floor must concern the same expression before the optional shift.
// Infer unsigned endpoints only for values in the signed positive half.
pub(super) fn offset(v: &Value, floors: &[Option<Floor<'_>>]) -> Option<super::Fact> {
    use Value::{Binary, Lit};
    let Binary(Op::Sub, input, base) = v else {
        return None;
    };
    let Lit(base) = **base else { return None };
    let base = u64::try_from(base).ok()?;
    let (input, shift) = match input.as_ref() {
        Binary(Op::Shr, x, n) => {
            let Lit(n @ 0..=63) = **n else { return None };
            (x.as_ref(), Some(n as u32))
        }
        input => (input, None),
    };
    let Binary(Op::BitAnd, left, right) = input else {
        return None;
    };
    let (mask_left, top) = match (&**left, &**right) {
        (_, Lit(m)) => (false, u64::try_from(*m).ok()?),
        (Lit(m), _) => (true, u64::try_from(*m).ok()?),
        _ => return None,
    };
    let bits = shift.unwrap_or(0);
    if (top >> bits) >= base + 256 {
        return None;
    }
    floors.iter().enumerate().rev().find_map(|(gate, fact)| {
        let floor = fact.as_ref()?;
        (input == floor.value && (floor.minimum >> bits) >= base).then_some(super::Fact::Offset {
            gate,
            negated: floor.negated,
            mask_left,
            top,
            shift,
        })
    })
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
            constructors: BTreeSet::new(),
        };
        let c = crate::proof::structural::check_rows(c, ir, rows, true, &Value::Slot(1))?;
        self.limits.insert(i, (input, c.constructors));
        Some(())
    }
}
