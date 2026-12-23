//! Replay byte production with structural induction over the same
//! equations that implement the reference. All arithmetic is checked
//! before any conversion to a physical byte.
use super::super::{comparison, sort, term, Equations, Proof, Sort, Value};
use hale_types::proof::structural::range::{Bound, Step};
use std::fmt::Write;

fn proof(step: &Step, v: &Value, tail: usize) -> String {
    let sub = |s, x| proof(s, x, tail);
    match (step, v) {
        (Step::Terminal, _) => "nilExact".into(),
        (Step::Input, _) => "hx".into(),
        (Step::Tail, _) => "(tailExact hx)".into(),
        (Step::Emit(head, rest), Value::Construct(_, _, xs)) => {
            let head = match head {
                Bound::Head => "(headExact hx)",
                Bound::Literal => "(by decide +kernel)",
                Bound::MaskLeft => "(leftExact (by decide +kernel))",
                Bound::MaskRight => "(rightExact (by decide +kernel))",
            };
            format!("(consExact {head} {})", sub(rest, &xs[tail]))
        }
        (Step::Either(l, r), Value::Branch(op, test, x, y)) => {
            let cond = comparison(*op, &term(&test[0]), &term(&test[1]));
            format!(
                "(choiceExact words {cond} {} {} {} {})",
                term(x),
                term(y),
                sub(l, x),
                sub(r, y)
            )
        }
        (
            Step::Call {
                hypothesis,
                premise,
            },
            Value::Apply(i, args),
        ) => {
            let mut s = match hypothesis {
                Some(k) => format!("(ih{k}"),
                None => format!("(octets_{i}"),
            };
            for a in args.iter().skip(usize::from(hypothesis.is_some())) {
                write!(s, " {}", term(a)).unwrap();
            }
            if let Some(h) = premise {
                write!(s, " {}", sub(h, &args[0])).unwrap();
            }
            s.push(')');
            s
        }
        _ => unreachable!("checked emission step has its original source expression"),
    }
}

pub(super) fn emit(out: &mut String, p: &Proof<'_>, ns: &str, tail: usize, parent: &str) {
    let Some(summaries) = &p.bytes else { return };
    writeln!(out, "namespace {ns}\nopen HaleIR.Structural.Output").unwrap();
    for plan in summaries {
        let i = plan.function;
        let f = &p.program.functions[i];
        let n = f.inputs.len();
        let binders = f
            .inputs
            .iter()
            .enumerate()
            .map(|(j, t)| format!(" (x{j} : {})", sort(*t)))
            .collect::<String>();
        let args = (0..n).map(|j| format!(" x{j}")).collect::<String>();
        let premise = if plan.requires_input {
            "Exact (words x0) → "
        } else {
            ""
        };
        let intro = if plan.requires_input {
            "intro hx\n    "
        } else {
            ""
        };
        writeln!(
            out,
            "theorem octets_{i}{binders} : {premise}Exact (words (f{i}{args})) := by"
        )
        .unwrap();
        match f.equations.as_ref().expect("projected") {
            Equations::Return(v) => {
                if plan.requires_input {
                    writeln!(out, "  intro hx").unwrap();
                }
                writeln!(out, "  exact {}", proof(&plan.arms[0], v, tail)).unwrap();
            }
            Equations::Cases(rows) => {
                let Sort::Data(k) = f.inputs[0] else {
                    unreachable!()
                };
                let general = if n == 1 {
                    String::new()
                } else {
                    format!(
                        " generalizing{}",
                        (1..n).map(|j| format!(" x{j}")).collect::<String>()
                    )
                };
                writeln!(out, "  induction x0{general} with").unwrap();
                for (tag, v) in rows.iter().enumerate() {
                    let fields = &p.program.families[k].variants[tag].1;
                    let mut names = (n..n + fields.len())
                        .map(|j| format!(" x{j}"))
                        .collect::<String>();
                    for (j, t) in fields.iter().enumerate() {
                        if *t == Sort::Data(k) {
                            write!(names, " ih{}", n + j).unwrap();
                        }
                    }
                    writeln!(
                        out,
                        "  | c{tag}{names} =>\n    {intro}rw [f{i}]\n    exact {}",
                        proof(&plan.arms[tag], v, tail)
                    )
                    .unwrap();
                }
            }
        }
    }
    writeln!(out, "end {ns}").unwrap();
    let spec = p.spec.1;
    let args = (0..p.program.functions[spec].inputs.len())
        .map(|j| format!(" x{j}"))
        .collect::<String>();
    let capacity = p.capacity.as_ref().unwrap().budget;
    let statement = |i| {
        format!("(∀{args}, HaleIR.Structural.Output.Ready source (.r{i}{args}) stream (f{spec}{args}) x{capacity}.toNat)")
    };
    let piece = |idx, suffix: &str| {
        format!(
            "fun{args} => ⟨{parent}_buffer{}{suffix}{args}, octets_{spec}{args}⟩",
            ".2".repeat(idx)
        )
    };
    let mut goal = statement(spec);
    let mut derivation = piece(p.entries.len(), "");
    for (idx, (_, i, _)) in p.entries.iter().enumerate().rev() {
        goal = format!("{} ∧\n  {goal}", statement(*i));
        derivation = format!("And.intro ({}) ({derivation})", piece(idx, ".1"));
    }
    writeln!(
        out,
        "open {ns} in\ntheorem {parent}_bytes :\n  {goal} :=\n  {derivation}"
    )
    .unwrap();
}
