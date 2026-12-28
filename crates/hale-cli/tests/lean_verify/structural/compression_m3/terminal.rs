//! A terminal case can consume a deep cursor without using the
//! contents of the allowance. The two arguments are still distinct.
use super::{
    audit_clean, check, copy_deflate, fs, lake, project, repo, run, scratch, Command, Path,
};

fn dynamic(dir: &Path) -> String {
    let base = repo().join("tests/lean/verification");
    copy_deflate(dir);
    fs::copy(
        base.join("interleaved_runs.hl"),
        dir.join("interleaved_runs.hl"),
    )
    .unwrap();
    fs::read_to_string(base.join("dynamic_runs.hl")).unwrap()
}

#[test]
fn a_dynamic_final_match_uses_the_previous_blocks_history() {
    let dir = scratch("m3-dynamic-final");
    let src = dynamic(&dir);
    let proof = check(&dir, &src);
    assert!(proof.contains("have consumed : 0 + 104 ≤ rank fuel"));
    let m: serde_json::Value =
        serde_json::from_slice(&fs::read(dir.join("pkg/MANIFEST.json")).unwrap()).unwrap();
    let bounds = m["sequence_bounds"].as_array().unwrap();
    for i in 1..=4 {
        assert!(bounds
            .iter()
            .any(|r| r["ordinal"] == i && r["argument"] == 1 && r["word_fit"].is_object()));
    }
    audit_clean(&dir, "pkg", "audit", 16);
    let (code, out, err) = run(&["run", "--lean-derive", "main.hl"], &dir);
    assert_eq!(code, 0, "{out} {err}");
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn the_dynamic_writer_reaches_both_streaming_readers_with_the_original_limit() {
    let dir = scratch("m3-dynamic-stream");
    super::mixed_decoder(&dir);
    fs::write(
        dir.join("unaligned_widths.hl"),
        super::unaligned_widths(&dir),
    )
    .unwrap();
    let base = repo().join("tests/lean/verification");
    for file in [
        "interleaved_runs.hl",
        "dynamic_runs.hl",
        "unaligned_decoder.hl",
        "dynamic_stream.hl",
    ] {
        fs::copy(base.join(file), dir.join(file)).unwrap();
    }
    let m = super::project_entry(
        &dir,
        "dynamic_stream.hl",
        true,
        78,
        &(0..78).collect::<Vec<_>>(),
    );
    let bounds = m["sequence_bounds"].as_array().unwrap();
    assert_eq!(bounds.len(), 40);
    assert_eq!(
        bounds.iter().filter(|r| r["word_fit"].is_object()).count(),
        27
    );
    for (i, name) in ["everyFrame", "output", "online", "singlePass", "batch"]
        .iter()
        .enumerate()
    {
        assert_eq!(m["theorems"][i]["name"], *name);
        assert!(bounds
            .iter()
            .any(|r| r["ordinal"] == i && r["argument"] == 1 && r["word_fit"].is_object()));
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn unused_padding_and_an_absent_distance_have_different_observations() {
    let dir = scratch("m3-dynamic-mutations");
    let src = dynamic(&dir);
    // Bit 7 is padding. Bit 3 changes the distance alphabet.
    let last = "put(25,";
    assert_eq!(src.matches(last).count(), 1);
    project(
        &dir,
        &src.replace(last, "put(153,"),
        true,
        16,
        &(0..16).collect::<Vec<_>>(),
    );
    for (from, to, preserved, label) in [
        (last, "put(17,", 2, "agreement"),
        ("put(13, put(192", "put(12, put(192", 2, "agreement"),
        (
            "inflate(send(xs), n)",
            "inflate(send(xs), n + 1)",
            0,
            "sequence",
        ),
    ] {
        assert_eq!(src.matches(from).count(), 1);
        let keep: Vec<_> = std::iter::once(preserved).chain(5..16).collect();
        let m = project(&dir, &src.replace(from, to), true, 16, &keep);
        assert_eq!(m["theorems"][0]["name"], label);
        assert!(m["not_emitted"]
            .as_array()
            .unwrap()
            .iter()
            .all(|row| row["verdict"] == "uncertified"));
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_missing_dynamic_end_code_preserves_the_prefix_and_earlier_output_limit() {
    let dir = scratch("m3-dynamic-no-end");
    copy_deflate(&dir);
    let src = fs::read_to_string(repo().join("tests/lean/verification/stored_faults.hl")).unwrap();
    // Existing malformed continuation from check-fixed-block.py.
    // Replace the final reserved block with a dictionary lacking 256.
    let mut bytes = "Octets { node: Item::End }".to_owned();
    for x in [5, 192, 183, 13, 0, 0, 12, 195, 48, 242, 255, 171, 1]
        .into_iter()
        .rev()
    {
        bytes = format!("put({x}, {bytes})");
    }
    let old = "put(7, Octets { node: Item::End })";
    assert_eq!(src.matches(old).count(), 1);
    let proof = check(&dir, &src.replace(old, &bytes));
    assert!(proof.contains("have consumed : 0 + 104 ≤ rank fuel"));
    audit_clean(&dir, "pkg", "audit", 11);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_terminal_fold_keeps_the_two_offsets_and_cannot_read_the_allowance() {
    let dir = scratch("m3-meter-offsets");
    let src = fs::read_to_string(repo().join("tests/lean/verification/meter_page.hl")).unwrap();
    project(&dir, &src, false, 1, &[]);
    let proof = check(&dir, &src);
    let rank = "0 + 129 ≤ rank fuel";
    assert!(proof.contains(rank));
    audit_clean(&dir, "pkg", "audit", 1);
    let (code, out, err) = run(&["run", "--lean-derive", "main.hl"], &dir);
    assert_eq!(code, 0, "{out} {err}");
    if let Some(lake) = lake() {
        // The goal is unchanged. Changing only the measured length
        // should fail at the exact equality with the source cursor.
        let changed = proof.replace(rank, "0 + 128 ≤ rank fuel");
        fs::write(dir.join("ShortPage.lean"), changed).unwrap();
        let output = Command::new(lake)
            .args(["env", "lean", "../ShortPage.lean"])
            .current_dir(dir.join("pkg"))
            .output()
            .unwrap();
        let log = String::from_utf8_lossy(&output.stdout);
        assert!(
            !output.status.success() && log.contains("error:") && log.contains("budget"),
            "{log}"
        );
    }
    for (from, to, verdict) in [
        (
            "accumulate(tail(xs), 3)",
            "accumulate(tail(xs), -4)",
            "uncertified",
        ),
        (
            "accumulate(tail(xs), 3)",
            "accumulate(tail(xs), spare + 3)",
            "uncertified",
        ),
        ("Scale(124, 131)", "Scale(124, 124)", "uncertified"),
        (
            "word(half(half(Page { data: Cell::End })), 0)",
            "Page { data: Cell::End }",
            "violated",
        ),
    ] {
        assert_eq!(src.matches(from).count(), 1);
        let m = project(&dir, &src.replace(from, to), true, 1, &[]);
        assert_eq!(m["not_emitted"][0]["verdict"], verdict);
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_concrete_value_too_deep_for_kernel_replay_stays_open() {
    let dir = scratch("m3-meter-depth");
    let src = fs::read_to_string(repo().join("tests/lean/verification/meter_page.hl")).unwrap();
    let mut functions = String::new();
    let mut name = "half".to_owned();
    for i in 0..4 {
        functions.push_str(&format!(
            "fn page{i}(t: Page) -> Page {{ return {name}({name}(t)); }}\n"
        ));
        name = format!("page{i}");
    }
    // The offsets are correct for the 2,048-word page. A stackless
    // evaluation alone cannot justify a replayable certificate.
    let deep = src
        .replace("fn record(", &format!("{functions}fn record("))
        .replace("half(half(Page", "page3(page3(Page")
        .replace("Scale(124, 131)", "Scale(2044, 2051)");
    let m = project(&dir, &deep, true, 1, &[]);
    assert_eq!(m["not_emitted"][0]["verdict"], "uncertified");
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_symbolic_producer_guard_must_preserve_the_measured_cursor() {
    let base = repo().join("tests/lean/verification");
    for (file, cell, tail, verdict) in [
        (
            "meter_page.hl",
            "word(word(record(t), x), 1)",
            "record(t)",
            "uncertified",
        ),
        (
            "journal_cursor.hl",
            "write(write(publish(t), x), 1)",
            "publish(t)",
            "violated",
        ),
    ] {
        let dir = scratch("m3-guarded-length");
        let src = fs::read_to_string(base.join(file)).unwrap();
        assert_eq!(src.matches(cell).count(), 1);
        let guarded = |test: &str, other: &str| {
            src.replace(cell, &format!("if {test} {{ {cell} }} else {{ {other} }}"))
        };
        check(&dir, &guarded("x == x", tail));
        let proof = check(&dir, &guarded("x > 33", cell));
        // Even after simplifying the guard, the original premise must
        // justify the length. No inequality may be assumed for the tail.
        let rank = "rank (cursor x2) + 2 ≤ rank fuel";
        assert!(proof.contains(rank));
        if let Some(lake) = lake() {
            let changed = proof.replacen(rank, "rank (cursor x2) + 3 ≤ rank fuel", 1);
            fs::write(dir.join("Longer.lean"), changed).unwrap();
            let output = Command::new(lake)
                .args(["env", "lean", "../Longer.lean"])
                .current_dir(dir.join("pkg"))
                .output()
                .unwrap();
            let log = String::from_utf8_lossy(&output.stdout);
            assert!(
                !output.status.success() && log.contains("error:") && log.contains("rank fuel"),
                "{log}"
            );
        }
        let m = project(&dir, &guarded("x > 33", tail), true, 1, &[]);
        assert_eq!(m["not_emitted"][0]["verdict"], verdict);
        fs::remove_dir_all(dir).unwrap();
    }
}
