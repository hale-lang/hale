//! Recheck the entire conditional result, including branches for which
//! discovery found no common constructor. A mismatching branch must be
//! excluded by a kernel proof about its actual guard.
use super::{literal, sort, term};
use hale_model::proof::Term;
use hale_types::proof::structural::{Comparison, Guarded};
use std::fmt::Write;

fn proof(c: &Comparison) -> String {
    use Comparison::*;
    match c {
        Same => "(.same _)".into(),
        Impossible => "(.skip _ _)".into(),
        Words => "(.words _ _)".into(),
        Left(a, b) | Right(a, b) | Shared(a, b) | Apply(a, b) => {
            let rule = match c {
                Left(..) => "left",
                Right(..) => "right",
                Shared(..) => "shared",
                _ => "app",
            };
            format!("(.{rule} {} {})", proof(a), proof(b))
        }
    }
}

pub(super) fn emit(out: &mut String, name: &str, law: &Guarded) {
    let binders = law
        .slots
        .iter()
        .map(|(i, t)| format!(" (x{i} : {})", sort(*t)))
        .collect::<String>();
    let args = law
        .names
        .iter()
        .map(|i| format!("x{i}"))
        .collect::<Vec<_>>()
        .join(", ");
    let verdict =
        super::super::refinement::bit_equality(law.names.len(), &law.indicator, &Term::Lit(1))
            .expect("certified indicator");
    let mapped = law
        .indicator
        .bind(&mut |i| Ok::<_, std::convert::Infallible>(Term::Arg(law.names[*i])))
        .unwrap();
    let signal = super::super::render_expr(&mapped, None, literal);
    let (lhs, rhs, tree) = (term(&law.left), term(&law.right), proof(&law.structure));
    writeln!(
        out,
        "theorem {name}{binders} : {lhs} = {rhs} := by
  have checked := {verdict} (fun i => ([{args}] : List (BitVec 64)).get i)
  have valid : {signal} = 1#64 := by
    simp only [HaleIR.subst] at checked
    simp only [HaleIR.Bits.Choice.if_eq, HaleIR.Bits.Choice.if_ne, HaleIR.Bits.Choice.if_lt, HaleIR.Bits.Choice.if_le] at checked
    exact checked
  apply HaleIR.Structural.Certified.checked valid
  exact {tree}"
    )
    .unwrap();
}
