//! Arithmetic intervals are over mathematical naturals only after
//! checking that the actual wrapping word operation agrees with them.
use super::{Clause, Test};
use hale_model::proof::{
    structural::{Op, Value},
    Compare,
};
use std::collections::BTreeSet;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Band(pub u64, pub u64);

impl Band {
    pub(super) fn point(k: i64) -> Self {
        Self(k as u64, k as u64)
    }
    pub(super) fn include(&mut self, b: Self) {
        self.0 = self.0.min(b.0);
        self.1 = self.1.max(b.1);
    }
}

#[derive(Debug)]
pub enum Calculation {
    Literal(i64),
    Parameter(usize),
    Bit(usize),
    Combine(Op, Box<Self>, Box<Self>),
    /// The else arm of a signed comparison against a nonnegative
    /// literal gives a lower bound on this exact expression.
    Lower(Box<Self>, usize),
}

pub(super) fn slots(v: &Value, indices: &mut BTreeSet<usize>) -> Option<()> {
    match v {
        Value::Slot(j) => {
            indices.insert(*j);
        }
        Value::Lit(_) => {}
        Value::Binary(Op::Add | Op::Sub | Op::Mul, x, y) => {
            slots(x, indices)?;
            slots(y, indices)?;
        }
        _ => return None,
    }
    Some(())
}

pub(super) struct Frame<'a> {
    pub axes: &'a [usize],
    pub values: &'a [Band],
    pub bits: &'a BTreeSet<usize>,
    pub guards: &'a [Test<'a>],
}

impl Frame<'_> {
    pub fn eval(&self, v: &Value) -> Option<(Band, Calculation)> {
        use Calculation::*;
        let (mut range, mut rule) = match v {
            Value::Lit(k) => (Band::point(*k), Literal(*k)),
            Value::Slot(j) if self.bits.contains(j) => (Band(0, 1), Bit(*j)),
            Value::Slot(j) => (self.values[self.axes.binary_search(j).ok()?], Parameter(*j)),
            Value::Binary(op, x, y) => {
                let (Band(a, b), lhs) = self.eval(x)?;
                let (Band(c, d), rhs) = self.eval(y)?;
                let range = match op {
                    Op::Add => Band(a.checked_add(c)?, b.checked_add(d)?),
                    Op::Mul => Band(a.checked_mul(c)?, b.checked_mul(d)?),
                    Op::Sub => Band(a.checked_sub(d)?, b.checked_sub(c)?),
                    _ => return None,
                };
                (range, Combine(*op, Box::new(lhs), Box::new(rhs)))
            }
            _ => return None,
        };
        for (depth, test) in self.guards.iter().enumerate() {
            if let Test {
                args: [lhs, Value::Lit(n)],
                clause:
                    Clause {
                        op: Compare::Lt,
                        yes: false,
                    },
            } = test
            {
                if lhs == v && *n >= 0 && (*n as u64) > range.0 && (*n as u64) <= range.1 {
                    range.0 = *n as u64;
                    rule = Lower(Box::new(rule), depth);
                }
            }
        }
        Some((range, rule))
    }
}
