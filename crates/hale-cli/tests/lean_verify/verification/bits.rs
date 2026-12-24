use super::{fs, lake, manifest, repo, run, scratch};

#[test]
fn linked_bit_contracts_keep_positional_inputs_and_extra_binders() {
    let dir = scratch("positional-bits");
    let src =
        fs::read_to_string(repo().join("tests/lean/verification/positional_bits.hl")).unwrap();
    fs::write(dir.join("main.hl"), src).unwrap();
    let mut args = vec![
        "verify",
        "main.hl",
        "--target",
        "wasm32",
        "--lean",
        "pkg",
        "--lean-derive",
    ];
    let link = std::process::Command::new("wasm-ld")
        .arg("--version")
        .output()
        .is_ok();
    if link {
        let (code, out, err) = run(
            &["build", "main.hl", "--target", "wasm32", "-o", "app.wasm"],
            &dir,
        );
        assert_eq!(code, 0, "{out} {err}");
        args.extend(["--lean-artifact", "app.wasm"]);
    } else {
        eprintln!("wasm-ld unavailable, checking the source proofs only");
    }
    if lake().is_some() {
        args.extend(["--check-lean", "pkg"]);
    }
    let (code, out, err) = run(&args, &dir);
    assert_eq!(code, 0, "{out} {err}");
    let pkg = dir.join("pkg");
    let source = fs::read_to_string(pkg.join("Proofs.lean")).unwrap();
    let linked = link.then(|| fs::read_to_string(pkg.join("Artifact.lean")).unwrap());
    for (i, params) in ["x0", "x0 x1"].iter().enumerate() {
        let law = source
            .lines()
            .find(|s| s.starts_with(&format!("theorem c_{i} :")))
            .unwrap();
        assert!(
            law.contains(&format!("∀ {params} : BitVec 64")) && law.contains("HaleIR.Bits.checked"),
            "{law}"
        );
        if let Some(linked) = &linked {
            assert!(
                linked.contains(&format!("theorem c_{i}_bytes"))
                    && linked.contains(&format!("c_{i} {params}"))
            );
        }
    }
    fs::remove_dir_all(dir).unwrap();
}

fn check_window(dir: &std::path::Path, src: &str, pass: bool) -> serde_json::Value {
    fs::write(dir.join("main.hl"), src).unwrap();
    let mut args = vec!["verify", "main.hl", "--lean", "pkg", "--lean-derive"];
    if pass && lake().is_some() {
        args.extend(["--check-lean", "pkg"]);
    }
    let (code, out, err) = run(&args, dir);
    assert_eq!(code == 0, pass, "{out} {err}");
    manifest(dir)
}

#[test]
fn fixed_alphabet_checks_every_prefix_and_binds_the_consumed_length() {
    let dir = scratch("fixed-alphabet");
    let src = fs::read_to_string(repo().join("tests/lean/verification/fixed_codes.hl")).unwrap();
    let m = check_window(&dir, &src, true);
    assert_eq!(m["term_proofs"], serde_json::json!([0, 1, 2, 3]));
    let replay = fs::read_to_string(dir.join("pkg/Proofs.lean")).unwrap();
    // Count certificates on the actual law rows. A projected comparison
    // also uses its certificate to transport agreement to both executions.
    for (n, kind) in ["masked", "masked", "checked", "masked"].iter().enumerate() {
        let law = replay
            .lines()
            .find(|line| line.starts_with(&format!("theorem c_{n} :")))
            .unwrap();
        let certificate = format!("@HaleIR.Bits.{kind} ");
        assert_eq!(law.matches("@HaleIR.Bits.").count(), 1, "law {n}");
        assert!(law.contains(&certificate), "law {n} needs {kind}");
        if n < 3 {
            let routines = format!("HaleIR.Routines{n}");
            assert!(law.contains(&format!("HaleIR.SameWord {routines}.")));
            assert!(law.contains(&format!("HaleIR.Replaces {routines}.")));
            let (_, body) = replay
                .split_once(&format!("namespace {routines}\n"))
                .unwrap();
            let (body, _) = body.split_once(&format!("end {routines}\n")).unwrap();
            assert!(
                body.lines().any(|line| {
                    line.trim_start().starts_with("have agree :") && line.contains(&certificate)
                }),
                "execution {n} needs {kind}"
            );
        }
    }
    // A single reserved prefix, well away from the boundary samples.
    let bad = src.replacen("if p >= 396", "if p > 396", 1);
    let m = check_window(&dir, &bad, false);
    assert_eq!(m["term_proofs"], serde_json::json!([0, 2, 3]));
    let failed = &m["not_emitted"][0];
    assert_eq!(failed["verdict"], "violated");
    assert!(failed["reason"].as_str().unwrap().contains("[396]"));
    // All prefixes below 512 still agree. The high bits now matter:
    // default checking leaves the unmasked dependency uncertified, while
    // `--lean-derive` harvests the guard literal and refutes `[12345]`.
    let high = src.replace(
        "let p = x & 511;",
        "if x == 12345 { return 0; } let p = x & 511;",
    );
    fs::write(dir.join("main.hl"), &high).unwrap();
    let (code, out, err) = run(&["verify", "main.hl", "--lean", "pkg"], &dir);
    assert_ne!(code, 0, "{out} {err}");
    let m = manifest(&dir);
    assert_eq!(m["term_proofs"], serde_json::json!([0, 2, 3]));
    assert_eq!(m["not_emitted"][0]["verdict"], "uncertified");
    let m = check_window(&dir, &high, false);
    assert_eq!(m["term_proofs"], serde_json::json!([0, 2, 3]));
    assert_eq!(m["not_emitted"][0]["verdict"], "violated");
    assert!(m["not_emitted"][0]["reason"]
        .as_str()
        .unwrap()
        .contains("[12345]"));
    // Preserve every symbol but report the wrong number of bits for a length.
    let bad = src.replace("(7 << 9)", "(8 << 9)");
    let m = check_window(&dir, &bad, false);
    assert_eq!(m["term_proofs"], serde_json::json!([0, 1, 2]));
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn masked_arithmetic_keeps_ordered_guards_in_contracts_and_multi_input_comparisons() {
    let dir = scratch("masked-tariff");
    let src = fs::read_to_string(repo().join("tests/lean/verification/tariff.hl")).unwrap();
    let m = check_window(&dir, &src, true);
    assert_eq!(m["term_proofs"], serde_json::json!([0, 1]));
    let wider = src.replace("& 63", "& 2047");
    let m = check_window(&dir, &wider, false);
    assert_eq!(m["term_proofs"], serde_json::json!([1]));
    let proof = &m["not_emitted"][0]["proof"];
    assert_eq!(proof["kind"], "exhausted");
    let b = proof["budgets"]
        .as_array()
        .unwrap()
        .iter()
        .find(|b| b["name"] == "window_values")
        .unwrap();
    assert_eq!(b["configured"], 1024);
    assert_eq!(b["consumed"], 0);
    assert_eq!(b["requested"], 2048);
    let sparse = src
        .replace("let d = (a - b) & 63;", "let d = a & 5;")
        .replace("if d < 23", "if d == 2 { return 99; } if d < 23");
    let m = check_window(&dir, &sparse, false);
    assert_eq!(m["term_proofs"], serde_json::json!([1]));
    assert_eq!(m["not_emitted"][0]["verdict"], "uncertified");
    let bad = src.replace("return v - 8;", "if v == 17 { return 100; } return v - 8;");
    let m = check_window(&dir, &bad, false);
    assert_eq!(m["term_proofs"], serde_json::json!([0]));
    assert_eq!(m["not_emitted"][0]["verdict"], "violated");
    assert!(m["not_emitted"][0]["reason"]
        .as_str()
        .unwrap()
        .contains("[17]"));
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn logical_bit_routes_check_every_output_and_preserve_unrelated_claims() {
    let dir = scratch("bit-routes");
    let source = fs::read_to_string(repo().join("tests/lean/verification/lengths.hl")).unwrap();
    let verify = |src: &str, pass| {
        fs::write(dir.join("main.hl"), src).unwrap();
        let (code, out, err) = run(
            &["verify", "main.hl", "--lean", "pkg", "--lean-derive"],
            &dir,
        );
        assert_eq!(code == 0, pass, "{out} {err}");
        manifest(&dir)
    };
    let m = verify(&source, true);
    assert_eq!(m["term_proofs"], serde_json::json!([0, 1, 2, 3]));
    if let Some(lake) = lake() {
        let (code, out, err) = run(
            &["verify", "main.hl", "--lean-derive", "--check-lean", "pkg"],
            &dir,
        );
        assert_eq!(code, 0, "{out} {err}");
        let pkg = dir.join("pkg");
        let text = fs::read_to_string(pkg.join("Proofs.lean")).unwrap();
        let good = text
            .lines()
            .find(|s| s.starts_with("theorem c_0 :"))
            .unwrap();
        assert!(good.contains("HaleIR.Bits.checked"));
        let bad = good.replacen("⟨16, by decide⟩", "⟨15, by decide⟩", 1);
        assert_ne!(bad, good);
        fs::write(pkg.join("Stale.lean"), text.replace(good, &bad)).unwrap();
        let r = std::process::Command::new(lake)
            .args(["env", "lean", "Stale.lean"])
            .current_dir(&pkg)
            .output()
            .unwrap();
        assert!(
            !r.status.success(),
            "a changed shift received the original proof"
        );
    }
    for (before, after, failed, status) in [
        ("right & 255", "right & 127", vec![1], "violated"),
        ("b << 16", "b << 15", vec![0, 2], "violated"),
        ("len ^ 65535", "len ^ 65534", vec![0, 3], "violated"),
        ("w >> 24", "w >> 64", vec![1], "uncertified"),
        ("w >> 24", "w >> w", vec![1], "uncertified"),
    ] {
        let changed = source.replace(before, after);
        let m = verify(&changed, false);
        let expected: Vec<_> = (0..4).filter(|i| !failed.contains(i)).collect();
        assert_eq!(m["term_proofs"], serde_json::json!(expected), "{m}");
        let missing = m["not_emitted"].as_array().unwrap();
        assert_eq!(missing.len(), failed.len(), "{m}");
        for (n, row) in failed.iter().zip(missing) {
            assert_eq!(row["ordinal"], *n);
            assert_eq!(row["verdict"], status, "{row}");
        }
    }
    fs::remove_dir_all(dir).unwrap();
}
