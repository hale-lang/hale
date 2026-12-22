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
    assert_eq!(m["theorems"].as_array().unwrap().len(), 5);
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
