//! Reuse the capacity argument for inner prefix operations. These
//! predicates refer to word counts on the intermediate family only.
use super::{term, Proof, Sort, Value};
use hale_model::proof::structural::Op;
use hale_types::proof::structural::range::indexed::{Contracts, Requirement};
use std::fmt::Write;

const INDEX: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../lean/Verification/IndexBound.lean"
));
pub(super) fn prelude(out: &mut String) {
    if !out.contains(INDEX) {
        out.push_str(INDEX);
    }
}

pub(super) fn size(out: &mut String, p: &Proof<'_>, c: &Contracts) {
    for (&k, rows) in &c.counts {
        writeln!(out, "def width_{k} : D{k} → Nat").unwrap();
        for (tag, tail) in rows.iter().enumerate() {
            write!(out, "  | .c{tag}").unwrap();
            for j in 0..p.program.families[k].variants[tag].1.len() {
                out.push_str(if *tail == Some(j) { " rest" } else { " _" });
            }
            if tail.is_some() {
                writeln!(out, " => width_{k} rest + 1").unwrap();
            } else {
                out.push_str(" => 0\n");
            }
        }
    }
    for (&i, (input, helpers)) in &c.limits {
        let Sort::Data(k) = p.program.functions[i].result else {
            unreachable!()
        };
        let wrappers = helpers
            .iter()
            .map(|j| format!(", f{j}"))
            .collect::<String>();
        writeln!(
            out,
            "theorem prefix_{i} (xs : D{input}) (n : BitVec 64) :
    width_{k} (f{i} xs n) ≤ n.toNat := by
  induction xs generalizing n <;> simp only [f{i}{wrappers}]
  all_goals repeat' split
  all_goals try simp only [width_{k}]
  all_goals solve_by_elim [HaleIR.boundStep, Nat.zero_le, Ne.symm]"
        )
        .unwrap();
    }
}

pub(super) fn premise(
    kind: Requirement,
    types: &[Sort],
    j: usize,
    selected: impl FnOnce() -> String,
) -> String {
    match kind {
        Requirement::Selected => selected(),
        Requirement::Nonnegative => format!("x{j}.toNat < 2^63"),
        Requirement::Length => {
            let Sort::Data(k) = types[j] else {
                unreachable!()
            };
            format!("width_{k} x{j} ≤ 2^63")
        }
        Requirement::Position => {
            let Sort::Data(k) = types[0] else {
                unreachable!()
            };
            format!("x{j}.toNat + width_{k} x0 ≤ 2^63")
        }
    }
}

pub(super) fn natural(v: &Value) -> String {
    match v {
        Value::Lit(_) => format!("(Band.literal {})", term(v)),
        Value::Binary(Op::Add, x, y) => format!(
            "(Band.add {} {} (by decide +kernel))",
            natural(x),
            natural(y)
        ),
        Value::Binary(Op::BitAnd, x, y) => format!("(Index.mask {} {})", term(x), term(y)),
        _ => unreachable!("static initializer was checked"),
    }
}
