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
    assert!(m["artifact"].get("byte_transfers").is_none());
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

// This history retains arbitrary words. Publication requires a separate
// premise about the input. A successful command cannot discharge it.
#[test]
fn retained_readings_require_byte_fit_before_caller_publication() {
    if !available() {
        return;
    }
    let dir = fixture("ring_telemetry.hl", "wasm-history-publication");
    let path = dir.join("main.hl");
    let src = fs::read_to_string(&path).unwrap();
    let (prefix, _) = src.split_once("claims {").unwrap();
    let law = r#"claims { saved: require refines(all trimSteps, dropOldestSpec); }
fn tally(log: Readings) -> Int {
    return match log.node {
        SampleCell::Empty -> 0,
        SampleCell::Push(x, rest) -> x + tally(rest),
    };
}
fn main() {
    let end = Readings { node: SampleCell::Empty };
    let samples = pushReading(511, pushReading(3, end));
    println(tally(trimmedDrop(samples, 3)) + tally(trimmedDrop(samples, 2)));
}"#;
    fs::write(&path, format!("{prefix}{law}\n")).unwrap();
    build_derived(&dir);
    execute(&dir, 1025, 0);
    let (code, out, err) = verify(&dir);
    assert_eq!(code, 0, "{out} {err}");
    let m = manifest(&dir);
    let a = &m["artifact"];
    let bound = &m["sequence_bounds"][0];
    assert!(bound.get("word_fit").is_none());
    assert_eq!(
        bound["conditional_word_fit"]["requires"],
        json!([
            {"argument":0,"predicate":"exact_words"}
        ])
    );
    let transfers = a["byte_transfers"].as_array().unwrap();
    assert_eq!(transfers.len(), 1);
    let t = &transfers[0];
    assert_eq!(t["scope"], "caller");
    assert_eq!(t["bits"], 32);
    assert_eq!(t["binding"], a["bindings"][0]["theorem"]);
    audit_results(&dir, "app.wasm", &m, "checked", None);
    let graph: serde_json::Value =
        serde_json::from_slice(&fs::read(dir.join("checked/coverage.json")).unwrap()).unwrap();
    assert_eq!(
        graph["package"]["claim_rows"][0]["byte_transfers"],
        a["byte_transfers"]
    );
    assert!(graph["roots"].as_array().unwrap().contains(&t["theorem"]));
    for (key, value) in [
        ("scope", json!("linked_stores")),
        ("bits", json!(64)),
        ("requires", json!(["address_and_room_fit"])),
        ("theorem", t["binding"].clone()),
    ] {
        let mut bad = m.clone();
        bad["artifact"]["byte_transfers"][0][key] = value;
        audit_results(
            &dir,
            "app.wasm",
            &bad,
            key,
            Some("invalid publication contract"),
        );
    }
    let mut unguarded = m.clone();
    unguarded["sequence_bounds"][0]
        .as_object_mut()
        .unwrap()
        .remove("conditional_word_fit");
    audit_results(
        &dir,
        "app.wasm",
        &unguarded,
        "unguarded",
        Some("invalid publication evidence"),
    );
    let mut substituted = m.clone();
    substituted["artifact"]["bindings"][0]["theorem"] = t["theorem"].clone();
    audit_results(
        &dir,
        "app.wasm",
        &substituted,
        "substituted",
        Some("cannot certify another role"),
    );

    // Keep the proof valid and all named dependencies intact. Even so,
    // an extra restriction on the caller's offset changes the contract.
    let artifact = dir.join("pkg/Artifact.lean");
    let source = fs::read_to_string(&artifact).unwrap();
    let (prefix, body) = source.split_once(t["theorem"].as_str().unwrap()).unwrap();
    let restricted = body
        .replacen("∀ m b off, Fits 32", "∀ m b off, off = 0 → Fits 32", 1)
        .replacen("m b off fit", "m b off _zero fit", 1);
    assert!(restricted.contains("off = 0 → Fits 32"));
    let changed = format!("{prefix}{}{restricted}", t["theorem"].as_str().unwrap());
    reject_restriction(&dir, &m, &changed);
}

fn reject_restriction(dir: &Path, m: &serde_json::Value, changed: &str) {
    let artifact = dir.join("pkg/Artifact.lean");
    let digest: String = openssl::sha::sha256(changed.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    let mut restricted = m.clone();
    restricted["files"]["Artifact.lean"] = digest.into();
    fs::write(artifact, changed).unwrap();
    audit_results(
        dir,
        "app.wasm",
        &restricted,
        "offset",
        Some("structural observations against the imported package"),
    );
}

#[test]
fn masked_measurements_discharge_the_byte_premise_for_all_readings() {
    if !available() {
        return;
    }
    let dir = fixture("paired_readings.hl", "wasm-measurement-bytes");
    let path = dir.join("main.hl");
    let original = fs::read_to_string(&path).unwrap();
    // Both readers retain the low eight bits. Their printed observations
    // agree with the wider program, which lacks a byte guarantee.
    fs::write(path, original.replace("4095", "255")).unwrap();
    build_derived(&dir);
    execute(&dir, 180, 0);
    let (code, out, err) = verify(&dir);
    assert_eq!(code, 0, "{out} {err}");
    let m = manifest(&dir);
    let a = &m["artifact"];
    assert!(m["sequence_bounds"][0].get("word_fit").is_some());
    assert_eq!(
        a["byte_transfers"][0]["requires"],
        json!(["address_and_room_fit"])
    );
    assert_eq!(
        a["byte_transfers"][0]["binding"],
        a["bindings"][0]["theorem"]
    );
    audit_results(&dir, "app.wasm", &m, "checked", None);
    let mut missing = m.clone();
    missing["sequence_bounds"][0]
        .as_object_mut()
        .unwrap()
        .remove("word_fit");
    audit_results(
        &dir,
        "app.wasm",
        &missing,
        "missing",
        Some("invalid publication evidence"),
    );
    // Removing the optional publication still permits the ordinary bound.
    missing["artifact"]
        .as_object_mut()
        .unwrap()
        .remove("byte_transfers");
    audit_results(&dir, "app.wasm", &missing, "bounded", None);
}

#[test]
fn the_reader_runs_on_the_sources_actual_arguments() {
    if !available() {
        return;
    }
    let dir = fixture("paired_readings.hl", "wasm-source-observation");
    let path = dir.join("main.hl");
    let src = fs::read_to_string(&path).unwrap();
    let (prefix, _) = src.split_once("fn main()").unwrap();
    let caller = r#"fn prepare(xs: Samples) -> Samples { return put(5, put(300, xs)); }
fn label(log: Log) -> Log { return Log { row: Row::Reading(9, log) }; }
fn observe(xs: Samples, n: Int) -> Log {
    return label(recording(prepare(xs), n));
}
fn forward(xs: Samples, n: Int) -> Log { return observe(put(3, put(12, xs)), n); }
fn optional(xs: Samples, n: Int) -> Log {
    return if n == 0 { Log { row: Row::Done } } else { recording(prepare(xs), n) };
}
fn main() {
    let end = Samples { item: Item::End };
    let readings = put(7, put(50, put(9, put(100, end))));
    println(total(forward(readings, 4)) + total(optional(readings, 0)));
}
"#;
    fs::write(&path, format!("{}{caller}", prefix.replace("4095", "255"))).unwrap();
    build_derived(&dir);
    execute(&dir, 215, 0);
    let (code, out, err) = verify(&dir);
    assert_eq!(code, 0, "{out} {err}");
    let m = manifest(&dir);
    let a = &m["artifact"];
    let table = m["structural_projections"][0]["functions"]
        .as_array()
        .unwrap();
    let index = |name: &str| table.iter().find(|f| f["name"] == name).unwrap()["index"].clone();
    let sites = a["byte_transfers"][0]["source_calls"].as_array().unwrap();
    let find = |name: &str| sites.iter().position(|s| s["path"][0] == index(name));
    assert_eq!(sites.len(), 2);
    let outer = find("forward").unwrap();
    let inner = find("observe").unwrap();
    assert_eq!(
        sites[outer]["path"],
        json!([index("forward"), index("observe")])
    );
    assert_eq!(sites[inner]["path"], json!([index("observe")]));
    assert_eq!(find("optional"), None);
    assert_eq!(a["bindings"].as_array().unwrap().len(), 1);
    audit_results(&dir, "app.wasm", &m, "actual", None);

    // The callee and returned word of the closed command are identical.
    // Omitting an intermediate frame still loses the source use.
    let mut shortcut = m.clone();
    shortcut["artifact"]["byte_transfers"][0]["source_calls"][outer]["path"] =
        json!([index("forward")]);
    audit_results(
        &dir,
        "app.wasm",
        &shortcut,
        "shortcut",
        Some("structural observations against the imported package"),
    );
    let mut promoted = m.clone();
    promoted["artifact"]["bindings"][0]["theorem"] = sites[inner]["theorem"].clone();
    audit_results(
        &dir,
        "app.wasm",
        &promoted,
        "promoted",
        Some("cannot certify another role"),
    );
    let mut target = m.clone();
    target["artifact"]["byte_transfers"][0]["source_calls"][inner]["scope"] = json!("target");
    audit_results(
        &dir,
        "app.wasm",
        &target,
        "scope",
        Some("invalid source reader use"),
    );
}

#[test]
fn published_history_needs_the_actual_producers_byte_invariant() {
    if !available() {
        return;
    }
    let law = r#"claims { saved: require refines(all trimSteps, dropOldestSpec); }
fn tally(log: Readings) -> Int {
    return match log.node {
        SampleCell::Empty -> 0,
        SampleCell::Push(x, rest) -> x + tally(rest),
    };
}
fn untilMarker(log: Readings) -> Readings {
    return match log.node {
        SampleCell::Empty -> Readings { node: SampleCell::Empty },
        SampleCell::Push(x, rest) -> if x == 0 {
            Readings { node: SampleCell::Empty }
        } else {
            Readings { node: SampleCell::Push(x, untilMarker(rest)) }
        },
    };
}
fn publishLatest(log: Readings, n: Int) -> Readings {
    return untilMarker(trimmedDrop(clampReadings(log), n));
}
fn main() {
    let end = Readings { node: SampleCell::Empty };
    let samples = pushReading(45, pushReading(3, end));
    println(tally(publishLatest(samples, 3)) + tally(publishLatest(samples, 2)));
}"#;
    for (tag, mask, word) in [
        ("prepared-history", "255", "x"),
        ("rewritten-history", "255", "x & 63"),
        ("wide-history", "4095", "x"),
    ] {
        let dir = fixture("ring_telemetry.hl", tag);
        let path = dir.join("main.hl");
        let src = fs::read_to_string(&path).unwrap();
        let (prefix, _) = src.split_once("claims {").unwrap();
        let prefix = prefix.replace(
            "x & 255, clampReadings",
            &format!("x & {mask}, clampReadings"),
        );
        let law = law.replace("Push(x, untilMarker", &format!("Push({word}, untilMarker"));
        fs::write(&path, format!("{prefix}{law}\n")).unwrap();
        build_derived(&dir);
        execute(&dir, 93, 0);
        let (code, out, err) = verify(&dir);
        assert_eq!(code, 0, "{out} {err}");
        let m = manifest(&dir);
        let row = &m["artifact"]["byte_transfers"][0];
        assert_eq!(row["requires"][0], "conditional_word_fit");
        let site = &row["source_calls"][0];
        assert_eq!(site["scope"], "source");
        audit_results(&dir, "app.wasm", &m, "actual", None);
        // All sample values fit both masks. Only the first mask works
        // on every possible input to the reader's producer.
        if mask != "255" {
            assert!(site.get("prepared").is_none());
            continue;
        }
        let functions = m["structural_projections"][0]["functions"]
            .as_array()
            .unwrap();
        let index =
            |name: &str| functions.iter().find(|f| f["name"] == name).unwrap()["index"].clone();
        let ready = &site["prepared"];
        assert_eq!(ready["producer"], index("clampReadings"));
        assert_eq!(ready["requires"], json!(["address_and_room_fit"]));
        // Changing a returned word loses only the prefix proof.
        // Publication of the reader result remains valid.
        assert_eq!(ready.get("delivery").is_some(), word == "x");
        let mut wrong = m.clone();
        wrong["artifact"]["byte_transfers"][0]["source_calls"][0]["prepared"]["producer"] =
            index("keepRecent");
        audit_results(
            &dir,
            "app.wasm",
            &wrong,
            "wrong",
            Some("missing producer dependencies"),
        );
        let mut promoted = m.clone();
        let result = ready.get("delivery").unwrap_or(&ready["theorem"]);
        promoted["artifact"]["bindings"][0]["theorem"] = result.clone();
        audit_results(
            &dir,
            "app.wasm",
            &promoted,
            "promoted",
            Some("cannot certify another role"),
        );
        // A valid proof restricted to a single horizon no longer
        // promises publication for every call.
        let artifact = fs::read_to_string(dir.join("pkg/Artifact.lean")).unwrap();
        let name = result.as_str().unwrap();
        let (before, after) = artifact.split_once(&format!("theorem {name}")).unwrap();
        let restricted = after.replacen(
            "(x1 : BitVec 64) :",
            "(x1 : BitVec 64) (_only : x1 = 2#64) :",
            1,
        );
        assert_ne!(after, restricted);
        reject_restriction(&dir, &m, &format!("{before}theorem {name}{restricted}"));
    }
}
