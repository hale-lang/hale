//! A checked domain is part of a word obligation. These examples have
//! identical storage widths and different declared units and policies.
use super::*;
use hale_model::{
    proof::meaning::{Meaning, Site},
    ClaimIr,
};
use hale_types::proof::{evaluate, Refusal};

#[test]
fn signed_counts_and_half_even_conversions_replay_in_two_dimensions() {
    for (name, scale, n) in [("denominations.hl", 100, 3), ("revolutions.hl", 12, 2)] {
        let dir = fixture(name, "typed-quantity");
        for derive in [false, true] {
            let mut args = vec!["verify", "main.hl", "--lean", "pkg"];
            if derive {
                args.push("--lean-derive");
            }
            if lake().is_some() {
                args.extend(["--check-lean", "pkg"]);
            }
            let (code, out, err) = run(&args, &dir);
            assert_eq!(code, 0, "{out} {err}");
            let report = manifest(&dir);
            assert!(report.get("artifact").is_none());
            assert_eq!(report["theorems"].as_array().unwrap().len(), n);
            let text = fs::read_to_string(dir.join("pkg/Proofs.lean")).unwrap();
            assert!(text.contains("theorem c_0 : (HaleIR.Quantity.ExactArithmetic"));
            assert!(text.contains(&format!("HaleIR.Quantity.halfEven {scale} x")));
            assert!(text.contains(&format!("theorem c_{} : (HaleIR.Quantity.Converts", n - 1)));
            assert!(text.contains("HaleIR.Quantity.Accepts measure_"));
        }
        fs::remove_dir_all(dir).unwrap();
    }
}

#[test]
fn changed_arithmetic_or_policy_does_not_erase_unrelated_claims() {
    let dir = fixture("denominations.hl", "quantity-control");
    let src = dir.join("main.hl");
    let original = fs::read_to_string(&src).unwrap();
    for (changed, ordinal, verdict, detail) in [
        (
            original.replacen("a + b", "a - b", 1),
            0,
            "violated",
            "falsifies the contract",
        ),
        (
            original.replacen("result == b + a", "implies(b > 0, result >= a)", 1),
            0,
            "violated",
            "9223372036854775807",
        ),
        (
            original.replacen("or half_even", "or trunc", 1),
            2,
            "violated",
            "99 counts",
        ),
        (
            original.replacen("or half_even", "or floor", 1),
            2,
            "uncertified",
            "half-even conversion",
        ),
        (
            original
                .replace(
                    "type Dollars = Money in USD;",
                    "unit pair = 2 cent; type Twos = Money in pair; type Dollars = Money in USD;",
                )
                .replace(
                    "y: Money) -> Dollars { return y.in(USD)",
                    "y: Money) -> Twos { return y.in(pair)",
                ),
            2,
            "invalid",
            "different quantity domains",
        ),
    ] {
        assert_ne!(original, changed);
        fs::write(&src, &changed).unwrap();
        let (code, out, err) = run(
            &["verify", "main.hl", "--lean", "pkg", "--lean-derive"],
            &dir,
        );
        assert_eq!(code, 1, "{out} {err}");
        assert!(err.contains(detail), "{err}");
        let report = manifest(&dir);
        assert_eq!(report["theorems"].as_array().unwrap().len(), 2);
        assert_eq!(report["not_emitted"][0]["ordinal"], ordinal);
        assert_eq!(report["not_emitted"][0]["verdict"], verdict);
    }
    let mixed = original
        .replace(
            "unit cent;",
            "unit cent; unit token; type Credits = quantity Int in token;",
        )
        .replace("b: Money", "b: Credits");
    fs::write(&src, mixed).unwrap();
    let (code, out, err) = run(&["check", "main.hl"], &dir);
    assert_ne!(code, 0, "{out} {err}");
    assert!(err.contains("Credits") || err.contains("token"), "{err}");
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn equal_spans_and_types_do_not_rebind_an_old_body() {
    use hale_frontend::snapshot::{Config, Snapshot};
    let src = fs::read_to_string(repo().join("tests/lean/verification/denominations.hl")).unwrap();
    let src = src.replace("fn combine", "const z: Money = 0cent;\nfn combine");
    let snapshot = |s: &str| {
        let program = hale_syntax::parse_source(s).unwrap();
        let Ok(snap) = Snapshot::from_program(program, vec![], Config::check(true, false)) else {
            panic!("snapshot")
        };
        snap
    };
    let original = snapshot(&src);
    let old = &original.demand_model().unwrap().analyses.proof_bodies;
    for (name, from, to, index) in [
        ("combine", "a + b", "a - b", 0),
        ("combine", "a + b", "a + a", 0),
        ("settle", "Dollars(x)", "Dollars(z)", 2),
    ] {
        let changed = snapshot(&src.replacen(from, to, 1));
        let mut model = changed.demand_model().unwrap().clone();
        let table = hale_types::claim_lowering::lower_claims_over(
            &changed.bundle(),
            &model,
            changed.demand_law_selection().unwrap(),
        );
        let ClaimIr::Proof(q) = &table.rows[index].law else {
            panic!("expected a claim")
        };
        let id = *old
            .meanings
            .functions
            .iter()
            .find(|(_, f)| f.name == name)
            .unwrap()
            .0;
        let facts = &mut model.analyses.proof_bodies;
        assert_eq!(old.meanings.functions[&id], facts.meanings.functions[&id]);
        assert_eq!(
            old.meanings.conversions.get(&id),
            facts.meanings.conversions.get(&id)
        );
        facts.measured.insert(id, old.measured[&id].clone());
        assert!(
            matches!(evaluate(&table, &model, q), Err(Refusal::Missing(_))),
            "{to}"
        );
    }
}

#[test]
fn changing_only_a_model_domain_cannot_reuse_an_earlier_projection() {
    use hale_frontend::snapshot::{Config, Snapshot};
    let src = fs::read_to_string(repo().join("tests/lean/verification/denominations.hl")).unwrap();
    let program = hale_syntax::parse_source(&src).unwrap();
    let Ok(snap) = Snapshot::from_program(program, vec![], Config::check(true, false)) else {
        panic!("snapshot")
    };
    let model = snap.demand_model().expect("typed program");
    let table = hale_types::claim_lowering::lower_claims_over(
        &snap.bundle(),
        model,
        snap.demand_law_selection().unwrap(),
    );
    let id = |name: &str| {
        *model
            .analyses
            .proof_bodies
            .meanings
            .functions
            .iter()
            .find(|(_, sig)| sig.name == name)
            .unwrap()
            .0
    };
    let law = |i: usize| {
        let ClaimIr::Proof(q) = &table.rows[i].law else {
            panic!("expected a claim")
        };
        q
    };
    for i in 0..3 {
        evaluate(&table, model, law(i)).unwrap();
    }
    let stale = |m: &hale_model::ApplicationModel, i| {
        assert!(matches!(
            evaluate(&table, m, law(i)),
            Err(Refusal::Missing(_))
        ));
        evaluate(&table, m, law(1)).unwrap();
    };
    let mut m = model.clone();
    let typed = &mut m.analyses.proof_bodies.meanings;
    typed.functions.get_mut(&id("combine")).unwrap().params[1].ty =
        Meaning::Scalar("Dollars".into());
    stale(&m, 0);
    let mut m = model.clone();
    let types = &mut m.analyses.proof_bodies.meanings;
    types
        .scalars
        .get_mut("Money")
        .unwrap()
        .scale
        .as_mut()
        .unwrap()
        .numerator = "2".into();
    stale(&m, 0);
    stale(&m, 2);
    for name in ["settle", "quote"] {
        let key = id(name);
        let sites = &model.analyses.proof_bodies.meanings.conversions[&key];
        for i in 0..sites.len() {
            for change in 0..4 {
                let mut m = model.clone();
                let row = &mut m
                    .analyses
                    .proof_bodies
                    .meanings
                    .conversions
                    .get_mut(&key)
                    .unwrap()[i];
                match change {
                    0 => row.site = Site::Printed,
                    1 => row.path.push(10),
                    2 => row.from = Meaning::Unknown,
                    _ => row.to = Meaning::Unknown,
                }
                stale(&m, 2);
                evaluate(&table, &m, law(0)).unwrap();
            }
        }
    }
}
