//! Replay the per-phase input bound on the source equations themselves.
//! Each step specializes only the phase. All other registers are arbitrary.
use super::super::{comparison, literal, term, Proof, Value};
use hale_types::proof::structural::{spine::Step, Consumption};
use std::fmt::Write;

// Reconstruct the transition to check specialization by conversion before
// splitting. A wrong phase, expression or tail changes this equality.
fn body(c: &Consumption, step: &Step) -> String {
    match step {
        Step::Test(op, [a, b], yes, no) => {
            let test = comparison(*op, &term(a), &term(b));
            format!("(if {test} then {} else {})", body(c, yes), body(c, no))
        }
        Step::Return { call, output } => {
            let m = &c.machine;
            let tail = m.initial.len() + 2;
            let recur = || {
                let args = call
                    .as_ref()
                    .unwrap()
                    .iter()
                    .map(|a| format!(" {}", term(a)))
                    .collect::<String>();
                format!("(f{} x{tail}{args})", m.worker)
            };
            if let Some((tag, fields)) = output {
                let args = fields
                    .iter()
                    .map(|v| format!(" {}", v.as_ref().map(term).unwrap_or_else(recur)))
                    .collect::<String>();
                format!("(D{}.c{tag}{args})", c.output)
            } else {
                recur()
            }
        }
    }
}

fn branch(out: &mut String, c: &Consumption, step: &Step, indent: &str) {
    match step {
        Step::Test(op, [a, b], yes, no) => {
            let test = comparison(*op, &term(a), &term(b));
            writeln!(out, "{indent}by_cases hit : {test}").unwrap();
            for (arm, rule) in [(yes, "ite_eq_left"), (no, "ite_eq_right")] {
                writeln!(out, "{indent}· rw [{rule} hit]").unwrap();
                branch(out, c, arm, &format!("{indent}  "));
            }
        }
        Step::Return { call, output } => {
            if output.is_some() {
                writeln!(out, "{indent}simp only [span]").unwrap();
            }
            if let Some(args) = call {
                let Value::Lit(phase) = args[0] else {
                    unreachable!()
                };
                let phases = &c.machine.phases;
                let i = phases.iter().position(|(v, _)| *v == phase).unwrap();
                let path = ".2".repeat(i) + if i + 1 == phases.len() { "" } else { ".1" };
                let rest = args[1..]
                    .iter()
                    .map(|v| format!(" {}", term(v)))
                    .collect::<String>();
                writeln!(out, "{indent}have child := (ih{rest}){path}").unwrap();
            }
            writeln!(out, "{indent}omega").unwrap();
        }
    }
}

pub(super) fn emit(out: &mut String, n: u32, p: &Proof<'_>, ns: &str, c: &Consumption) {
    let k = p.family;
    let j = c.output;
    let m = &c.machine;
    let variants = &p.program.families[k].variants;
    writeln!(out, "namespace {ns}\ndef inputSpan : D{k} → Nat").unwrap();
    for (i, (_, fields)) in variants.iter().enumerate() {
        if fields.is_empty() {
            writeln!(out, "  | .c{i} => 0").unwrap();
        } else {
            writeln!(out, "  | .c{i} _ xs => inputSpan xs + 1").unwrap();
        }
    }
    writeln!(
        out,
        "def span : D{j} → Nat\n  | .c{} _ xs => span xs + 1\n  | _ => 0\nend {ns}",
        c.cell.tag
    )
    .unwrap();
    super::view(out, ns, j, &c.cell);
    let stride = c.stride;
    let word = m.initial.len() + 1;
    let tail = word + 1;
    let vars = (2..word).map(|i| format!(" x{i}")).collect::<String>();
    let quant = if vars.is_empty() {
        String::new()
    } else {
        format!("∀{vars} : BitVec 64, ")
    };
    let clauses = m
        .phases
        .iter()
        .zip(&c.credits)
        .map(|((phase, _), credit)| {
            format!(
                "span (f{} x {}{vars}) * {stride} ≤ inputSpan x + {credit}",
                m.worker,
                literal(*phase)
            )
        })
        .collect::<Vec<_>>();
    writeln!(
        out,
        "namespace {ns}\ntheorem consumed (x : D{k}) : {quant}\n    {} := by\n  induction x with",
        clauses.join(" ∧\n    ")
    )
    .unwrap();
    for (tag, (_, fields)) in variants.iter().enumerate() {
        let bind = if fields.is_empty() {
            String::new()
        } else {
            format!(" x{word} x{tail} ih")
        };
        writeln!(out, "  | c{tag}{bind} =>").unwrap();
        if !vars.is_empty() {
            writeln!(out, "    intro{vars}").unwrap();
        }
        writeln!(out, "    refine ⟨{}⟩", vec!["?_"; clauses.len()].join(", ")).unwrap();
        for ((_, steps), credit) in m.phases.iter().zip(&c.credits) {
            let step = &steps[tag];
            let rhs = if fields.is_empty() {
                "0".to_owned()
            } else {
                format!("inputSpan x{tail} + 1")
            };
            writeln!(
                out,
                "    · change span {} * {stride} ≤ {rhs} + {credit}",
                body(c, step)
            )
            .unwrap();
            branch(out, c, step, "      ");
        }
    }
    let i = c.member;
    let r = p.spec.1;
    let initial = m.initial[1..]
        .iter()
        .map(|v| format!(" {}", literal(*v)))
        .collect::<String>();
    writeln!(
        out,
        "end {ns}
open {ns} HaleIR.Structural.Output in
theorem c_{n}_consumption (x : {ns}.D{k}) :
    span (f{r} x) ≤ inputSpan x / {stride} ∧
    Provides source (.r{i} x) stream (f{r} x) (inputSpan x / {stride}) := by
  rw [← returns_{i} x trivial]
  have size : span (f{i} x) ≤ inputSpan x / {stride} :=
    (Nat.le_div_iff_mul_le (by decide : 0 < {stride})).2 (consumed x{initial}).1
  exact ⟨size, provides (v := stream) (run_{i} x) rfl size⟩"
    )
    .unwrap();
}
