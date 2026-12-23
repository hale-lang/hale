//! Replay arithmetic at the original word expressions. The case split
//! is on the inferred finite state, with no unrolling of the input.
use super::super::super::literal;
use super::{comparison, term, Value};
use hale_model::proof::structural::Op;
use hale_types::proof::structural::range::phase::{Calculation, Case, Control, Evidence, State};
use std::fmt::Write;

const INTERVALS: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../lean/Verification/Intervals.lean"
));

pub(super) fn prelude(out: &mut String) {
    if !out.contains(INTERVALS) {
        out.push_str(INTERVALS);
    }
}

fn clause(c: Control, lhs: &str) -> String {
    let test = comparison(c.clause.op, lhs, &literal(c.literal));
    if c.clause.yes {
        test
    } else {
        format!("(¬ {test})")
    }
}

fn region(i: usize, s: &State, arg: impl Fn(usize) -> String) -> String {
    let mut result = format!("region_{i} {}", arg(s.counter));
    for &j in &s.axes {
        write!(result, " {}", arg(j)).unwrap();
    }
    result
}

pub(super) fn predicate(out: &mut String, i: usize, s: &State) -> String {
    write!(out, "inductive region_{i} (x{}", s.counter).unwrap();
    for j in &s.axes {
        write!(out, " x{j}").unwrap();
    }
    out.push_str(" : BitVec 64) : Prop where\n");
    for (k, row) in s.rows.iter().enumerate() {
        write!(out, "  | s{k} (tick : x{} = ({k}#64))", s.counter).unwrap();
        for (j, b) in s.axes.iter().zip(row) {
            write!(out, " (a{j} : Band x{j} {} {})", b.0, b.1).unwrap();
        }
        out.push('\n');
    }
    let mut prop = String::new();
    for &control in &s.active {
        write!(
            prop,
            "{} → ",
            clause(control, &format!("x{}", control.slot))
        )
        .unwrap();
    }
    prop.push_str(&region(i, s, |j| format!("x{j}")));
    format!("({prop}) → ")
}

fn calculate(c: &Calculation, bit: &impl Fn(usize) -> String) -> String {
    match c {
        Calculation::Parameter(j) => format!("a{j}"),
        Calculation::Literal(k) => format!("(Band.literal {})", literal(*k)),
        Calculation::Bit(j) => format!("(Band.bit {})", bit(*j)),
        Calculation::Combine(op, x, y) => {
            let method = match op {
                Op::Add => "add",
                Op::Mul => "mul",
                Op::Sub => "sub",
                _ => unreachable!(),
            };
            format!(
                "(Band.{method} {} {} (by decide +kernel))",
                calculate(x, bit),
                calculate(y, bit)
            )
        }
        Calculation::Lower(x, depth) => format!(
            "(Band.ge {} _gate{depth} (by decide +kernel))",
            calculate(x, bit)
        ),
    }
}

fn transition(i: usize, k: usize, tick: &str, values: impl Iterator<Item = String>) -> String {
    let mut step = format!("(region_{i}.s{k} {tick}");
    for b in values {
        write!(
            step,
            " (Band.weaken {b} (by decide +kernel) (by decide +kernel))"
        )
        .unwrap();
    }
    step.push(')');
    step
}

pub(super) fn prove(
    i: usize,
    s: &State,
    e: &Evidence,
    v: &Value,
    bit: impl Fn(usize) -> String,
) -> String {
    let mut out = String::from("(");
    let target = if let Value::Apply(_, args) = v {
        if !s.active.is_empty() {
            out.push_str("fun");
            for j in 0..s.active.len() {
                write!(out, " _phase{j}").unwrap();
            }
            out.push_str(" => ");
        }
        region(i, s, |j| term(&args[j]))
    } else {
        format!("{}.toNat < 256", term(v))
    };
    match e {
        Evidence::Inactive { guard, actual } => {
            let impossible = clause(s.active[*guard], &literal(*actual));
            write!(
                out,
                "False.elim ((by decide +kernel : ¬ {impossible}) _phase{guard})"
            )
            .unwrap();
        }
        Evidence::Reset => {
            let Value::Apply(_, args) = v else {
                unreachable!()
            };
            out.push_str(&transition(
                i,
                0,
                "rfl",
                s.axes
                    .iter()
                    .map(|&j| format!("(Band.literal {})", term(&args[j]))),
            ));
        }
        Evidence::Split { active, cases } => {
            write!(
                out,
                "region_{i}.casesOn (motive := fun _ => {target}) (hphase"
            )
            .unwrap();
            for d in active {
                write!(out, " _gate{d}").unwrap();
            }
            out.push(')');
            for (k, row) in cases.iter().enumerate() {
                out.push_str(" (fun tick");
                for j in &s.axes {
                    write!(out, " a{j}").unwrap();
                }
                out.push_str(" => ");
                match row {
                    Case::Impossible { depth, test } => {
                        let impossible = clause(*test, &literal(k as i64));
                        write!(out,"False.elim ((by decide +kernel : ¬ {impossible}) (tick ▸ _gate{depth}))").unwrap();
                    }
                    Case::Emit(c) => {
                        write!(out, "Band.byte {} (by decide +kernel)", calculate(c, &bit)).unwrap()
                    }
                    Case::Advance { increment, values } => {
                        let tick = if *increment {
                            "(by rw [tick]; decide +kernel)"
                        } else {
                            "rfl"
                        };
                        out.push_str(&transition(
                            i,
                            k + 1,
                            tick,
                            values.iter().map(|c| calculate(c, &bit)),
                        ));
                    }
                }
                out.push(')');
            }
        }
    }
    out.push(')');
    out
}
