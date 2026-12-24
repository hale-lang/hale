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
        ("clipping.hl", 2usize, "0\n4\n7"),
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
        if let Some(lake) = lake() {
            if fixture_name == "clipping.hl" {
                // This leaf reduces to reflexivity. Its own certificate
                // must still be checked if simplification solves the goal.
                let changed = pr.replacen(
                    "have selected : (x0 = x0)",
                    "have selected : (x0 = (3 : BitVec 64))",
                    1,
                );
                assert_ne!(changed, pr);
                fs::write(dir.join("Changed.lean"), changed).unwrap();
                let result = Command::new(lake)
                    .current_dir(dir.join("pkg"))
                    .args(["env", "lean", "../Changed.lean"])
                    .output()
                    .unwrap();
                let log = String::from_utf8_lossy(&result.stdout);
                assert!(
                    !result.status.success() && log.contains("mismatch"),
                    "{log}"
                );
            }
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
fn preserving_the_output_range_does_not_establish_refinement() {
    let dir = fixture("clipping.hl", "algebra-altered-clip");
    let src = dir.join("main.hl");
    let original = fs::read_to_string(&src).unwrap();
    let changed = original.replace("clip(clip(x))", "clip(clip(x) - 1)");
    assert_ne!(original, changed);
    fs::write(src, changed).unwrap();

    let (code, out, err) = run(
        &["verify", "main.hl", "--lean", "pkg", "--lean-derive"],
        &dir,
    );
    assert_ne!(code, 0, "{out} {err}");
    let m = manifest(&dir);
    assert_eq!(m["term_proofs"], json!([0]));
    assert_eq!(m["theorems"][0]["name"], "bounded_level");
    assert_eq!(m["not_emitted"][0]["name"], "stable");
    assert_eq!(m["not_emitted"][0]["verdict"], "violated");
    fs::remove_dir_all(dir).unwrap();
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

#[test]
fn isolated_uniform_quantity_refinement_checks_unit_group_and_sampling() {
    let dir = fixture("escrow_settlement.hl", "algebra-quantity-refines");
    let orig = fs::read_to_string(dir.join("main.hl")).unwrap();
    let c_start = orig.find("    claims {").expect("claims block");
    let r_start = orig.find("    run {").expect("run block");
    let isolated = format!(
        "{}    claims {{\n        mask_invariant: require refines(all masked_settlement, settle_direct_escrow);\n    }}\n\n{}",
        &orig[..c_start],
        &orig[r_start..]
    );
    fs::write(dir.join("main.hl"), &isolated).unwrap();

    // Without `--lean-derive`, the primitive Int evaluator declines `Money` signatures.
    let (default_code, _, _) = run(&["verify", "main.hl", "--lean", "pkg"], &dir);
    assert_ne!(default_code, 0);

    let mut args = vec!["verify", "main.hl", "--lean", "pkg", "--lean-derive"];
    if lake().is_some() {
        args.extend(["--check-lean", "pkg"]);
    }
    let (code, out, err) = run(&args, &dir);
    assert_eq!(code, 0, "{out} {err}");
    let m = manifest(&dir);
    assert_eq!(m["theorems"].as_array().unwrap().len(), 1);
    assert!(m["not_emitted"].as_array().unwrap().is_empty());

    let pr = fs::read_to_string(dir.join("pkg/Proofs.lean")).unwrap();
    assert!(
        pr.contains("structure ExactArithmetic"),
        "isolated Money refines package must bundle Measured.lean"
    );
    let law = pr
        .lines()
        .find(|s| s.starts_with("theorem c_0 :"))
        .expect("theorem c_0");
    assert!(
        law.contains("(HaleIR.Quantity.ExactArithmetic measure_refines_0 ∧ (@HaleIR.Refines 4 model")
            && law.contains("HaleIR.Quantity.arithmetic measure_refines_0 (by decide +kernel)")
            && law.contains("HaleIR.checked (by decide +kernel)"),
        "expected conjoined ExactArithmetic and HaleIR.Refines on c_0, got:\n{law}"
    );
    assert!(
        pr.contains("theorem c_0_sampling_0 :")
            && pr.contains("HaleIR.Sampling.checked c_0.2"),
        "expected additive-slot sampling theorem projecting c_0.2, got:\n{pr}"
    );

    if let Some(lake) = lake() {
        // Negative control A: corrupting the unit scale breaks `ExactArithmetic` in the kernel.
        let unit_line = pr
            .lines()
            .find(|s| s.starts_with("def measure_refines_0 :"))
            .expect("def measure_refines_0");
        let bad_unit_def = unit_line
            .replacen("def measure_refines_0", "def bad_measure_0", 1)
            .replace(", 1, 1⟩", ", 0, 1⟩");
        assert_ne!(bad_unit_def, unit_line);
        let bad_unit_thm = law
            .replacen("theorem c_0", "theorem bad_c_0", 1)
            .replace("measure_refines_0", "bad_measure_0");
        // Negative control B: dropping the group implementation entry breaks `HaleIR.checked` in the kernel.
        let (before_list, _) = law.split_once(" [⟨").expect("entry list start");
        let bad_empty_group = format!(
            "{} [])) := ⟨HaleIR.Quantity.arithmetic measure_refines_0 (by decide +kernel), HaleIR.checked (by decide +kernel) (trivial)⟩",
            before_list.replacen("theorem c_0", "theorem bad_c_0_empty", 1)
        );

        for (fname, snippet) in [
            ("BadUnit.lean", format!("import Proofs\nopen HaleCore\n{bad_unit_def}\n{bad_unit_thm}\n")),
            ("BadGroup.lean", format!("import Proofs\nopen HaleCore\n{bad_empty_group}\n")),
        ] {
            fs::write(dir.join(fname), &snippet).unwrap();
            let done = Command::new(&lake)
                .args(["env", "lean", &format!("../{fname}")])
                .current_dir(dir.join("pkg"))
                .output()
                .unwrap();
            assert!(
                !done.status.success(),
                "expected Lean kernel to reject {fname}:\n{snippet}"
            );
        }
    }
    fs::remove_dir_all(dir).unwrap();
}
