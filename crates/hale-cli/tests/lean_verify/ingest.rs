//! Import declaration dumps, trusted Lake modules and emitted proof packages.
use super::{lake, repo, run, scratch};
use std::fs;

#[test]
fn declaration_import_keeps_holes_and_rejects_duplicates() {
    let dir = scratch("ingest-open");
    let row = r#"{"name":"T","module":"E","kind":"theorem","signature":"True","body_bytes":0,"sorry":false,"unsafe":false,"native_decide":false,"type_uses":["Missing"],"proof_uses":[]}"#;
    fs::write(dir.join("open.jsonl"), row).unwrap();
    let args = ["ingest-lean", "open.jsonl", "T", "-o", "seed"];
    let (code, out, err) = run(&args, &dir);
    assert_eq!(code, 0, "{out} {err}");
    let coverage: serde_json::Value =
        serde_json::from_slice(&fs::read(dir.join("seed/coverage.json")).unwrap()).unwrap();
    assert_eq!(coverage["closed_over_dump"], false);
    assert_eq!(coverage["holes"], serde_json::json!(["Missing", "T"]));
    let (code, out, err) = run(&["verify", "seed/main.hl"], &dir);
    assert_ne!(code, 0, "{out} {err}");
    assert!(err.contains("no_hole"), "{err}");
    assert_ne!(run(&args, &dir).0, 0);
    fs::write(dir.join("open.jsonl"), format!("{row}\n{row}")).unwrap();
    assert!(run(&args, &dir).2.contains("duplicate declaration"));
}

#[test]
fn declaration_ingestion_follows_a_proof_only_axiom() {
    let Some(lake) = lake() else {
        return;
    };
    let dir = scratch("ingest-module");
    fs::copy(
        repo().join("tests/lean/verification/mathematics.lean"),
        dir.join("Example.lean"),
    )
    .unwrap();
    fs::copy(
        repo().join("lean/HaleCore/lean-toolchain"),
        dir.join("lean-toolchain"),
    )
    .unwrap();
    fs::write(
        dir.join("lakefile.toml"),
        "name = \"importCheck\"\n[[lean_lib]]\nname = \"Example\"\n",
    )
    .unwrap();
    assert!(std::process::Command::new(lake)
        .args(["build", "Example"])
        .current_dir(&dir)
        .status()
        .unwrap()
        .success());
    let (code, out, err) = run(
        &[
            "ingest-lean",
            "--module",
            "Example",
            "Example.headline",
            "-o",
            "seed",
        ],
        &dir,
    );
    assert_eq!(code, 0, "{out} {err}");
    let (code, out, err) = run(
        &[
            "verify",
            "seed/main.hl",
            "--lean",
            "pkg",
            "--lean-derive",
            "--check-lean",
            "pkg",
        ],
        &dir,
    );
    assert_eq!(code, 0, "{out} {err}");
    let m: serde_json::Value =
        serde_json::from_slice(&fs::read(dir.join("pkg/MANIFEST.json")).unwrap()).unwrap();
    let theorems = m["theorems"].as_array().unwrap();
    for name in [
        "theories_are_sealed",
        "horizon_is_quarantined",
        "layer_0_no_upward",
        "no_hole",
        "no_sorry",
        "no_custom_axiom",
        "no_native_decide",
        "no_unsafe",
    ] {
        assert!(theorems.iter().any(|t| t["name"] == name), "{name}");
    }
    let (code, out, err) = run(
        &[
            "ingest-lean",
            "--fold-imports",
            "--module",
            "Example",
            "Example.unsound",
            "-o",
            "bad",
        ],
        &dir,
    );
    assert_eq!(code, 0, "{out} {err}");
    let coverage: serde_json::Value =
        serde_json::from_slice(&fs::read(dir.join("bad/coverage.json")).unwrap()).unwrap();
    let root = coverage["declarations"]
        .as_array()
        .unwrap()
        .iter()
        .find(|d| d["name"] == "Example.unsound")
        .unwrap();
    for edge in ["type_uses", "proof_uses"] {
        assert_eq!(
            root[edge]
                .as_array()
                .unwrap()
                .iter()
                .any(|v| v == "Example.onlyInProof"),
            edge == "proof_uses"
        );
    }
    let (code, out, err) = run(&["verify", "bad/main.hl"], &dir);
    assert_ne!(code, 0, "{out} {err}");
    assert!(err.contains("no_custom_axiom"), "{err}");

    let (code, out, err) = run(
        &[
            "ingest-lean",
            "--module",
            "Example",
            "Example.nativeTrial",
            "-o",
            "native",
        ],
        &dir,
    );
    assert_eq!(code, 0, "{out} {err}");
    let (code, out, err) = run(&["verify", "native/main.hl"], &dir);
    assert_ne!(code, 0, "{out} {err}");
    assert!(err.contains("no_native_decide"), "{err}");
    assert!(err.contains("no_custom_axiom"), "{err}");
}

#[test]
fn recurrence_package_keeps_missing_and_model_only_claims() {
    if lake().is_none() {
        return;
    }
    let dir = scratch("missing-claim");
    fs::copy(
        repo().join("tests/lean/verification/recurrence.hl"),
        dir.join("main.hl"),
    )
    .unwrap();
    let path = dir.join("main.hl");
    let text = fs::read_to_string(&path)
        .unwrap()
        .replace("count * rate, 0", "count * rate, 1");
    fs::write(path, text).unwrap();
    let (code, out, err) = run(
        &["verify", "main.hl", "--lean", "pkg", "--lean-derive"],
        &dir,
    );
    assert_ne!(code, 0, "{out} {err}");
    let ingest = |out| {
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
    let (code, out, err) = ingest("audit");
    assert_eq!(code, 0, "{out} {err}");
    let report: serde_json::Value =
        serde_json::from_slice(&fs::read(dir.join("audit/coverage.json")).unwrap()).unwrap();
    assert_eq!(report["proof_reconstructed"], false);
    let root_count = report["roots"].as_array().unwrap().len();
    assert!(root_count > 1);
    let seed = fs::read_to_string(dir.join("audit/main.hl")).unwrap();
    assert_eq!(seed.matches("tower.root_theory_").count(), root_count);
    let (code, out, err) = run(&["verify", "audit/main.hl"], &dir);
    assert_eq!(code, 0, "{out} {err}");
    let p = &report["package"];
    assert_eq!(p["open_ordinals"], serde_json::json!([0]));
    assert_eq!(p["model_only_ordinals"], serde_json::json!([1]));
    assert_eq!(p["linked_claims"], 0);
    assert_eq!(p["artifact_digest_checked"], false);
    fs::write(dir.join("pkg/Proofs.lean"), "-- changed").unwrap();
    let (code, out, err) = ingest("stale");
    assert_ne!(code, 0, "{out} {err}");
    assert!(err.contains("stale package file"), "{err}");
}

#[test]
fn folded_imports_keep_statement_flags_and_ignore_unreachable_declarations() {
    let dir = scratch("ingest-fold");
    let decl = |name, module, kind| {
        serde_json::json!({
            "name":name, "module":module, "kind":kind, "signature":"True", "body_present":true,
            "sorry":false, "unsafe":false, "native_decide":false,
            "type_uses":[], "proof_uses":[]
        })
    };
    let mut root = decl("Root", "Local", "theorem");
    root["type_uses"] = serde_json::json!(["A"]);
    root["proof_uses"] = serde_json::json!(["B"]);
    let mut a = decl("A", "Imported.First", "def");
    a["unsafe"] = serde_json::json!(true);
    let mut b = decl("B", "Imported.Second", "opaque");
    b["proof_uses"] = serde_json::json!(["sorryAx"]);
    let mut body = String::new();
    for row in [
        root,
        a,
        b,
        decl("sorryAx", "Init", "axiom"),
        decl("Unrelated", "Imported.First", "axiom"),
    ] {
        body.push_str(&format!("{row}\n"));
    }
    fs::write(dir.join("rows.jsonl"), body).unwrap();
    let (code, out, err) = run(
        &[
            "ingest-lean",
            "--fold-imports",
            "rows.jsonl",
            "Root",
            "-o",
            "graph",
        ],
        &dir,
    );
    assert_eq!(code, 0, "{out} {err}");
    let report: serde_json::Value =
        serde_json::from_slice(&fs::read(dir.join("graph/coverage.json")).unwrap()).unwrap();
    assert_eq!(report["closed_over_dump"], true);
    assert_eq!(report["input_declarations"], 5);
    assert_eq!(report["reachable_symbols"], 4);
    assert_eq!(report["projected_nodes"], 3);
    assert_eq!(report["type_edges"], 1);
    assert_eq!(report["proof_edges"], 2);
    let (code, out, err) = run(&["verify", "graph/main.hl"], &dir);
    assert_ne!(code, 0, "{out} {err}");
    assert!(
        err.contains("no_sorry") && err.contains("no_unsafe"),
        "{err}"
    );
    assert!(!err.contains("no_custom_axiom"), "{err}");
}

fn decl(name: &str, module: &str, kind: &str, ty: &[&str], proof: &[&str]) -> serde_json::Value {
    serde_json::json!({
        "name":name, "module":module, "kind":kind, "signature":"P", "body_present":true,
        "sorry":false, "unsafe":false, "native_decide":false,
        "type_uses":ty, "proof_uses":proof
    })
}

fn project_rows(
    dir: &std::path::Path,
    rows: &[serde_json::Value],
    out_dir: &str,
) -> (String, serde_json::Value) {
    let lines = rows
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join("\n");
    fs::write(dir.join("graph.jsonl"), lines).unwrap();
    let (code, out, err) = run(&["ingest-lean", "graph.jsonl", "R", "-o", out_dir], dir);
    assert_eq!(code, 0, "{out} {err}");
    let app = dir.join(out_dir);
    let text = fs::read_to_string(app.join("main.hl")).unwrap();
    assert_eq!(hale_syntax::fmt::format_source(&text).unwrap(), text);
    (
        text,
        serde_json::from_slice(&fs::read(app.join("coverage.json")).unwrap()).unwrap(),
    )
}

#[test]
fn sealed_diamond_has_one_shared_receiver_and_exact_layers() {
    let dir = scratch("theory-diamond");
    let mut rows = [
        decl("R", "Root", "theorem", &["A"], &["B"]),
        decl("A", "First", "theorem", &[], &["C"]),
        decl("B", "Second", "theorem", &[], &["C"]),
        decl("C", "Base", "theorem", &[], &[]),
    ];
    let (src, report) = project_rows(&dir, &rows, "app");
    rows.reverse();
    let (second, reversed) = project_rows(&dir, &rows, "reversed");
    assert_eq!(second, src);
    assert_eq!(report["loci"], reversed["loci"]);
    let loci = report["loci"].as_array().unwrap();
    assert_eq!(
        loci.iter()
            .map(|l| l["layer"].as_u64().unwrap())
            .collect::<Vec<_>>(),
        [0, 1, 1, 2]
    );
    assert_eq!(
        loci[3]["callees"],
        serde_json::json!(["Theory_1", "Theory_2"])
    );
    assert_eq!(
        report["declarations"][2]["shared_result_consumers"],
        serde_json::json!(["A", "B"])
    );
    assert_eq!(src.matches("let dep_theory_0 = Theory_0").count(), 1);
    assert_eq!(src.matches("dep_theory_0: dep_theory_0").count(), 2);
    assert!(src.contains("adopt ProofLaw;"));
    let (code, out, err) = run(&["verify", "app/main.hl"], &dir);
    assert_eq!(code, 0, "{out} {err}");
    // Check that the structural law really is in force even for a pure graph.
    let broken = src.replacen(
        "let _ = depth;",
        "let upper = Theory_3 { }; upper.decl_3(depth);",
        1,
    );
    fs::write(dir.join("app/main.hl"), broken).unwrap();
    let (code, out, err) = run(&["verify", "app/main.hl"], &dir);
    assert_ne!(code, 0, "{out} {err}");
    assert!(err.contains("layer_0_no_upward"), "{err}");
}

#[test]
fn open_single_module_keeps_method_witness_and_separate_horizon() {
    let dir = scratch("theory-open");
    let rows = [
        decl("R", "Local", "theorem", &[], &["B"]),
        decl("B", "Local", "theorem", &["A"], &[]),
        decl("A", "Local", "def", &["Mathlib.Data.External"], &[]),
    ];
    let (_, report) = project_rows(&dir, &rows, "app");
    let loci = report["loci"].as_array().unwrap();
    assert_eq!(
        loci.iter()
            .map(|l| l["domain"].as_str().unwrap())
            .collect::<Vec<_>>(),
        [
            "Mathlib.Data",
            "Local.Definitions",
            "Local.Lemmas",
            "Local.Headline"
        ]
    );
    let (code, out, err) = run(&["verify", "app/main.hl"], &dir);
    assert_ne!(code, 0, "{out} {err}");
    assert!(err.contains("no_hole") && err.contains(
        "`headline_entry` -> `Theory_2::decl_3` -> `Theory_2::proof_3` -> `Theory_1::decl_1` -> `Theory_1::statement_1` -> `Theory_0::decl_0` -> `Theory_0::statement_0` -> `Horizon_0::decl_2`"
    ), "{err}");
    for name in ["horizon_is_quarantined", "theories_are_sealed", "no_upward"] {
        assert!(!err.contains(name), "{err}");
    }
}

#[test]
fn condense_mutual_modules_but_preserve_method_cycles_and_edge_kinds() {
    let dir = scratch("theory-cycle");
    let mut rows = [
        decl("R", "Root", "theorem", &[], &["B"]),
        decl("A", "One", "def", &["B"], &["B"]),
        decl("B", "Two", "theorem", &[], &["A"]),
    ];
    let (src, report) = project_rows(&dir, &rows, "app");
    assert_eq!(report["loci"].as_array().unwrap().len(), 2);
    assert_eq!(
        report["loci"][0]["modules"],
        serde_json::json!(["One", "Two"])
    );
    assert_eq!(report["loci"][0]["callees"], serde_json::json!([]));
    assert_eq!(src.matches("self.decl_1(depth - 1);").count(), 2);
    assert_eq!(src.matches("self.decl_0(depth - 1);").count(), 1);
    let (code, out, err) = run(&["verify", "app/main.hl"], &dir);
    assert_eq!(code, 0, "{out} {err}");
    rows[1]["body_present"] = false.into();
    let (_, open) = project_rows(&dir, &rows, "open");
    assert_eq!(open["loci"][0]["kind"], "horizon");
    let (code, out, err) = run(&["verify", "open/main.hl"], &dir);
    assert_ne!(code, 0, "{out} {err}");
    assert!(
        err.contains("no_hole") && !err.contains("horizon_is_quarantined"),
        "{err}"
    );
}

#[test]
fn theorem_application_supplies_a_specific_hypothesis_without_rewiring_edges() {
    if lake().is_none() {
        return;
    }
    let dir = scratch("proof-slot");
    fs::copy(
        repo().join("lean/HaleCore/lean-toolchain"),
        dir.join("lean-toolchain"),
    )
    .unwrap();
    fs::write(dir.join("lakefile.toml"), "name = \"slots\"\n").unwrap();
    let (code, out, err) = run(
        &[
            "ingest-lean",
            "--module",
            "Init",
            "Nat.le_of_succ_le",
            "-o",
            "app",
        ],
        &dir,
    );
    assert_eq!(code, 0, "{out} {err}");
    let report: serde_json::Value =
        serde_json::from_slice(&fs::read(dir.join("app/coverage.json")).unwrap()).unwrap();
    let row = |name: &str| {
        report["declarations"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["name"] == name)
            .unwrap()
    };
    let parent = row("Nat.le_of_succ_le");
    assert_eq!(parent["hypotheses"][0]["index"], 2);
    assert_eq!(
        parent["bindings"],
        serde_json::json!([{"consumer":"Nat.le_trans","index":3,"provider":"Nat.le_succ"}])
    );
    let target = row("Nat.le_trans");
    assert_eq!(target["hypotheses"][0]["index"], 3);
    assert!(!target["proof_uses"]
        .as_array()
        .unwrap()
        .contains(&serde_json::json!("Nat.le_succ")));
    let input = "app/declarations.jsonl";
    let (code, out, err) = run(
        &["ingest-lean", input, "Nat.le_of_succ_le", "-o", "copy"],
        &dir,
    );
    assert_eq!(code, 0, "{out} {err}");
    assert_eq!(
        fs::read(dir.join("app/main.hl")).unwrap(),
        fs::read(dir.join("copy/main.hl")).unwrap()
    );
    let mut lines = fs::read_to_string(dir.join(input))
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str::<serde_json::Value>(line).unwrap())
        .collect::<Vec<_>>();
    lines[0]["bindings"][0]["index"] = 0.into();
    fs::write(
        dir.join("bad.jsonl"),
        lines
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join("\n"),
    )
    .unwrap();
    let (code, out, err) = run(
        &["ingest-lean", "bad.jsonl", "Nat.le_of_succ_le", "-o", "bad"],
        &dir,
    );
    assert_ne!(code, 0, "{out} {err}");
    assert!(err.contains("invalid proof binding"), "{err}");
}

#[test]
fn every_trust_policy_survives_each_edge_relation_with_and_without_folding() {
    let dir = scratch("trust-edges");
    for edge in ["type_uses", "proof_uses"] {
        let mut root = decl("R", "Local", "theorem", &[], &[]);
        root[edge] = serde_json::json!(["unsafeHelper", "admitted", "native", "external", "hole"]);
        let mut unsafe_fn = decl("unsafeHelper", "Lib.One", "def", &[], &[]);
        unsafe_fn["unsafe"] = true.into();
        let mut admitted = decl("admitted", "Lib.Two", "theorem", &[], &[]);
        admitted["sorry"] = true.into();
        let mut native = decl("native", "Lib.Three", "def", &[], &[]);
        native["native_decide"] = true.into();
        let rows = [
            root,
            unsafe_fn,
            admitted,
            native,
            decl("external", "Lib.Four", "axiom", &[], &[]),
        ];
        project_rows(&dir, &rows, edge);
        let folded = format!("{edge}-folded");
        let (code, out, err) = run(
            &[
                "ingest-lean",
                "--fold-imports",
                "graph.jsonl",
                "R",
                "-o",
                &folded,
            ],
            &dir,
        );
        assert_eq!(code, 0, "{out} {err}");
        for seed in [edge, &folded] {
            let (code, out, err) = run(&["verify", &format!("{seed}/main.hl")], &dir);
            assert_ne!(code, 0, "{out} {err}");
            for policy in [
                "no_sorry",
                "no_custom_axiom",
                "no_native_decide",
                "no_unsafe",
                "no_hole",
            ] {
                assert!(
                    err.contains(&format!("claim `{policy}` violated")),
                    "{seed} {err}"
                );
            }
            assert!(!err.contains("horizon_is_quarantined"), "{err}");
        }
    }
}

#[test]
fn signature_rendering_counts_repeated_occurrences_before_printing() {
    let Some(lake) = lake() else {
        return;
    };
    let dir = scratch("bounded-display");
    fs::copy(
        repo().join("lean/HaleCore/lean-toolchain"),
        dir.join("lean-toolchain"),
    )
    .unwrap();
    fs::write(dir.join("lakefile.toml"), "name = \"display\"\n").unwrap();
    let mut src = fs::read_to_string(repo().join("lean/Verification/Dump.lean")).unwrap();
    src.push_str(
        r#"
#eval show IO Unit from do
  let atom := mkConst `Nat
  unless signature? atom == some (toString atom) do
    throw (IO.userError "lost ordinary type preview")
  let shared := (List.range 32).foldl (fun e _ => mkApp e e) atom
  unless (signature? shared).isNone do
    throw (IO.userError "expanded a shared type")
"#,
    );
    fs::write(dir.join("Guard.lean"), src).unwrap();
    let output = std::process::Command::new(lake)
        .args(["env", "lean", "Guard.lean"])
        .current_dir(&dir)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{} {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn unfolded_replay_checks_all_sites_and_rejects_altered_inputs() {
    let dir = scratch("unfolded-tower");
    let rows = [
        decl("R", "Root", "theorem", &["A"], &["B"]),
        decl("A", "First", "theorem", &[], &["C"]),
        decl("B", "Second", "theorem", &[], &["C"]),
        decl("C", "Base", "theorem", &[], &[]),
    ];
    let (source, _) = project_rows(&dir, &rows, "app");
    let generate = [
        "ingest-lean",
        "--verify-architecture",
        "app",
        "R",
        "-o",
        "certificate",
    ];
    let check = [
        "ingest-lean",
        "--check-architecture",
        "certificate",
        "app",
        "R",
    ];
    for (old, new) in [
        ("@sealed", ""),
        ("depth - 1", "depth"),
        ("self.statement_3(depth)", "self.proof_3(depth)"),
        ("dep_theory_0.decl_2", "dep_theory_0.decl_1"),
        ("let dep_theory_0", "let dep_theory_fake"),
        ("upper_from_1_loci", "upper_from_2_loci"),
        ("effects(lean_unsafe)", "effects(lean_hole)"),
    ] {
        let changed = source.replacen(old, new, 1);
        assert_ne!(changed, source, "{old}");
        fs::write(dir.join("app/main.hl"), changed).unwrap();
        let (code, _, err) = run(&generate, &dir);
        assert_ne!(code, 0);
        assert!(err.contains("audit"), "{err}");
        assert!(!dir.join("certificate").exists());
    }
    fs::write(dir.join("app/main.hl"), &source).unwrap();
    // A closed dump and a canonical source can still carry a prohibited effect.
    let flagged = [
        decl("R", "Top", "theorem", &[], &["A"]),
        decl("A", "Lib", "axiom", &[], &[]),
    ];
    project_rows(&dir, &flagged, "flagged");
    let mut bad = generate;
    bad[2] = "flagged";
    let (code, _, err) = run(&bad, &dir);
    assert_ne!(code, 0);
    assert!(err.contains("custom_axiom"), "{err}");
    project_rows(
        &dir,
        &[decl("R", "Top", "theorem", &["Missing"], &[])],
        "missing",
    );
    bad[2] = "missing";
    assert!(run(&bad, &dir).2.contains("unresolved"));
    if lake().is_none() {
        return;
    }
    let (code, out, err) = run(&generate, &dir);
    assert_eq!(code, 0, "{out} {err}");
    let manifest: serde_json::Value =
        serde_json::from_slice(&fs::read(dir.join("certificate/MANIFEST.json")).unwrap()).unwrap();
    assert_eq!(manifest["sites"], 10);
    assert_eq!(manifest["methods"], 10);
    assert_eq!(manifest["claims"].as_array().unwrap().len(), 9);
    assert_eq!(manifest["execution_theorems"].as_array().unwrap().len(), 8);
    assert_eq!(manifest["statement_edges"], 1);
    assert_eq!(manifest["proof_edges"], 3);
    // The temporary path must still resolve after Lean changes working directory.
    fs::create_dir(dir.join("relative-tmp")).unwrap();
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_hale"))
        .args(check)
        .current_dir(&dir)
        .env("TMPDIR", "relative-tmp")
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    for name in [
        "Data.lean",
        "TowerData.lean",
        "Claims.lean",
        "MANIFEST.json",
    ] {
        let path = dir.join("certificate").join(name);
        let orig = fs::read(&path).unwrap();
        fs::write(&path, b"").unwrap();
        let (code, _, err) = run(&check, &dir);
        assert_ne!(code, 0);
        assert!(err.contains(name), "{err}");
        fs::write(path, orig).unwrap();
    }
    let path = dir.join("app/declarations.jsonl");
    let input = fs::read_to_string(&path).unwrap();
    fs::write(&path, format!("{input}\n{}", rows[0])).unwrap();
    assert!(run(&check, &dir).2.contains("duplicate"));
}
