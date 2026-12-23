//! End-to-end CLI verification, Lean kernel replay, dependency-graph audit,
//! independent `leanchecker` term replay, runtime execution and negative
//! mutation controls for opt-in algebraic normalization (`--lean-derive`).
use super::*;
use serde_json::{json, Value};
use std::collections::BTreeSet;
use std::process::Command;

fn replay_exported_terms_if_available(pkg_dir: &Path, roots: &[String]) {
    if roots.is_empty() || lake().is_none() {
        return;
    }
    let has_export = Command::new("lake")
        .current_dir(pkg_dir)
        .args(["env", "leanexport", "--help"])
        .output()
        .is_ok_and(|o| o.status.success() || !o.stdout.is_empty() || !o.stderr.is_empty());
    let has_checker = Command::new("lake")
        .current_dir(pkg_dir)
        .args(["env", "leanchecker", "--help"])
        .output()
        .is_ok_and(|o| o.status.success() || !o.stdout.is_empty() || !o.stderr.is_empty());
    if has_export && has_checker {
        let mut cmd = Command::new("lake");
        cmd.current_dir(pkg_dir)
            .args(["env", "leanexport", "Main", "--"]);
        for r in roots {
            cmd.arg(r);
        }
        let exp = cmd.output().expect("run leanexport");
        assert!(
            exp.status.success(),
            "leanexport failed:\n{}",
            String::from_utf8_lossy(&exp.stderr)
        );
        let export_path = pkg_dir.parent().unwrap().join("exported_proofs.jsonl");
        fs::write(&export_path, &exp.stdout).unwrap();
        let chk = Command::new("lake")
            .current_dir(pkg_dir)
            .args(["env", "leanchecker", "--from-export"])
            .arg(&export_path)
            .output()
            .expect("run leanchecker --from-export");
        assert!(
            chk.status.success(),
            "leanchecker --from-export failed:\n{}\n{}",
            String::from_utf8_lossy(&chk.stdout),
            String::from_utf8_lossy(&chk.stderr)
        );
    } else if has_checker {
        let chk = Command::new("lake")
            .current_dir(pkg_dir)
            .args(["env", "leanchecker", "--fresh", "Main"])
            .output()
            .expect("run leanchecker --fresh Main");
        assert!(
            chk.status.success(),
            "leanchecker --fresh Main failed:\n{}\n{}",
            String::from_utf8_lossy(&chk.stdout),
            String::from_utf8_lossy(&chk.stderr)
        );
    }
}

#[test]
fn ordinary_hale_examples_prove_replay_audit_and_execute_under_lean_derive() {
    for (fixture_name, expected_theorems, expected_output) in [
        (
            "escrow_settlement.hl",
            4usize,
            "13350cent\n13350cent\n425\n0",
        ),
        (
            "spatial_telemetry.hl",
            5usize,
            "790mm\n790mm\n4225\n4225\n4225\n60\n400",
        ),
    ] {
        let dir = fixture(fixture_name, &format!("algebra-{}", fixture_name.trim_end_matches(".hl")));

        // 1. Default `hale verify` without `--lean-derive` does NOT run algebraic search.
        let (default_code, _, _) = run(&["verify", "main.hl"], &dir);
        assert_ne!(
            default_code, 0,
            "{fixture_name} must require opt-in --lean-derive"
        );

        // 2. Opt-in `--lean-derive` certifies every claim, emits a fresh Lean package,
        //    and passes `lake build` (`--check-lean`) when `lake` is installed.
        let mut verify_args = vec!["verify", "main.hl", "--lean", "pkg", "--lean-derive"];
        if lake().is_some() {
            verify_args.extend(["--check-lean", "pkg"]);
        }
        let (code, out, err) = run(&verify_args, &dir);
        assert_eq!(code, 0, "{fixture_name}: {out} {err}");

        let (chk_code, chk_out, chk_err) = run(
            &["verify", "main.hl", "--lean-check", "pkg", "--lean-derive"],
            &dir,
        );
        assert_eq!(chk_code, 0, "{fixture_name}: {chk_out} {chk_err}");

        let m = manifest(&dir);
        assert_eq!(m["theorems"].as_array().unwrap().len(), expected_theorems);
        assert!(m["not_emitted"].as_array().unwrap().is_empty());
        let pr = fs::read_to_string(dir.join("pkg/Proofs.lean")).unwrap();
        assert!(pr.contains("namespace HaleIR.Algebra"));
        if fixture_name == "escrow_settlement.hl" {
            assert!(
                pr.contains("HaleIR.Quantity.ExactArithmetic measure_"),
                "expected typed Quantity.ExactArithmetic obligation in escrow_settlement Proofs.lean"
            );
            assert!(
                pr.contains("((0 : Int) ≤ x0.toInt)") && pr.contains("(x0.toInt ≤ (10000 : Int))"),
                "expected BasisPoints enforced range bounds in escrow_settlement Proofs.lean"
            );
        }
        if fixture_name == "spatial_telemetry.hl" {
            assert!(
                pr.contains("@HaleIR.Refines 4 model") && pr.contains("HaleIR.checked"),
                "expected HaleIR.Refines group coverage check in spatial_telemetry Proofs.lean"
            );
        }
        // Verify every `theorem c_<n>` line recorded in MANIFEST.json matches Proofs.lean!
        let pr_lines: Vec<&str> = pr.lines().collect();
        for t in m["theorems"].as_array().unwrap() {
            let line_no = t["line"].as_u64().unwrap() as usize;
            let thm_name = t["theorem"].as_str().unwrap();
            assert!(
                pr_lines[line_no - 1].starts_with(&format!("theorem {thm_name} :")),
                "manifest line {line_no} for {thm_name} pointed to `{}`",
                pr_lines[line_no - 1]
            );
        }

        // 3. Full `ingest-lean --fold-imports --package pkg` dependency audit + policy verification
        //    + independent `leanchecker` replay when `lake` is installed!
        if lake().is_some() {
            let (icode, iout, ierr) = run(
                &[
                    "ingest-lean",
                    "--fold-imports",
                    "--package",
                    "pkg",
                    "-o",
                    "audit",
                ],
                &dir,
            );
            assert_eq!(icode, 0, "{fixture_name} ingest-lean: {iout} {ierr}");
            let cov: Value =
                serde_json::from_slice(&fs::read(dir.join("audit/coverage.json")).unwrap())
                    .unwrap();
            assert_eq!(cov["flagged"], json!([]));
            assert_eq!(cov["holes"], json!([]));
            assert_eq!(cov["package"]["open_ordinals"], json!([]));

            let (acode, aout, aerr) = run(
                &[
                    "verify",
                    "audit/main.hl",
                    "--lean",
                    "replay",
                    "--lean-derive",
                    "--check-lean",
                    "replay",
                ],
                &dir,
            );
            assert_eq!(acode, 0, "{fixture_name} audit verify: {aout} {aerr}");
            let replay_manifest: Value =
                serde_json::from_slice(&fs::read(dir.join("replay/MANIFEST.json")).unwrap())
                    .unwrap();
            assert!(replay_manifest["not_emitted"].as_array().unwrap().is_empty());
            let proved_policies: BTreeSet<&str> = replay_manifest["theorems"]
                .as_array()
                .unwrap()
                .iter()
                .map(|r| r["name"].as_str().unwrap())
                .collect();
            for required in [
                "no_sorry",
                "no_custom_axiom",
                "no_native_decide",
                "no_unsafe",
                "no_hole",
                "theories_are_sealed",
                "horizon_is_quarantined",
            ] {
                assert!(
                    proved_policies.contains(required),
                    "missing trust policy `{required}` in {proved_policies:?}"
                );
            }

            let roots: Vec<String> = cov["roots"]
                .as_array()
                .unwrap()
                .iter()
                .map(|v| v.as_str().unwrap().to_string())
                .collect();
            replay_exported_terms_if_available(&dir.join("pkg"), &roots);
        }

        // 4. Ordinary `hale run` execution of the application without verification-only claims
        //    produces the exact expected runtime output.
        let full_src = fs::read_to_string(dir.join("main.hl")).unwrap();
        let c_start = full_src.find("    claims {").expect("claims block");
        let r_start = full_src.find("    run {").expect("run block");
        let exec_src = format!("{}{}", &full_src[..c_start], &full_src[r_start..]);
        fs::write(dir.join("exec.hl"), exec_src).unwrap();
        let (rcode, rout, rerr) = run(&["run", "exec.hl"], &dir);
        assert_eq!(rcode, 0, "{fixture_name} run: {rout} {rerr}");
        assert_eq!(rout.trim(), expected_output);

        fs::remove_dir_all(dir).unwrap();
    }
}

#[test]
fn invalid_algebraic_mutations_produce_counterexamples_or_domain_refusals() {
    // 1. Even zero-divisor cancellation (`2 * quote_a == 2 * quote_b => quote_a^2 == quote_b^2` fails at `(0, i64::MIN)`!)
    let dir = fixture("escrow_settlement.hl", "algebra-neg-escrow");
    let escrow_orig = fs::read_to_string(dir.join("main.hl")).unwrap();
    let even_cancel = escrow_orig.replace("(3 * quote_a) - (3 * quote_b)", "(2 * quote_a) - (2 * quote_b)");
    assert_ne!(escrow_orig, even_cancel);
    fs::write(dir.join("main.hl"), even_cancel).unwrap();
    let (code, out, err) = run(
        &["verify", "main.hl", "--lean", "pkg", "--lean-derive"],
        &dir,
    );
    assert_ne!(code, 0, "{out} {err}");
    let m = manifest(&dir);
    assert_eq!(m["theorems"].as_array().unwrap().len(), 3);
    assert_eq!(m["not_emitted"][0]["name"], "odd_unit_reconcile");
    assert_eq!(m["not_emitted"][0]["verdict"], "violated");

    // 2. Unit denomination mismatch (`Money` vs `Dollars` on identical raw `gross - fee - holdback` term -> `invalid`)!
    let wrong_scale = escrow_orig
        .replace(
            "type Money = quantity Int in cent;",
            "unit USD = 100 cent;\ntype Money = quantity Int in cent;\ntype Dollars = Money in USD;",
        )
        .replace(
            "fn settle_direct_escrow(gross: Money, fee: Money, holdback: Money, nonce_mask: Money) -> Money",
            "fn settle_direct_escrow(gross: Dollars, fee: Dollars, holdback: Dollars, nonce_mask: Dollars) -> Dollars",
        )
        .replace(
            "settle_direct_escrow(15000cent, 450cent, 1200cent, 987654cent)",
            "settle_direct_escrow(150USD, 4USD, 12USD, 9876USD)",
        );
    assert_ne!(escrow_orig, wrong_scale);
    fs::write(dir.join("main.hl"), wrong_scale).unwrap();
    let (code, out, err) = run(
        &["verify", "main.hl", "--lean", "pkg", "--lean-derive"],
        &dir,
    );
    assert_ne!(code, 0, "{out} {err}");
    let m = manifest(&dir);
    assert_eq!(m["not_emitted"][0]["name"], "mask_invariant");
    assert_eq!(m["not_emitted"][0]["verdict"], "invalid");

    // 3. Descriptive quantity range (`quantity Int in cent { range: 0..20000; }`) must NOT supply value bounds
    //    when `0 <= fee` is omitted from `escrow_solvency`!
    let descriptive_range = escrow_orig
        .replace(
            "type Money = quantity Int in cent;",
            "type Money = quantity Int in cent { range: 0..20000; }",
        )
        .replace("0 <= fee && ", "");
    assert_ne!(escrow_orig, descriptive_range);
    fs::write(dir.join("main.hl"), descriptive_range).unwrap();
    let (code, out, err) = run(
        &["verify", "main.hl", "--lean", "pkg", "--lean-derive"],
        &dir,
    );
    assert_ne!(code, 0, "{out} {err}");
    let m = manifest(&dir);
    assert_eq!(m["not_emitted"][0]["name"], "escrow_solvency");
    assert_eq!(m["not_emitted"][0]["verdict"], "violated");
    fs::remove_dir_all(dir).unwrap();

    // 4. Overflowing square bound (`3037000500^2` wraps negative in `Int`) is refuted!
    let tdir = fixture("spatial_telemetry.hl", "algebra-neg-telemetry");
    let tele_orig = fs::read_to_string(tdir.join("main.hl")).unwrap();
    let overflow_sq = tele_orig.replace("1000000", "3037000500");
    assert_ne!(tele_orig, overflow_sq);
    fs::write(tdir.join("main.hl"), overflow_sq).unwrap();
    let (code, out, err) = run(
        &["verify", "main.hl", "--lean", "pkg", "--lean-derive"],
        &tdir,
    );
    assert_ne!(code, 0, "{out} {err}");
    let m = manifest(&tdir);
    assert_eq!(m["not_emitted"][0]["name"], "bounded_distance_nonneg");
    assert_eq!(m["not_emitted"][0]["verdict"], "violated");
    fs::remove_dir_all(tdir).unwrap();
}
