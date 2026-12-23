//! Fixed point and bounded backward proof search over a selected table of
//! mathematical claims. A declaration is never a premise just because it
//! occurs in the table. Synthesized intermediate propositions stay separate
//! from the seed set and must be independently checked before any consumer
//! may use them.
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SearchLimits {
    /// Number of frontiers after the seed pass.
    pub rounds: usize,
    /// Seed checks, goal visits, backward expansions, matching and term visits.
    pub work: usize,
    /// Maximum backward goal-decomposition depth from an open source goal.
    pub depth: usize,
    /// Maximum synthesized candidate propositions retained during search.
    pub subgoals: usize,
}

impl Default for SearchLimits {
    fn default() -> Self {
        Self {
            rounds: 32,
            work: 1_000_000,
            depth: 4,
            subgoals: 256,
        }
    }
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct SearchOutcome {
    /// Synthesized intermediate statements required to justify proved source
    /// goals. Disjoint from the caller's source table; every entry has a
    /// checked fact at round >= 1.
    pub lemmas: Table,
    /// Proved source goals (round >= 0) and required synthesized lemmas
    /// (round >= 1).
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
    let empty = Table::new();
    let stmts = plan::Statements {
        table,
        lemmas: &empty,
    };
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
            match index.derive(stmts, &table[id], false, &mut meter, &mut accept) {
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

fn rule_deps<'a>(rule: &'a Rule, out: &mut Vec<&'a str>) {
    match rule {
        Rule::Apply { fact, premises, .. } => {
            out.push(fact.as_str());
            for p in premises {
                if let Source::Fact { id, .. } = p {
                    out.push(id.as_str());
                }
            }
        }
        Rule::Equality { path, .. } => {
            for link in path {
                if let Source::Fact { id, .. } = &link.source {
                    out.push(id.as_str());
                }
            }
        }
    }
}

fn prune(
    table: &Table,
    lemmas: &Table,
    facts: &BTreeMap<String, Fact>,
) -> (Table, BTreeMap<String, Fact>) {
    let mut needed = BTreeSet::new();
    let mut stack = vec![];
    for id in facts.keys() {
        if table.contains_key(id) && needed.insert(id.clone()) {
            stack.push(id.as_str());
        }
    }
    while let Some(id) = stack.pop() {
        let Some(fact) = facts.get(id) else { continue };
        let Some(rule) = &fact.rule else { continue };
        let mut deps = vec![];
        rule_deps(rule, &mut deps);
        for dep in deps {
            if needed.insert(dep.to_string()) {
                stack.push(dep);
            }
        }
    }
    let pruned_lemmas = lemmas
        .iter()
        .filter(|(id, _)| needed.contains(*id))
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect();
    let pruned_facts = facts
        .iter()
        .filter(|(id, _)| needed.contains(*id))
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect();
    (pruned_lemmas, pruned_facts)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SearchExhaustion {
    Work,
    Rounds,
    Depth,
    Subgoals,
    TermSize,
}

/// Bounded forward saturation combined with opt-in backward goal decomposition
/// and intermediate lemma synthesis. Synthesized candidates stay disjoint from
/// `table`, never enter round 0, and enter the published frontier only after
/// both `validate` and `check` accept their derivation.
///
/// The `lemmas` argument supplied to `check` holds only synthesized lemmas
/// already accepted in strictly earlier rounds (`round < current_round`).
pub fn search(
    table: &Table,
    limits: SearchLimits,
    check: impl FnMut(&str, &Statement, &Table, Option<&Rule>) -> bool,
) -> Result<SearchOutcome, String> {
    let mut peak = 0;
    search_observed(table, limits, &mut peak, check)
}

pub(crate) fn search_with_reason(
    table: &Table,
    limits: SearchLimits,
    check: impl FnMut(&str, &Statement, &Table, Option<&Rule>) -> bool,
) -> Result<(SearchOutcome, Option<SearchExhaustion>), String> {
    let mut peak = 0;
    search_detailed(table, limits, &mut peak, check)
}

fn search_observed(
    table: &Table,
    limits: SearchLimits,
    peak_pending: &mut usize,
    check: impl FnMut(&str, &Statement, &Table, Option<&Rule>) -> bool,
) -> Result<SearchOutcome, String> {
    search_detailed(table, limits, peak_pending, check).map(|(out, _)| out)
}

fn search_detailed(
    table: &Table,
    limits: SearchLimits,
    peak_pending: &mut usize,
    mut check: impl FnMut(&str, &Statement, &Table, Option<&Rule>) -> bool,
) -> Result<(SearchOutcome, Option<SearchExhaustion>), String> {
    let domain = validate::table_domain(table)?;
    let mut out = SearchOutcome::default();
    let mut meter = Meter(limits.work);
    let mut index = plan::Index::default();
    let mut published_lemmas = Table::new();
    let mut candidates = Table::new();
    let mut candidate_depths: BTreeMap<String, usize> = BTreeMap::new();
    let mut known_statements: BTreeSet<Statement> = table.values().cloned().collect();
    let mut open_goals = BTreeSet::new();
    let mut open_subgoals = BTreeSet::new();
    let mut immediate_reason = None;
    for (id, s) in table {
        if meter.visit().is_err() {
            out.exhausted = true;
            immediate_reason = Some(SearchExhaustion::Work);
            break;
        }
        if check(id, s, &published_lemmas, None) {
            out.facts.insert(
                id.clone(),
                Fact {
                    round: 0,
                    rule: None,
                },
            );
            index.publish(id, s);
        } else {
            open_goals.insert(id.clone());
        }
    }
    let mut active = open_goals.clone();
    let mut expanded_at: BTreeMap<String, usize> = BTreeMap::new();
    let mut round = 0usize;
    let mut next_lemma = 0usize;
    let mut hit_depth = false;
    let mut hit_subgoals = false;
    let mut hit_term_size = false;
    while !out.exhausted && !open_goals.is_empty() {
        if !active.is_empty() {
            if round == limits.rounds {
                out.exhausted = true;
                immediate_reason = Some(SearchExhaustion::Rounds);
                break;
            }
            let next_round = round + 1;
            let stmts = plan::Statements {
                table,
                lemmas: &published_lemmas,
            };
            let mut added = vec![];
            for id in std::mem::take(&mut active) {
                let goal = table
                    .get(&id)
                    .or_else(|| candidates.get(&id))
                    .expect("open goal");
                let mut accept = |r: &Rule| {
                    validate::rule_over(
                        table,
                        &published_lemmas,
                        &id,
                        goal,
                        &out.facts,
                        next_round,
                        r,
                    )
                    .is_ok()
                        && check(&id, goal, &published_lemmas, Some(r))
                };
                match index.derive(stmts, goal, true, &mut meter, &mut accept) {
                    Ok(Some(rule)) => added.push((id, rule)),
                    Ok(None) => (),
                    Err(Limit) => {
                        out.exhausted = true;
                        immediate_reason = Some(SearchExhaustion::Work);
                        break;
                    }
                }
            }
            if out.exhausted {
                break;
            }
            if !added.is_empty() {
                round = next_round;
                let mut changed = BTreeSet::new();
                for (id, rule) in added {
                    if let Some(s) = candidates.get(&id) {
                        published_lemmas.insert(id.clone(), s.clone());
                        open_subgoals.remove(&id);
                        index.publish(&id, s);
                        changed.insert(plan::head(&s.conclusion));
                    } else {
                        let s = &table[&id];
                        open_goals.remove(&id);
                        index.publish(&id, s);
                        changed.insert(plan::head(&s.conclusion));
                    }
                    out.facts.insert(
                        id,
                        Fact {
                            round,
                            rule: Some(rule),
                        },
                    );
                }
                if open_goals.is_empty() {
                    break;
                }
                active = open_goals
                    .iter()
                    .chain(open_subgoals.iter())
                    .filter(|id| {
                        let goal = table
                            .get(id.as_str())
                            .or_else(|| candidates.get(id.as_str()))
                            .expect("open goal");
                        index.affected(goal, &changed)
                    })
                    .cloned()
                    .collect();
                continue;
            }
        }
        // Forward saturation reached a local fixed point with open source
        // goals remaining. Expand open goals/subgoals backward one layer.
        if round == limits.rounds {
            out.exhausted = true;
            immediate_reason = Some(SearchExhaustion::Rounds);
            break;
        }
        let to_expand: Vec<String> = open_goals
            .iter()
            .chain(open_subgoals.iter())
            .filter(|id| expanded_at.get(id.as_str()) != Some(&round))
            .cloned()
            .collect();
        if to_expand.is_empty() {
            break;
        }
        let stmts = plan::Statements {
            table,
            lemmas: &published_lemmas,
        };
        let remaining = limits.subgoals.saturating_sub(candidates.len());
        let mut pending: BTreeMap<Statement, usize> = BTreeMap::new();
        let mut capacity_full = false;
        for id in to_expand {
            if capacity_full {
                break;
            }
            let depth = candidate_depths.get(&id).copied().unwrap_or(0);
            let goal = table
                .get(&id)
                .or_else(|| candidates.get(&id))
                .expect("open goal");
            expanded_at.insert(id.clone(), round);
            if depth >= limits.depth || remaining == 0 {
                let mut blocked = false;
                let probe = index.expand(stmts, goal, &mut meter, &mut |sub| {
                    if !known_statements.contains(&sub)
                        && !pending.contains_key(&sub)
                        && validate::lemma_statement(&domain, &sub).is_ok()
                    {
                        blocked = true;
                        return Ok(false);
                    }
                    Ok(true)
                });
                match probe {
                    Ok(term_limited) => {
                        if blocked {
                            if depth >= limits.depth {
                                hit_depth = true;
                            } else {
                                hit_subgoals = true;
                                capacity_full = true;
                            }
                        }
                        if term_limited {
                            hit_term_size = true;
                        }
                    }
                    Err(Limit) => {
                        out.exhausted = true;
                        immediate_reason = Some(SearchExhaustion::Work);
                        break;
                    }
                }
                continue;
            }
            let next_depth = depth + 1;
            let expanded = index.expand(stmts, goal, &mut meter, &mut |sub| {
                if known_statements.contains(&sub) {
                    return Ok(true);
                }
                if let Some(d) = pending.get_mut(&sub) {
                    *d = (*d).min(next_depth);
                    return Ok(true);
                }
                if validate::lemma_statement(&domain, &sub).is_err() {
                    hit_term_size = true;
                    return Ok(true);
                }
                if pending.len() >= remaining {
                    hit_subgoals = true;
                    capacity_full = true;
                    return Ok(false);
                }
                pending.insert(sub, next_depth);
                *peak_pending = (*peak_pending).max(pending.len());
                Ok(true)
            });
            match expanded {
                Ok(term_limited) => {
                    if term_limited {
                        hit_term_size = true;
                    }
                }
                Err(Limit) => {
                    out.exhausted = true;
                    immediate_reason = Some(SearchExhaustion::Work);
                    break;
                }
            }
        }
        if out.exhausted {
            break;
        }
        let mut admitted = 0usize;
        for (stmt, depth) in pending {
            let mut id = format!("lemma:{next_lemma}");
            while table.contains_key(&id) || candidates.contains_key(&id) {
                next_lemma += 1;
                id = format!("lemma:{next_lemma}");
            }
            next_lemma += 1;
            known_statements.insert(stmt.clone());
            candidates.insert(id.clone(), stmt);
            candidate_depths.insert(id.clone(), depth);
            open_subgoals.insert(id.clone());
            active.insert(id);
            admitted += 1;
        }
        if admitted == 0 {
            break;
        }
    }
    if !open_goals.is_empty() && (hit_depth || hit_subgoals || hit_term_size) {
        out.exhausted = true;
    }
    let reason = if !out.exhausted {
        None
    } else {
        immediate_reason.or({
            if hit_subgoals {
                Some(SearchExhaustion::Subgoals)
            } else if hit_depth {
                Some(SearchExhaustion::Depth)
            } else if hit_term_size {
                Some(SearchExhaustion::TermSize)
            } else {
                None
            }
        })
    };
    let (pruned_lemmas, pruned_facts) = prune(table, &published_lemmas, &out.facts);
    out.lemmas = pruned_lemmas;
    out.facts = pruned_facts;
    out.work = limits.work - meter.0;
    Ok((out, reason))
}

/// Replay a search outcome with synthesized intermediate lemmas without
/// repeating search. The supplied `lemmas` and `facts` are untrusted: every
/// lemma must be disjoint from `table`, well-typed over `table`'s symbols,
/// proved at `round >= 1`, and validated in strict round order before the
/// external checker sees any dependent step.
pub fn replay_search(
    table: &Table,
    lemmas: &Table,
    facts: &BTreeMap<String, Fact>,
    mut check: impl FnMut(&str, &Statement, &Table, Option<&Rule>) -> bool,
) -> Result<(), String> {
    let domain = validate::table_domain(table)?;
    for (id, stmt) in lemmas {
        validate::lemma(table, &domain, id, stmt)?;
        let Some(fact) = facts.get(id) else {
            return Err(format!("unproved synthesized lemma: {id}"));
        };
        if fact.round == 0 || fact.rule.is_none() {
            return Err(format!("synthesized lemma cannot be a seed: {id}"));
        }
    }
    let mut by_round: BTreeMap<usize, Vec<(&str, &Fact)>> = BTreeMap::new();
    for (id, fact) in facts {
        let in_table = table.contains_key(id);
        let in_lemmas = lemmas.contains_key(id);
        if (!in_table && !in_lemmas)
            || (in_table && in_lemmas)
            || (fact.round == 0) != fact.rule.is_none()
            || (in_lemmas && fact.round == 0)
        {
            return Err(format!("invalid fact identity or round: {id}"));
        }
        by_round.entry(fact.round).or_default().push((id.as_str(), fact));
    }
    let mut published_lemmas = Table::new();
    let mut published_facts = BTreeMap::new();
    for (round, entries) in by_round {
        for &(id, fact) in &entries {
            let stmt = table.get(id).or_else(|| lemmas.get(id)).expect("checked id");
            if let Some(rule) = &fact.rule {
                validate::rule_over(
                    table,
                    &published_lemmas,
                    id,
                    stmt,
                    &published_facts,
                    round,
                    rule,
                )?;
            }
            if !check(id, stmt, &published_lemmas, fact.rule.as_ref()) {
                return Err(format!("proof rejected: {id}"));
            }
        }
        for (id, fact) in entries {
            if let Some(stmt) = lemmas.get(id) {
                published_lemmas.insert(id.to_string(), stmt.clone());
            }
            published_facts.insert(id.to_string(), fact.clone());
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests;
