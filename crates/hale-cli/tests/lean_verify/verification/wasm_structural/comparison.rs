//! Distinct retained readers, one input and the original observation.
use super::*;
use serde_json::json;

fn measurements(tag: &str) -> PathBuf {
    let dir = fixture("paired_readings.hl", tag);
    build_derived(&dir);
    execute(&dir, 180, 0);
    dir
}

#[test]
fn both_entries_use_the_same_readings_including_incomplete_samples() {
    if !available() {
        return;
    }
    let dir = measurements("wasm-paired-readings");
    let (code, out, err) = verify(&dir);
    assert_eq!(code, 0, "{out} {err}");
    let m = manifest(&dir);
    let rows = m["artifact"]["bindings"].as_array().unwrap();
    assert_eq!(rows.len(), 1);
    let row = &rows[0];
    assert_eq!(row["symbol"], "sample");
    assert_eq!(row["capacity"], "c_0_capacity");
    let peer = &row["reader_comparison"];
    assert_eq!(peer["symbol"], "collect");
    assert_eq!(peer["initial_words"], json!([0]));
    assert_eq!(
        peer["theorem"],
        format!("c_0_f{}_observed", row["function"])
    );
    audit_results(&dir, "app.wasm", &m, "both", None);
    let mut substituted = m.clone();
    substituted["artifact"]["bindings"][0]["theorem"] = peer["theorem"].clone();
    audit_results(
        &dir,
        "app.wasm",
        &substituted,
        "standalone",
        Some("cannot certify another role"),
    );
    for (key, replacement) in [
        ("worker", row["structural_worker"].clone()),
        ("observer", peer["adapter"].clone()),
        ("theorem", row["theorem"].clone()),
    ] {
        let mut wrong = m.clone();
        wrong["artifact"]["bindings"][0]["reader_comparison"][key] = replacement;
        let reason = if key == "theorem" {
            "invalid reader comparison"
        } else {
            "recursive image evidence mismatch"
        };
        audit_results(&dir, "app.wasm", &wrong, key, Some(reason));
    }
}

#[test]
fn missing_second_entry_keeps_the_bounded_result() {
    if !available() {
        return;
    }
    let dir = measurements("wasm-paired-missing");
    // The code is intact, but that private name no longer resolves.
    let bytes = fs::read(dir.join("app.wasm")).unwrap();
    mutate_word(&dir, &bytes, b"\x07collect", 1, b'X');
    execute(&dir, 180, 0);
    let (code, out, err) = verify(&dir);
    assert_eq!(code, 0, "{out} {err}");
    let m = manifest(&dir);
    let b = &m["artifact"]["bindings"][0];
    assert_eq!(b["symbol"], "sample");
    assert_eq!(b["capacity"], "c_0_capacity");
    assert!(b.get("reader_comparison").is_none());
    audit_results(&dir, "app.wasm", &m, "bounded_only", None);
}

#[test]
fn a_changed_full_reader_keeps_the_sample_total_but_loses_agreement() {
    if !available() {
        return;
    }
    let dir = measurements("wasm-paired-change");
    // Both example values are even. Drop the low bit only in the
    // full reader. The bounded worker and the reference stay intact.
    let mut bytes = fs::read(dir.join("app.wasm")).unwrap();
    let masks = bytes
        .windows(4)
        .enumerate()
        .filter_map(|(i, w)| (w == [0x42, 0xff, 0x1f, 0x83]).then_some(i))
        .collect::<Vec<_>>();
    assert_eq!(masks.len(), 2);
    bytes[masks[0] + 1] = 0xfe;
    fs::write(dir.join("app.wasm"), bytes).unwrap();
    execute(&dir, 180, 0);
    let (code, out, err) = verify(&dir);
    assert_ne!(code, 0, "{out} {err}");
    let row = &manifest(&dir)["artifact"]["bindings"][0];
    assert_eq!(row["reader_comparison"]["symbol"], "collect");
    let script = fs::read_to_string(dir.join("pkg/Artifact.lean")).unwrap();
    let before = script
        .split_once(&format!("namespace LinkedMap0_{}.Reader", row["function"]))
        .unwrap()
        .0;
    let start = before.lines().count();
    let log = format!("{out}{err}");
    assert!(
        log.lines()
            .filter_map(|s| s
                .split_once("Artifact.lean:")?
                .1
                .split(':')
                .next()?
                .parse::<usize>()
                .ok())
            .any(|line| line > start),
        "{log}"
    );
}
