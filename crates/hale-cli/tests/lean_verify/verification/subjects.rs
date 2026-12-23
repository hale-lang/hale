use super::{fs, lake, manifest, repo, run, scratch};

#[test]
fn a_selected_method_has_distinct_result_state_and_effect_observations() {
    let dir = scratch("method-claims");
    let original = fs::read_to_string(repo().join("tests/lean/verification/methods.hl")).unwrap();
    let verify = |src: &str, ok: bool| {
        fs::write(dir.join("main.hl"), src).unwrap();
        let (code, out, err) = run(
            &["verify", "main.hl", "--lean", "pkg", "--lean-derive"],
            &dir,
        );
        assert_eq!(code == 0, ok, "{out} {err}");
        manifest(&dir)
    };
    let m = verify(&original, true);
    assert_eq!(m["term_proofs"], serde_json::json!([0, 1, 2, 3]));
    if lake().is_some() {
        let (code, out, err) = run(
            &["verify", "main.hl", "--lean-derive", "--check-lean", "pkg"],
            &dir,
        );
        assert_eq!(code, 0, "{out} {err}");
    }
    for (from, to, failures) in [
        ("return prior;", "return self.balance;", vec![0, 2]),
        ("self.balance + n", "self.balance - n", vec![1]),
        ("return prior;", "self.other = n; return prior;", vec![3]),
    ] {
        let m = verify(&original.replace(from, to), false);
        let got = m["not_emitted"].as_array().unwrap();
        assert!(got.iter().all(|r| r["verdict"] == "violated"), "{m}");
        assert_eq!(
            got.iter()
                .map(|r| r["ordinal"].as_u64().unwrap())
                .collect::<Vec<_>>(),
            failures,
            "{m}"
        );
        let remaining: Vec<_> = (0..4).filter(|i| !failures.contains(i)).collect();
        assert_eq!(m["term_proofs"], serde_json::json!(remaining), "{m}");
    }
    let m = verify(&original.replace("Ledger::apply", "Ledger::log"), false);
    let open = m["not_emitted"].as_array().unwrap();
    assert_eq!(open.len(), 5, "{m}");
    assert!(
        open.iter()
            .filter(|r| r["verdict"] == "uncertified")
            .count()
            == 4,
        "{m}"
    );
    assert!(
        open.iter()
            .any(|r| r["ordinal"] == 4 && r["verdict"] == "violated"),
        "{m}"
    );
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn through_a_middle_child_the_reply_and_writes_have_separate_observations() {
    let dir = scratch("observed-call");
    let source = fs::read_to_string(repo().join("tests/lean/verification/station.hl")).unwrap();
    let verify = |src: &str, success| {
        fs::write(dir.join("main.hl"), src).unwrap();
        let (code, out, err) = run(
            &["verify", "main.hl", "--lean", "pkg", "--lean-derive"],
            &dir,
        );
        assert_eq!(code == 0, success, "{out} {err}");
        manifest(&dir)
    };
    let m = verify(&source, true);
    let methods = &m["method_projections"];
    assert!(m["idempotency"].is_null());
    assert_eq!(m["inferred_repetition"][0]["method"], "Cell::exchange");
    assert_eq!(m["inferred_repetition"][0]["status"], "refuted");
    assert!(methods[2]["retry"].is_null());
    for caller in [&methods[1], &methods[2]] {
        assert_eq!(caller["direct_repetition"]["status"], "refuted");
        assert_eq!(
            caller["direct_repetition"]["theorem"],
            format!("retry_witness_{}", caller["function"])
        );
    }
    assert_eq!(methods[1]["offset"], 1);
    assert_eq!(
        methods[2]["fields"],
        serde_json::json!(["multiplier", "slot.saved", "slot.tag", "bias"])
    );
    assert_eq!(
        methods[2]["arguments"],
        serde_json::json!(["input.amount", "input.offset"])
    );
    assert_eq!(methods[2]["reply_fields"], serde_json::json!(["old_value"]));
    let pkg = dir.join("pkg");
    let original = fs::read_to_string(pkg.join("Proofs.lean")).unwrap();
    let id = methods[2]["function"].as_u64().unwrap();
    let result = original
        .lines()
        .find(|s| s.starts_with("theorem c_1 :"))
        .unwrap();
    assert!(result.contains(&format!("Functional.invoke_{id} ")));
    assert!(result.contains(&format!("method_behavior_{id}.1")));
    assert!(result.contains("∃"));
    let inner = methods[1]["function"].as_u64().unwrap();
    assert!(original.contains(&format!("def capture_{inner} ")));
    assert!(original.contains(&format!("def request_{inner} ")));
    assert!(original.contains(&format!("def resume_{inner} ")));
    if let Some(lake) = lake() {
        let (code, out, err) = run(
            &["verify", "main.hl", "--lean-derive", "--check-lean", "pkg"],
            &dir,
        );
        assert_eq!(code, 0, "{out} {err}");
        // Keep the body projection intact but change the field observed
        // by the claim. A valid proof must depend on its actual post-state.
        let wrong = result.replacen("x10 =", "x9 =", 1);
        assert_ne!(wrong, result, "{result}");
        fs::write(pkg.join("Stale.lean"), original.replace(result, &wrong)).unwrap();
        let check = std::process::Command::new(&lake)
            .args(["env", "lean", "Stale.lean"])
            .current_dir(&pkg)
            .output()
            .unwrap();
        assert!(
            !check.status.success(),
            "an arbitrary field replaced the reply"
        );
        // Misroute the callee's result to the first input slot. The
        // same final observation still has to follow from the actual call.
        let broken = original.replacen(
            "let resumed := HaleIR.write ⟨⟨4, by decide⟩, .lit v⟩ saved",
            "let resumed := HaleIR.write ⟨⟨0, by decide⟩, .lit v⟩ saved",
            1,
        );
        assert_ne!(broken, original);
        fs::write(pkg.join("LostReply.lean"), broken).unwrap();
        let check = std::process::Command::new(lake)
            .args(["env", "lean", "LostReply.lean"])
            .current_dir(&pkg)
            .output()
            .unwrap();
        assert!(!check.status.success(), "a misrouted reply was accepted");
        let mut changed = m.clone();
        changed["method_projections"][2]["callee"] = methods[0]["function"].clone();
        fs::write(
            pkg.join("MANIFEST.json"),
            serde_json::to_vec(&changed).unwrap(),
        )
        .unwrap();
        let (code, out, err) = run(
            &[
                "ingest-lean",
                "--fold-imports",
                "--package",
                "pkg",
                "-o",
                "changed",
            ],
            &dir,
        );
        assert_eq!(code, 1, "{out} {err}");
        assert!(err.contains("direct callee mismatch"), "{err}");
    }
    for (from, to, missing) in [
        ("res - input.offset", "res + input.offset", 1),
        ("self.saved = z;", "self.saved = z + 1;", 2),
        ("self.tag + 1", "self.tag + 2", 3),
    ] {
        let m = verify(&source.replace(from, to), false);
        let kept: Vec<_> = (0..5).filter(|&i| i != missing).collect();
        assert_eq!(m["term_proofs"], serde_json::json!(kept), "{m}");
        assert_eq!(m["not_emitted"][0]["verdict"], "violated");
    }
    let m = verify(&source.replace("result.old_value", "result.other"), false);
    assert_eq!(m["not_emitted"][0]["verdict"], "invalid");
    let m = verify(
        &source.replace("let res =", "println(input.amount); let res ="),
        false,
    );
    assert_eq!(m["term_proofs"], serde_json::json!([0]));
    assert!(m["not_emitted"]
        .as_array()
        .unwrap()
        .iter()
        .all(|r| r["verdict"] == "uncertified"));
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_transitive_alias_cannot_replace_a_method_or_exclusion() {
    let dir = scratch("method-transitive");
    for seed in ["entry", "bridge", "leaf"] {
        fs::create_dir(dir.join(seed)).unwrap();
    }
    let source = fs::read_to_string(repo().join("tests/lean/verification/methods.hl")).unwrap();
    let (decls, _) = source.split_once("group handlers").unwrap();
    let base = decls.replace("return prior;", "return n;");
    let groups = "group writers = { Ledger::apply };\n\
        group both = { Ledger::apply, previous };\n\
        group rest = both except { Ledger::apply };\n\
        claims { bad: require refines(all writers, previous);\n\
        kept: require refines(all rest, previous); }\nfn main() { }\n";
    let leaf = "fn apply(total: Int, rest: Int, n: Int) -> Int { return total; }\n";
    let entry = dir.join("entry/main.hl");
    let run_case = |imports: &str, body: &str| {
        fs::write(&entry, format!("{imports}{base}{body}")).unwrap();
        run(
            &["verify", "entry/main.hl", "--lean", "pkg", "--lean-derive"],
            &dir,
        )
    };
    fs::write(
        dir.join("bridge/lib.hl"),
        "import \"../leaf\" as Ledger;\nfn helper() { }\n",
    )
    .unwrap();
    for (imports, name) in [
        ("", "apply"),
        ("import \"../bridge\" as via;\n", "different"),
        ("import \"../bridge\" as via;\n", "apply"),
    ] {
        fs::write(dir.join("leaf/lib.hl"), leaf.replace("apply", name)).unwrap();
        let (code, out, err) = run_case(imports, groups);
        assert_eq!(code, 1, "{out} {err}");
        let m = manifest(&dir);
        assert_eq!(m["not_emitted"][0]["verdict"], "violated", "{m}");
        assert_eq!(m["not_emitted"][0]["ordinal"], 0);
        assert_eq!(m["term_proofs"], serde_json::json!([1]), "{m}");
    }
    let (code, out, err) = run_case(
        "import \"../leaf\" as direct;\n",
        &groups.replace("Ledger::apply", "direct::apply"),
    );
    assert_eq!(code, 0, "{out} {err}");
    assert_eq!(manifest(&dir)["term_proofs"], serde_json::json!([0, 1]));

    let book = decls
        .split_once("fn previous")
        .unwrap()
        .0
        .replace("Ledger", "Book");
    fs::write(dir.join("leaf/lib.hl"), book).unwrap();
    let via = "import \"../bridge\" as via;\n";
    let undeclared = groups.replace("Ledger::apply", "Ledger::Book::apply");
    for imports in ["", via] {
        let (code, out, err) = run_case(imports, &undeclared);
        assert_ne!(code, 0, "{out} {err}");
        assert!(err.contains("Ledger::Book::apply"), "{out} {err}");
    }
    // An invalid exclusion cannot hide a declared member either.
    let direct = groups.replace("Ledger::apply", "direct::Book::apply");
    let imports = format!("{via}import \"../leaf\" as direct;\n");
    let except = direct.replace(
        "except { direct::Book::apply",
        "except { Ledger::Book::apply",
    );
    let (code, out, err) = run_case(&imports, &except);
    assert_ne!(code, 0, "{out} {err}");
    assert!(err.contains("Ledger::Book::apply"), "{out} {err}");
    let (code, out, err) = run_case(&imports, &direct);
    assert_eq!(code, 0, "{out} {err}");
    assert_eq!(manifest(&dir)["term_proofs"], serde_json::json!([0, 1]));

    // Move the same declarations to an imported seed. Both the
    // mangled and unmangled paths must respect the declaring scope.
    fs::create_dir(dir.join("host")).unwrap();
    fs::write(
        dir.join("host/main.hl"),
        "import \"../entry\" as app;\nfn main() { }\n",
    )
    .unwrap();
    for (body, valid) in [(&undeclared, false), (&except, false), (&direct, true)] {
        let body = body.split_once("fn main()").unwrap().0;
        fs::write(&entry, format!("{imports}{base}{body}")).unwrap();
        let (code, out, err) = run(
            &["verify", "host/main.hl", "--lean", "pkg", "--lean-derive"],
            &dir,
        );
        assert_eq!(code == 0, valid, "{out} {err}");
        if valid {
            assert_eq!(manifest(&dir)["term_proofs"], serde_json::json!([0, 1]));
        } else {
            assert!(err.contains("Ledger::Book::apply"), "{out} {err}");
        }
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn method_paths_follow_the_named_seed_even_with_a_conflicting_importer() {
    let dir = scratch("method-seed");
    let file = dir.join("lib/ledger.hl");
    fs::create_dir(dir.join("lib")).unwrap();
    fs::create_dir(dir.join("host")).unwrap();
    let original = fs::read_to_string(repo().join("tests/lean/verification/methods.hl")).unwrap();
    let (lib, _) = original.split_once("fn main()").unwrap();
    let host="import \"../lib\" as shop;\n\
        locus Ledger { params { balance: Int = 0; other: Int = 3; } fn apply(n: Int) -> Int { return n; } }\n\
        fn defined(x: Int, y: Int, z: Int) -> Int {return x;}\n\
        group endpoints = { shop::Ledger::apply };\n\
        claims { agrees: require refines(all endpoints, defined); }\n\
        fn main() { }\n";
    fs::write(&file, lib).unwrap();
    let entry = dir.join("host/main.hl");
    fs::write(&entry, host).unwrap();
    let verify = || run(&["verify", "host/main.hl", "--lean", "pkg"], &dir);
    let (code, out, err) = verify();
    assert_eq!(code, 0, "{out} {err}");
    assert_eq!(manifest(&dir)["theorems"].as_array().unwrap().len(), 6);
    fs::write(&entry, host.replace("locus Ledger", "locus Missing")).unwrap();
    fs::write(
        &file,
        lib.replace("Ledger::apply", "Ledger::apply, Missing::apply"),
    )
    .unwrap();
    let (code, _, err) = verify();
    assert_ne!(code, 0);
    assert!(
        err.contains("Missing::apply") && !err.contains("__unbound"),
        "{err}"
    );
    assert_eq!(manifest(&dir)["not_emitted"].as_array().unwrap().len(), 5);
    fs::remove_dir_all(dir).unwrap();
}
