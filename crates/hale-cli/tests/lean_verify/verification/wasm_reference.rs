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
    assert!(entry["requires"].as_str().unwrap().contains("table bytes"));

    // A different domain and table layout. First change a fee that the
    // program's main never asks for. Then widen the guard to admit an
    // extra index. Recheck each edited artifact against the same source.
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
