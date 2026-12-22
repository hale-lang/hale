//! End-to-end tests use declarations from the project's pinned Lean library.
use super::{lake, repo, run, scratch};
use serde_json::Value;
use std::{
    fs,
    path::{Path, PathBuf},
};

fn project(tag: &str) -> PathBuf {
    let dir = scratch(tag);
    fs::copy(
        repo().join("lean/HaleCore/lean-toolchain"),
        dir.join("lean-toolchain"),
    )
    .unwrap();
    fs::write(
        dir.join("lakefile.toml"),
        "name = \"translation\"\n[[lean_lib]]\nname = \"Overrides\"\n",
    )
    .unwrap();
    dir
}

fn read(dir: &Path, path: &str) -> String {
    fs::read_to_string(dir.join(path)).unwrap()
}

fn report(dir: &Path) -> Value {
    serde_json::from_str(&read(dir, "app/coverage.json")).unwrap()
}

fn row<'a>(report: &'a Value, name: &str) -> &'a Value {
    report["declarations"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["name"] == name)
        .unwrap()
}

#[test]
fn translate_real_declarations_replay_execute_and_reject_changes() {
    if lake().is_none() {
        return;
    }
    let dir = project("translate-words");
    let roots = [
        "Int64.add",
        "Int64.mul",
        "Int64.le_trans",
        "Int64.sub_add_cancel",
        "Nat.add_comm",
    ];
    let mut args = vec!["ingest-lean", "--translate", "--module", "Init"];
    args.extend(roots);
    args.extend(["-o", "app"]);
    let (code, out, err) = run(&args, &dir);
    assert_eq!(code, 0, "{out} {err}");
    let report = report(&dir);
    assert_eq!(report["translated_roots"], 4);
    assert_eq!(report["unsupported_roots"], 1);
    let unsupported = row(&report, "Nat.add_comm");
    assert_eq!(unsupported["status"], "unsupported");
    assert_eq!(unsupported["failure_stage"], "lowering");
    assert!(unsupported.get("independent_proof").is_none());
    assert!(unsupported["reason"].is_string() && unsupported.get("symbol").is_none());
    let trans = row(&report, "Int64.le_trans");
    assert_eq!(trans["binders"].as_array().unwrap().len(), 3);
    assert_eq!(trans["independent_proof"]["verdict"], "holds");
    let add = row(&report, "Int64.add")["symbol"].as_str().unwrap();
    assert_eq!(add, "lean_d_496e7436342e616464");
    let src = read(&dir, "app/main.hl");
    assert!(src.contains("adopt ProofLaw;"));
    assert!(src.contains("theories_are_sealed: require sealed(all theory_loci);"));
    for d in report["declarations"].as_array().unwrap() {
        if d["status"] == "unsupported" {
            assert!(d.get("locus").is_none() && d.get("method").is_none());
            continue;
        }
        let owner = d["locus"].as_str().unwrap();
        let method = d["method"].as_str().unwrap();
        let members: Vec<_> = report["loci"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|l| l["declarations"].as_array().unwrap().contains(&d["symbol"]))
            .collect();
        assert_eq!(members.len(), 1);
        assert_eq!(members[0]["symbol"], owner);
        assert_eq!(members[0]["layer"], d["layer"]);
        assert!(src.contains(&format!("@sealed locus {owner}")));
        assert!(src.contains(&format!("fn {method}(")));
        if d["kind"] == "theorem" {
            let law = d["constitution"].as_str().unwrap();
            assert!(src.contains(&format!("adopt {law};")));
        }
    }
    assert!(src.contains("let tower = LeanTranslation"));
    assert!(src.contains("forall(p0,") && src.contains("implies("));
    for line in read(&dir, "app/expressions.jsonl").lines() {
        let d: Value = serde_json::from_str(line).unwrap();
        assert!(d["nodes"].as_array().unwrap().len() > d["type"].as_u64().unwrap() as usize);
        if d["kind"] == "theorem" {
            assert!(d["value"].is_null());
        }
        if d["kind"] == "def" {
            assert!(d["value"].is_number());
        }
    }
    let mut check = vec![
        "ingest-lean",
        "--check-translation",
        "app",
        "--module",
        "Init",
    ];
    check.extend(roots.iter().rev().copied());
    let (code, out, err) = run(&check, &dir);
    assert_eq!(code, 0, "{out} {err}");
    let (code, out, err) = run(
        &[
            "verify",
            "app/main.hl",
            "--lean",
            "pkg",
            "--lean-derive",
            "--check-lean",
            "pkg",
        ],
        &dir,
    );
    assert_eq!(code, 0, "{out} {err}");
    let manifest: Value = serde_json::from_str(&read(&dir, "pkg/MANIFEST.json")).unwrap();
    let laws = manifest["theorems"].as_array().unwrap();
    assert!(laws.iter().any(|t| t["name"] == "theories_are_sealed"));
    assert!(manifest["not_emitted"].as_array().unwrap().is_empty());
    assert_eq!(manifest["term_proofs"].as_array().unwrap().len(), 2);
    for name in ["Int64.le_trans", "Int64.sub_add_cancel"] {
        assert!(laws
            .iter()
            .any(|t| t["name"] == row(&report, name)["symbol"]));
    }
    // Execute the actual generated body at the signed overflow boundary.
    let (prefix, _) = src.split_once("fn main()").unwrap();
    let plus = row(&report, "Int64.add");
    let owner = plus["locus"].as_str().unwrap();
    let method = plus["method"].as_str().unwrap();
    let laws_owner = trans["locus"].as_str().unwrap();
    let predicate = trans["method"].as_str().unwrap();
    fs::write(
        dir.join("run.hl"),
        format!(
            "{prefix}fn main() {{
        LeanTranslation {{ }};
        let ops = {owner} {{ }};
        let predicates = {laws_owner} {{ }};
        println({add}(9223372036854775807, 1));
        println(ops.{method}(9223372036854775807, 1));
        println(predicates.{predicate}(-3, 0, 5));
    }}\n"
        ),
    )
    .unwrap();
    let (code, out, err) = run(&["run", "run.hl"], &dir);
    assert_eq!(code, 0, "{out} {err}");
    assert_eq!(out.trim(), format!("{0}\n{0}\ntrue", i64::MIN));
    let edited = src.replacen("p0 + p1", "p0 - p1", 1);
    assert_ne!(src, edited);
    fs::write(dir.join("app/main.hl"), edited).unwrap();
    let (code, out, err) = run(&check, &dir);
    assert_ne!(code, 0, "{out} {err}");
    assert!(err.contains("main.hl"), "{err}");
}

#[test]
fn translate_keeps_overloaded_operations_out_of_the_target() {
    let Some(lake) = lake() else {
        return;
    };
    let dir = project("translate-overrides");
    let lake_ok = |args: &[&str]| {
        assert!(std::process::Command::new(&lake)
            .args(args)
            .current_dir(&dir)
            .status()
            .unwrap()
            .success());
    };
    let translate = |out_dir: &str| {
        let (code, out, err) = run(
            &[
                "ingest-lean",
                "--translate",
                "--module",
                "Overrides",
                "swapped",
                "importedAdd",
                "Int64.add",
                "-o",
                out_dir,
            ],
            &dir,
        );
        assert_eq!(code, 0, "{out} {err}");
    };
    // Leave a compiled, older target on Lake's workspace search path.
    // Its stable symbol returns subtraction, so it would mask the error.
    fs::write(
        dir.join("Overrides.lean"),
        "def swapped (a b : BitVec 64) := a - b\ndef importedAdd (a b : Int64) := Int64.add a b\n",
    )
    .unwrap();
    lake_ok(&["build", "Overrides"]);
    translate("old");
    assert!(read(&dir, "old/main.hl").contains("p0 - p1"));
    lake_ok(&[
        "env",
        "lean",
        "-R",
        "old",
        "-o",
        ".lake/build/lib/lean/HaleTranslationWords.olean",
        "old/HaleTranslationWords.lean",
    ]);

    // The new target adds. The source still subtracts via its instance.
    fs::write(dir.join("Overrides.lean"),
        "instance (priority := high) : Add (BitVec 64) := ⟨BitVec.sub⟩\ndef swapped (a b : BitVec 64) := a + b\ndef importedAdd (a b : Int64) := Int64.add a b\n"
    ).unwrap();
    lake_ok(&["build", "Overrides"]);
    translate("app");
    let report = report(&dir);
    assert_eq!(row(&report, "swapped")["status"], "unsupported");
    assert_eq!(row(&report, "Int64.add")["status"], "translated");
    let caller = row(&report, "importedAdd");
    let callee = row(&report, "Int64.add");
    assert_eq!(caller["status"], "translated");
    assert!(caller["layer"].as_u64().unwrap() > callee["layer"].as_u64().unwrap());
    let locus = report["loci"]
        .as_array()
        .unwrap()
        .iter()
        .find(|l| l["symbol"] == caller["locus"])
        .unwrap();
    assert!(locus["callees"]
        .as_array()
        .unwrap()
        .contains(&callee["locus"]));
    let src = read(&dir, "app/main.hl");
    assert!(!src.contains("lean_d_73776170706564"));
    assert!(src.contains("layer_0_no_upward"));
    let (code, out, err) = run(&["verify", "app/main.hl"], &dir);
    assert_eq!(code, 0, "{out} {err}");
}

#[test]
fn translate_rejects_missing_and_duplicate_declarations() {
    if lake().is_none() {
        return;
    }
    let dir = project("translate-selection");
    for (name, out) in [
        ("Int64.add", "duplicate"),
        ("TranslationMissing", "missing"),
    ] {
        let (code, _, err) = run(
            &[
                "ingest-lean",
                "--translate",
                "--module",
                "Init",
                "Int64.add",
                name,
                "-o",
                out,
            ],
            &dir,
        );
        assert_ne!(code, 0, "{err}");
        assert!(!dir.join(out).join("coverage.json").exists());
    }
}

#[test]
fn translate_preserves_assumptions_and_separates_proof_discovery() {
    if lake().is_none() {
        return;
    }
    let dir = project("translate-quantifiers");
    let (code, out, err) = run(
        &[
            "ingest-lean",
            "--translate",
            "--module",
            "Init",
            "Int64.sub_le",
            "Int64.add_eq_left",
            "Bool.eq_false_or_eq_true",
            "UInt64.add",
            "UInt64.le_trans",
            "Int64.minValue",
            "-o",
            "app",
        ],
        &dir,
    );
    assert_eq!(code, 0, "{out} {err}");
    let r = report(&dir);
    for name in [
        "Int64.sub_le",
        "Int64.add_eq_left",
        "Bool.eq_false_or_eq_true",
        "UInt64.add",
        "Int64.minValue",
    ] {
        assert_eq!(
            row(&r, name)["status"],
            "translated",
            "{name}: {}",
            row(&r, name)
        );
    }
    assert_eq!(row(&r, "UInt64.le_trans")["status"], "unsupported");
    assert_eq!(
        row(&r, "Bool.eq_false_or_eq_true")["binders"][0]["representation"],
        "equals_one"
    );
    let src = read(&dir, "app/main.hl");
    let sub = row(&r, "Int64.sub_le")["symbol"].as_str().unwrap();
    let clause = src.split_once(sub).unwrap().1.split_once(';').unwrap().0;
    assert_eq!(clause.matches("implies(").count(), 2);
    assert_eq!(clause.matches("forall(").count(), 2);
    assert!(clause.contains("0 <= p1") && clause.contains("p1 <= p0"));
    assert!(clause.contains("p0 - p1"));
    let original = read(&dir, "app/Correspondence.lean");
    assert!(original.contains("type_of% @_root_.«Int64».«sub_le»"));
    assert!(original.contains("HaleTranslationWords.boolInputs"));
    // Same ordinal and machine-readable diagnostic as ordinary verification.
    // The proof engine can improve without changing the translation.
    let (code, out, err) = run(&["verify", "app/main.hl", "--lean", "pkg"], &dir);
    assert!(matches!(code, 0 | 1), "{out} {err}");
    let manifest: Value = serde_json::from_str(&read(&dir, "pkg/MANIFEST.json")).unwrap();
    let proof = &row(&r, "Int64.sub_le")["independent_proof"];
    let held = manifest["theorems"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["name"] == sub);
    if let Some(law) = held {
        assert_eq!(proof["verdict"], "holds");
        assert_eq!(proof["ordinal"], law["ordinal"]);
    } else {
        let open = manifest["not_emitted"]
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["name"] == sub)
            .unwrap();
        assert_eq!(proof["ordinal"], open["ordinal"]);
        assert_eq!(proof["verdict"], open["verdict"]);
        assert_eq!(proof["diagnostic"], open["proof"]);
    }
}

#[test]
fn translate_all_unsupported_keeps_inventory_without_fictitious_theories() {
    if lake().is_none() {
        return;
    }
    let dir = project("translate-empty");
    let (code, out, err) = run(
        &[
            "ingest-lean",
            "--translate",
            "--module",
            "Init",
            "Nat.add_comm",
            "-o",
            "app",
        ],
        &dir,
    );
    assert_eq!(code, 0, "{out} {err}");
    let r = report(&dir);
    assert_eq!(row(&r, "Nat.add_comm")["status"], "unsupported");
    assert!(r["loci"].as_array().unwrap().is_empty());
    assert!(!read(&dir, "app/main.hl").contains("adopt ProofLaw"));
    let (code, out, err) = run(&["verify", "app/main.hl"], &dir);
    assert_eq!(code, 0, "{out} {err}");
}
