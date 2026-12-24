//! The calls a closed command makes, as definitions beside the source
//! equations, with a proof that the source execution makes each one.
//! Linked evidence compares a program's own calls with this list.
use super::{super::super::super::structural_command, super::sort, super::term, Evaluation};
use hale_model::proof::{
    structural::{Command, Equations, Op, Program, Sort, Value},
    Compare, ProjectionIssue,
};
use hale_types::proof::structural::Proof;
use std::{fmt::Write, rc::Rc};

/// Calls a certified command may make. Each is compared with the calls
/// of the linked program, in the kernel.
const CALLS: usize = 2048;
const DEPTH: usize = 256;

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
    if let Err(reason) = succeeds(p.program, c) {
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

#[derive(Clone, PartialEq)]
enum Datum {
    Word(i64),
    Node(usize, Rc<[Datum]>),
}

/// Whether the source passes its checks and prints. This decides only
/// what to emit. The package proves the same outcome in the kernel.
fn succeeds(program: &Program, c: &Command) -> Result<(), String> {
    let mut left = CALLS;
    for (a, b) in &c.equalities {
        if run(program, a, &[], &mut left, 0)? != run(program, b, &[], &mut left, 0)? {
            return Err("a source assertion fails, so the command prints no result".into());
        }
    }
    run(program, &c.printed, &[], &mut left, 0).map(drop)
}

fn run(
    program: &Program,
    v: &Value,
    slots: &[Datum],
    left: &mut usize,
    depth: usize,
) -> Result<Datum, String> {
    let mut go = |x: &Value| run(program, x, slots, left, depth);
    let word = |x: Datum| match x {
        Datum::Word(n) => Ok(n),
        Datum::Node(..) => Err("the command computes with a constructor".to_owned()),
    };
    Ok(match v {
        Value::Slot(i) => slots
            .get(*i)
            .cloned()
            .ok_or("the command has an open input")?,
        Value::Lit(n) => Datum::Word(*n),
        Value::Binary(op, a, b) => {
            let (a, b) = (word(go(a)?)?, word(go(b)?)?);
            Datum::Word(match op {
                Op::Add => a.wrapping_add(b),
                Op::Sub => a.wrapping_sub(b),
                Op::Mul => a.wrapping_mul(b),
                Op::Rem if b == 0 => return Err("the command divides by zero".into()),
                Op::Rem => a.wrapping_rem(b),
                Op::BitAnd => a & b,
                Op::BitOr => a | b,
                Op::BitXor => a ^ b,
                Op::Shl => a.wrapping_shl(b as u32),
                Op::Shr => ((a as u64).wrapping_shr(b as u32)) as i64,
            })
        }
        Value::Branch(op, test, yes, no) => {
            let (a, b) = (word(go(&test[0])?)?, word(go(&test[1])?)?);
            let taken = match op {
                Compare::Eq => a == b,
                Compare::Ne => a != b,
                Compare::Lt => a < b,
                Compare::Le => a <= b,
                Compare::Gt => a > b,
                Compare::Ge => a >= b,
            };
            go(if taken { yes } else { no })?
        }
        Value::Construct(_, k, xs) => Datum::Node(*k, xs.iter().map(go).collect::<Result<_, _>>()?),
        Value::Apply(i, xs) => {
            let mut inner = xs.iter().map(go).collect::<Result<Vec<_>, _>>()?;
            if *left == 0 || depth == DEPTH {
                return Err(format!(
                    "the command makes more than {CALLS} calls, or nests them past {DEPTH}"
                ));
            }
            *left -= 1;
            let body =
                match program.functions[*i]
                    .equations
                    .as_ref()
                    .map_err(|issue| match issue {
                        ProjectionIssue::Unsupported(what) => {
                            format!("a called function has no equations: {what} is unsupported")
                        }
                        ProjectionIssue::Limit(what, limit, ..) => {
                            format!("a called function has no equations: {what} passes {limit}")
                        }
                    })? {
                    Equations::Return(v) => v,
                    Equations::Cases(rows) => {
                        let Datum::Node(k, fields) = inner[0].clone() else {
                            return Err("the command matches on a word".into());
                        };
                        inner.extend(fields.iter().cloned());
                        &rows[k]
                    }
                };
            run(program, body, &inner, left, depth + 1)?
        }
    })
}
