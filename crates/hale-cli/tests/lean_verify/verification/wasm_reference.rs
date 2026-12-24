//! Linked reference proofs quantify over the model inputs. The linked
//! member may have different syntax, use a scratch region or contain
//! multiple paths. A model reference need not be present in the link.
use super::*;

fn ready() -> bool {
    lake().is_some()
        && std::process::Command::new("wasm-ld")
            .arg("--version")
            .output()
            .is_ok()
}

fn check(dir: &Path) -> (i32, String, String) {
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

fn artifact(source: &str, tag: &str, expected: &[(&str, &str)]) -> PathBuf {
    let dir = fixture(source, tag);
    let (code, out, err) = run(
        &["build", "main.hl", "--target", "wasm32", "-o", "app.wasm"],
        &dir,
    );
    assert_eq!(code, 0, "{out} {err}");
    let (code, out, err) = check(&dir);
    assert_eq!(code, 0, "{out} {err}");
    let package = manifest(&dir);
    let a = &package["artifact"];
    assert_eq!(a["coverage"]["model_only_ordinals"], serde_json::json!([]));
    assert_eq!(a["coverage"]["whole_program"], false);
    let bindings = a["bindings"].as_array().unwrap();
    let proof = fs::read_to_string(dir.join("pkg/Artifact.lean")).unwrap();
    for &(member, reference) in expected {
        let binding = bindings
            .iter()
            .find(|b| b["symbol"] == member && b["reference_symbol"] == reference)
            .unwrap_or_else(|| panic!("expected {member} against {reference} in {a}"));
        let name = binding["theorem"].as_str().unwrap();
        assert!(proof.contains(&format!(
            "theorem {name} : HaleReference.Computes (run linked_"
        )));
    }
    dir
}

#[test]
fn wasm_references_follow_every_member_and_reject_an_edited_multiplier() {
    if !ready() {
        return;
    }
    let dir = artifact(
        "refinement.hl",
        "wasm-reference",
        &[
            ("scale", "triple"),
            ("folded", "triple"),
            ("clamp", "floor_at"),
        ],
    );
    let file = dir.join("app.wasm");
    let mut bytes = fs::read(&file).unwrap();
    let muls = bytes
        .windows(6)
        .enumerate()
        .filter_map(|(i, seq)| (seq == [32, 1, 66, 3, 126, 11]).then_some(i))
        .collect::<Vec<_>>();
    assert!(!muls.is_empty());
    // Keep the signature and the complete arena lifetime. The
    // modified word still returns successfully.
    for start in muls {
        bytes[start + 3] = 4;
    }
    fs::write(&file, bytes).unwrap();
    let (code, out, err) = check(&dir);
    assert_ne!(code, 0, "{out} {err}");
    assert!(
        format!("{out}{err}").contains("Artifact.lean"),
        "{out} {err}"
    );
}

#[test]
fn wasm_references_check_the_two_calls_and_result_of_each_fold() {
    if !ready() {
        return;
    }
    let dir = artifact(
        "folds.hl",
        "wasm-folds",
        &[
            ("fivefold", "five"),
            ("spread", "lean_to"),
            ("gap", "thrice_apart"),
            ("floor_sum", "doubled_floor"),
        ],
    );
    let package = manifest(&dir);
    let entries = package["artifact"]["entries"].as_array().unwrap();
    assert_eq!(entries.len(), 4);
    for e in entries {
        let f = e["function"].as_u64().unwrap();
        assert_eq!(e["regions"]["theorem"], format!("scope_{f}"));
        assert_eq!(e["regions"]["execution"], format!("scratch_{f}"));
    }
}

#[test]
fn wasm_reference_projects_all_four_members_in_model_order() {
    if !ready() {
        return;
    }
    let dir = artifact(
        "several.hl",
        "wasm-several",
        &[
            ("scale", "triple"),
            ("folded", "triple"),
            ("apart", "triple"),
            ("spare", "triple"),
        ],
    );
    let package = manifest(&dir);
    let entries = package["artifact"]["entries"].as_array().unwrap();
    assert_eq!(entries.len(), 4);
    for e in entries {
        assert_eq!(
            e["regions"]["execution"].is_string(),
            e["symbol"] == "folded"
        );
    }

    // The imported model fixes the group, even when the manifest
    // changes the order or drops a member before folding the imports.
    let audit = |m: &serde_json::Value, dst| {
        fs::write(dir.join("pkg/MANIFEST.json"), m.to_string()).unwrap();
        run(
            &[
                "ingest-lean",
                "--fold-imports",
                "--package",
                "pkg",
                "--artifact",
                "app.wasm",
                "-o",
                dst,
            ],
            &dir,
        )
    };
    let mut reordered = package.clone();
    reordered["artifact"]["bindings"]
        .as_array_mut()
        .unwrap()
        .reverse();
    let (code, out, err) = audit(&reordered, "reordered");
    assert_eq!(code, 0, "{out} {err}");
    let mut partial = reordered.clone();
    partial["artifact"]["bindings"]
        .as_array_mut()
        .unwrap()
        .pop()
        .unwrap();
    let mut wrong = reordered;
    for row in wrong["artifact"]["bindings"].as_array_mut().unwrap() {
        row["reference_function"] = entries[0]["function"].clone();
    }
    for (m, dst, reason) in [
        (partial, "partial", "incomplete or incorrect linked group"),
        (wrong, "wrong", "wrong reference function"),
    ] {
        let (code, out, err) = audit(&m, dst);
        assert_ne!(code, 0, "{out} {err}");
        assert!(format!("{out}{err}").contains(reason), "{out} {err}");
        assert!(!dir.join(dst).join("coverage.json").exists());
    }
}

#[test]
fn wasm_length_fields_bind_all_members_and_reject_a_changed_complement() {
    if !ready() {
        return;
    }
    let dir = artifact(
        "lengths.hl",
        "wasm-lengths",
        &[
            ("bytes", "fields"),
            ("packed", "fields"),
            ("check_bytes", "discrepancy"),
        ],
    );
    let m = manifest(&dir);
    let bindings = m["artifact"]["bindings"].as_array().unwrap();
    assert_eq!(bindings.len(), 5);
    for (ordinal, symbol) in [(2, "unpack"), (3, "check_write")] {
        assert!(bindings
            .iter()
            .any(|b| b["ordinal"] == ordinal && b["symbol"] == symbol));
    }

    // Alter bit 16 of the i64.const before the final i64.xor. Only
    // one payload bit of the signed LEB changes. The same module and
    // function types, operand widths and instruction boundaries remain.
    let path = dir.join("app.wasm");
    let mut bytes = fs::read(&path).unwrap();
    let complement = [0x42, 0x80, 0x80, 0xfc, 0xff, 0x0f, 0x85, 0x0b];
    let at = bytes
        .windows(complement.len())
        .position(|w| w == complement)
        .expect("i64.const 0xffff0000, i64.xor, end");
    bytes[at + 3] ^= 4;
    fs::write(path, bytes).unwrap();
    let (code, out, err) = check(&dir);
    assert_ne!(code, 0, "{out} {err}");
    let report = format!("{out}{err}");
    assert!(
        report.contains("Artifact.lean") && report.contains("comparison of output bits"),
        "{report}"
    );
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn wasm_fixed_codes_bind_packed_results_and_reserved_prefixes() {
    if !ready() {
        return;
    }
    let dir = artifact(
        "fixed_codes.hl",
        "wasm-fixed-codes",
        &[
            ("read_back", "valid_symbol"),
            ("lookup", "decode"),
            ("restore", "field"),
            ("fast_wire", "read_wire"),
        ],
    );
    let path = dir.join("app.wasm");
    let mut bytes = fs::read(&path).unwrap();
    // The first reserved nine-bit prefix is 396. Move the unsigned
    // comparison against 395 by one without changing a section size.
    let guard = [0x42, 0x8b, 0x03, 0x56, 0x0d];
    let at = bytes.windows(guard.len()).position(|w| w == guard).unwrap();
    bytes[at + 1] = 0x8c;
    fs::write(path, bytes).unwrap();
    let (code, out, err) = check(&dir);
    assert_ne!(code, 0, "{out} {err}");
    assert!(
        format!("{out}{err}").contains("Artifact.lean"),
        "{out} {err}"
    );
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn wasm_table_reads_check_both_segment_contents_and_access_coverage() {
    if !ready() {
        return;
    }
    let dir = artifact("postage.hl", "wasm-postage", &[("postage", "quoted")]);
    let path = dir.join("app.wasm");
    let original = fs::read(&path).unwrap();
    let manifest = manifest(&dir);
    let entry = &manifest["artifact"]["entries"][0];
    assert_eq!(
        entry["requires"],
        manifest["artifact"]["bindings"][0]["requires"]
    );
    assert!(entry["requires"].as_str().unwrap().contains("table bytes"));

    // Erasing the assumptions consistently from both rows must still
    // fail against the actual decoder in the imported declaration.
    let report = dir.join("pkg/MANIFEST.json");
    let mut changed = manifest.clone();
    for field in ["entries", "bindings"] {
        changed["artifact"][field][0]
            .as_object_mut()
            .unwrap()
            .remove("requires");
    }
    fs::write(&report, serde_json::to_vec(&changed).unwrap()).unwrap();
    let (code, out, err) = run(
        &[
            "ingest-lean",
            "--fold-imports",
            "--package",
            "pkg",
            "--artifact",
            "app.wasm",
            "-o",
            "missing",
        ],
        &dir,
    );
    assert_ne!(code, 0, "{out} {err}");
    assert!(
        format!("{out}{err}").contains("Wasm value premises"),
        "{out} {err}"
    );
    fs::write(&report, serde_json::to_vec(&manifest).unwrap()).unwrap();

    // A different domain and table layout. First change a fee that the
    // program's main never asks for. Then widen the guard to admit an
    // extra index. The table expression's default zero would agree
    // with the source at that index. The access still needs coverage.
    let prices = [295u64, 305, 410]
        .into_iter()
        .flat_map(u64::to_le_bytes)
        .collect::<Vec<_>>();
    let guard = [0x42, 7, 0x56, 0x0d];
    for (pattern, offset) in [(&prices[..], 8), (&guard[..], 1)] {
        let at = original
            .windows(pattern.len())
            .position(|w| w == pattern)
            .unwrap();
        let mut bytes = original.clone();
        bytes[at + offset] += 1;
        fs::write(&path, bytes).unwrap();
        let (code, out, err) = check(&dir);
        assert_ne!(code, 0, "{out} {err}");
        assert!(
            format!("{out}{err}").contains("Artifact.lean"),
            "{out} {err}"
        );
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn wasm_array_routines_preserve_guarded_stores_and_load_order() {
    if !ready() {
        return;
    }
    let dir = fixture("berths.hl", "wasm-berths");
    let (code, out, err) = run(
        &["build", "main.hl", "--target", "wasm32", "-o", "app.wasm"],
        &dir,
    );
    assert_eq!(code, 0, "{out} {err}");
    let (code, out, err) = check(&dir);
    assert_eq!(code, 0, "{out} {err}");
    let mut package = manifest(&dir);
    let artifact = &mut package["artifact"];
    // The progress law and each linked execution are separate roots.
    assert_eq!(
        artifact["coverage"]["model_only_ordinals"],
        serde_json::json!([0])
    );
    let entries = artifact["buffers"].as_array_mut().unwrap();
    assert_eq!(entries.len(), 2);
    for symbol in ["enter", "trade"] {
        let row = entries.iter().find(|r| r["symbol"] == symbol).unwrap();
        let id = row["function"].as_u64().unwrap();
        assert_eq!(row["abi"], "wasm32");
        assert_eq!(row["theorem"], format!("carries_{id}"));
        assert_eq!(row["source"], format!("source_{id}"));
    }

    // A report cannot omit the premise about the declared arrays.
    let report = dir.join("pkg/MANIFEST.json");
    let original = fs::read(&report).unwrap();
    entries[0]["requires"].as_array_mut().unwrap().pop();
    fs::write(&report, serde_json::to_vec(&package).unwrap()).unwrap();
    let (code, out, err) = run(
        &[
            "ingest-lean",
            "--fold-imports",
            "--package",
            "pkg",
            "--artifact",
            "app.wasm",
            "-o",
            "wrong",
        ],
        &dir,
    );
    assert_ne!(code, 0, "{out} {err}");
    assert!(
        format!("{out}{err}").contains("buffer contract"),
        "{out} {err}"
    );
    fs::write(report, original).unwrap();

    // Replace an unsigned range check by a signed check (accepts
    // negative indices), then redirect the last cell to its neighbor.
    let path = dir.join("app.wasm");
    let original = fs::read(&path).unwrap();
    for (pattern, offset, value) in [
        ([0x42, 4, 0x5a, 0x0d], 2, 0x59),
        ([0x41, 24, 0x6a, 0x22], 1, 16),
    ] {
        let at = original
            .windows(pattern.len())
            .position(|w| w == pattern)
            .unwrap();
        let mut bytes = original.clone();
        bytes[at + offset] = value;
        fs::write(&path, bytes).unwrap();
        let (code, out, err) = check(&dir);
        assert_ne!(code, 0, "{out} {err}");
        assert!(
            format!("{out}{err}").contains("ordered routine"),
            "{out} {err}"
        );
    }
    // A missing private symbol leaves only its own row open. The
    // untouched function still owes the complete byte-memory proof.
    let mut missing = original;
    let at = missing.windows(6).position(|w| w == b"\x05enter").unwrap();
    missing[at + 1] = b'E';
    fs::write(&path, missing).unwrap();
    let (code, out, err) = check(&dir);
    assert_eq!(code, 0, "{out} {err}");
    let package = manifest(&dir);
    let rows = package["artifact"]["buffers"].as_array().unwrap();
    assert!(rows
        .iter()
        .any(|r| r["symbol"] == "trade" && r["status"] == "linked"));
    assert!(rows
        .iter()
        .any(|r| r["symbol"] == "enter" && r["status"] == "open" && r.get("theorem").is_none()));
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn wasm_overlap_reloads_the_word_just_written_and_checks_errors_in_order() {
    if !ready() {
        return;
    }
    let dir = fixture("back_reference.hl", "wasm-overlap");
    let (code, out, err) = run(
        &["build", "main.hl", "--target", "wasm32", "-o", "app.wasm"],
        &dir,
    );
    assert_eq!(code, 0, "{out} {err}");
    let (code, out, err) = check(&dir);
    assert_eq!(code, 0, "{out} {err}");
    let package = manifest(&dir);
    let a = &package["artifact"];
    assert_eq!(a["coverage"]["model_only_ordinals"], serde_json::json!([0]));
    let routine = &a["buffers"][0];
    assert_eq!(routine["symbol"], "expand");
    assert_eq!(routine["status"], "linked");
    assert_eq!(routine["registers"], serde_json::json!([1, 2, 3]));

    // For distance one, the second load must see the first store.
    // At a malformed distance the length error must not win, even if
    // the length is also malformed. Both changes are valid Wasm.
    let path = dir.join("app.wasm");
    let original = fs::read(&path).unwrap();
    for (pattern, replacement) in [
        (&[0x41, 5, 0x20, 5, 0x6b, 0x41, 3, 0x74][..], 4),
        (&[0x42, 0x7f, 0x21, 4, 0x20, 0][..], 0x7e),
    ] {
        let mut matches = original
            .windows(pattern.len())
            .enumerate()
            .filter(|(_, w)| *w == pattern);
        let (at, _) = matches.next().unwrap();
        assert!(matches.next().is_none());
        let mut bytes = original.clone();
        bytes[at + 1] = replacement;
        fs::write(&path, bytes).unwrap();
        let (code, out, err) = check(&dir);
        assert_ne!(code, 0, "{out} {err}");
        assert!(
            format!("{out}{err}").contains("ordered routine"),
            "{out} {err}"
        );
    }
    fs::remove_dir_all(dir).unwrap();
}
