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
        super::super::refinement::bit_equality(law.names.len(), &law.indicator, &Term::Lit(1));
    let mapped = law
        .indicator
        .bind(&mut |i| Ok::<_, std::convert::Infallible>(Term::Arg(law.names[*i])))
        .unwrap();
    let signal = super::super::render_expr(&mapped, None, literal);
    let (lhs, rhs, tree) = (term(&law.left), term(&law.right), proof(&law.structure));
    let checked_name = if law.unmasked.is_some() {
        format!("{name}_projected")
    } else {
        name.to_string()
    };
    writeln!(out, "theorem {checked_name}{binders} : {lhs} = {rhs} := by").unwrap();
    if let Some(verdict) = verdict {
        writeln!(out, "  have checked := {verdict} (fun i => ([{args}] : List (BitVec 64)).get i)
  have valid : {signal} = 1#64 := by
    simp only [HaleIR.subst] at checked
    simp only [HaleIR.Bits.Choice.if_eq, HaleIR.Bits.Choice.if_ne, HaleIR.Bits.Choice.if_lt, HaleIR.Bits.Choice.if_le] at checked
    exact checked").unwrap();
    } else if !law.offsets.is_empty() {
        use hale_types::proof::structural::Offset;
        let rules = law.offsets.iter().map(|step| match *step {
            Offset::Zero => "HaleIR.Structural.offset_zero".to_owned(),
            Offset::Window { slot, lo, mask, hi } => {
                let x = law.names[slot];
                let width = mask.count_ones();
                format!("HaleIR.Structural.mask_range x{x} {lo}#64 {mask}#64 {hi}#64 {width} (by decide)")
            }
        }).collect::<Vec<_>>().join(", ");
        writeln!(
            out,
            "  have valid : {signal} = 1#64 := by\n    simp only [{rules}] <;> grind"
        )
        .unwrap();
    } else {
        writeln!(
            out,
            "  have valid : {signal} = 1#64 := {}",
            super::super::SOLVE
        )
        .unwrap();
    }
    writeln!(
        out,
        "  apply HaleIR.Structural.Certified.checked valid\n  exact {tree}"
    )
    .unwrap();
    if let Some((left, right, laws)) = &law.unmasked {
        let rules = super::route_rules(
            out,
            name,
            laws,
            "first | exact result | simpa [HaleIR.eval] using result",
        )
        .into_iter()
        .map(|(_, n)| format!("↓{n}"))
        .collect::<Vec<_>>()
        .join(", ");
        let values = law
            .slots
            .iter()
            .map(|(i, _)| format!(" x{i}"))
            .collect::<String>();
        let (x, y) = (term(left), term(right));
        writeln!(
            out,
            "theorem {name}{binders} : {x} = {y} := by
  have h := {checked_name}{values}
  simp only [{rules}] at h ⊢
  exact h"
        )
        .unwrap();
    }
}
