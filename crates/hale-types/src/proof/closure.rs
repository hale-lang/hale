//! Fixed point over a selected table of mathematical claims. A declaration
//! is never a premise just because it occurs in the table. The caller
//! supplies the independent checker for both seed proofs and derived terms.
pub use hale_model::proof::closure::*;
use std::collections::{BTreeMap, BTreeSet};
mod plan;
mod validate;

#[derive(Debug, Clone, Copy)]
pub struct Limits {
    /// Number of frontiers after the seed pass.
    pub rounds: usize,
    /// Seed checks, open goal visits, candidate and term visits.
    pub work: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            rounds: 32,
            work: 1_000_000,
        }
    }
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Outcome {
    pub facts: BTreeMap<String, Fact>,
    /// Unfinished search is never a refutation.
    pub exhausted: bool,
    pub work: usize,
}

struct Limit;
struct Meter(usize);
impl Meter {
    fn visit(&mut self) -> Result<(), Limit> {
        self.0 = self.0.checked_sub(1).ok_or(Limit)?;
        Ok(())
    }
}

/// Evaluate one immutable law selection from one application model. The
/// callback is a trust boundary. With None, check the goal independently
/// of this batch. With Some, check the indicated derivation in the same
/// model. A refused proposal cannot enter the next frontier.
pub fn saturate(
    table: &Table,
    limits: Limits,
    mut check: impl FnMut(&str, Option<&Rule>) -> bool,
) -> Result<Outcome, String> {
    validate::table(table)?;
    let mut out = Outcome::default();
    let mut meter = Meter(limits.work);
    let mut open = BTreeSet::new();
    let mut index = plan::Index::default();
    for (id, s) in table {
        if meter.visit().is_err() {
            out.exhausted = true;
            break;
        }
        if check(id, None) {
            out.facts.insert(
                id.clone(),
                Fact {
                    round: 0,
                    rule: None,
                },
            );
            index.publish(id, s);
        } else {
            open.insert(id.as_str());
        }
    }
    let mut active = open.clone();
    let mut round = 0;
    while !out.exhausted && !active.is_empty() {
        if round == limits.rounds {
            out.exhausted = true;
            break;
        }
        round += 1;
        let mut added = vec![];
        for id in active {
            let mut accept = |r: &Rule| {
                validate::rule(table, id, &out.facts, round, r).is_ok() && check(id, Some(r))
            };
            match index.derive(table, &table[id], &mut meter, &mut accept) {
                Ok(Some(rule)) => added.push((id, rule)),
                Ok(None) => (),
                Err(Limit) => {
                    out.exhausted = true;
                    break;
                }
            }
        }
        // Publish simultaneously. An answer for an earlier name never
        // changes the candidates considered later in the same round.
        if added.is_empty() {
            break;
        }
        let mut changed = BTreeSet::new();
        for (id, rule) in added {
            let s = &table[id];
            index.publish(id, s);
            changed.insert(plan::head(&s.conclusion));
            open.remove(id);
            out.facts.insert(
                id.to_string(),
                Fact {
                    round,
                    rule: Some(rule),
                },
            );
        }
        active = open
            .iter()
            .copied()
            .filter(|id| index.affected(&table[*id], &changed))
            .collect();
    }
    out.work = limits.work - meter.0;
    Ok(out)
}

/// Replay without search. The supplied map is untrusted. Its labels,
/// scope, application arguments, edge directions, and round references
/// are checked again before the external checker sees the derivation.
pub fn replay(
    table: &Table,
    facts: &BTreeMap<String, Fact>,
    mut check: impl FnMut(&str, Option<&Rule>) -> bool,
) -> Result<(), String> {
    validate::table(table)?;
    let mut order = facts.iter().collect::<Vec<_>>();
    order.sort_by_key(|(_, f)| f.round);
    for (id, f) in order {
        if !table.contains_key(id) || (f.round == 0) != f.rule.is_none() {
            return Err(format!("invalid fact identity or round: {id}"));
        }
        if let Some(r) = &f.rule {
            validate::rule(table, id, facts, f.round, r)?;
        }
        if !check(id, f.rule.as_ref()) {
            return Err(format!("proof rejected: {id}"));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests;
