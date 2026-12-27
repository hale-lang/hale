//! Diagnostic metadata for the first structural equation. The reducer
//! still returns exactly one success or failure to its existing callers.
use super::{Lemma, Program, Refusal, Sort, Value};
use hale_model::proof::ProjectionIssue::{self, Limit, Unsupported};
use hale_syntax::error::{ProofBudget, ProofDiagnostic};

#[derive(Debug)]
pub(super) struct Failure {
    detail: &'static str,
    issue: Option<ProjectionIssue>,
    case: Option<Box<Case>>,
}

#[derive(Debug)]
struct Case {
    equation: String,
    assumptions: Vec<String>,
}

impl From<&'static str> for Failure {
    fn from(detail: &'static str) -> Self {
        Self {
            detail,
            issue: None,
            case: None,
        }
    }
}

impl From<ProjectionIssue> for Failure {
    fn from(issue: ProjectionIssue) -> Self {
        let detail = match issue {
            Unsupported(op) => op,
            Limit(..) => "structural term exceeds depth limit",
        };
        Self {
            detail,
            issue: Some(issue),
            case: None,
        }
    }
}

impl Failure {
    // A bounded fallback can discover a limit while trying the
    // original obligation. Preserve the first case, its hypotheses
    // and any earlier, more specific reason for refusal.
    pub(super) fn note_limit(&mut self, name: &'static str, configured: usize, requested: usize) {
        self.issue
            .get_or_insert(Limit(name, configured, configured, requested));
    }

    pub(super) fn limit(
        name: &'static str,
        configured: usize,
        requested: usize,
        detail: &'static str,
    ) -> Self {
        Self::spent(name, configured, configured, requested, detail)
    }

    pub(super) fn spent(
        name: &'static str,
        configured: usize,
        consumed: usize,
        requested: usize,
        detail: &'static str,
    ) -> Self {
        Self {
            detail,
            issue: Some(Limit(name, configured, consumed, requested)),
            case: None,
        }
    }

    pub(super) fn at(mut self, ir: &Program, family: usize, tag: usize, lemma: &Lemma) -> Self {
        let data = &ir.families[family];
        let (name, fields) = &data.variants[tag];
        let n = lemma.params.len() + 1;
        let args = (n..n + fields.len())
            .map(|i| format!("x{i}"))
            .collect::<Vec<_>>();
        let input = format!("{}::{name}({})", data.tags, args.join(", "));
        let equation = |x: &str| {
            format!(
                "{} == {}",
                render(ir, &lemma.left, x, &mut 64),
                render(ir, &lemma.right, x, &mut 64)
            )
        };
        let binders = if n == 1 {
            String::new()
        } else {
            format!(
                "for all {}, ",
                (1..n)
                    .map(|i| format!("x{i}"))
                    .collect::<Vec<_>>()
                    .join(", ")
            )
        };
        let assumptions = fields
            .iter()
            .zip(args)
            .filter(|(t, _)| **t == Sort::Data(family))
            .map(|(_, arg)| format!("{binders}{}", equation(&arg)))
            .collect();
        self.case = Some(Box::new(Case {
            equation: equation(&input),
            assumptions,
        }));
        self
    }

    pub(super) fn project(self, name: &str) -> Refusal {
        self.finish(name, format!("project {name}"), None)
    }

    pub(super) fn report(self, name: &str, spec: &str, closure: Option<ProofBudget>) -> Refusal {
        self.finish(name, format!("{name} refines {spec}"), closure)
    }

    pub(super) fn budget(&self) -> Option<ProofBudget> {
        let Some(Limit(resource, configured, consumed, requested)) = self.issue else {
            return None;
        };
        let mut budget = super::super::diagnostic::limit(resource, configured, requested);
        budget.consumed = consumed;
        Some(budget)
    }

    fn finish(self, name: &str, mut obligation: String, closure: Option<ProofBudget>) -> Refusal {
        let mut budgets: Vec<_> = self.budget().into_iter().collect();
        let mut unsupported = vec![];
        if let Some(Unsupported(op)) = self.issue {
            unsupported.push(op);
        }
        budgets.extend(closure);
        let kind = if !budgets.is_empty() {
            "exhausted"
        } else if !unsupported.is_empty() {
            "unsupported"
        } else {
            "unresolved"
        };
        let mut assumptions = vec![];
        if let Some(case) = self.case {
            obligation = format!("{obligation} ({})", case.equation);
            assumptions = case.assumptions;
        }
        Refusal::Open(Box::new(ProofDiagnostic {
            ordinal: 0,
            kind,
            obligation,
            assumptions,
            budgets,
            unsupported,
            detail: format!("`{name}`: {}", self.detail),
        }))
    }
}

// Report the actual generalized hypothesis, including any unfolded
// producer or consumer. Bound rendering separately from proof search.
fn render(ir: &Program, v: &Value, input: &str, room: &mut usize) -> String {
    use Value::*;
    if *room == 0 {
        return "…".into();
    }
    *room -= 1;
    let mut sub = |t: &Value| render(ir, t, input, room);
    match v {
        Slot(0) => input.into(),
        Slot(i) => format!("x{i}"),
        Lit(i) => i.to_string(),
        Binary(op, a, b) => format!("{op:?}({}, {})", sub(a), sub(b)),
        Branch(op, p, a, b) => format!(
            "if {} {} {} then {} else {}",
            sub(&p[0]),
            op.symbol(),
            sub(&p[1]),
            sub(a),
            sub(b)
        ),
        Apply(f, xs) => format!(
            "{}({})",
            ir.functions[*f].name,
            xs.iter().map(sub).collect::<Vec<_>>().join(", ")
        ),
        Construct(k, t, xs) => format!(
            "{}::{}({})",
            ir.families[*k].tags,
            ir.families[*k].variants[*t].0,
            xs.iter().map(sub).collect::<Vec<_>>().join(", ")
        ),
    }
}
