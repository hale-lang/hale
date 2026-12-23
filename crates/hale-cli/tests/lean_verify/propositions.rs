//! Standalone theorem arguments keep their own typed telescope. A
//! deferred row must never mask the verdict of a neighboring claim.
use super::{hale, lake, repo, run, scratch};
use serde_json::{json, Value};
use std::{fmt::Write, fs, path::Path, process::Command};

fn example() -> String {
    fs::read_to_string(repo().join("tests/lean/verification/finite_positions.hl")).unwrap()
}

fn program(dir: &Path, formulas: &[&str]) {
    let mut source = String::from("claims {\n");
    for (i, p) in formulas.iter().enumerate() {
        writeln!(source, "    item_{i}: require theorem({p});").unwrap();
    }
    source.push_str("}\nfn main() {}\n");
    fs::write(dir.join("main.hl"), source).unwrap();
}

fn read(dir: &Path, file: &str) -> Value {
    serde_json::from_slice(&fs::read(dir.join(file)).unwrap()).unwrap()
}

fn diagnostics(out: &str) -> Vec<Value> {
    out.lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

fn derive(dir: &Path, success: bool) -> (Value, Vec<Value>) {
    let mut args = vec![
        "verify",
        "main.hl",
        "--lean",
        "pkg",
        "--lean-derive",
        "--json",
    ];
    if lake().is_some() {
        args.extend(["--check-lean", "pkg"]);
    }
    let (code, out, err) = run(&args, dir);
    assert_eq!(code == 0, success, "{out} {err}");
    if lake().is_some() {
        assert!(err.contains("Lean checked"), "{out} {err}");
    }
    (read(dir, "pkg/MANIFEST.json"), diagnostics(&out))
}

#[test]
fn ordinary_check_and_verify_defer_only_the_standalone_theorems() {
    let dir = scratch("propositions-default");
    let source = example();
    fs::write(dir.join("main.hl"), &source).unwrap();
    for verb in ["check", "verify"] {
        let (code, out, err) = run(&[verb, "main.hl"], &dir);
        assert_eq!(code, 0, "{out} {err}");
        assert!(
            err.contains("7 unchecked theorem") && err.contains("--lean-derive"),
            "{err}"
        );
        assert!(!err.contains("0 findings"));
        let (code, out, err) = run(&[verb, "main.hl", "--json"], &dir);
        assert_eq!(code, 0, "{out} {err}");
        let rows = diagnostics(&out);
        assert_eq!(rows.len(), 7);
        for (i, row) in rows.iter().enumerate() {
            assert_eq!(row["severity"], "warning");
            assert_eq!(row["proof"]["kind"], "unchecked");
            assert_eq!(row["proof"]["ordinal"], i);
            assert_eq!(row["proof"]["budgets"], json!([]));
        }
        assert_eq!(rows[0]["proof"]["assumptions"], json!(["x1 == x1.rev()"]));
        assert_eq!(
            rows[0]["proof"]["obligation"],
            "exists(x2: Nat, x0 == ((2 * x2) + 1))"
        );
    }
    let (code, out, err) = run(&["verify", "main.hl", "--lean", "plain"], &dir);
    assert_eq!(code, 0, "{out} {err}");
    let m = read(&dir, "plain/MANIFEST.json");
    assert_eq!(m["term_proofs"], json!([7, 8]));
    let deferred = m["not_emitted"].as_array().unwrap();
    assert_eq!(deferred.len(), 7);
    for (i, row) in deferred.iter().enumerate() {
        assert_eq!(row["ordinal"], i);
        assert_eq!(row["verdict"], "uncertified");
        assert_eq!(row["proof"]["kind"], "unchecked");
    }
    let (code, out, err) = run(&["run", "main.hl"], &dir);
    assert_eq!(code, 0, "{out} {err}");
    assert_eq!(out.trim(), "18");
    let broken = source.replace("return y - x == x;", "return y - x == x + 1;");
    assert_ne!(broken, source);
    fs::write(dir.join("main.hl"), broken).unwrap();
    let (code, out, err) = run(&["verify", "main.hl", "--json"], &dir);
    assert_eq!(code, 1, "{out} {err}");
    assert!(diagnostics(&out)
        .iter()
        .any(|row| row["severity"] == "error"
            && row["message"]
                .as_str()
                .unwrap()
                .contains("`named` violated")));
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn exact_claims_round_trip_and_replay_alongside_machine_contracts() {
    let dir = scratch("propositions-derived");
    fs::write(dir.join("main.hl"), example()).unwrap();
    let (manifest, diags) = derive(&dir, true);
    assert!(diags.is_empty());
    assert_eq!(manifest["term_proofs"], json!([0, 1, 2, 3, 4, 5, 6, 7, 8]));
    assert_eq!(manifest["not_emitted"], json!([]));
    let proof = fs::read_to_string(dir.join("pkg/Proofs.lean")).unwrap();
    assert!(proof.contains(
        "∀ x0 : Nat, (¬ (∃ k : Nat, x0 = 2*k+1)) → ∀ x1 : Fin x0, (¬ (x1 = (Fin.rev x1)))"
    ));
    assert!(proof.contains("(18446744073709551615 : Nat) + (1 : Nat)"));
    assert!(proof.contains("theorem c_7 : (∀ x0 : BitVec 64"));
    if let Some(lake) = lake() {
        let weak = proof.replacen("(x1 = (Fin.rev x1)) → ", "(x1 = x1) → ", 1);
        assert_ne!(weak, proof);
        fs::write(dir.join("Weakened.lean"), weak).unwrap();
        let check = Command::new(lake)
            .current_dir(dir.join("pkg"))
            .args(["env", "lean", "../Weakened.lean"])
            .output()
            .unwrap();
        assert!(!check.status.success(), "a weakened premise still replayed");
    }
    for derive in [false, true] {
        let mut args = vec!["verify", "main.hl"];
        if derive {
            args.push("--lean-derive");
        }
        for action in [
            &["--dump-topology=law.json"][..],
            &["--check-topology", "law.json"],
        ] {
            let (code, out, err) = run(&[args.as_slice(), action].concat(), &dir);
            assert_eq!(code, 0, "{out} {err}");
        }
        let top = read(&dir, "law.json");
        let rows = &top["law"]["rows"];
        assert_eq!(rows[0]["law"]["groups"], json!([]));
        let mirror = concat!(
            "forall(x0: Nat, x1: Fin<x0>, implies(x1 == x1.rev(), ",
            "exists(x2: Nat, x0 == ((2 * x2) + 1))))"
        );
        assert_eq!(rows[0]["law"]["operand"], mirror);
        assert_eq!(
            rows[0]["verdict"],
            if derive { "holds" } else { "uncertified" }
        );
        assert_eq!(rows[7]["law"]["operand"], "doubling");
        assert_eq!(rows[7]["verdict"], "holds");
        assert_eq!(rows[8]["law"]["predicate"], "ensures");
        if derive {
            assert_eq!(top["law"]["law_digest"], manifest["law_digest"]);
        }
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn grouped_witnesses_round_trip_through_law_admission() {
    let dir = scratch("grouped-witnesses");
    for count in [63, 64, 256] {
        let names = (0..count)
            .map(|i| format!("z{i}: Nat"))
            .collect::<Vec<_>>()
            .join(", ");
        let first = format!("exists({names}, z0 == z0)");
        let last = count - 1;
        let odd = format!("exists({names}, z0 == 2 * z{last} + 1)");
        program(&dir, &[&first, &odd]);
        for args in [
            &["verify", "main.hl", "--dump-topology=grouped.json"][..],
            &["verify", "main.hl", "--check-topology", "grouped.json"],
            // The exact gate compares bytes. Graph admission also decodes
            // and re-renders every law from its canonical payload.
            &["topology", "graph", "grouped.json"],
        ] {
            let (code, out, err) = run(args, &dir);
            assert_eq!(code, 0, "{count} {args:?} {out} {err}");
        }
        let top = read(&dir, "grouped.json");
        let rows = top["law"]["rows"].as_array().unwrap();
        assert_eq!(rows.len(), 2);
        for row in rows {
            let text = row["law"]["operand"].as_str().unwrap();
            assert_eq!(text.matches("exists(").count(), 1);
            assert_eq!(text.matches(": Nat").count(), count);
            assert_eq!(row["verdict"], "uncertified");
        }
        assert!(rows[1]["law"]["operand"]
            .as_str()
            .unwrap()
            .ends_with(&format!("x0 == ((2 * x{last}) + 1))")));
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn disequality_remains_one_comparison_at_the_proposition_limit() {
    let dir = scratch("comparison-depth");
    for n in [62, 63] {
        let nested = |head: &str, atom: &str| format!("{}{atom}{}", head.repeat(n), ")".repeat(n));
        let goal = nested("implies(0 == 0, ", "0 != 1");
        let premise = nested("implies(0 != 1, ", "0 == 0");
        let negated = nested("!(", "0 != 1");
        program(&dir, &[&goal, &premise, &negated]);
        for args in [
            &["verify", "main.hl", "--dump-topology=depth.json"][..],
            &["verify", "main.hl", "--check-topology", "depth.json"],
            &["topology", "graph", "depth.json"],
        ] {
            let (code, out, err) = run(args, &dir);
            assert_eq!(code, 0, "{n} {args:?} {out} {err}");
        }
        let top = read(&dir, "depth.json");
        let rows = top["law"]["rows"].as_array().unwrap();
        assert_eq!(rows.len(), 3);
        for (row, expected) in rows.iter().zip([goal, premise, negated]) {
            assert_eq!(row["law"]["operand"], expected);
            assert_eq!(row["verdict"], "uncertified");
        }
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn failed_and_unsupported_goals_preserve_independent_evidence() {
    let dir = scratch("propositions-partial");
    program(
        &dir,
        &[
            "forall(a: Nat, b: Nat, implies(a < b, 3 * a + 2 < 3 * b))",
            "forall(a: Nat, b: Nat, implies(a <= b, 3 * a + 2 < 3 * b))",
            "forall(lo: Nat, hi: Nat, implies(lo <= hi, forall(i: Fin<hi>, i.val < lo)))",
            "exists(k: Nat, k == 2 * k + 1)",
            "!(exists(z: Nat, z == 7))",
            "forall(z: Nat, 0 <= 18446744073709551615 * (18446744073709551615 * z))",
            "forall(c: Nat, exists(k: Nat, c < k))",
        ],
    );
    let (m, diags) = derive(&dir, false);
    assert_eq!(m["term_proofs"], json!([0, 6]));
    let skipped = m["not_emitted"].as_array().unwrap();
    assert_eq!(diags.len(), 5);
    assert_eq!(skipped.len(), 5);
    for (i, row) in skipped.iter().enumerate() {
        assert_eq!(row["ordinal"], i + 1);
        assert_eq!(row["proof"], diags[i]["proof"]);
        assert_eq!(
            row["proof"]["kind"],
            if i < 3 { "unresolved" } else { "unsupported" }
        );
    }
    assert_eq!(skipped[0]["proof"]["assumptions"], json!(["x0 <= x1"]));
    assert_eq!(skipped[1]["proof"]["obligation"], "x2.val < x0");
    assert_eq!(
        skipped[2]["proof"]["obligation"],
        "exists(x0: Nat, x0 == ((2 * x0) + 1))"
    );
    assert_eq!(
        skipped[3]["proof"]["unsupported"],
        json!(["index_proposition"])
    );
    assert_eq!(
        skipped[4]["proof"]["unsupported"],
        json!(["index_coefficient"])
    );
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn invalid_binders_and_receivers_fail_even_without_derivation() {
    let dir = scratch("propositions-scopes");
    program(
        &dir,
        &[
            "forall(n: Nat, exists(n: Nat, n == n))",
            "forall(n: Nat, implies(exists(k: Nat, n == 2 * k + 1), k < n))",
            "forall(n: Nat, m: Nat, i: Fin<n>, j: Fin<m>, i == j)",
            "forall(i: Fin<n>, n: Nat, i.val < n)",
            "forall(n: Int, n == n)",
            "forall(n: Nat, n.rev() == n)",
            "2 + 3 == 5",
        ],
    );
    let (code, out, err) = run(&["check", "main.hl", "--json"], &dir);
    assert_eq!(code, 1, "{out} {err}");
    let rows = diagnostics(&out);
    for (i, reason) in [
        "duplicate theorem variable",
        "unbound theorem variable `k`",
        "identical types and finite bounds",
        "unbound theorem variable `n`",
        "expected Nat or Fin",
        "expected a Fin receiver",
    ]
    .iter()
    .enumerate()
    {
        assert_eq!(rows[i]["severity"], "error");
        assert!(
            rows[i]["message"].as_str().unwrap().contains(reason),
            "{out}"
        );
    }
    assert_eq!(rows[6]["proof"]["kind"], "unchecked");
    let (code, out, err) = run(
        &["verify", "main.hl", "--lean", "pkg", "--lean-derive"],
        &dir,
    );
    assert_eq!(code, 1, "{out} {err}");
    let m = read(&dir, "pkg/MANIFEST.json");
    assert_eq!(m["term_proofs"], json!([6]));
    let bad = m["not_emitted"].as_array().unwrap();
    assert_eq!(bad.len(), 6);
    assert!(bad.iter().all(|r| r["verdict"] == "invalid"));
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn ordinary_checks_need_no_external_prover_or_arithmetic_search() {
    let dir = scratch("propositions-no-search");
    let cap = hale_types::proof::index::MAX_NODES;
    let names = (0..cap - 2)
        .map(|i| format!("n{i}: Nat, "))
        .collect::<String>();
    let source = example();
    fs::write(
        dir.join("ordinary.hl"),
        &source[source.find("fn twice(").unwrap()..],
    )
    .unwrap();
    // The equality and its operands would exceed the search limit by one.
    program(&dir, &[&format!("forall({names}n0 == n0)")]);
    #[cfg(unix)]
    for tool in ["lean", "lake", "leanexport", "leanchecker", "lean4lean"] {
        use std::os::unix::fs::PermissionsExt;
        let path = dir.join(tool);
        fs::write(&path, "#!/bin/sh\n: > \"$STARTED\"\nexit 97\n").unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
    }
    for verb in ["check", "verify"] {
        let ordinary = |file: &str| {
            let out = hale()
                .current_dir(&dir)
                .env("PATH", &dir)
                .env("HOME", &dir)
                .env("STARTED", dir.join("started"))
                .args([verb, file, "--json"])
                .output()
                .unwrap();
            assert!(out.status.success(), "{out:?}");
            assert!(!dir.join("started").exists());
            diagnostics(&String::from_utf8(out.stdout).unwrap())
        };
        assert!(ordinary("ordinary.hl").is_empty());
        let d = ordinary("main.hl");
        assert_eq!(d[0]["proof"]["kind"], "unchecked");
        assert_eq!(d[0]["proof"]["budgets"], json!([]));
    }
    let (code, out, err) = run(&["verify", "main.hl", "--lean-derive", "--json"], &dir);
    assert_eq!(code, 1, "{out} {err}");
    let d = diagnostics(&out);
    let proof = &d[0]["proof"];
    assert_eq!(proof["kind"], "exhausted");
    assert_eq!(proof["budgets"][0]["configured"], cap);
    assert_eq!(proof["budgets"][0]["consumed"], cap);
    fs::remove_dir_all(dir).unwrap();
}
