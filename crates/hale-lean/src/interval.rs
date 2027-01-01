//! Render a discovered interval derivation. Lean checks the operands,
//! numeric side conditions and signed endpoints at every application.
use crate::{condition, expr};
use hale_model::proof::{
    algebra::RingAtom,
    interval::{Bound, Certificate, ClampCert, ClampRule, ClampStepKind, RefineKind, Rule},
    Compare, Condition, Term,
};
use std::fmt::Write;

const CHECK: &str = "(by decide +kernel)";

fn render_clamp_rule(rule: &ClampRule) -> String {
    match rule {
        ClampRule::Id(_) => "HaleIR.Range.clampId".to_owned(),
        ClampRule::Step {
            kind, cmp, c, rest, ..
        } => {
            let thm = match kind {
                ClampStepKind::LowerLt => "clampLowerLt",
                ClampStepKind::LowerLe => "clampLowerLe",
                ClampStepKind::LowerGeSwap => "clampLowerGeSwap",
                ClampStepKind::LowerGtSwap => "clampLowerGtSwap",
                ClampStepKind::UpperGt => "clampUpperGt",
                ClampStepKind::UpperGe => "clampUpperGe",
                ClampStepKind::UpperLeSwap => "clampUpperLeSwap",
                ClampStepKind::UpperLtSwap => "clampUpperLtSwap",
            };
            format!(
                "(HaleIR.Range.{thm} {} {} {} {CHECK})",
                expr(cmp, None),
                expr(c, None),
                render_clamp_rule(rest)
            )
        }
    }
}

fn render_clamp(c: &ClampCert) -> String {
    render_clamp_rule(&c.rule)
}

fn render_ring_env(atoms: &[RingAtom]) -> String {
    let items: Vec<String> = atoms
        .iter()
        .map(|a| match a {
            RingAtom::Input(i) => format!("x{i}"),
            RingAtom::Opaque(t) => expr(t, None),
        })
        .collect();
    format!("[{}]", items.join(", "))
}

fn render_ring_term(t: &Term, atoms: &[RingAtom]) -> String {
    match t {
        Term::Lit(k) => format!("(HaleIR.Algebra.RingExpr.lit ({k} : BitVec 64))"),
        Term::Arg(i) => {
            let idx = atoms
                .iter()
                .position(|a| a == &RingAtom::Input(*i))
                .expect("interned input atom");
            format!("(HaleIR.Algebra.RingExpr.var {idx})")
        }
        Term::Neg(x) => format!(
            "(HaleIR.Algebra.RingExpr.neg {})",
            render_ring_term(x, atoms)
        ),
        Term::Add(x, y) => format!(
            "(HaleIR.Algebra.RingExpr.add {} {})",
            render_ring_term(x, atoms),
            render_ring_term(y, atoms)
        ),
        Term::Sub(x, y) => format!(
            "(HaleIR.Algebra.RingExpr.sub {} {})",
            render_ring_term(x, atoms),
            render_ring_term(y, atoms)
        ),
        Term::Mul(x, y) => format!(
            "(HaleIR.Algebra.RingExpr.mul {} {})",
            render_ring_term(x, atoms),
            render_ring_term(y, atoms)
        ),
        _ => {
            let idx = atoms
                .iter()
                .position(|a| a == &RingAtom::Opaque(t.clone()))
                .expect("interned opaque atom");
            format!("(HaleIR.Algebra.RingExpr.var {idx})")
        }
    }
}

fn derive(b: &Bound) -> String {
    let part = |x: &Bound| format!("({})", derive(x));
    match b.rule.as_ref() {
        Rule::Literal(x) => format!("HaleIR.Range.literal {}", expr(x, None)),
        Rule::WordBounds(x) => format!("HaleIR.Range.wordBounds {}", expr(x, None)),
        Rule::Mask(x, k) => format!("HaleIR.Range.mask {} {k} {CHECK}", expr(x, None)),
        Rule::LowMaskBounds { mask, bits, inner } => format!(
            "HaleIR.Range.lowMaskBounds (m := {}) {} {bits} {CHECK}",
            expr(mask, None),
            part(inner)
        ),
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
        Rule::ByLowMaskRight {
            mask,
            bits,
            right_bound,
            diff,
        } => format!(
            "HaleIR.Range.byLowMaskRight (m := {}) {} {bits} {CHECK} {}",
            expr(mask, None),
            part(right_bound),
            part(diff)
        ),
        Rule::ByLowMaskLeft {
            mask,
            bits,
            left_bound,
            diff,
        } => format!(
            "HaleIR.Range.byLowMaskLeft (m := {}) {} {bits} {CHECK} {}",
            expr(mask, None),
            part(left_bound),
            part(diff)
        ),
        Rule::ByOffset(x, delta) => format!(
            "HaleIR.Range.byOffset {} {} {CHECK}",
            expr(x, None),
            part(delta)
        ),
        Rule::Neg(x) => format!("HaleIR.Range.neg {} {CHECK}", part(x)),
        Rule::Shl(x, k) => format!(
            "HaleIR.Range.shl {} {k} ({}) ({}) {CHECK} {CHECK}",
            part(x),
            b.lo,
            b.hi
        ),
        Rule::Shr(x, k) => format!(
            "HaleIR.Range.shr {} {k} ({}) ({}) {CHECK}",
            part(x),
            b.lo,
            b.hi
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
        Rule::Choose { cond, yes, no } => format!(
            "HaleIR.Range.choose (P := {}) {} {} ({}) ({}) {CHECK}",
            condition(cond, None),
            part(yes),
            part(no),
            b.lo,
            b.hi
        ),
        Rule::ChooseWith {
            cond,
            hyp_yes,
            hyp_no,
            yes,
            no,
        } => format!(
            "HaleIR.Range.chooseWith (P := {}) (fun {hyp_yes} => {}) (fun {hyp_no} => {}) ({}) ({}) {CHECK}",
            condition(cond, None),
            derive(yes),
            derive(no),
            b.lo,
            b.hi
        ),
        Rule::GuardRefine {
            kind,
            hyp,
            threshold,
            base,
        } => {
            let (thm, endpoint) = match kind {
                RefineKind::Lt => ("refineLt", b.hi),
                RefineKind::NotLt => ("refineNotLt", b.lo),
                RefineKind::Le => ("refineLe", b.hi),
                RefineKind::NotLe => ("refineNotLe", b.lo),
            };
            format!(
                "HaleIR.Range.{thm} (k := {}) {hyp} {} ({endpoint}) {CHECK}",
                expr(threshold, None),
                part(base)
            )
        }
        Rule::ClampBounds { clamp, inner } => format!(
            "HaleIR.Range.clampBounds {} {} ({}) ({}) {CHECK}",
            render_clamp(clamp),
            part(inner),
            b.lo,
            b.hi
        ),
        Rule::Exact { left, right, tight } => format!("({}).1", exact(left, right, tight)),
        Rule::Same(x) => format!("HaleIR.Range.same {}", expr(x, None)),
        Rule::Lost(x, m, n) => format!(
            "HaleIR.Range.lost {} {m} {n} {CHECK} {CHECK}",
            expr(x, None)
        ),
        Rule::ByNeg(x) => format!("HaleIR.Range.byNeg {} {CHECK}", part(x)),
        Rule::ByAddRight(dxy, hz) => {
            format!("HaleIR.Range.byAddRight {} {} {CHECK}", part(dxy), part(hz))
        }
        Rule::BySubRight(dxy, hz) => {
            format!("HaleIR.Range.bySubRight {} {} {CHECK}", part(dxy), part(hz))
        }
        Rule::ByAddLeft(dxy, hz) => {
            format!("HaleIR.Range.byAddLeft {} {} {CHECK}", part(dxy), part(hz))
        }
        Rule::BySubLeft(dxy, hz) => {
            format!("HaleIR.Range.bySubLeft {} {} {CHECK}", part(dxy), part(hz))
        }
        Rule::BySum(x) => format!("HaleIR.Range.bySum {}", part(x)),
        Rule::ByDiff(x) => format!("HaleIR.Range.byDiff {}", part(x)),
        Rule::ByLeft(x) => format!("HaleIR.Range.byLeft {}", part(x)),
        Rule::ByRight(x) => format!("HaleIR.Range.byRight {}", part(x)),
        Rule::ByBilinear(x) => format!("HaleIR.Range.byBilinear {}", part(x)),
        Rule::ByBilinearAlt(x) => format!("HaleIR.Range.byBilinearAlt {}", part(x)),
        Rule::ShrDiff {
            left,
            right,
            diff,
            shift,
        } => format!(
            "HaleIR.Range.shrDiff {} {} {} {shift} ({}) ({}) {CHECK} {CHECK} {CHECK} {CHECK}",
            part(left),
            part(right),
            part(diff),
            b.lo,
            b.hi
        ),
        Rule::ClampBothDiff {
            left_clamp,
            right_clamp,
            left_inner,
            right_inner,
            diff,
        } => format!(
            "HaleIR.Range.clampBothDiff {} {} {} {} {CHECK} {} ({}) ({}) {CHECK} {CHECK}",
            render_clamp(left_clamp),
            render_clamp(right_clamp),
            part(left_inner),
            part(right_inner),
            part(diff),
            b.lo,
            b.hi
        ),
        Rule::ClampRightDiff {
            right_clamp,
            left_inner,
            right_inner,
            diff,
        } => format!(
            "HaleIR.Range.clampRightDiff {} {} {} {CHECK} {} ({}) ({}) {CHECK} {CHECK}",
            render_clamp(right_clamp),
            part(left_inner),
            part(right_inner),
            part(diff),
            b.lo,
            b.hi
        ),
        Rule::ClampLeftDiff {
            left_clamp,
            left_inner,
            right_inner,
            diff,
        } => format!(
            "HaleIR.Range.clampLeftDiff {} {} {} {CHECK} {} ({}) ({}) {CHECK} {CHECK}",
            render_clamp(left_clamp),
            part(left_inner),
            part(right_inner),
            part(diff),
            b.lo,
            b.hi
        ),
        Rule::ByAlgebra {
            target,
            paired,
            atoms,
            inner,
        } => {
            let env = render_ring_env(atoms);
            let rl = render_ring_term(target, atoms);
            let rr = render_ring_term(paired, atoms);
            format!(
                "HaleIR.Range.byEqual (HaleIR.Algebra.eq_of_norm {env} {rl} {rr} {CHECK}) {}",
                part(inner)
            )
        }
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

/// A named lemma for an exact difference, reusable by later buffer obligations.
pub struct Delta<'a> {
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
        match (t, b.rule.as_ref()) {
            (Term::Add(x, y), Rule::Add(bx, by)) => {
                return format!(
                    "HaleIR.Range.add ({}) ({}) {CHECK}",
                    self.endpoint(x, bx),
                    self.endpoint(y, by)
                );
            }
            (Term::Sub(x, y), Rule::Sub(bx, by)) => {
                return format!(
                    "HaleIR.Range.sub ({}) ({}) {CHECK}",
                    self.endpoint(x, bx),
                    self.endpoint(y, by)
                );
            }
            _ => {}
        }
        let (Term::Sub(x, y), Rule::Exact { left, right, tight }) = (t, b.rule.as_ref()) else {
            return derive(b);
        };
        let vars = self.vars;
        if let Some(Delta { name: id, .. }) = self.emitted.iter().find(|d| d.term == t) {
            return if vars.is_empty() {
                format!("{id}.1")
            } else {
                format!("({id} {vars}).1")
            };
        }
        let id = format!("{}_{}", self.prefix, self.emitted.len());
        let binder = if vars.is_empty() {
            String::new()
        } else {
            format!(" ({vars} : BitVec 64)")
        };
        let (x, y) = (expr(x, None), expr(y, None));
        let (lo, hi) = (b.lo, b.hi);
        let proof = exact(left, right, tight);
        if x.len() + y.len() > 2048 {
            writeln!(
                self.definitions,
                "\nset_option linter.unusedVariables false in\nset_option maxHeartbeats 4000000 in\ntheorem {id}{binder} : HaleIR.Range.ExactDelta {x} {y} ({lo}) ({hi}) :=\n  {proof}\n"
            )
            .unwrap();
        } else {
            let delta = format!("({x}.toInt - {y}.toInt)");
            writeln!(
                self.definitions,
                "\nset_option linter.unusedVariables false in\ntheorem {id}{binder} :\n    HaleIR.Range.Between ({x} - {y}) ({lo}) ({hi}) ∧\n    ({x} - {y}).toInt = {delta} ∧\n    ({lo} : Int) ≤ {delta} ∧ {delta} ≤ ({hi} : Int) :=\n  {proof}\n"
            )
            .unwrap();
        }
        let application = if vars.is_empty() {
            format!("{id}.1")
        } else {
            format!("({id} {vars}).1")
        };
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

/// Each entry has a distinct destination slot. Identical arithmetic
/// may reuse a lemma, independently of whether any claim succeeded.
pub fn written<'a>(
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

/// As [`written`], with a caller-generated prefix for the lemmas.
pub fn named_written<'a>(
    definitions: &mut String,
    prefix: String,
    inputs: usize,
    observations: &'a [Option<(Term, Bound)>],
) -> Vec<Delta<'a>> {
    let vars = (0..inputs)
        .map(|i| format!("x{i}"))
        .collect::<Vec<_>>()
        .join(" ");
    let mut output = Output {
        definitions,
        prefix,
        vars: &vars,
        emitted: Vec::new(),
    };
    for (term, bound) in observations.iter().flatten() {
        output.endpoint(term, bound);
    }
    output.emitted
}

/// Emit the signed bound for one term under a generated theorem name.
pub fn emit_value_bound(
    definitions: &mut String,
    name: &str,
    inputs: usize,
    term: &Term,
    b: &Bound,
) {
    let vars = (0..inputs)
        .map(|i| format!("x{i}"))
        .collect::<Vec<_>>()
        .join(" ");
    let binder = if vars.is_empty() {
        String::new()
    } else {
        format!(" ({vars} : BitVec 64)")
    };
    let val = expr(term, None);
    let (lo, hi) = (b.lo, b.hi);
    let proof = format!(
        "HaleIR.Range.endpoints ({}) ({lo}) ({hi}) {CHECK}",
        derive(b)
    );
    writeln!(
        definitions,
        "\nset_option linter.unusedVariables false in\nset_option maxHeartbeats 4000000 in\ntheorem {name}{binder} : HaleIR.Range.Between ({val}) ({lo}) ({hi}) :=\n  {proof}\n"
    )
    .unwrap();
}

/// Render a compiler-selected proof of `goal` and its reusable difference lemmas.
/// The goal and certificate must come from the same judgment. Their shapes
/// must agree, and the caller supplies the space-separated Lean binders.
pub fn statement<'a>(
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
