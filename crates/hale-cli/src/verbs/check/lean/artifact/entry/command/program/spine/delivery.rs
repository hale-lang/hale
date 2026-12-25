//! A caller may inspect the words or choose a different terminal. Check
//! every arm of every enclosing function on arbitrary arguments.
use super::*;
use spine::{PrefixArm, PrefixStep};
const PREFIX: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../lean/Verification/StructuralDelivery.lean"
));

fn arm(out: &mut String, a: &PrefixArm<'_>, indent: &str) {
    match a {
        PrefixArm::Empty => writeln!(out, "{indent}exact List.nil_prefix").unwrap(),
        PrefixArm::Identity => writeln!(out, "{indent}exact List.prefix_refl _").unwrap(),
        PrefixArm::Select(yes, no) => {
            writeln!(out, "{indent}split").unwrap();
            for child in [yes, no] {
                writeln!(out, "{indent}·").unwrap();
                arm(out, child, &format!("{indent}  "));
            }
        }
        PrefixArm::Next(args) => {
            let actual = args
                .iter()
                .map(replay::structural_term)
                .collect::<Vec<_>>()
                .join(" ");
            writeln!(
                out,
                "{indent}exact List.cons_prefix_cons.mpr ⟨rfl, ih {actual}⟩"
            )
            .unwrap();
        }
    }
}

fn lemma(out: &mut String, p: &Proof<'_>, s: &PrefixStep<'_>, n: u32, name: &str) {
    let i = s.function;
    let f = &p.program.functions[i];
    let Sort::Data(k) = f.inputs[0] else {
        unreachable!()
    };
    let (bind, args) = caller::arguments(&f.inputs);
    writeln!(out,"open HaleIR.Equations{n} in\nprivate theorem {name}{bind} : List.IsPrefix (words (f{i}{args})) (words x{}) := by",s.input).unwrap();
    if s.input == 0 {
        let rest = (1..f.inputs.len())
            .map(|j| format!(" x{j}"))
            .collect::<String>();
        let general = if rest.is_empty() {
            rest
        } else {
            format!(" generalizing{rest}")
        };
        writeln!(out, "  induction x0{general} with").unwrap();
    } else {
        writeln!(out, "  cases x0 with").unwrap();
    }
    for (tag, body) in s.arms.iter().enumerate() {
        let fields = &p.program.families[k].variants[tag].1;
        write!(out, "  | c{tag}").unwrap();
        for j in 0..fields.len() {
            write!(out, " x{}", j + f.inputs.len()).unwrap();
        }
        if s.input == 0 && fields.contains(&Sort::Data(k)) {
            out.push_str(" ih");
        }
        writeln!(out, " =>\n    rw [f{i}]").unwrap();
        arm(out, body, "    ");
    }
}

pub(super) fn emit(
    out: &mut String,
    p: &Proof<'_>,
    n: u32,
    site: &spine::ReaderUse,
    root: &str,
) -> Option<String> {
    let steps = spine::payload_prefix(p, site)?;
    if !out.contains(PREFIX) {
        out.push_str(PREFIX);
    }
    let caller = site.path[0];
    let f = &p.program.functions[caller];
    let (bind, inputs) = caller::arguments(&f.inputs);
    let hole = f.inputs.len();
    let Value::Slot(room) = site.arguments[p.capacity.as_ref()?.budget] else {
        return None;
    };
    let reference = p.spec.1;
    let args = site
        .arguments
        .iter()
        .map(replay::structural_term)
        .collect::<Vec<_>>()
        .join(" ");
    let result = format!("(f{caller}{inputs})");
    let reader = format!("(f{reference} {args})");
    let mut chain = "(List.prefix_refl _)".to_string();
    for (j, step) in steps.iter().enumerate().rev() {
        let name = format!("{root}_step{j}");
        lemma(out, p, step, n, &name);
        let values = step
            .args
            .iter()
            .map(replay::structural_term)
            .collect::<Vec<_>>()
            .join(" ");
        chain = format!("(List.IsPrefix.trans ({name} {values}) {chain})");
    }
    let name = format!("{root}_delivered");
    writeln!(out,"
open HaleIR.Equations{n} HaleIR.Structural.Output in
theorem {name}{bind} :
    List.IsPrefix (words {result}) (words {reader}) ∧
    (∀ m b off, Fits 32 b off x{room}.toNat →
      ∃ after, publish stream {result} m 32 b off x{room}.toNat =
        some (after, span {result}, terminal {result}) ∧
        Written stream {result} m after 32 b off x{room}.toNat) := by
  have kept : List.IsPrefix (words {result}) (words {reader}) := by
    rw [(run_{caller}{inputs}).unique ({root}{inputs}).2.2]
    let x{hole} := {reader}
    exact {chain}
  exact ⟨kept, publishPrefix stream (x := {reader}) (y := {result}) kept ({root}_prepared{inputs})⟩").unwrap();
    Some(name)
}
