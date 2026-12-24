use super::{fs, lake, manifest, repo, run, scratch};
use std::path::Path;

fn package(dir: &Path, source: &str, pass: bool) -> serde_json::Value {
    fs::write(dir.join("main.hl"), source).unwrap();
    let (code, out, err) = run(
        &["verify", "main.hl", "--lean", "pkg", "--lean-derive"],
        dir,
    );
    assert_eq!(code == 0, pass, "{out} {err}");
    manifest(dir)
}

fn check(dir: &Path) {
    if lake().is_some() {
        let (code, out, err) = run(
            &["verify", "main.hl", "--lean-derive", "--check-lean", "pkg"],
            dir,
        );
        assert_eq!(code, 0, "{out} {err}");
    }
}

#[test]
fn checked_array_loads_keep_each_members_position_derivation() {
    let dir = scratch("array-positions");
    let src = fs::read_to_string(repo().join("tests/lean/verification/array_offsets.hl")).unwrap();
    let m = package(&dir, &src, true);
    assert_eq!(m["term_proofs"], serde_json::json!([0]));
    let proof = fs::read_to_string(dir.join("pkg/Proofs.lean")).unwrap();
    for i in 0..2 {
        assert!(proof.contains(&format!("theorem position_0_{i} :")));
        assert!(proof.contains(&format!("compute_0_{i} ")));
    }
    check(&dir);
    let broken = src.replace("result * 3 < 196", "result * 3 < 4");
    let m = package(&dir, &broken, false);
    assert_eq!(m["not_emitted"][0]["verdict"], "violated");
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn signed_differences_include_the_exact_integer_error() {
    let dir = scratch("signed-error");
    let src = fs::read_to_string(repo().join("tests/lean/verification/quantized.hl")).unwrap();
    let m = package(&dir, &src, true);
    assert_eq!(m["term_proofs"], serde_json::json!([0, 1]));
    check(&dir);
    let pkg = dir.join("pkg");
    let text = fs::read_to_string(pkg.join("Proofs.lean")).unwrap();
    assert_eq!(text.matches("theorem signed_1_0_").count(), 1);
    assert!(text.contains("HaleIR.Range.exactDelta"));
    assert!(text.contains("(signed_1_0_0 x0 x1 x2 x3).1"));
    assert!(text.contains("(-1792 : Int) ≤"));
    if let Some(lake) = lake() {
        let bad = text.replacen("(-1792 : Int) ≤", "(-1791 : Int) ≤", 1);
        assert_ne!(text, bad);
        fs::write(pkg.join("Tighter.lean"), bad).unwrap();
        let r = std::process::Command::new(lake)
            .args(["env", "lean", "Tighter.lean"])
            .current_dir(&pkg)
            .output()
            .unwrap();
        assert!(!r.status.success(), "an off-by-one lower endpoint replayed");
    }
    // All inputs -1 attain the upper bound. Dropping another bit also
    // invalidates it. The independent accumulator proof must survive.
    for (before, after) in [("<= 1778", "<= 1777"), ("x & 248", "x & 240")] {
        let changed = src.replace(before, after);
        assert_ne!(src, changed);
        let m = package(&dir, &changed, false);
        assert_eq!(m["term_proofs"], serde_json::json!([0]), "{m}");
        assert_eq!(m["not_emitted"][0]["verdict"], "violated", "{m}");
        assert_eq!(m["not_emitted"][0]["ordinal"], 1);
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn right_factor_and_noncontiguous_masks() {
    let dir = scratch("channel-range");
    let src = fs::read_to_string(repo().join("crates/hale-cli/tests/fixtures/calibration/main.hl"))
        .unwrap();
    let m = package(&dir, &src, true);
    assert_eq!(m["term_proofs"], serde_json::json!([0]));
    let text = fs::read_to_string(dir.join("pkg/Proofs.lean")).unwrap();
    assert!(text.contains("HaleIR.Range.byRight"));
    check(&dir);
    let changed = src.replace("x & 74", "x & 98");
    let m = package(&dir, &changed, false);
    assert!(m.get("term_proofs").is_none(), "{m}");
    let row = &m["not_emitted"][0];
    assert_eq!(row["verdict"], "violated", "{m}");
    // Recompute the residual at the reported inputs, independent of search order.
    let reason = row["reason"].as_str().unwrap();
    let [x, gain]: [i64; 2] =
        serde_json::from_str(&reason[reason.find('[').unwrap()..=reason.find(']').unwrap()]).unwrap();
    let residual = ((x & 95) - (x & 98)) * ((gain & 15) - 4);
    assert!(!(-84..=231).contains(&residual), "{reason}");

    let (code, out, err) = run(&["verify", "main.hl", "--lean", "pkg"], &dir);
    assert_ne!(code, 0, "{out} {err}");
    let m = manifest(&dir);
    assert!(m.get("term_proofs").is_none(), "{m}");
    assert_eq!(m["not_emitted"][0]["verdict"], "uncertified", "{m}");
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn strided_reads_follow_the_actual_index_and_callee_arguments() {
    let dir = scratch("stride-bounds");
    let src = include_str!("../../fixtures/strided/main.hl");
    let m = package(&dir, src, true);
    check(&dir);
    let buffers = m["buffers"].as_array().unwrap();
    assert_eq!(buffers.len(), 3);
    for (port, scalar) in [(0, 1), (1, 0)] {
        let row = buffers
            .iter()
            .find(|b| b["widths"][port] == 6 && b["widths"].as_array().unwrap().len() == 2)
            .unwrap();
        assert_eq!(
            row["reads"],
            serde_json::json!([[scalar, null], [port, 1], [port, 3], [port, 5]])
        );
        assert_eq!(row["loads"], 3);
        assert_eq!(row["ownership"], "conditional");
    }
    let reused = buffers
        .iter()
        .find(|b| b["widths"] == serde_json::json!([6]))
        .unwrap();
    assert_eq!(reused["reads"], serde_json::json!([[0, 2], [0, 3]]));
    assert_eq!(reused["loads"], 3);

    // The load at 2*i+1 no longer agrees with the chosen in-range slot.
    if let Some(lake) = lake() {
        let pkg = dir.join("pkg");
        let text = fs::read_to_string(pkg.join("Proofs.lean")).unwrap();
        let bad = text.replacen("(0, some 5)", "(0, some 4)", 1);
        assert_ne!(bad, text);
        fs::write(pkg.join("Shifted.lean"), bad).unwrap();
        let r = std::process::Command::new(lake)
            .args(["env", "lean", "Shifted.lean"])
            .current_dir(&pkg)
            .output()
            .unwrap();
        assert!(!r.status.success(), "a changed read index replayed");
    }
    for (from, to, remaining) in [
        ("2 * i + 1", "2 * i + 2", 1),
        ("2 * i + 1", "2 * i + bias", 1),
        ("xs[2]", "xs[1 + 5]", 0),
    ] {
        let bad = src.replace(from, to);
        assert_ne!(bad, src);
        let m = package(&dir, &bad, false);
        assert_eq!(m["not_emitted"][0]["verdict"], "uncertified", "{m}");
        assert_eq!(m["term_proofs"], serde_json::json!([remaining]), "{m}");
        assert_eq!(
            m["not_emitted"][0]["proof"]["unsupported"],
            serde_json::json!(["array_subscript"])
        );
    }
    let m = package(&dir, &src.replace("<= 384", "<= 383"), false);
    assert_eq!(m["not_emitted"][0]["verdict"], "violated");
    assert_eq!(m["buffers"].as_array().unwrap().len(), 3);
    fs::remove_dir_all(dir).unwrap();
}

// Change only the reporting layer. Keeping every copy of a false
// interval in sync must still fail the imported theorem comparison.
fn audit_scalar_interval(dir: &Path, m: &serde_json::Value) {
    if lake().is_none() {
        return;
    }
    let path = dir.join("pkg/MANIFEST.json");
    let bytes = fs::read(&path).unwrap();
    let audit = |out: &str| {
        run(
            &[
                "ingest-lean",
                "--fold-imports",
                "--package",
                "pkg",
                "-o",
                out,
            ],
            dir,
        )
    };
    let (code, out, err) = audit("original");
    assert_eq!(code, 0, "{out} {err}");
    let mut altered = m.clone();
    let row = &mut altered["external_transfers"][0];
    for pointer in [
        "/source_error",
        "/fallback/error",
        "/little_endian/error",
        "/written/error",
        "/written/fallback/error",
    ] {
        if let Some(pair) = row.pointer_mut(pointer) {
            *pair = serde_json::json!([0, 0]);
        }
    }
    fs::write(&path, serde_json::to_vec(&altered).unwrap()).unwrap();
    let (code, out, err) = audit("false-interval");
    assert!(
        code != 0 && err.contains("confirm component coverage"),
        "{out} {err}"
    );
    assert!(!dir.join("false-interval/coverage.json").exists());
    fs::write(path, bytes).unwrap();
}

#[test]
fn array_comparison_composes_external_error_and_write_contracts() {
    let dir = scratch("external-buffer");
    let src = fs::read_to_string(repo().join("tests/lean/verification/weights.hl")).unwrap();
    let m = package(&dir, &src, true);
    check(&dir);
    audit_scalar_interval(&dir, &m);
    assert_eq!(m["term_proofs"], serde_json::json!([0, 1]));
    let rows = m["buffers"].as_array().unwrap();
    assert_eq!(rows.len(), 4);
    assert!(rows
        .iter()
        .all(|r| r["reads"].as_array().unwrap().len() == 8));
    let combined = rows.iter().find(|r| r["loads"] == 16).unwrap();
    let binding = &m["external_transfers"][0];
    assert_eq!(binding["function"], combined["function"]);
    assert_eq!(combined["execution"]["status"], "proved");
    assert_eq!(
        combined["execution"]["theorem"],
        format!("execution_{}", combined["function"])
    );
    assert_eq!(combined["execution"]["observation"], "return_and_memory");
    assert_eq!(
        combined["execution"]["little_endian_requires"],
        combined["store"]["little_endian"]["requires"]
    );
    let stored = &combined["store"];
    assert_eq!(stored["port"], 2);
    assert_eq!(stored["index"], 1);
    assert_eq!(stored["readback_count"], 1);
    assert_eq!(stored["bounds"], "proved");
    assert_eq!(
        stored["little_endian"]["theorem"],
        format!("bytes_{}", combined["function"])
    );
    assert_eq!(
        stored["little_endian"]["requires"],
        serde_json::json!(["each_declared_array_base_plus_8_times_length_le_2_pow_64"])
    );
    assert_eq!(
        stored["written"]["requires"],
        serde_json::json!(["round_trip_codec"])
    );
    assert_eq!(stored["preservation"]["status"], "conditional");
    assert_eq!(binding["written"]["theorem"], stored["theorem"]);
    assert_eq!(binding["written"]["error"], binding["source_error"]);
    let callee = rows.iter().find(|b| b["store"]["port"] == 0).unwrap();
    assert_eq!(callee["store"]["index"], 1);
    assert_eq!(callee["execution"]["status"], "proved");
    assert_ne!(callee["store"]["theorem"], stored["theorem"]);
    assert_eq!(binding["source_error"], serde_json::json!([-3584, 3556]));
    assert_eq!(binding["success"]["status"], "conditional");
    assert_eq!(binding["preservation"]["status"], "conditional");
    assert_eq!(binding["failure"], "no_value_guarantee");
    assert_eq!(
        binding["single_word_frame"]["requires"],
        serde_json::json!([
            "layout",
            "index_in_bounds",
            "allocated_word",
            "permission",
            "private_output",
            "separate_input_allocations",
            "writes_only_output_word"
        ])
    );
    assert_eq!(binding["fallback"]["error"], binding["source_error"]);
    assert_eq!(
        binding["fallback"]["requires"],
        binding["preservation"]["requires"]
    );
    assert_eq!(
        binding["written"]["fallback"]["requires"],
        serde_json::json!([
            "layout",
            "writes_exclude_input_allocations",
            "round_trip_codec"
        ])
    );
    let pkg = dir.join("pkg");
    let proof = fs::read_to_string(pkg.join("Proofs.lean")).unwrap();
    assert!(proof.contains("theorem transfer_1_0 : HaleIR.Buffer.LittleEndian.Transfer"));
    assert_eq!(binding["little_endian"]["error"], binding["source_error"]);
    assert_eq!(
        binding["little_endian"]["theorem"],
        stored["little_endian"]["theorem"]
    );
    assert_eq!(
        binding["little_endian"]["requires"],
        stored["little_endian"]["requires"]
    );
    assert_eq!(
        binding["little_endian"]["observation"],
        "decoded_destination_word"
    );
    assert_eq!(
        binding["little_endian"]["fallback_requires"],
        binding["preservation"]["requires"]
    );
    assert_eq!(proof.matches("def readLE (m : Bytes)").count(), 1);
    if let Some(lake) = lake() {
        // Corrupt only the advertised integer guarantee. The source
        // result proof remains unchanged.
        let bad = proof.replacen("(-3584) (3556) :=", "(-3584) (3555) :=", 1);
        assert_ne!(proof, bad);
        fs::write(pkg.join("Narrower.lean"), bad).unwrap();
        let result = std::process::Command::new(&lake)
            .args(["env", "lean", "Narrower.lean"])
            .current_dir(&pkg)
            .output()
            .unwrap();
        assert!(
            !result.status.success(),
            "weaker evidence replayed against a stricter claim"
        );
        let control = include_str!("../../../../../tests/lean/verification/external.lean");
        fs::write(pkg.join("Controls.lean"), control).unwrap();
        let result = std::process::Command::new(&lake)
            .args(["env", "lean", "Controls.lean"])
            .current_dir(&pkg)
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stdout)
        );
    }
    let unrelated = src.replace(
        "out[1] = packed(xs, weights);\n    return out[1];",
        "let y = packed(xs, weights); out[1] = y + 1; return y;",
    );
    assert_ne!(src, unrelated);
    let held = package(&dir, &unrelated, true);
    assert_eq!(held["term_proofs"], serde_json::json!([0, 1]));
    assert!(held.get("external_transfers").is_none());
    let opaque = src.replace(
        "let expected = reference(xs, weights)",
        "println(xs[0]); let expected = reference(xs, weights)",
    );
    let open = package(&dir, &opaque, false);
    assert_eq!(open["not_emitted"][0]["verdict"], "uncertified");
    assert_eq!(open["term_proofs"], serde_json::json!([0]));
    assert_eq!(open["buffers"].as_array().unwrap().len(), 3);
    assert!(open.get("external_transfers").is_none());
    for (from, to) in [
        ("<= 3556", "<= 3555"),
        ("signed5(weights[i])", "signed5(weights[0])"),
    ] {
        let bad = src.replace(from, to);
        assert_ne!(bad, src);
        let m = package(&dir, &bad, false);
        assert_eq!(m["term_proofs"], serde_json::json!([0]));
        assert_eq!(m["not_emitted"][0]["verdict"], "violated");
        assert!(m.get("external_transfers").is_none());
        assert_eq!(m["buffers"].as_array().unwrap().len(), 4);
        assert!(m["buffers"]
            .as_array()
            .unwrap()
            .iter()
            .any(|b| b["store"].is_object()));
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn readback_follows_the_actual_destination_and_preserves_independent_claims() {
    let dir = scratch("written-observation");
    let src = fs::read_to_string(repo().join("tests/lean/verification/word_copy.hl")).unwrap();
    let m = package(&dir, &src, true);
    check(&dir);
    assert_eq!(m["term_proofs"], serde_json::json!([0, 1]));
    let shape = &m["buffers"][0];
    assert_eq!(shape["store"]["port"], 1);
    assert_eq!(shape["execution"]["status"], "proved");
    assert_eq!(shape["store"]["index"], 4);
    assert_eq!(shape["store"]["readback_count"], 2);
    assert_eq!(shape["reads"], serde_json::json!([[0, 4]]));
    if let Some(lake) = lake() {
        let pkg = dir.join("pkg");
        let proof = fs::read_to_string(pkg.join("Proofs.lean")).unwrap();
        // Change only the independently recorded raw load. The
        // expanded arithmetic and the shape certificate still use 4.
        let def = format!("def source_{} :", shape["function"]);
        let (prefix, routine) = proof.split_once(&def).unwrap();
        let shifted = routine.replacen(
            "(.load 0 (.lit (4 : BitVec 64))",
            "(.load 0 (.lit (5 : BitVec 64))",
            1,
        );
        assert_ne!(routine, shifted);
        fs::write(pkg.join("Outside.lean"), format!("{prefix}{def}{shifted}")).unwrap();
        let result = std::process::Command::new(&lake)
            .args(["env", "lean", "Outside.lean"])
            .current_dir(&pkg)
            .output()
            .unwrap();
        let diagnostic = String::from_utf8_lossy(&result.stdout);
        assert!(
            !result.status.success() && diagnostic.contains("Type mismatch"),
            "{diagnostic}"
        );
        // Keep the scalar proof unchanged. First shift only the
        // destination index, then delete the mask on the stored value.
        let index = "(.mul (.lit (2 : BitVec 64)) (.lit (2 : BitVec 64)))";
        let mask = "(.band (.arg ⟨0, by decide⟩) (.lit (63 : BitVec 64)))";
        for (from, to) in [(index, "(.lit 3)"), (mask, "(.arg ⟨0, by decide⟩)")] {
            let bad = proof.replacen(from, to, 1);
            assert_ne!(proof, bad);
            fs::write(pkg.join("Incorrect.lean"), bad).unwrap();
            let r = std::process::Command::new(&lake)
                .args(["env", "lean", "Incorrect.lean"])
                .current_dir(&pkg)
                .output()
                .unwrap();
            assert!(!r.status.success(), "a changed assignment replayed");
        }
    }
    let invoke = "return publish_sample(display, 2, src[4]);";
    for (before, after, reason) in [
        ("display, 2", "display, 3", "array_store"),
        ("display, 2", "display, src[0]", "array_store"),
        ("dst[cell + cell]", "dst[cell + 1]", "array_readback"),
        ("return dst[cell", "dst[2 * cell] = 0; return dst[cell", "array_store"),
        (invoke, "let y = publish_sample(display, 2, src[4]); let old = src[4]; return y;", "array_readback"),
        (invoke, "let k = src[0]; let mut n = 0; for i in 0..k { n += publish_sample(display, 2, src[4]); } return n;", "repeated_array_store"),
    ] {
        let changed = src.replace(before, after);
        assert_ne!(src, changed);
        let open = package(&dir, &changed, false);
        assert_eq!(open["not_emitted"][0]["verdict"], "uncertified", "{open}");
        assert_eq!(open["not_emitted"][0]["proof"]["unsupported"], serde_json::json!([reason]));
        assert_eq!(open["term_proofs"], serde_json::json!([1]));
        assert!(open.get("buffers").is_none());
    }
    let bad = src.replace("<= 126", "<= 125");
    let refused = package(&dir, &bad, false);
    assert_eq!(refused["not_emitted"][0]["verdict"], "violated");
    assert_eq!(refused["buffers"][0]["store"], shape["store"]);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_sparse_sensor_drift_uses_the_same_transfer_rule() {
    let dir = scratch("external-drift");
    let src = fs::read_to_string(repo().join("tests/lean/verification/drift.hl")).unwrap();
    let m = package(&dir, &src, true);
    let binding = &m["external_transfers"][0];
    assert_eq!(binding["source_error"], serde_json::json!([-84, 231]));
    assert!(binding.get("written").is_none());
    let proof = fs::read_to_string(dir.join("pkg/Proofs.lean")).unwrap();
    assert!(!proof.contains("namespace HaleMemory"));
    assert_eq!(
        binding["fallback"]["requires"],
        binding["preservation"]["requires"]
    );
    assert_eq!(binding["theorem"], "transfer_0_0");
    assert_eq!(
        m["buffers"][0]["reads"],
        serde_json::json!([[0, 2], [0, 0]])
    );
    check(&dir);
    audit_scalar_interval(&dir, &m);
    let shifted = src.replace("retained(samples);", "retained(samples) + 1;");
    let relaxed = shifted.replace("< 232", "< 233");
    let m = package(&dir, &relaxed, true);
    assert!(
        m.get("external_transfers").is_none(),
        "nested residual escaped its context"
    );
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn packed_bytes_use_the_same_execution_and_separate_endpoint_proofs() {
    use serde_json::json;
    let dir = scratch("packed-weights");
    let src = fs::read_to_string(repo().join("tests/lean/verification/packed_weights.hl")).unwrap();
    let m = package(&dir, &src, true);
    assert_eq!(m["term_proofs"], json!([0, 1]));
    let b = &m["buffers"][0];
    assert_eq!(b["reads"], json!([[0, 0], [1, 0]]));
    assert_eq!(b["loads"], 4);
    assert_eq!(b["execution"]["status"], "proved");
    assert_eq!(b["store"]["index"], 0);
    for ordinal in [0, 1] {
        let transfer = &m["external_transfers"][ordinal];
        assert_eq!(transfer["ordinal"], ordinal);
        assert_eq!(transfer["function"], b["function"]);
        assert_eq!(transfer["source_error"], json!([-15360, 15240]));
    }
    check(&dir);
    for (from, to, kept) in [("<= 15240", "<= 15239", 0), (">= -15360", ">= -15359", 1)] {
        let bad = package(&dir, &src.replace(from, to), false);
        assert_eq!(bad["not_emitted"][0]["verdict"], "violated");
        assert_eq!(bad["term_proofs"], json!([kept]));
        assert_eq!(bad["external_transfers"][0]["ordinal"], kept);
        assert_eq!(bad["buffers"][0], *b);
    }
    let coarser = package(&dir, &src.replace("weights, 240", "weights, 224"), false);
    assert_eq!(coarser["not_emitted"].as_array().unwrap().len(), 2);
    assert!(coarser.get("external_transfers").is_none());
    assert_eq!(coarser["buffers"][0], *b);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn each_decoded_output_has_its_own_signed_comparison_and_shared_frame() {
    use serde_json::json;
    let dir = scratch("layer-words");
    let src = fs::read_to_string(repo().join("tests/lean/verification/layer.hl")).unwrap();
    let m = package(&dir, &src, true);
    let row = &m["buffers"][0];
    let store = &row["store"];
    assert_eq!(row["loads"], 16);
    assert_eq!(row["reads"].as_array().unwrap().len(), 6);
    assert_eq!(store["port"], 2);
    assert_eq!(store["distinct"], "proved");
    assert_eq!(row["execution"]["status"], "proved");
    assert_eq!(
        store["words"],
        json!([
            {"slot":0,"index":2,"readback_count":1},
            {"slot":1,"index":0,"readback_count":1}
        ])
    );
    let transfer = &m["external_transfers"][0];
    assert_eq!(transfer["function"], row["function"]);
    assert_eq!(transfer["written"]["theorem"], store["theorem"]);
    assert_eq!(
        transfer["little_endian"]["theorem"],
        store["little_endian"]["theorem"]
    );
    assert_eq!(transfer["scope"], "written_components");
    assert_eq!(transfer["origin"], "buffer");
    assert!(transfer.get("ordinal").is_none());
    assert_eq!(
        transfer["theorem"],
        format!("transfer_buffer_{}", row["function"])
    );
    assert_eq!(transfer["complete"], true);
    assert_eq!(transfer["unresolved_slots"], json!([]));
    assert_eq!(
        transfer["components"],
        json!([
            {"slot":0,"index":2,"error":[-768,762]},
            {"slot":1,"index":0,"error":[-1792,1778]}
        ])
    );
    assert!(transfer.get("source_error").is_none());
    assert_eq!(
        transfer["device"]["requires"],
        json!([
            "each_declared_array_base_plus_8_times_length_le_2_pow_64",
            "signed_error_per_observed_word"
        ])
    );
    assert_eq!(
        transfer["output_frame"]["requires"],
        json!([
            "layout",
            "private_output",
            "separate_input_allocations",
            "writes_only_output_words"
        ])
    );
    assert_eq!(transfer["failure"], "no_value_guarantee");
    check(&dir);

    // Swapping the two labels would give one component the narrower
    // interval. A proof of the sum cannot justify that change.
    if let Some(lake) = lake() {
        let pkg = dir.join("pkg");
        let proof = fs::read_to_string(pkg.join("Proofs.lean")).unwrap();
        // Keep the projected words and all source operations. A
        // shorter declared range cannot supply the second iteration.
        let short = proof.replacen("(.range 0 2 false", "(.range 0 1 false", 1);
        assert_ne!(proof, short);
        fs::write(pkg.join("Short.lean"), short).unwrap();
        let mismatch = std::process::Command::new(&lake)
            .args(["env", "lean", "Short.lean"])
            .current_dir(&pkg)
            .output()
            .unwrap();
        let diagnostic = String::from_utf8_lossy(&mismatch.stdout);
        assert!(
            !mismatch.status.success() && diagnostic.contains("Type mismatch"),
            "{diagnostic}"
        );
        let wrong = proof.replacen("(-1792), (1778)", "(-768), (762)", 1);
        assert_ne!(proof, wrong);
        fs::write(pkg.join("Narrower.lean"), wrong).unwrap();
        let result = std::process::Command::new(lake)
            .args(["env", "lean", "Narrower.lean"])
            .current_dir(&pkg)
            .output()
            .unwrap();
        assert!(!result.status.success(), "a narrower component replayed");
    }
    // Bounds and the exact written memory survive refutation of the
    // return contract. No transfer is attributed to that claim.
    let tight = package(&dir, &src.replace("<= 2540", "<= 2539"), false);
    assert_eq!(tight["not_emitted"][0]["verdict"], "violated");
    assert_eq!(tight["buffers"][0], *row);
    assert_eq!(tight["external_transfers"][0], *transfer);
    assert!(tight.get("term_proofs").is_none());
    for (statement, reason) in [
        ("out[2] = first;", "array_store"),
        ("out[3] = first;", "array_store"),
        ("out[0] = out[2] + first;", "array_store"),
        ("let stale = xs[0]; out[0] = first;", "array_readback"),
    ] {
        let bad = src.replace("out[0] = first;", statement);
        assert_ne!(bad, src);
        let m = package(&dir, &bad, false);
        assert_eq!(m["not_emitted"][0]["verdict"], "uncertified");
        assert_eq!(m["not_emitted"][0]["proof"]["unsupported"], json!([reason]));
        assert!(m.get("buffers").is_none());
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn signed_masks_keep_the_bias_and_nonadjacent_discarded_bits() {
    use serde_json::json;
    let dir = scratch("biased-dither");
    let src = fs::read_to_string(repo().join("tests/lean/verification/dither.hl")).unwrap();
    let result = package(&dir, &src, true);
    assert_eq!(result["term_proofs"], json!([0, 1]));
    let text = fs::read_to_string(dir.join("pkg/Proofs.lean")).unwrap();
    for name in ["highMask", "byOffset", "byMask"] {
        assert!(text.contains(&format!("HaleIR.Range.{name}")));
    }
    check(&dir);
    for (from, to) in [("-11", "-15"), ("<= 10", "<= 9"), (">= -3", ">= -2")] {
        let changed = src.replacen(from, to, 1);
        assert_ne!(changed, src);
        let wrong = package(&dir, &changed, false);
        assert_eq!(wrong["term_proofs"], json!([0]));
        assert_eq!(wrong["not_emitted"][0]["ordinal"], 1);
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn packed_rows_retain_signed_errors_after_repeated_writes() {
    use serde_json::json;
    let dir = scratch("rounded-scatter");
    let src = fs::read_to_string(repo().join("tests/lean/verification/rounded_layer.hl")).unwrap();
    let m = package(&dir, &src, true);
    assert_eq!(m["term_proofs"], json!([0, 1]));
    let row = &m["buffers"][0];
    assert_eq!(row["execution"]["status"], "proved");
    assert_eq!(row["loads"], 8);
    assert_eq!(row["execution"]["calls"]["status"], "proved");
    assert_eq!(
        row["execution"]["calls"]["theorem"],
        format!("buffer_calls_{}", row["function"])
    );
    let store = &row["store"];
    assert_eq!(store["distinct"], "proved");
    let bytes = &store["little_endian"];
    assert_eq!(
        bytes["frame"]["scope"],
        "all_iterations_outside_written_words"
    );
    let t = &m["external_transfers"][0];
    assert_eq!(t["function"], row["function"]);
    assert_eq!(t["complete"], true);
    assert_eq!(
        t["components"],
        json!([
            {"slot":0,"index":1,"error":[-2032,2048]},
            {"slot":1,"index":3,"error":[-4064,4096]},
        ])
    );
    assert_eq!(t["trajectory"]["execution"], row["execution"]["theorem"]);
    assert_eq!(
        t["trajectory"]["theorem"],
        format!("trajectory_{}", row["function"])
    );
    assert_eq!(t["trajectory"]["requires"], bytes["requires"]);
    assert_eq!(t["repeated"]["scope"], "source");
    assert_eq!(t["repeated"]["status"], "conditional");
    assert_eq!(
        t["repeated"]["requires"],
        json!([
            "each_declared_array_base_plus_8_times_length_le_2_pow_64",
            "layout",
            "private_output",
            "separate_input_allocations"
        ])
    );
    assert_eq!(
        t["repeated"]["requires"],
        bytes["repeated_inputs"]["requires"]
    );
    assert_eq!(t["failure"], "no_value_guarantee");
    check(&dir);

    // Read the low channel before writing the high one. This must
    // preserve both error bounds and their ordered transfer.
    let earlier = src
        .replace("output[1] = a;", "output[1] = a; let saved = output[1];")
        .replace("lo - output[1]", "lo - saved");
    assert_ne!(earlier, src);
    let before = package(&dir, &earlier, true);
    assert_eq!(before["term_proofs"], m["term_proofs"]);
    assert_eq!(before["buffers"], m["buffers"]);
    assert_eq!(before["external_transfers"], m["external_transfers"]);
    check(&dir);

    // The per-word proofs and the complete transition survive a
    // stronger aggregate claim even if a counterexample is not found.
    for (from, to, keep) in [(">= -6096", ">= -6095", 1), ("<= 6144", "<= 6143", 0)] {
        let bad = src.replacen(from, to, 1);
        assert_ne!(src, bad);
        let changed = package(&dir, &bad, false);
        assert_eq!(changed["term_proofs"], json!([keep]));
        assert_eq!(changed["buffers"][0], *row);
        assert_eq!(changed["external_transfers"][0], *t);
    }
    // The wrong filter invalidates both scalar endpoints. The
    // other decoded component still has a repeated execution proof.
    let swapped = src.replacen("0, 4, -8", "1, 4, -8", 1);
    assert_ne!(src, swapped);
    let wrong = package(&dir, &swapped, false);
    for ordinal in 0..2 {
        assert_eq!(wrong["not_emitted"][ordinal]["verdict"], "violated");
    }
    let partial = &wrong["external_transfers"][0];
    assert_eq!(partial["unresolved_slots"], json!([0]));
    assert_eq!(partial["components"], json!([t["components"][1]]));
    assert_eq!(partial["trajectory"], t["trajectory"]);
    for line in ["output[1] = b;", "output[5] = b;"] {
        let bad = src.replacen("output[3] = b;", line, 1);
        assert_ne!(src, bad);
        let changed = package(&dir, &bad, false);
        assert_eq!(
            changed["not_emitted"][0]["proof"]["unsupported"],
            json!(["array_store"])
        );
        assert!(changed.get("buffers").is_none());
        assert!(changed.get("external_transfers").is_none());
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn conflicting_component_references_leave_only_that_slot_open() {
    use serde_json::json;
    let dir = scratch("conflicting-observations");
    let src = fs::read_to_string(repo().join("tests/lean/verification/rounded_layer.hl")).unwrap();
    let with_reference = |name: &str| {
        src.replace(
            "return (lo - output[1])",
            &format!("return 0 * ({name} - output[1]) + (lo - output[1])"),
        )
    };
    let repeated = package(&dir, &with_reference("lo"), true);
    let complete = &repeated["external_transfers"][0];
    assert_eq!(complete["complete"], true);
    assert_eq!(
        complete["components"],
        json!([
            {"slot":0,"index":1,"error":[-2032,2048]},
            {"slot":1,"index":3,"error":[-4064,4096]},
        ])
    );
    let pkg = dir.join("pkg");
    let proof = fs::read_to_string(pkg.join("Proofs.lean")).unwrap();
    let observations = proof
        .lines()
        .find(|l| l.starts_with("def observations_0 "))
        .unwrap();

    // Both pointwise errors for the first slot have arithmetic proofs,
    // but the new first occurrence compares the assigned word to itself.
    let m = package(&dir, &with_reference("a"), true);
    assert_eq!(m["term_proofs"], json!([0, 1]));
    assert_eq!(m["buffers"][0]["execution"]["status"], "proved");
    let partial = &m["external_transfers"][0];
    assert_eq!(partial["complete"], false);
    assert_eq!(partial["unresolved_slots"], json!([0]));
    assert_eq!(partial["components"], json!([complete["components"][1]]));
    assert!(partial["trajectory"]["theorem"].is_string());
    check(&dir);
    if let Some(lake) = lake() {
        // The store values are unchanged. Replay the original references
        // against the new return expression, independently of all bounds.
        let stale = observations.replacen("observations_0", "stale", 1);
        fs::write(pkg.join("Conflict.lean"), format!(
            "import Proofs\n{stale}\nexample : ∀ r ∈ stale, r.Declared :=\n  List.forall_mem_cons.mpr ⟨⟨rfl, rfl⟩, List.forall_mem_cons.mpr ⟨⟨rfl, rfl⟩, List.forall_mem_nil _⟩⟩\n"
        )).unwrap();
        let result = std::process::Command::new(lake)
            .args(["env", "lean", "Conflict.lean"])
            .current_dir(&pkg)
            .output()
            .unwrap();
        let error = String::from_utf8_lossy(&result.stdout);
        assert!(!result.status.success() && error.contains("rfl"), "{error}");
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn only_explicit_component_differences_receive_external_contracts() {
    use serde_json::json;
    let dir = scratch("strided-output");
    let src = fs::read_to_string(repo().join("tests/lean/verification/spread.hl")).unwrap();
    let m = package(&dir, &src, true);
    let t = &m["external_transfers"][0];
    assert_eq!(m["buffers"][0]["execution"]["status"], "proved");
    assert_eq!(t["complete"], false);
    assert_eq!(t["unresolved_slots"], json!([0, 2]));
    assert_eq!(t["components"], json!([{"slot":1,"index":3,"error":[0,3]}]));
    check(&dir);
    if let Some(lake) = lake() {
        let pkg = dir.join("pkg");
        let proof = fs::read_to_string(pkg.join("Proofs.lean")).unwrap();
        let wrong = proof.replacen("observations_0 false :=", "observations_0 true :=", 1);
        assert_ne!(proof, wrong);
        fs::write(dir.join("Complete.lean"), wrong).unwrap();
        let result = std::process::Command::new(lake)
            .args(["env", "lean", "../Complete.lean"])
            .current_dir(&pkg)
            .output()
            .unwrap();
        assert!(!result.status.success(), "false coverage replayed");
    }
    if lake().is_some() {
        // Only edit MANIFEST.json. The imports, theorem names, direct
        // dependencies and file digests are identical in every run.
        let path = dir.join("pkg/MANIFEST.json");
        let original = fs::read(&path).unwrap();
        let audit = |out: &str| {
            run(
                &[
                    "ingest-lean",
                    "--fold-imports",
                    "--package",
                    "pkg",
                    "-o",
                    out,
                ],
                &dir,
            )
        };
        let (code, out, err) = audit("good");
        assert_eq!(code, 0, "{out} {err}");
        let coverage: serde_json::Value =
            serde_json::from_slice(&fs::read(dir.join("good/coverage.json")).unwrap()).unwrap();
        assert_eq!(coverage["package"]["external_transfers"][0], *t);
        let mut port = m.clone();
        port["buffers"][0]["store"]["port"] = json!(1);
        let mut shape = m.clone();
        shape["buffers"][0]["widths"][0] = json!(7);
        let mut reads = m.clone();
        reads["buffers"][0]["reads"] = json!([[0, 0]]);
        let mut counts = m.clone();
        counts["buffers"][0]["store"]["words"][0]["readback_count"] = json!(99);
        let mut full = m.clone();
        let claimed = &mut full["external_transfers"][0];
        claimed["components"] = json!([
            {"slot":0,"index":1,"error":[0,0]}, t["components"][0],
            {"slot":2,"index":5,"error":[0,0]}
        ]);
        claimed["complete"] = json!(true);
        claimed["unresolved_slots"] = json!([]);
        let mut tight = m.clone();
        tight["external_transfers"][0]["components"][0]["error"] = json!([0, 2]);
        let mut offset = m.clone();
        offset["external_transfers"][0]["components"][0]["index"] = json!(4);
        offset["buffers"][0]["store"]["words"][1]["index"] = json!(4);
        let mut moved = m.clone();
        moved["external_transfers"][0]["components"][0] = json!({"slot":0,"index":1,"error":[0,3]});
        moved["external_transfers"][0]["unresolved_slots"] = json!([1, 2]);
        for (name, draft) in [
            ("port", port),
            ("width", shape),
            ("reads", reads),
            ("counts", counts),
            ("full", full),
            ("tight", tight),
            ("offset", offset),
            ("moved", moved),
        ] {
            fs::write(&path, serde_json::to_vec(&draft).unwrap()).unwrap();
            let (code, out, err) = audit(name);
            assert_ne!(code, 0, "{name} {out} {err}");
            assert!(
                err.contains("confirm component coverage"),
                "{name} {out} {err}"
            );
            assert!(!dir.join(name).join("coverage.json").exists());
        }
        for (name, pointer, forged) in [
            (
                "status",
                "/external_transfers/0/trajectory/status",
                json!("proved"),
            ),
            (
                "frame",
                "/external_transfers/0/output_frame/requires",
                json!([]),
            ),
            (
                "layout",
                "/buffers/0/store/preservation/requires",
                json!([]),
            ),
            ("borrow", "/buffers/0/ownership", json!("proved")),
        ] {
            let mut changed = m.clone();
            *changed.pointer_mut(pointer).unwrap() = forged;
            fs::write(&path, serde_json::to_vec(&changed).unwrap()).unwrap();
            let (code, out, err) = audit(name);
            assert!(
                code != 0 && err.contains("invalid buffer contract"),
                "{out} {err}"
            );
            assert!(!dir.join(name).join("coverage.json").exists());
        }
        fs::write(path, original).unwrap();
    }
    // An unbounded second difference can refute the scalar claim.
    // It has no signed comparison certificate of its own. Keep the
    // proved middle component and report both other slots as open.
    let wide = src.replace("+ dst[1] + dst[5]", "+ (bits - dst[1]) + dst[5]");
    let failed = package(&dir, &wide, false);
    assert_eq!(failed["not_emitted"][0]["verdict"], "violated");
    assert_eq!(failed["external_transfers"][0], *t);

    // No independent projection beyond its budget. A long prefix
    // of harmless local bindings leaves the existing value proof.
    let prefix = (0..129)
        .map(|k| format!("let u{k} = {k}; "))
        .collect::<String>();
    let long = src.replace("let source =", &format!("{prefix} let source ="));
    let limited = package(&dir, &long, true);
    assert_eq!(limited["buffers"][0]["execution"]["status"], "open");
    assert!(limited["buffers"][0]["execution"]["reason"]
        .as_str()
        .unwrap()
        .contains("128-operation limit"));
    // Only the joint root depends on a successful ordered trace.
    let mut abstract_only = t.clone();
    let trajectory = abstract_only
        .as_object_mut()
        .unwrap()
        .remove("trajectory")
        .unwrap();
    assert_eq!(
        trajectory["execution"],
        m["buffers"][0]["execution"]["theorem"]
    );
    assert_eq!(limited["external_transfers"][0], abstract_only);

    let unrelated = src.replace("(source - dst[3]) + ", "");
    let proved = package(&dir, &unrelated, true);
    assert_eq!(proved["term_proofs"], json!([0]));
    assert!(proved.get("external_transfers").is_none());
    assert_eq!(
        proved["buffers"][0]["store"]["words"][1]["readback_count"],
        0
    );

    // The saved word survives both subsequent stores.
    let mixed = src
        .replace(
            "for i in 0..3 {\n        dst[2 * i + 1] = base + i;\n    }",
            "dst[1] = base; let first = dst[1]; dst[3] = base + 1; dst[5] = base + 2;",
        )
        .replace("+ dst[1] + dst[5]", "+ first + dst[5]");
    let still = package(&dir, &mixed, true);
    assert_eq!(still["term_proofs"], json!([0]));
    assert_eq!(still["buffers"][0]["execution"]["status"], "proved");
    assert_eq!(still["external_transfers"][0], *t);
    check(&dir);

    // Even when earlier stores exist, a data-dependent loop cannot
    // silently project another by evaluating its body once.
    let repeat = format!(
        "fn fill(dst: [Int; 6]) -> Int {{ dst[0] = 1; return 0; }}\n{}",
        src.replace(
            "return (source",
            "let mut n = 0; for j in 0..bits { n += fill(dst); } return (source"
        )
    );
    let open = package(&dir, &repeat, false);
    assert_eq!(
        open["not_emitted"][0]["proof"]["unsupported"],
        json!(["repeated_array_store"])
    );
    assert!(open.get("buffers").is_none());
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn an_equal_shape_does_not_relabel_a_transfer() {
    if lake().is_none() {
        return;
    }
    let dir = scratch("transfer-siblings");
    let src=fs::read_to_string(repo().join("tests/lean/verification/drift.hl")).unwrap()
        .replace("group channels = { drift };",
            "fn twin(samples: [Int; 3]) -> Int { return full(samples) - retained(samples); }\ngroup channels = { drift, twin };");
    let mut m = package(&dir, &src, true);
    let audit = |out: &str| {
        run(
            &[
                "ingest-lean",
                "--fold-imports",
                "--package",
                "pkg",
                "-o",
                out,
            ],
            &dir,
        )
    };
    let (code, out, err) = audit("valid");
    assert_eq!(code, 0, "{out} {err}");
    assert_eq!(m["external_transfers"].as_array().unwrap().len(), 2);
    assert_ne!(
        m["external_transfers"][0]["function"],
        m["external_transfers"][1]["function"]
    );
    m["external_transfers"][0]["function"] = m["external_transfers"][1]["function"].clone();
    fs::write(
        dir.join("pkg/MANIFEST.json"),
        serde_json::to_vec(&m).unwrap(),
    )
    .unwrap();
    let (code, out, err) = audit("changed");
    assert!(
        code != 0 && err.contains("transfer function mismatch"),
        "{out} {err}"
    );
    assert!(!dir.join("changed/coverage.json").exists());
    fs::remove_dir_all(dir).unwrap();
}
