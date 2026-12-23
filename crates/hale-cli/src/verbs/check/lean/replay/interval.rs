//! Render a discovered interval derivation. Lean checks the operands,
//! numeric side conditions and signed endpoints at every application.
use super::expr;
use hale_model::proof::{Compare, Condition, Term};
use hale_types::proof::interval::{Bound, Certificate, Rule};
use std::fmt::Write;

const CHECK: &str = "(by decide +kernel)";

fn derive(b: &Bound) -> String {
    let part = |x: &Bound| format!("({})", derive(x));
    match b.rule.as_ref() {
        Rule::Literal(x) => format!("HaleIR.Range.literal {}", expr(x, None)),
        Rule::Mask(x, k) => format!("HaleIR.Range.mask {} {k} {CHECK}", expr(x, None)),
        Rule::HighMask(m, x) => format!(
            "HaleIR.Range.highMask {} {} {CHECK} {CHECK}",
            expr(m, None),
            part(x)
        ),
        Rule::ByMask(m, x) => format!(
            "HaleIR.Range.byMask {} {} {CHECK} {CHECK}",
            expr(m, None),
            part(x)
        ),
        Rule::ByOffset(x, delta) => format!(
            "HaleIR.Range.byOffset {} {} {CHECK}",
            expr(x, None),
            part(delta)
        ),
        Rule::Add(x, y) => format!("HaleIR.Range.add {} {} {CHECK}", part(x), part(y)),
        Rule::Sub(x, y) => format!("HaleIR.Range.sub {} {} {CHECK}", part(x), part(y)),
        Rule::Mul(x, y) => format!(
            "HaleIR.Range.mul {} {} ({}) ({}) {CHECK} {CHECK}",
            part(x),
            part(y),
            b.lo,
            b.hi
        ),
        Rule::Exact { left, right, tight } => format!("({}).1", exact(left, right, tight)),
        Rule::Same(x) => format!("HaleIR.Range.same {}", expr(x, None)),
        Rule::Lost(x, m, n) => format!(
            "HaleIR.Range.lost {} {m} {n} {CHECK} {CHECK}",
            expr(x, None)
        ),
        Rule::BySum(x) => format!("HaleIR.Range.bySum {}", part(x)),
        Rule::ByDiff(x) => format!("HaleIR.Range.byDiff {}", part(x)),
        Rule::ByLeft(x) => format!("HaleIR.Range.byLeft {}", part(x)),
        Rule::ByRight(x) => format!("HaleIR.Range.byRight {}", part(x)),
    }
}

fn exact(left: &Bound, right: &Bound, tight: &Bound) -> String {
    format!(
        "HaleIR.Range.exactDelta ({}) ({}) {CHECK} (HaleIR.Range.endpoints ({}) ({}) ({}) {CHECK})",
        derive(left),
        derive(right),
        derive(tight),
        tight.lo,
        tight.hi
    )
}

pub(super) struct Delta<'a> {
    pub term: &'a Term,
    pub name: String,
    pub lo: i64,
    pub hi: i64,
}

struct Output<'a, 'w> {
    definitions: &'w mut String,
    prefix: String,
    vars: &'w str,
    emitted: Vec<Delta<'a>>,
}

impl<'a> Output<'a, '_> {
    // Give consumers the integer comparison as well as the word claim.
    // Reuse a shared difference for the two sides of a range contract.
    fn endpoint(&mut self, t: &'a Term, b: &Bound) -> String {
        let (Term::Sub(x, y), Rule::Exact { left, right, tight }) = (t, b.rule.as_ref()) else {
            return derive(b);
        };
        let vars = self.vars;
        if let Some(Delta { name: id, .. }) = self.emitted.iter().find(|d| d.term == t) {
            return format!("({id} {vars}).1");
        }
        let id = format!("{}_{}", self.prefix, self.emitted.len());
        let binder = if vars.is_empty() {
            String::new()
        } else {
            format!(" ({vars} : BitVec 64)")
        };
        let (x, y) = (expr(x, None), expr(y, None));
        let delta = format!("({x}.toInt - {y}.toInt)");
        let (lo, hi) = (b.lo, b.hi);
        let proof = exact(left, right, tight);
        writeln!(self.definitions, "\ntheorem {id}{binder} :\n    HaleIR.Range.Between ({x} - {y}) ({lo}) ({hi}) ∧\n    ({x} - {y}).toInt = {delta} ∧\n    ({lo} : Int) ≤ {delta} ∧ {delta} ≤ ({hi} : Int) :=\n  {proof}\n").unwrap();
        let application = format!("({id} {vars}).1");
        self.emitted.push(Delta {
            term: t,
            name: id,
            lo,
            hi,
        });
        application
    }

    fn prove(&mut self, goal: &'a Condition<usize>, c: &Certificate) -> String {
        match (goal, c) {
            (Condition::And(a, b), Certificate::Both(l, r)) => {
                format!("And.intro ({}) ({})", self.prove(a, l), self.prove(b, r))
            }
            (
                Condition::Compare(op, x, y),
                Certificate::Ordered {
                    strict,
                    left,
                    right,
                },
            ) => {
                let (x, y) = if matches!(op, Compare::Gt | Compare::Ge) {
                    (y, x)
                } else {
                    (x, y)
                };
                let order = if *strict { "lt" } else { "le" };
                format!(
                    "HaleIR.Range.{order} ({}) ({}) {CHECK}",
                    self.endpoint(x, left),
                    self.endpoint(y, right)
                )
            }
            _ => unreachable!("certificate and original goal have different shapes"),
        }
    }
}

// Each entry has a distinct destination slot. Identical arithmetic
// may reuse a lemma, independently of whether any claim succeeded.
pub(super) fn written<'a>(
    definitions: &mut String,
    id: usize,
    inputs: usize,
    observations: &'a [Option<(Term, Bound)>],
) -> Vec<Delta<'a>> {
    let vars = (0..inputs)
        .map(|i| format!("x{i}"))
        .collect::<Vec<_>>()
        .join(" ");
    let mut output = Output {
        definitions,
        prefix: format!("signed_word_{id}"),
        vars: &vars,
        emitted: Vec::new(),
    };
    for (term, bound) in observations.iter().flatten() {
        output.endpoint(term, bound);
    }
    output.emitted
}

pub(super) fn statement<'a>(
    definitions: &mut String,
    ordinal: u32,
    member: usize,
    vars: &str,
    goal: &'a Condition<usize>,
    c: &Certificate,
) -> (String, Vec<Delta<'a>>) {
    let mut out = Output {
        definitions,
        prefix: format!("signed_{ordinal}_{member}"),
        vars,
        emitted: Vec::new(),
    };
    let proof = out.prove(goal, c);
    let theorem = if vars.is_empty() {
        proof
    } else {
        format!("fun {vars} => {proof}")
    };
    (theorem, out.emitted)
}
