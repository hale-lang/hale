//! A record of the existing search. Diagnostics neither retry a goal
//! nor contribute facts to a proof.
use super::{Goal, Refusal};
use hale_model::proof::{Compare, Condition, Term, Word};
use hale_syntax::error::{ProofBudget as Budget, ProofDiagnostic as Report};
use serde_json::{json, Value};

pub fn json(p: &Report) -> Value {
    let budgets: Vec<_> = p
        .budgets
        .iter()
        .map(|b| {
            json!({
                "name": b.name, "configured": b.configured, "consumed": b.consumed,
                "exhausted": b.exhausted, "requested": b.requested
            })
        })
        .collect();
    json!({"ordinal":p.ordinal,"kind":p.kind,"obligation":p.obligation,
        "assumptions":p.assumptions,"budgets":budgets,"unsupported":p.unsupported,"detail":p.detail})
}

impl Refusal {
    /// The ordinal and goal come from the same claim row as the evaluation.
    pub fn report(&self, ordinal: u32, goal: &Goal) -> Value {
        json(&self.diagnostic(ordinal, goal))
    }

    pub fn diagnostic(&self, ordinal: u32, goal: &Goal) -> Report {
        let (kind, detail) = match self {
            Self::Open(p) => {
                let mut p = (**p).clone();
                p.ordinal = ordinal;
                return p;
            }
            Self::Missing(s) => ("unresolved", s),
            Self::Violated(s) | Self::KeyedRestart(s) | Self::Restart { reason: s, .. } => ("counterexample", s),
            Self::Invalid(s) => ("invalid", s),
        };
        let (law, arg, bound) = goal.predicate.parts();
        let obligation = goal
            .predicate
            .formula()
            .map(ToString::to_string)
            .unwrap_or_else(|| {
                let mut s = law.to_owned();
                if let Some(x) = arg {
                    let x = hale_syntax::ast::unbound_group_name(x).unwrap_or(x);
                    s.push_str(&format!(" {x}"));
                }
                if let Some(n) = bound {
                    s.push_str(&format!(" {n}"));
                }
                s
            });
        Report {
            ordinal,
            kind,
            obligation,
            assumptions: vec![],
            budgets: vec![],
            unsupported: vec![],
            detail: detail.clone(),
        }
    }
}

pub(super) fn projection(
    name: &str,
    why: &str,
    issue: Option<&hale_model::proof::ProjectionIssue>,
) -> Refusal {
    use hale_model::proof::ProjectionIssue;
    let obligation = format!("evaluate {name}");
    let (kind, unsupported, budgets) = match issue {
        Some(ProjectionIssue::Limit(resource, n, used, required)) => {
            let mut b = limit(resource, *n, *required);
            b.consumed = *used;
            ("exhausted", vec![], vec![b])
        }
        Some(ProjectionIssue::Unsupported(op)) => ("unsupported", vec![*op], vec![]),
        None => return Refusal::Missing(format!("`{name}` {why}")),
    };
    Refusal::Open(Box::new(Report {
        ordinal: 0,
        kind,
        obligation,
        assumptions: vec![],
        budgets,
        unsupported,
        detail: format!("`{name}` {why}"),
    }))
}

pub fn describe(p: &Report) -> String {
    let mut s = format!(
        "{}. First unresolved obligation `{}`.",
        p.detail, p.obligation
    );
    if p.assumptions.is_empty() {
        s.push_str(" No local assumptions.");
    } else {
        s.push_str(&format!(" Assuming {}.", p.assumptions.join(", ")));
    }
    // Projection can already name the unsupported operation verbatim.
    if !p.unsupported.is_empty()
        && !matches!(p.unsupported.as_slice(), [op] if p.detail.ends_with(*op))
    {
        s.push_str(&format!(
            " The unsupported step involves {}.",
            p.unsupported.join(", ").replace('_', " ")
        ));
    }
    for b in &p.budgets {
        let label = b.name.replace('_', " ");
        s.push_str(&format!(" Used {} of {} {label}", b.consumed, b.configured));
        if b.exhausted {
            s.push_str(" (limit reached");
            if let Some(n) = b.requested {
                s.push_str(&format!(", needed {n}"));
            }
            s.push(')');
        }
        s.push('.');
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::proof::decide;
    use hale_model::proof::{Goal, Predicate};

    fn row() -> Goal {
        Goal {
            predicate: Predicate::Theorem("test".into()),
            groups: vec![],
            topics: vec![],
        }
    }

    #[test]
    fn exhaustion_is_observed_on_a_refused_step() {
        fn full(depth: u8) -> Expr {
            if depth == 0 {
                return Condition::Bool(true);
            }
            let x = full(depth - 1);
            Condition::And(x.clone().into(), x.into())
        }
        // Every leaf is true. The traversal refuses its 1025th call.
        let exact = Condition::Not(Condition::Not(Condition::Bool(true).into()).into());
        let boundary = Condition::And(
            full(8).into(),
            Condition::And(full(8).into(), exact.into()).into(),
        );
        let why = decide::check("branches", 0, boundary).unwrap_err();
        let r = why.report(17, &row());
        assert_eq!(r["kind"], "exhausted");
        assert_eq!(r["ordinal"], 17);
        assert_eq!(
            r["budgets"][0],
            json!({"name":"proof_steps","configured":1024,"consumed":1024,"requested":1025,"exhausted":true})
        );
        assert_eq!(r["unsupported"], json!([]));
        assert!(decide::check("smaller", 0, full(9)).is_ok());
    }

    #[test]
    fn a_later_index_limit_preserves_the_first_unresolved_comparison() {
        let lower = Condition::Compare(Compare::Le, Term::Lit(0), Term::Arg(0));
        let mut guard = lower.clone();
        for _ in 0..65 {
            guard = Condition::And(guard.into(), lower.clone().into());
        }
        let post = Condition::Compare(
            Compare::Le,
            Term::Arg(0),
            Term::Add(Term::Arg(0).into(), Term::Lit(0).into()),
        );
        let mut search = Search::new(true);
        search.fail(&post, true, &[(lower, true)], vec![]);
        let goal = Condition::Implies(guard.into(), post.into());
        assert!(crate::proof::index::word::prove(1, &goal, &mut search).is_none());
        let report = search.refusal("index", &[]).report(0, &row());
        assert_eq!(report["kind"], "exhausted");
        assert_eq!(report["assumptions"].as_array().unwrap().len(), 1);
        assert_eq!(report["budgets"][1]["name"], "index_projection_nodes");
        assert_eq!(report["budgets"][1]["configured"], 256);
        assert_eq!(report["budgets"][1]["consumed"], 0);
        assert_eq!(report["budgets"][1]["requested"], goal.nodes());
    }

    #[test]
    fn polynomial_limits_are_distinct_from_case_search() {
        let mut lhs = Term::Arg(0);
        for _ in 1..17 {
            lhs = Term::Mul(lhs.into(), Term::Arg(0).into());
        }
        let rhs = Term::Mul(Term::Lit(1).into(), lhs.clone().into());
        let err = decide::check("power", 1, Condition::Compare(Compare::Eq, lhs, rhs)).unwrap_err();
        let p = err.report(1, &row());
        assert_eq!(p["kind"], "exhausted");
        assert_eq!(p["budgets"][0]["exhausted"], false);
        assert_eq!(p["budgets"][1]["name"], "polynomial_degree");
        assert_eq!(p["budgets"][1]["configured"], 16);
        assert_eq!(p["budgets"][1]["requested"], 17);
    }

    #[test]
    fn counterexamples_still_override_unsolved_leaves() {
        let err = decide::check(
            "false",
            1,
            Condition::Compare(Compare::Le, Term::Arg(0), Term::Lit(0)),
        )
        .unwrap_err();
        assert!(matches!(err, Refusal::Violated(_)));
        let p = err.report(8, &row());
        assert_eq!(p["kind"], "counterexample");
        assert_eq!(p["budgets"], json!([]));
        assert!(p["detail"].as_str().unwrap().contains("[1]"));
    }
}

type Expr = Condition<usize>;
pub(super) const STEPS: usize = 1024;
pub(super) const NODES: usize = 16384;
pub(super) const INPUTS: usize = 128;

pub(super) fn limit(name: &'static str, configured: usize, requested: usize) -> Budget {
    Budget {
        name,
        configured,
        consumed: configured,
        exhausted: true,
        requested: Some(requested),
    }
}

pub(super) fn oversized(name: &str, obligation: String, budget: Budget) -> Refusal {
    Refusal::Open(Box::new(Report {
        ordinal: 0,
        kind: "exhausted",
        obligation,
        assumptions: vec![],
        budgets: vec![budget],
        unsupported: vec![],
        detail: format!("`{name}` exceeds the projection budget"),
    }))
}

pub(super) fn render(expr: &Expr, positive: bool, names: &[&str]) -> String {
    let named = expr
        .bind(&mut |i| {
            Ok::<_, std::convert::Infallible>(Word::Arg(
                names
                    .get(*i)
                    .map(|x| x.to_string())
                    .unwrap_or_else(|| format!("x{i}")),
            ))
        })
        .unwrap();
    if positive {
        named.to_string()
    } else {
        Condition::Not(named.into()).to_string()
    }
}

struct Leaf {
    goal: Expr,
    positive: bool,
    facts: Vec<(Expr, bool)>,
    limits: Vec<Budget>,
}

pub(super) struct Search {
    pub remaining: usize,
    /// Opt-in word contracts can follow unshared conditional operands.
    pub split_operands: bool,
    pub exhausted: bool,
    pub record: bool,
    first: Option<Leaf>,
}

impl Search {
    pub fn new(record: bool) -> Self {
        Self {
            remaining: STEPS,
            split_operands: false,
            exhausted: false,
            record,
            first: None,
        }
    }
    pub fn has_leaf(&self) -> bool {
        self.first.is_some()
    }
    pub fn clear(&mut self) {
        self.first = None;
    }
    pub fn fail(
        &mut self,
        goal: &Expr,
        positive: bool,
        facts: &[(Expr, bool)],
        limits: Vec<Budget>,
    ) -> bool {
        if self.record && self.first.is_none() {
            self.first = Some(Leaf {
                goal: goal.clone(),
                positive,
                facts: facts.to_vec(),
                limits,
            });
        }
        false
    }
    pub fn record_limit(&mut self, budget: Budget) {
        if let Some(leaf) = &mut self.first {
            leaf.limits.push(budget);
        }
    }
    pub fn refusal(self, name: &str, names: &[&str]) -> Refusal {
        let leaf = self.first.expect("an unresolved search has a failed leaf");
        let mut budgets = vec![Budget {
            name: "proof_steps",
            configured: STEPS,
            consumed: STEPS - self.remaining,
            exhausted: self.exhausted,
            requested: self.exhausted.then_some(STEPS + 1),
        }];
        budgets.extend(leaf.limits);
        let mut unsupported = Vec::new();
        let (kind, why) = if budgets.iter().any(|b| b.exhausted) {
            ("exhausted", "reached a search limit")
        } else if matches!(&leaf.goal, Condition::Compare(Compare::Ge|Compare::Gt|Compare::Le|Compare::Lt,a,b)
            if [a,b].iter().any(|t|matches!(t,Term::Sub(..)|Term::Add(..)|Term::Mul(..)|Term::Neg(..))))
        {
            unsupported.push("signed_order_over_wrapping_arithmetic");
            ("unsupported", "could not establish the signed comparison")
        } else {
            ("unresolved", "has no proof from the available facts")
        };
        Refusal::Open(Box::new(Report {
            ordinal: 0,
            kind,
            obligation: render(&leaf.goal, leaf.positive, names),
            assumptions: leaf
                .facts
                .iter()
                .map(|(f, p)| render(f, *p, names))
                .collect(),
            budgets,
            unsupported,
            detail: format!("`{name}` {why}"),
        }))
    }
}
