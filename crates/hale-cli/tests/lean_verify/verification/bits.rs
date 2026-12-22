use super::{fs, lake, manifest, repo, run, scratch};

#[test]
fn linked_bit_contracts_keep_positional_inputs_and_extra_binders() {
    let dir = scratch("positional-bits");
    let src = r#"fn identity(x: Int) -> Int { return x; }
group ids = { identity };
claims {
    masked: require ensures(all ids, result == (x ^ 0));
    extra: require ensures(all ids, forall(k, result == (x | (k & 0))));
}
fn main() { }
"#;
    fs::write(dir.join("main.hl"), src).unwrap();
    let (code, out, err) = run(
        &["build", "main.hl", "--target", "wasm32", "-o", "app.wasm"],
        &dir,
    );
    assert_eq!(code, 0, "{out} {err}");
    let mut args = vec![
        "verify",
        "main.hl",
        "--target",
        "wasm32",
        "--lean-artifact",
        "app.wasm",
        "--lean",
        "pkg",
        "--lean-derive",
    ];
    if lake().is_some() {
        args.extend(["--check-lean", "pkg"]);
    }
    let (code, out, err) = run(&args, &dir);
    assert_eq!(code, 0, "{out} {err}");
    let pkg = dir.join("pkg");
    let source = fs::read_to_string(pkg.join("Proofs.lean")).unwrap();
    let linked = fs::read_to_string(pkg.join("Artifact.lean")).unwrap();
    for (i, params) in ["x0", "x0 x1"].iter().enumerate() {
        let law = source
            .lines()
            .find(|s| s.starts_with(&format!("theorem c_{i} :")))
            .unwrap();
        assert!(
            law.contains(&format!("∀ {params} : BitVec 64")) && law.contains("HaleIR.Bits.checked"),
            "{law}"
        );
        assert!(
            linked.contains(&format!("theorem c_{i}_bytes"))
                && linked.contains(&format!("c_{i} {params}"))
        );
    }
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
