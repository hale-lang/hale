//! Each checked operation preserves a prefix on every input, including
//! failures. Model bounds and linked delivery use the same induction.
use super::super::{measure, term, Proof, Sort};
use hale_types::proof::structural::spine::{PrefixArm, PrefixStep};
use std::fmt::Write;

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
            let actual = args.iter().map(term).collect::<Vec<_>>().join(" ");
            writeln!(
                out,
                "{indent}exact List.cons_prefix_cons.mpr ⟨rfl, ih {actual}⟩"
            )
            .unwrap();
        }
    }
}

pub(in crate::verbs::check::lean) fn prefix_lemma(
    out: &mut String,
    p: &Proof<'_>,
    s: &PrefixStep<'_>,
    n: u32,
    name: &str,
) {
    let i = s.function;
    let f = &p.program.functions[i];
    let Sort::Data(k) = f.inputs[0] else {
        unreachable!()
    };
    let (bind, args) = measure::binders(&f.inputs);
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
