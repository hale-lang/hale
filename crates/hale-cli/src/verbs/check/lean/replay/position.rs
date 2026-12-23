//! Replay each mathematical bound at the original machine arguments.
//! A projected size cannot replace a signed input without a sign proof.
use hale_types::proof::index::word::{Calculation, Claim, Operation, Proof};
use std::fmt::Write;

fn value(x: &Calculation) -> String {
    match x {
        Calculation::Input(i) => format!("(HaleIR.Position.input x{i} (by omega))"),
        Calculation::Literal(n) => format!("(HaleIR.Position.literal {n} {n} (by decide +kernel))"),
        Calculation::Step { op, x, y, fits } => {
            let name = match op {
                Operation::Add => "add",
                Operation::ScaleLeft => "mul",
                Operation::ScaleRight => "mulRight",
            };
            format!("(HaleIR.Position.{name} {} {} b{fits})", value(x), value(y))
        }
    }
}

fn conclusion(c: &Claim) -> String {
    match c {
        Claim::Both(x, y) => format!("(And.intro {} {})", conclusion(x), conclusion(y)),
        Claim::Order {
            strict,
            a,
            b,
            reason,
        } => {
            let op = if *strict { "lt" } else { "le" };
            format!("(HaleIR.Position.{op} {} {} b{reason})", value(a), value(b))
        }
    }
}

pub(super) fn statement(
    out: &mut String,
    ordinal: u32,
    member: usize,
    p: &Proof,
) -> (String, String) {
    let id = format!("position_{ordinal}_{member}");
    let mut goal = super::condition(&p.goal, None);
    let mut args = String::new();
    let mut binders = String::new();
    for i in 0..p.inputs {
        write!(binders, " x{i}").unwrap();
        write!(args, " x{i}.toInt.toNat").unwrap();
    }
    if !binders.is_empty() {
        goal = format!("(∀{binders} : BitVec 64, {goal})");
    }
    args.push_str(&" (by omega)".repeat(p.hypotheses));
    for (i, c) in p.obligations.iter().enumerate() {
        writeln!(out, "\ntheorem {id}_{i} : {} := {}", c.proposition, c.proof).unwrap();
    }
    writeln!(out, "\ntheorem {id} : {goal} := by\n  intro{binders} guard").unwrap();
    for k in &p.constants {
        writeln!(out,"  have k{k} : ({k} : BitVec 64).toInt = {k} := by decide +kernel\n  rw [k{k}] at guard").unwrap();
    }
    for i in 0..p.obligations.len() {
        writeln!(out, "  have b{i} := {id}_{i}{args}").unwrap();
    }
    writeln!(out, "  exact {}\n", conclusion(&p.conclusion)).unwrap();
    (goal, id)
}
