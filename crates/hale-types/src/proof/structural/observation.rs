//! Transport a closed command's checks and print expression along the
//! exact member equations already required by this structural claim.
//! The command, including its original effect order, is left untouched.
use super::{Proof, Value};
use hale_model::proof::structural::Command;
use std::collections::BTreeSet;

pub struct Observation {
    /// The actual member identities used by the transported expressions.
    pub members: BTreeSet<usize>,
    /// Checks still required for output, in order. A failure has no word.
    pub checks: Vec<(Value, Value)>,
    pub printed: Value,
}

impl Proof<'_> {
    pub fn observation(&self, command: &Command) -> Option<Observation> {
        let reference = self.spec.1;
        let replacements: BTreeSet<_> = self
            .entries
            .iter()
            .map(|(_, f, _)| *f)
            .filter(|f| *f != reference)
            .collect();
        let mut members = BTreeSet::new();
        let mut rewrite = |v: &Value| {
            let mut value = v.clone();
            substitute(&mut value, reference, &replacements, &mut members);
            value
        };
        let mut checks = Vec::new();
        for (left, right) in &command.equalities {
            let (x, y) = (rewrite(left), rewrite(right));
            if x != y {
                checks.push((x, y));
            }
        }
        let printed = rewrite(&command.printed);
        if members.is_empty() {
            return None;
        }
        Some(Observation {
            members,
            checks,
            printed,
        })
    }
}

fn substitute(
    v: &mut Value,
    reference: usize,
    replacements: &BTreeSet<usize>,
    members: &mut BTreeSet<usize>,
) {
    let mut visit = |x: &mut Value| substitute(x, reference, replacements, members);
    match v {
        Value::Slot(_) | Value::Lit(_) => (),
        Value::Binary(_, x, y) => {
            visit(x);
            visit(y);
        }
        Value::Branch(_, tests, yes, no) => {
            for t in tests.iter_mut() {
                visit(t);
            }
            visit(yes);
            visit(no);
        }
        Value::Construct(_, _, xs) => xs.iter_mut().for_each(visit),
        Value::Apply(i, xs) => {
            xs.iter_mut().for_each(visit);
            if replacements.contains(i) {
                members.insert(*i);
                *i = reference;
            }
        }
    }
}
