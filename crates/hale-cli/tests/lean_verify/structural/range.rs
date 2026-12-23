use super::{check, fs, lake, repo, run, scratch, Command, Path};

fn retains_conditional_output(dir: &Path, src: &str) {
    fs::write(dir.join("main.hl"), src).unwrap();
    let (code, out, err) = run(
        &["verify", "main.hl", "--lean", "pkg", "--lean-derive"],
        dir,
    );
    assert_eq!(code, 0, "{out} {err}");
    let m: serde_json::Value =
        serde_json::from_slice(&fs::read(dir.join("pkg/MANIFEST.json")).unwrap()).unwrap();
    assert_eq!(m["term_proofs"], serde_json::json!([0]));
    let row = &m["sequence_bounds"][0];
    assert_eq!(row["theorem"], "c_0_capacity_arg2");
    assert_eq!(row["byte_output"]["conditional"], true);
    assert!(row.get("word_fit").is_none());
    let proof = fs::read_to_string(dir.join("pkg/Proofs.lean")).unwrap();
    assert!(proof.contains("theorem c_0_capacity_arg2_buffer :"));
    assert!(!proof.contains("theorem c_0_capacity_arg2_bytes :"));
}

#[test]
fn an_error_test_applies_only_to_the_checked_call_on_that_path() {
    let dir = scratch("guarded-readings");
    let src =
        fs::read_to_string(repo().join("tests/lean/verification/sensor_readings.hl")).unwrap();
    let proof = check(&dir, &src);
    let (code, out, err) = run(&["run", "main.hl"], &dir);
    assert_eq!(code, 0, "{out} {err}");
    assert!(proof.contains("theorem c_0_capacity_arg2_bytes :"));

    // The inner test concerns saturation. Its branch fact cannot
    // discharge an outer check on the result of the classifier.
    if let Some(lake) = lake() {
        let changed = proof.replace("Ne.symm _gate0", "Ne.symm _gate1");
        assert_ne!(proof, changed);
        fs::write(dir.join("Changed.lean"), changed).unwrap();
        let out = Command::new(lake)
            .args(["env", "lean", "../Changed.lean"])
            .current_dir(dir.join("pkg"))
            .output()
            .unwrap();
        let log = String::from_utf8_lossy(&out.stdout);
        assert!(!out.status.success() && log.contains("mismatch"), "{log}");
    }

    // Mutate both programs together. A shared error still permits the
    // equality and budget proofs, even with a concrete 4097 in the output.
    let wrong = src
        .replace("4097 != bucket", "4098 != bucket")
        .replace("== -2,", "== 4097,");
    retains_conditional_output(&dir, &wrong);
    let (code, out, err) = run(&["run", "main.hl"], &dir);
    assert_eq!(code, 0, "{out} {err}");
    for (before, after) in [
        ("4097 != bucket(x, bias)", "4097 != bucket(x, bias + 1)"),
        ("4097 !=", "4097 =="),
        ("127 &", "511 &"),
        (
            "127 & (x - bias)",
            "if x == 17 { 4096 } else { 127 & (x - bias) }",
        ),
    ] {
        let wrong = src.replace(before, after);
        assert_ne!(src, wrong);
        retains_conditional_output(&dir, &wrong);
    }

    // The actual overlap reader must check the distance it emits.
    let history = fs::read_to_string(repo().join("tests/lean/verification/history.hl")).unwrap();
    let offset = history.replace("if load(h, d) == 256", "if load(h, d + 1) == 256");
    assert_ne!(offset, history);
    retains_conditional_output(&dir, &offset);
    fs::remove_dir_all(dir).unwrap();
}
