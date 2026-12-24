use super::{fs, lake, manifest, repo, run, scratch};
use serde_json::{json, Value};
use std::path::Path;

fn emit_pkg(dir: &Path, source: &str, expect_pass: bool) -> Value {
    fs::write(dir.join("main.hl"), source).unwrap();
    let (code, out, err) = run(
        &["verify", "main.hl", "--lean", "pkg", "--lean-derive"],
        dir,
    );
    assert_eq!(code == 0, expect_pass, "{out}\n{err}");
    manifest(dir)
}

fn check_lean_pkg(dir: &Path) {
    if std::env::var_os("HALE_REQUIRE_LEAN").is_some() {
        assert!(
            lake().is_some(),
            "HALE_REQUIRE_LEAN set but lake unavailable"
        );
    }
    if let Some(lake_bin) = lake() {
        let (code, out, err) = run(
            &["verify", "main.hl", "--lean-derive", "--check-lean", "pkg"],
            dir,
        );
        assert_eq!(code, 0, "{out}\n{err}");

        // Run independent external kernel checker (`leanchecker`) when installed.
        let pkg = dir.join("pkg");
        let has_checker = std::process::Command::new(&lake_bin)
            .args(["env", "which", "leanchecker"])
            .current_dir(&pkg)
            .output()
            .is_ok_and(|o| o.status.success());
        if has_checker {
            let r = std::process::Command::new(&lake_bin)
                .args(["env", "leanchecker", "Main"])
                .current_dir(&pkg)
                .output()
                .unwrap();
            assert!(
                r.status.success(),
                "leanchecker rejected Main: {}{}",
                String::from_utf8_lossy(&r.stdout),
                String::from_utf8_lossy(&r.stderr)
            );
        }
    }
}

#[test]
fn spectral_filter_bank_proves_two_stage_bilinear_shift_saturation_and_mapped_weights() {
    let dir = scratch("m4b-spectral-filter-bank");
    let src =
        fs::read_to_string(repo().join("tests/lean/verification/spectral_filter_bank.hl")).unwrap();
    let m = emit_pkg(&dir, &src, true);
    assert_eq!(m["term_proofs"], json!([0, 1, 2, 3]));

    let proof = fs::read_to_string(dir.join("pkg/Proofs.lean")).unwrap();
    assert!(!proof.contains("sorry") && !proof.contains("native_decide"));
    assert!(
        proof.contains("HaleIR.Range.byBilinear") || proof.contains("HaleIR.Range.byBilinearAlt"),
        "expected dual-quantized bilinear error derivation"
    );
    assert!(
        proof.contains("HaleIR.Algebra.eq_of_norm"),
        "expected algebraic normalization bridge for loop vs tree accumulation"
    );
    assert!(
        proof.contains("HaleIR.Range.shrDiff"),
        "expected shift rounding difference derivation"
    );
    assert!(
        proof.contains("HaleIR.Range.clampBothDiff")
            && proof.contains("HaleIR.Range.clampRightDiff")
            && proof.contains("HaleIR.Range.clampBounds"),
        "expected compositional saturation bounds, ReLU Lipschitz propagation, and unclamped-reference comparison"
    );
    assert!(
        proof.contains("HaleIR.Buffer.Mapped.ScatterTransfer")
            && proof.contains("HaleIR.Buffer.Pipeline.Composed")
            && proof.contains("HaleIR.Buffer.Pipeline.Ensures"),
        "expected mapped-weight and two-stage pipeline theorems"
    );

    // Check mapped-weight and pipeline manifest records.
    let mapped = m["mapped_weights"].as_array().unwrap();
    assert_eq!(
        mapped.len(),
        2,
        "both stage1 and stage2 have mapped weight contracts"
    );
    for row in mapped {
        assert_eq!(row["output_port"], json!(2));
        assert_eq!(row["eligible_ports"], json!([0, 1]));
    }
    let pipes = m["buffer_pipelines"].as_array().unwrap();
    assert_eq!(pipes.len(), 1);
    let p = &pipes[0];
    assert_eq!(p["mid_port"], json!(2));
    assert_eq!(p["out_port"], json!(4));
    assert_eq!(p["eligible_mapped_ports"], json!([0, 1, 3]));
    assert_eq!(
        p["output_ranges"],
        json!([
            {"slot": 0, "index": 0, "range": [0, 255]},
            {"slot": 1, "index": 1, "range": [0, 255]}
        ])
    );
    assert_eq!(p["end_to_end"].as_array().unwrap().len(), 2);
    for r in p["end_to_end"].as_array().unwrap() {
        let err = r["error"].as_array().unwrap();
        assert!(err[0].as_i64().unwrap() >= -28 && err[1].as_i64().unwrap() <= 28);
    }

    check_lean_pkg(&dir);

    // Native execution check (`hale run`).
    let (code, out, err) = run(&["run", "main.hl"], &dir);
    assert_eq!(code, 0, "{out}\n{err}");

    if let Some(lake_bin) = lake() {
        // Dependency & manifest audit (`hale ingest-lean --fold-imports --package`) must pass with 0 flags.
        let audit = |name: &str| {
            run(
                &[
                    "ingest-lean",
                    "--fold-imports",
                    "--package",
                    "pkg",
                    "-o",
                    name,
                ],
                &dir,
            )
        };
        let (code, out, err) = audit("good");
        assert_eq!(code, 0, "{out}\n{err}");
        let cov: Value =
            serde_json::from_slice(&fs::read(dir.join("good/coverage.json")).unwrap()).unwrap();
        assert_eq!(cov["flagged"], json!([]));
        assert_eq!(cov["package"]["mapped_weights"], m["mapped_weights"]);
        assert_eq!(cov["package"]["buffer_pipelines"], m["buffer_pipelines"]);

        // Direct Lean kernel rejection when tightening a saturation range or pipeline error bound in Proofs.lean.
        let pkg = dir.join("pkg");
        let bad_range = proof.replacen("(0) (255)", "(0) (254)", 1);
        assert_ne!(proof, bad_range);
        fs::write(pkg.join("BadRange.lean"), bad_range).unwrap();
        let r = std::process::Command::new(&lake_bin)
            .args(["env", "lean", "BadRange.lean"])
            .current_dir(&pkg)
            .output()
            .unwrap();
        assert!(
            !r.status.success(),
            "forged saturation range replayed in kernel"
        );

        // Manifest tamper-rejection controls in `hale ingest-lean --package`.
        let manifest_path = pkg.join("MANIFEST.json");
        let orig_bytes = fs::read(&manifest_path).unwrap();

        let mut forged_e2e = m.clone();
        let cur_hi = forged_e2e["buffer_pipelines"][0]["end_to_end"][0]["error"][1]
            .as_i64()
            .unwrap();
        forged_e2e["buffer_pipelines"][0]["end_to_end"][0]["error"][1] = json!(cur_hi - 1);

        let mut forged_sat = m.clone();
        forged_sat["buffer_pipelines"][0]["output_ranges"][0]["range"] = json!([0, 254]);

        let mut swapped_stages = m.clone();
        let s1_val = swapped_stages["buffer_pipelines"][0]["stage1"].clone();
        let s2_val = swapped_stages["buffer_pipelines"][0]["stage2"].clone();
        swapped_stages["buffer_pipelines"][0]["stage1"] = s2_val;
        swapped_stages["buffer_pipelines"][0]["stage2"] = s1_val;

        let mut dropped_pipe_req = m.clone();
        dropped_pipe_req["buffer_pipelines"][0]["requires"] = json!([]);

        let mut dropped_map_req = m.clone();
        dropped_map_req["mapped_weights"][0]["requires"] = json!([]);

        let mut out_in_mapped = m.clone();
        out_in_mapped["mapped_weights"][0]["eligible_ports"] = json!([0, 1, 2]);

        for (tag, bad_manifest) in [
            ("forged_e2e", forged_e2e),
            ("forged_sat", forged_sat),
            ("swapped_stages", swapped_stages),
            ("dropped_pipe_req", dropped_pipe_req),
            ("dropped_map_req", dropped_map_req),
            ("out_in_mapped", out_in_mapped),
        ] {
            fs::write(&manifest_path, serde_json::to_vec(&bad_manifest).unwrap()).unwrap();
            let (code, out, err) = audit(tag);
            assert_ne!(
                code, 0,
                "tampered manifest `{tag}` passed ingest-lean: {out} {err}"
            );
            assert!(!dir.join(tag).join("coverage.json").exists());
        }
        fs::write(&manifest_path, orig_bytes).unwrap();
    }

    // Negative program mutations:
    // 1. Tightening end-to-end bound beyond actual error fails just `end_to_end_error` (ordinal 2),
    //    preserving independent stage1 (ordinal 0), stage2 (ordinal 1), and mapped_weights!
    let too_tight = src.replace(
        "result >= -28 && result <= 28",
        "result >= -2 && result <= 2",
    );
    let m_tight = emit_pkg(&dir, &too_tight, false);
    assert_eq!(m_tight["term_proofs"], json!([0, 1, 3]));
    assert_eq!(m_tight["not_emitted"][0]["ordinal"], json!(2));
    assert_eq!(m_tight["mapped_weights"].as_array().unwrap().len(), 2);

    // 2. Narrowing Stage-1 clamp window from [0, 255] to [120, 135] introduces severe clipping
    //    error when reference reaches [65, 192], so `stage1_error` ([-12, 12]) is rejected!
    let clipped = src.replace(
        "if x < 0 { 0 } else if x > 255 { 255 } else { x }",
        "if x < 120 { 120 } else if x > 135 { 135 } else { x }",
    );
    let m_clipped = emit_pkg(&dir, &clipped, false);
    assert!(
        m_clipped["not_emitted"]
            .as_array()
            .unwrap()
            .iter()
            .any(|row| row["ordinal"] == 0),
        "clipping beyond [120, 135] must reject stage1 [-12, 12] claim: {m_clipped}"
    );

    // 3. Omitting offset-binary bias `+ 4096` before logical right shift `>> 5` exposes
    //    potentially negative signed words to 64-bit logical shift and must be refused!
    let bad_shift = src.replace("(acc + 16 + 4096) >> 5", "(acc + 16) >> 5");
    let m_shift = emit_pkg(&dir, &bad_shift, false);
    assert!(
        m_shift["not_emitted"]
            .as_array()
            .unwrap()
            .iter()
            .any(|row| row["ordinal"] == 0),
        "unguarded negative logical shift must be rejected: {m_shift}"
    );

    // 4. Aliasing intermediate buffer `mid` as final output `out` in `run_filter_bank`
    //    must refuse two-stage pipeline certification!
    let aliased_pipe = src.replace(
        "stage2_mixer(mid, mixer_weights, out);",
        "stage2_mixer(mid, mixer_weights, mid);",
    );
    let m_alias = emit_pkg(&dir, &aliased_pipe, false);
    assert!(
        m_alias.get("buffer_pipelines").is_none(),
        "aliased mid == out must not emit a buffer_pipeline: {m_alias}"
    );

    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn accelerated_classifier_preserves_independent_guarantees_across_ffi_and_mapped_weights() {
    let dir = scratch("m4b-accelerated-classifier");
    let src = fs::read_to_string(repo().join("tests/lean/verification/accelerated_classifier.hl"))
        .unwrap();
    let m = emit_pkg(&dir, &src, true);
    assert_eq!(m["term_proofs"], json!([0, 1, 2, 3]));

    let proof = fs::read_to_string(dir.join("pkg/Proofs.lean")).unwrap();
    assert!(!proof.contains("sorry") && !proof.contains("native_decide"));
    assert!(proof.contains("HaleIR.Buffer.Mapped.dispatchedMapped"));
    assert!(proof.contains("HaleIR.Buffer.Pipeline.composeAcceleratedStage1"));

    // Both `classify_local` and `classify_accelerated` emit pipeline theorems,
    // and `classify_accelerated` carries `accelerated_stage1` (`pipeline_accel_*`)!
    let pipes = m["buffer_pipelines"].as_array().unwrap();
    assert_eq!(pipes.len(), 2);
    let accel_pipe = pipes
        .iter()
        .find(|row| row.get("accelerated_stage1").is_some())
        .expect("accelerated two-stage pipeline row");
    assert_eq!(
        accel_pipe["accelerated_stage1"]["independent_stage2_saturation_on_untrusted_device"],
        json!("proved_under_frame")
    );
    assert_eq!(
        accel_pipe["accelerated_stage1"]["recovery_on_device_failure"],
        json!("proved_under_frame_and_mapped_placement")
    );
    assert_eq!(
        accel_pipe["output_ranges"],
        json!([
            {"slot": 0, "index": 0, "range": [1, 255]},
            {"slot": 1, "index": 1, "range": [0, 255]}
        ])
    );

    let mapped = m["mapped_weights"].as_array().unwrap();
    assert!(
        mapped.iter().any(|row| row.get("dispatches").is_some()),
        "Stage 1 mapped weights must include mapped_dispatch theorem"
    );

    check_lean_pkg(&dir);

    if lake().is_some() {
        let audit = |name: &str| {
            run(
                &[
                    "ingest-lean",
                    "--fold-imports",
                    "--package",
                    "pkg",
                    "-o",
                    name,
                ],
                &dir,
            )
        };
        let (code, out, err) = audit("good");
        assert_eq!(code, 0, "{out}\n{err}");
        let cov: Value =
            serde_json::from_slice(&fs::read(dir.join("good/coverage.json")).unwrap()).unwrap();
        assert_eq!(cov["flagged"], json!([]));
        assert_eq!(cov["package"]["linked_claims"], json!(0));

        // Tampering with `accelerated_stage1.success_status` in MANIFEST.json must fail audit.
        let manifest_path = dir.join("pkg/MANIFEST.json");
        let orig_bytes = fs::read(&manifest_path).unwrap();
        let mut bad_acc = m.clone();
        for row in bad_acc["buffer_pipelines"].as_array_mut().unwrap() {
            if let Some(acc) = row.get_mut("accelerated_stage1") {
                acc["success_status"] = json!(99);
            }
        }
        fs::write(&manifest_path, serde_json::to_vec(&bad_acc).unwrap()).unwrap();
        let (code, out, err) = audit("forged_accel_status");
        assert_ne!(code, 0, "{out} {err}");
        assert!(!dir.join("forged_accel_status/coverage.json").exists());
        fs::write(&manifest_path, orig_bytes).unwrap();
    }

    // Native C FFI execution (`hale run --csrc glue.c main.hl`):
    // - `handle == 42` returns status 0 WITHOUT writing `hidden` (leaving untrusted
    //   out-of-range sentinel words `[999999, -999999]` in `hidden`), yet Stage 2 STILL
    //   saturates `scores` cleanly into `[0, 255]` and preserves mapped weights!
    // - `handle == 17` returns nonzero failure `-5`, triggering local fallback recovery
    //   that overwrites `hidden` and brings end-to-end error back within `[-56, 56]`!
    let (head, _) = src.split_once("fn main()").unwrap();
    let ffi_main = [
        "fn main() {",
        "    let telemetry = [61, 12];",
        "    let embed_weights = [28, 9];",
        "    let head_weights = [14, 5];",
        "    let mut hidden = [999999, -999999];",
        "    let mut scores = [-1, -1];",
        "    let _ = classify_accelerated(telemetry, embed_weights, hidden, head_weights, scores, 42);",
        "    std::test::assert(hidden[0] == 999999 && hidden[1] == -999999, \"device left untrusted mid\");",
        "    std::test::assert(scores[0] >= 0 && scores[0] <= 255, \"stage2 ch0 saturated despite untrusted mid\");",
        "    std::test::assert(scores[1] >= 0 && scores[1] <= 255, \"stage2 ch1 saturated despite untrusted mid\");",
        "    std::test::assert(embed_weights[0] == 28 && head_weights[0] == 14, \"mapped weights untouched\");",
        "    let rec_err = classify_accelerated(telemetry, embed_weights, hidden, head_weights, scores, 17);",
        "    std::test::assert(rec_err >= -28 && rec_err <= 28, \"fallback recovers exact end-to-end error\");",
        "    std::test::assert(hidden[0] >= 0 && hidden[0] <= 255, \"fallback overwrote mid\");",
        "}",
    ]
    .join("\n");
    fs::write(dir.join("ffi_run.hl"), format!("{head}{ffi_main}\n")).unwrap();
    let c_stub = [
        "#include <stdint.h>",
        "int64_t npu_embed(int64_t handle, int64_t x0, int64_t x1, int64_t w0, int64_t w1) {",
        "    if (x0 != 61 || x1 != 12 || w0 != 28 || w1 != 9) return -99;",
        "    return handle == 42 ? 0 : -5;",
        "}",
    ]
    .join("\n");
    fs::write(dir.join("glue.c"), format!("{c_stub}\n")).unwrap();
    let (code, out, err) = run(&["run", "--csrc", "glue.c", "ffi_run.hl"], &dir);
    assert_eq!(code, 0, "{out}\n{err}");

    // Independent sibling survival: breaking `classifier_bound` leaves `embed_bound`,
    // `head_bound`, `independent_alert_range`, and all mapped/accelerated theorems intact!
    let broken_one = src.replace(
        "result >= -28 && result <= 28",
        "result >= 0 && result <= 1",
    );
    let m_partial = emit_pkg(&dir, &broken_one, false);
    assert_eq!(m_partial["term_proofs"], json!([0, 1, 3]));
    assert!(m_partial["buffer_pipelines"]
        .as_array()
        .unwrap()
        .iter()
        .any(|row| row.get("accelerated_stage1").is_some()));

    fs::remove_dir_all(dir).unwrap();
}
