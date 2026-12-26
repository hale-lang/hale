//! Replay bounds and polynomial identities on the projected word
//! equations. No normalized coefficient table is trusted by Lean.
use super::*;
use hale_types::proof::structural::Modular;

pub(super) const RESIDUE: &str =
    include_str!("../../../../../../../../lean/Verification/Residue.lean");

pub(super) fn track(v: &Value, m: i64) -> String {
    tracked(v, m, false)
}

fn tracked(v: &Value, m: i64, reduce: bool) -> String {
    use Value::*;
    let track = |x: &Value| tracked(x, m, reduce);
    match v {
        Slot(i) => format!("(Residue.input u{i})"),
        Lit(n) if reduce && *n >= m => format!(
            "(Residue.coefficient {m} {n} {} (by decide) (by decide))",
            *n % m
        ),
        Lit(n) => format!("(Residue.literal {m} {n} (by decide))"),
        Apply(g, _) => format!("(Residue.input h{g})"),
        Binary(Op::BitAnd, x, k) => {
            let Lit(mask) = **k else { unreachable!() };
            format!("(Residue.mask {m} {mask} {})", term(x))
        }
        Binary(Op::Rem, x, _) => format!(
            "(Residue.rem {} (by decide) (by decide) (by decide))",
            track(x)
        ),
        Binary(op @ (Op::Add | Op::Mul), x, y) => {
            let rule = if *op == Op::Add { "add" } else { "mul" };
            format!("(Residue.{rule} {} {} (by decide))", track(x), track(y))
        }
        _ => unreachable!("checked modular expression"),
    }
}

pub(super) fn guard(law: &hale_types::proof::structural::ResidueLaw) -> String {
    let a = tracked(&law.left, law.modulus, true);
    let b = tracked(&law.right, law.modulus, true);
    format!("Residue.same {a} {b} (by decide) (by decide) (by grind only)")
}

pub(super) fn emit(out: &mut String, family: usize, i: usize, proof: &Modular) -> String {
    // Keep the range library local to the claims that use it. A rewrite
    // inside another proof can select the same pair in a nested namespace.
    let ns = format!("Modular_{i}");
    let (m, f, g) = (proof.modulus, proof.fold, proof.formula);
    let n = proof.seeds.len();
    let args = (1..=n).map(|k| format!(" x{k}")).collect::<String>();
    let bounds = (1..=n)
        .map(|k| format!("x{k}.toNat < {m} → "))
        .collect::<String>();
    let names = (1..=n).map(|k| format!(" u{k}")).collect::<String>();
    writeln!(out, "namespace {ns}\n{RESIDUE}").unwrap();
    if let Some((actual, law)) = &proof.terminal {
        let expected = proof.observe.expect("component observation");
        route_rules(
            out,
            "observation",
            std::slice::from_ref(law),
            "first | exact result | simpa [HaleIR.eval] using result",
        );
        let params = (0..law.inputs)
            .map(|k| format!(" w{k}"))
            .collect::<String>();
        writeln!(
            out,
            "private theorem pack : f{actual} = f{expected} := by
  funext{params}
  exact route_observation_0{params}"
        )
        .unwrap();
    }
    writeln!(out, "private theorem invariantOn (x0 : D{family}) :").unwrap();
    for h in &proof.summaries {
        writeln!(out, "    (f{h} x0).toNat < {m} ∧").unwrap();
    }
    writeln!(
        out,
        "    (∀ ({args} : BitVec 64), {bounds}f{f} x0{args} = f{g} x0{args}) := by
  induction x0 with"
    )
    .unwrap();
    for (tag, case) in proof.cases.iter().enumerate() {
        write!(out, "  | c{tag}").unwrap();
        for j in 0..case.fields {
            write!(out, " x{}", n + j + 1).unwrap();
        }
        let tail = case.tail.is_some();
        let hypotheses = !proof.summaries.is_empty();
        match (tail, hypotheses) {
            (true, true) => {
                write!(out, " ih =>\n    rcases ih with ⟨").unwrap();
                for h in &proof.summaries {
                    write!(out, "h{h}, ").unwrap();
                }
                writeln!(out, "step⟩").unwrap();
            }
            (true, false) => writeln!(out, " step =>").unwrap(),
            _ => writeln!(out, " =>").unwrap(),
        }
        for v in &case.bounds {
            writeln!(
                out,
                "    refine ⟨Residue.reduced {} (by decide), ?_⟩",
                track(v, m)
            )
            .unwrap();
        }
        writeln!(out, "    intro{args}{names}").unwrap();
        if tail {
            write!(out, "    refine Eq.trans (step").unwrap();
            for v in &case.updates {
                write!(out, " {}", term(v)).unwrap();
            }
            for v in &case.updates {
                write!(out, " (Residue.reduced {} (by decide))", track(v, m)).unwrap();
            }
            writeln!(out, ") ?_").unwrap();
        }
        let mut result = proof.observe.map(|h| {
            if !tail && proof.terminal.is_some() {
                "pack".to_owned()
            } else {
                format!("(rfl : f{h} = f{h})")
            }
        });
        for (x, y) in &case.components {
            let eq = format!(
                "(Residue.same {} {} (by decide) (by decide) (by grind only))",
                track(x, m),
                track(y, m)
            );
            result = Some(match result {
                Some(prev) => format!("(congr {prev} {eq})"),
                None => eq,
            });
        }
        // Elaborate the exact arithmetic proof before converting its
        // endpoints to the executable equations. Otherwise elaboration
        // may unfold the observer and srem while inferring the atoms.
        writeln!(
            out,
            "    have final := {}\n    exact final",
            result.expect("nonempty observation")
        )
        .unwrap();
    }
    writeln!(out, "end {ns}").unwrap();
    let select = ".2".repeat(proof.summaries.len());
    let init = proof
        .seeds
        .iter()
        .map(|&x| format!(" {}", literal(x)))
        .collect::<String>();
    let fits = " (by decide)".repeat(n);
    format!("exact ({ns}.invariantOn x0){select}{init}{fits}")
}
