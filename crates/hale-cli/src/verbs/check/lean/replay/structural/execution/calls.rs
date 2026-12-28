//! The calls a closed command makes, as definitions beside the source
//! equations, with a proof that the source execution makes each one.
//! Linked evidence compares a program's own calls with this list.
use super::{super::super::super::structural_command, super::sort, super::term, Evaluation};
use hale_model::proof::structural::{Equations, Op, Sort, Value};
use hale_types::proof::structural::{command_succeeds, Proof};
use std::fmt::Write;

pub(in crate::verbs::check::lean) struct Calls {
    /// The namespace of the claim's equations.
    pub(in crate::verbs::check::lean) ns: String,
    pub(in crate::verbs::check::lean) text: String,
    /// The same word by the reference, and the checks that stay in the
    /// outcome theorem in front of it.
    pub(in crate::verbs::check::lean) reference: Option<(String, usize)>,
    /// Assertions passed before the print.
    pub(in crate::verbs::check::lean) checks: usize,
}

/// The list of calls, in the shape `Evaluation` gives the expression:
/// one append for every evaluation that comes first.
fn log(v: &Value) -> String {
    let sequence = |xs: &[&Value], last: String| {
        xs.iter()
            .rev()
            .fold(last, |rest, x| format!("({} ++ {rest})", log(x)))
    };
    match v {
        Value::Slot(_) | Value::Lit(_) => "[]".into(),
        // A shift evaluates only its first operand.
        Value::Binary(Op::Shl | Op::Shr, a, _) => sequence(&[a], "[]".into()),
        Value::Binary(_, a, b) => sequence(&[a, b], "[]".into()),
        Value::Branch(op, test, yes, no) => sequence(
            &[&test[0], &test[1]],
            format!(
                "(if {} then {} else {})",
                super::super::comparison(*op, &term(&test[0]), &term(&test[1])),
                log(yes),
                log(no)
            ),
        ),
        Value::Construct(_, _, xs) => sequence(&xs.iter().collect::<Vec<_>>(), "[]".into()),
        Value::Apply(i, xs) => {
            let args = xs
                .iter()
                .map(|x| format!(" {}", term(x)))
                .collect::<String>();
            sequence(
                &xs.iter().collect::<Vec<_>>(),
                format!("(⟨_,Request.r{i}{args}⟩ :: calls{i}{args})"),
            )
        }
    }
}

fn evidence(v: &Value, owner: usize) -> String {
    Evaluation::lower(v, owner)
        .evidence
        .replace("(run_", "(trace_")
}

fn definitions(out: &mut String, p: &Proof<'_>, order: &[usize]) {
    for &i in order {
        let f = &p.program.functions[i];
        let arity = f.inputs.len();
        let types = f
            .inputs
            .iter()
            .map(|t| format!("{} → ", sort(*t)))
            .collect::<String>();
        let xs = (0..arity).map(|j| format!(" x{j}")).collect::<String>();
        let vars = f
            .inputs
            .iter()
            .enumerate()
            .map(|(j, t)| format!(" (x{j} : {})", sort(*t)))
            .collect::<String>();
        let goal = format!(
            "theorem trace_{i}{vars} :
    Traced source (.call (.r{i}{xs})) (f{i}{xs}) (⟨_,Request.r{i}{xs}⟩ :: calls{i}{xs}) := by"
        );
        match f.equations.as_ref().expect("checked equations") {
            Equations::Return(v) => writeln!(
                out,
                "def calls{i}{vars} : List (Σ A : Type, Request A) := {}\n{goal}\n  exact .invoke {}",
                log(v),
                evidence(v, i)
            )
            .unwrap(),
            Equations::Cases(rows) => {
                let Sort::Data(t) = f.inputs[0] else {
                    unreachable!("checked cases")
                };
                let general = if arity > 1 {
                    format!(
                        " generalizing{}",
                        (1..arity).map(|j| format!(" x{j}")).collect::<String>()
                    )
                } else {
                    String::new()
                };
                writeln!(out, "def calls{i} : {types}List (Σ A : Type, Request A)").unwrap();
                let mut cases = String::new();
                for (k, v) in rows.iter().enumerate() {
                    let fields = &p.program.families[t].variants[k].1;
                    let args = (arity..arity + fields.len())
                        .map(|j| format!(" x{j}"))
                        .collect::<String>();
                    let ih = fields
                        .iter()
                        .enumerate()
                        .filter(|(_, s)| **s == Sort::Data(t))
                        .map(|(j, _)| format!(" ih{}", arity + j))
                        .collect::<String>();
                    let rest = (1..arity).map(|j| format!(", x{j}")).collect::<String>();
                    writeln!(out, "  | .c{k}{args}{rest} => {}", log(v)).unwrap();
                    writeln!(cases, "  | c{k}{args}{ih} => exact .invoke {}", evidence(v, i))
                        .unwrap();
                }
                write!(out, "{goal}\n  induction x0{general} with\n{cases}").unwrap();
            }
        }
    }
}

/// The definitions for the command of this claim, or the reason the
/// source itself does not reach its print within the budget.
pub(in crate::verbs::check::lean) fn calls(
    p: &Proof<'_>,
    ordinal: u32,
) -> Option<Result<Calls, String>> {
    let c = structural_command(p)?;
    if let Err(reason) = command_succeeds(p.program, c) {
        return Some(Err(reason));
    }
    let owner = p.program.functions.len();
    let ns = format!("HaleIR.Equations{ordinal}");
    let mut text = format!(
        "\nnamespace {ns}\nopen HaleIR.Structural\nset_option linter.unusedVariables false\n"
    );
    definitions(&mut text, p, &c.order);
    let mut list = log(&c.printed);
    let mut proof = format!("(Command.Traced.output {})", evidence(&c.printed, owner));
    for (a, b) in c.equalities.iter().rev() {
        list = format!("({} ++ ({} ++ {list}))", log(a), log(b));
        proof = format!(
            "(Command.Traced.passed {} {} (by decide +kernel) {proof})",
            evidence(a, owner),
            evidence(b, owner)
        );
    }
    let printed = term(&c.printed);
    writeln!(
        text,
        "def commandCalls : List (Σ A : Type, Request A) := {list}
def sourcePrinted : BitVec 64 := {printed}
end {ns}
open {ns} HaleIR.Structural in
theorem command_calls : Command.Traced source command sourcePrinted commandCalls := by
  unfold command commandCalls sourcePrinted
  exact {proof}"
    )
    .unwrap();
    Some(Ok(Calls {
        ns,
        text,
        reference: p.observation(c).map(|o| (term(&o.printed), o.checks.len())),
        checks: c.equalities.len(),
    }))
}
