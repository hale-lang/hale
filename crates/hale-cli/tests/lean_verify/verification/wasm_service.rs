//! Exercise both a composed seam with a repository and an inferred
//! single adapter. Keeping the declaration fixed, relink a different
//! receipt computation or change the parent of a subregion.
use super::*;
fn available() -> bool {
    lake().is_some()
        && std::process::Command::new("wasm-ld")
            .arg("--version")
            .output()
            .is_ok()
}

fn build(dir: &std::path::Path) {
    let (code, out, err) = run(
        &["build", "main.hl", "--target", "wasm32", "-o", "app.wasm"],
        dir,
    );
    assert_eq!(code, 0, "{out} {err}");
}

fn prove(dir: &std::path::Path) -> (i32, String, String) {
    run(
        &[
            "verify",
            "main.hl",
            "--target",
            "wasm32",
            "--lean",
            "pkg",
            "--lean-derive",
            "--lean-artifact",
            "app.wasm",
            "--check-lean",
            "pkg",
        ],
        dir,
    )
}

fn check(dir: &Path, symbol: &str, fields: &[usize], laws: usize, repeated: bool) {
    build(dir);
    let (code, out, err) = prove(dir);
    assert_eq!(code, 0, "{out} {err}");
    let manifest = manifest(dir);
    let artifact = &manifest["artifact"];
    let entry = artifact["entries"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["symbol"] == symbol)
        .unwrap();
    let id = entry["function"].as_u64().unwrap();
    assert_eq!(entry["offsets"], serde_json::json!(fields));
    assert_eq!(entry["child_offset"], 4);
    assert!(entry["observes"].as_str().unwrap().contains("refusal"));
    assert_eq!(entry["storage"], format!("service_{id}_history"));
    assert_eq!(entry["invocation"], format!("service_{id}_invoke"));
    assert_eq!(entry["refinement"].is_string(), repeated);
    assert!(!artifact["coverage"]["whole_program"].as_bool().unwrap());
    let claims = artifact["bindings"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|b| b["function"] == id && b["observation"] == "method-commit-and-receipt")
        .count();
    assert_eq!(claims, laws, "{artifact}");
    let text = fs::read_to_string(dir.join("pkg/Artifact.lean")).unwrap();
    assert!(text.contains("held_history reads path"));
    assert!(text.contains("captured reads path"));
    assert!(text.contains("o.events observe"));
    assert_eq!(
        text.contains(&format!("theorem service_{id}_retry ")),
        repeated
    );
}

fn reject(dir: &Path) {
    let (code, out, err) = prove(dir);
    assert_ne!(code, 0, "{out} {err}");
    assert!(
        format!("{out}{err}").contains("Artifact.lean"),
        "{out} {err}"
    );
}

fn dial(tag: &str) -> PathBuf {
    let dir = scratch(tag);
    fs::copy(
        repo().join("tests/lean/regressions/wasm-dial.hl"),
        dir.join("main.hl"),
    )
    .unwrap();
    dir
}

fn check_receiver_history(dir: &std::path::Path) {
    let audit = |out| {
        run(
            &[
                "ingest-lean",
                "--fold-imports",
                "--package",
                "pkg",
                "--artifact",
                "app.wasm",
                "-o",
                out,
            ],
            dir,
        )
    };
    let (code, out, err) = audit("receiver-history");
    assert_eq!(code, 0, "{out} {err}");
    let path = dir.join("pkg/MANIFEST.json");
    let original = fs::read(&path).unwrap();
    let mut edited = manifest(dir);
    let entries = edited["artifact"]["entries"].as_array_mut().unwrap();
    let record = entries
        .iter()
        .position(|e| e["profile"] == "wasm-service")
        .unwrap();
    let scalar = entries
        .iter()
        .position(|e| e["profile"] == "wasm-scalar")
        .unwrap();
    assert_eq!(entries[record]["offsets"], entries[scalar]["offsets"]);
    // The two methods have the same physical fields. Only the record
    // method keeps a new allocation for each completed receipt.
    let first = entries[record]["storage"].take();
    assert_ne!(first, entries[scalar]["storage"]);
    entries[record]["storage"] = entries[scalar]["storage"].take();
    entries[scalar]["storage"] = first;
    fs::write(&path, serde_json::to_vec(&edited).unwrap()).unwrap();
    let (code, out, err) = audit("swapped-histories");
    fs::write(&path, original).unwrap();
    assert_ne!(code, 0, "{out} {err}");
    assert!(err.contains("mismatched Wasm receiver"), "{err}");
    assert!(!dir.join("swapped-histories/coverage.json").exists());
}

#[test]
fn wasm_service_checks_record_state_reply_and_parent() {
    if !available() {
        return;
    }
    let dir = fixture("settings.hl", "wasm-service");
    check(&dir, "Panel.apply", &[8, 24, 16], 3, true);
    check_receiver_history(&dir);
    let package = manifest(&dir);
    let service = &package["artifact"];
    assert!(service["bindings"]
        .as_array()
        .unwrap()
        .iter()
        .any(|b| b["ordinal"] == 2
            && b["symbol"] == "Panel.commit"
            && b["observation"] == "method-commit-and-word"));
    assert!(service["entries"]
        .as_array()
        .unwrap()
        .iter()
        .any(|e| e["symbol"] == "Panel.commit"
            && e["profile"] == "wasm-scalar"
            && e["offsets"] == serde_json::json!([8, 24, 16])));
    let write = service["entries"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["symbol"] == "Register.install")
        .unwrap();
    assert_eq!(write["profile"], "wasm-direct");
    assert!(write["refinement"].is_string());
    assert!(write["storage"].is_string());
    check_examples(&dir, "wasm-service");
    let path = dir.join("app.wasm");
    let mut bytes = fs::read(&path).unwrap();
    // Use the child link instead of the arena word as input to the
    // first subregion creation. Every observed field is unchanged.
    let prefix = [0x20, 0, 0x28, 2, 0, 0x10];
    let i = bytes
        .windows(prefix.len())
        .position(|v| v == prefix)
        .unwrap();
    bytes[i + 4] = 4;
    fs::write(path, bytes).unwrap();
    reject(&dir);
}

#[test]
fn wasm_service_checks_inferred_repetition_and_arithmetic_receipts() {
    if !available() {
        return;
    }
    let dir = dial("wasm-dial");
    check(&dir, "Relay.rotate", &[8], 2, true);
    let path = dir.join("main.hl");
    let src = fs::read_to_string(&path).unwrap();
    let new = src
        .replace("prior + 1", "prior + 3")
        .replace(
            "first.before == 11 && next.before == 7",
            "first.before == 13 && next.before == 9",
        )
        .replace("old(dial.reading) + 1", "old(dial.reading) + 3");
    fs::write(&path, new).unwrap();
    build(&dir);
    fs::write(&path, src).unwrap();
    reject(&dir);
}

#[test]
fn wasm_service_retains_single_call_proofs_without_repetition() {
    if !available() {
        return;
    }
    let dir = dial("wasm-dial-add");
    let path = dir.join("main.hl");
    let src = fs::read_to_string(&path)
        .unwrap()
        .replace("self.reading = d", "self.reading += d")
        .replace(
            "dial.reading == shift.desired + 2",
            "dial.reading == old(dial.reading) + (shift.desired + 2)",
        )
        .replace("next.before == 7", "next.before == 17");
    fs::write(path, src).unwrap();
    check(&dir, "Relay.rotate", &[8], 2, false);
    let package = manifest(&dir);
    assert!(package["inferred_repetition"]
        .as_array()
        .unwrap()
        .iter()
        .any(|m| m["status"] == "refuted"));
}

#[test]
fn unrelated_word_claims_do_not_require_an_unused_service() {
    if !available() {
        return;
    }
    let dir = dial("wasm-unused-service");
    let path = dir.join("main.hl");
    let src = fs::read_to_string(&path).unwrap();
    let defs = src.split_once("api Controls").unwrap().0;
    let unrelated = fs::read_to_string(repo().join("tests/lean/verification/ordinary.hl")).unwrap();
    fs::write(
        &path,
        format!("{defs}\ngroup operations = {{ Relay::rotate }};\n{unrelated}"),
    )
    .unwrap();
    build(&dir);
    let (code, out, err) = prove(&dir);
    assert_eq!(code, 0, "{out} {err}");
    let pkg = manifest(&dir);
    let artifact = &pkg["artifact"];
    let entries = artifact["entries"].as_array().unwrap();
    assert!(entries.iter().any(|e| e["symbol"] == "quote"), "{artifact}");
    assert!(
        entries.iter().all(|e| e["symbol"] != "Relay.rotate"),
        "{artifact}"
    );
}

#[test]
fn cleared_override_can_query_the_fallback_but_is_not_the_issued_subregion() {
    if !available() {
        return;
    }
    let dir = fixture("settings.hl", "wasm-service-clear");
    build(&dir);
    let path = dir.join("app.wasm");
    let mut bytes = fs::read(&path).unwrap();
    // Replace the local holding the first subregion with i32.const 0.
    // The setter still has its original signature and the next query
    // can return a perfectly good fallback handle.
    let index = bytes
        .windows(12)
        .position(|b| b[..5] == [0x21, 4, 0x20, 2, 0x10] && b[6..] == [128, 128, 128, 0, 32, 0])
        .unwrap();
    bytes[index + 2..index + 4].copy_from_slice(&[0x41, 0]);
    fs::write(path, bytes).unwrap();
    reject(&dir);
}

#[test]
fn imported_scalar_receiver_uses_the_canonical_method_with_its_own_history() {
    if !available() {
        return;
    }
    let dir = scratch("wasm-knob-library");
    let source = fs::read_to_string(repo().join("tests/lean/regressions/wasm-knob.hl")).unwrap();
    let (leaf, owner) = source.split_once("locus Board {").unwrap();
    fs::create_dir(dir.join("lib")).unwrap();
    fs::write(dir.join("lib/knob.hl"), leaf).unwrap();
    let owner = owner.replace("Knob", "dial::Knob");
    fs::write(
        dir.join("main.hl"),
        format!("import \"./lib\" as dial;\nlocus Board {{{owner}"),
    )
    .unwrap();
    build(&dir);
    let (code, out, err) = prove(&dir);
    assert_eq!(code, 0, "{out} {err}");
    let package = manifest(&dir);
    let leaf = package["method_projections"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["method"] == "dial::Knob::replace")
        .unwrap();
    let entry = package["artifact"]["entries"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["function"] == leaf["function"])
        .unwrap();
    let canonical = leaf["canonical_method"].as_str().unwrap();
    assert_ne!(canonical, leaf["method"].as_str().unwrap());
    let (owner, method) = canonical.rsplit_once("::").unwrap();
    assert_eq!(entry["symbol"], format!("{owner}.{method}"));
    let (code, out, err) = run(
        &[
            "ingest-lean",
            "--fold-imports",
            "--package",
            "pkg",
            "--artifact",
            "app.wasm",
            "-o",
            "imported-knob",
        ],
        &dir,
    );
    assert_eq!(code, 0, "{out} {err}");
    assert!(dir.join("imported-knob/coverage.json").exists());
}

#[test]
fn scalar_adapter_proves_the_reference_but_cannot_credit_a_partial_group() {
    if !available() {
        return;
    }
    let dir = scratch("wasm-service-scalar");
    let path = dir.join("main.hl");
    let source = fs::read_to_string(repo().join("tests/lean/regressions/wasm-knob.hl")).unwrap();
    fs::write(&path, &source).unwrap();
    build(&dir);
    let (code, out, err) = prove(&dir);
    assert_eq!(code, 0, "{out} {err}");
    let package = manifest(&dir);
    let artifact = &package["artifact"];
    let entry = artifact["entries"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["symbol"] == "Board.tune")
        .unwrap();
    assert_eq!(entry["abi"], "hale-receiver");
    assert_eq!(entry["profile"], "wasm-scalar");
    assert_eq!(entry["offsets"], serde_json::json!([8]));
    assert_eq!(entry["child_offset"], 4);
    let ids: Vec<_> = artifact["bindings"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|b| b["observation"] == "method-commit-and-word")
        .map(|b| b["ordinal"].as_u64().unwrap())
        .collect();
    // The third claim includes both physical entries. The last
    // group also mentions a self adapter outside these profiles.
    assert_eq!(ids, vec![0, 1, 2, 2], "{artifact}");
    for symbol in ["Board.tune", "Knob.replace"] {
        assert!(artifact["bindings"]
            .as_array()
            .unwrap()
            .iter()
            .any(|b| b["ordinal"] == 2 && b["symbol"] == symbol));
    }
    let proof = fs::read_to_string(dir.join("pkg/Artifact.lean")).unwrap();
    assert!(proof.contains("HaleReference.member c_0.2.2"));
    assert!(proof.contains("Scalar.attempts"));
    // Same store, changed returned word. Check against the original law.
    fs::write(
        &path,
        source
            .replace("return before + 2", "return before + 5")
            .replace("previous + 2", "previous + 5")
            .replace("a == 12 && b == 6", "a == 15 && b == 9"),
    )
    .unwrap();
    build(&dir);
    fs::write(path, source).unwrap();
    reject(&dir);
}

#[test]
fn direct_receiver_retains_the_old_word_and_the_untouched_field() {
    if !available() {
        return;
    }
    let dir = fixture("methods.hl", "wasm-direct");
    build(&dir);
    let (code, out, err) = prove(&dir);
    assert_eq!(code, 0, "{out} {err}");
    let package = manifest(&dir);
    let artifact = &package["artifact"];
    let entry = artifact["entries"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["symbol"] == "Ledger.apply")
        .unwrap();
    assert_eq!(entry["profile"], "wasm-direct");
    assert!(entry["child_offset"].is_null());
    assert_eq!(entry["offsets"], serde_json::json!([8, 16]));
    assert!(entry["storage"].is_string());
    assert!(entry["refinement"].is_null());
    let bindings = artifact["bindings"].as_array().unwrap();
    for id in 0..4 {
        assert!(
            bindings
                .iter()
                .any(|b| b["ordinal"] == id && b["symbol"] == "Ledger.apply"),
            "{artifact}"
        );
    }
    // Redirect the actual store to the other valid, aligned field.
    // The value returned from the original load is unchanged.
    let file = dir.join("app.wasm");
    let mut bytes = fs::read(&file).unwrap();
    let instruction = [0x7c, 0x37, 3, 8, 0x20, 2, 0x0b];
    let at = bytes
        .windows(instruction.len())
        .position(|w| w == instruction)
        .unwrap();
    bytes[at + 3] = 16;
    fs::write(file, bytes).unwrap();
    reject(&dir);
}

#[test]
fn unmarked_store_keeps_independent_evidence_without_a_retry_theorem() {
    if !available() {
        return;
    }
    let dir = fixture("methods.hl", "wasm-unmarked");
    let path = dir.join("main.hl");
    let src = fs::read_to_string(&path)
        .unwrap()
        .replace("self.balance = self.balance + n", "self.balance = n")
        .replace("balance == old(balance) + n", "balance == n")
        .replace("ledger.balance == 13", "ledger.balance == 9");
    fs::write(path, src).unwrap();
    build(&dir);
    let (code, out, err) = prove(&dir);
    assert_eq!(code, 0, "{out} {err}");
    let pkg = manifest(&dir);
    let artifact = &pkg["artifact"];
    let entry = artifact["entries"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["symbol"] == "Ledger.apply")
        .unwrap();
    assert!(entry["invocation"].is_string());
    assert!(entry["storage"].is_string());
    assert!(entry["refinement"].is_null());
    assert_eq!(artifact["bindings"].as_array().unwrap().len(), 4);
}
