//! A producer can require a different number of reader iterations per
//! constructor. The cursor must be exactly the one at the next boundary.
use super::{
    audit_clean, check, copy_deflate, fs, lake, project, repo, reverse_laws, run, scratch, Command,
};

#[test]
fn overlapping_copies_cross_blocks_and_finish_at_the_first_unread_bit() {
    let dir = scratch("m3-interleaved-runs");
    copy_deflate(&dir);
    let src =
        fs::read_to_string(repo().join("tests/lean/verification/interleaved_runs.hl")).unwrap();
    let proof = check(&dir, &reverse_laws(&src));
    for part in [
        "have consumed : rank (cursor x2) + 48 ≤ rank fuel",
        "have consumed : rank (cursor x2) + 72 ≤ rank fuel",
        "have enough : rank (cursor x2) + 2 ≤ rank fuel",
        "have enough : 0 + 2 ≤ rank fuel",
        "have enough := Nat.le_of_succ_le_succ enough",
    ] {
        assert!(proof.contains(part), "missing {part}");
    }
    audit_clean(&dir, "pkg", "audit", 11);
    let (code, out, err) = run(&["run", "--lean-derive", "main.hl"], &dir);
    assert_eq!(code, 0, "{out} {err}");
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn unaligned_decoder_and_original_readers_have_identical_bounded_observations() {
    let dir = scratch("m3-interleaved-stream");
    super::mixed_decoder(&dir);
    fs::write(
        dir.join("unaligned_widths.hl"),
        super::unaligned_widths(&dir),
    )
    .unwrap();
    let base = repo().join("tests/lean/verification");
    for file in ["interleaved_runs.hl", "unaligned_decoder.hl"] {
        fs::copy(base.join(file), dir.join(file)).unwrap();
    }
    let src = fs::read_to_string(base.join("interleaved_stream.hl")).unwrap();
    let m = project(&dir, &src, true, 72, &(0..72).collect::<Vec<_>>());
    let bounds = m["sequence_bounds"].as_array().unwrap();
    assert_eq!(bounds.len(), 35);
    assert_eq!(
        bounds.iter().filter(|b| b["word_fit"].is_object()).count(),
        22
    );
    for (i, name) in [
        "everyFrame",
        "output",
        "online",
        "batch",
        "writer::outcomes",
        "writer::agreement",
    ]
    .iter()
    .enumerate()
    {
        assert_eq!(m["theorems"][i]["name"], *name);
        assert!(bounds
            .iter()
            .any(|b| b["ordinal"] == i && b["argument"] == 1 && b["word_fit"].is_object()));
    }
    let p = m["structural_projections"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["ordinal"] == 1)
        .unwrap();
    let funcs = p["functions"].as_array().unwrap();
    for name in ["unaligned", "afterCopy", "payload", "checkedWindowed"] {
        assert!(
            funcs.iter().any(|f| f["name"]
                .as_str()
                .is_some_and(|n| n.ends_with(&format!("__{name}")))),
            "{name}"
        );
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn arbitrary_payloads_mix_single_blocks_and_groups_with_three_reader_steps() {
    let dir = scratch("m3-grouped-blocks");
    copy_deflate(&dir);
    let base = repo().join("tests/lean/verification");
    fs::copy(
        base.join("distance_writer.hl"),
        dir.join("distance_writer.hl"),
    )
    .unwrap();
    let src = fs::read_to_string(base.join("grouped_blocks.hl")).unwrap();
    let m = project(
        &dir,
        &reverse_laws(&src),
        true,
        23,
        &(0..23).collect::<Vec<_>>(),
    );
    let proof = super::equation_sources(&dir, &m);
    for part in [
        "have consumed : rank (cursor x2) + 112 ≤ rank fuel",
        "have enough : rank (cursor x2) + 3 ≤ rank fuel",
        "have consumed : rank (cursor x2) + 48 ≤ rank fuel",
    ] {
        assert!(proof.contains(part), "missing {part}");
    }
    let row = m["theorems"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["name"] == "output")
        .unwrap();
    assert!(m["sequence_bounds"]
        .as_array()
        .unwrap()
        .iter()
        .any(|b| b["ordinal"] == row["ordinal"]
            && b["argument"] == 1
            && b["word_fit"].is_object()));
    let (code, out, err) = run(&["run", "--lean-derive", "main.hl"], &dir);
    assert_eq!(code, 0, "{out} {err}");

    // A final bit on the alignment block loses the unread suffix.
    // The two readers still agree. The original grouper and all of
    // its single-block comparisons are independent of this change.
    let bad = src.replace("put(2, put(2, put(0,", "put(2, put(2, put(64,");
    assert_ne!(bad, src);
    let m = project(&dir, &bad, true, 23, &(3..23).collect::<Vec<_>>());
    assert_eq!(m["theorems"][0]["name"], "agreement");
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn successive_samples_use_three_distinct_remaining_allowances() {
    let dir = scratch("m3-channels");
    let src =
        fs::read_to_string(repo().join("tests/lean/verification/channel_batches.hl")).unwrap();
    project(&dir, &src, false, 1, &[]);
    let proof = check(&dir, &src);
    audit_clean(&dir, "pkg", "audit", 1);
    let (code, out, err) = run(&["run", "--lean-derive", "main.hl"], &dir);
    assert_eq!(code, 0, "{out} {err}");
    let decrease = "rank (cursor x4) + 3 ≤ rank fuel";
    assert!(proof.contains(decrease));
    assert!(proof.contains("have next := ih x9"));
    if let Some(lake) = lake() {
        // The first two inequalities are valid. The third step is
        // missing a unit, although the public equality is unchanged.
        let changed = proof
            .replace(decrease, &decrease.replace("+ 3", "+ 2"))
            .replace("show 3 ≤ 6 by decide", "show 2 ≤ 6 by decide");
        fs::write(dir.join("TooFew.lean"), changed).unwrap();
        let output = Command::new(lake)
            .args(["env", "lean", "../TooFew.lean"])
            .current_dir(dir.join("pkg"))
            .output()
            .unwrap();
        let log = String::from_utf8_lossy(&output.stdout);
        assert!(
            !output.status.success() && log.contains("error:") && log.contains("enough"),
            "{log}"
        );
    }
    for (from, to) in [
        (
            "sample(b, sample(c, record(t)))",
            "sample(c, sample(b, record(t)))",
        ),
        ("sample(b, sample(c, record(t)))", "sample(b, record(t))"),
        ("value(rest(xs)) + 1", "value(rest(xs)) + ignored"),
        (
            "read(remaining, rest(rest(xs)))",
            "read(remaining, rest(xs))",
        ),
    ] {
        assert_eq!(src.matches(from).count(), 1);
        let m = project(&dir, &src.replace(from, to), true, 1, &[]);
        assert_eq!(m["not_emitted"][0]["verdict"], "violated");
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn mapped_measurements_reuse_only_the_original_child_call() {
    let dir = scratch("m3-grouped-mapping");
    let src =
        fs::read_to_string(repo().join("tests/lean/verification/channel_batches.hl")).unwrap();
    // Move the increment from the reader to a separate traversal over
    // the emitted stream. The end marker is incremented too.
    let mapped = src
        .replace(
            "fn read(",
            r#"fn countFromOne(xs: Trace) -> Trace {
    return match xs.step {
        Event::Push(t, v) -> push(countFromOne(t), v + 1),
        Event::Empty -> Trace { step: Event::Empty },
    };
}
fn read("#,
        )
        .replace("value(xs) == 0", "value(xs) == 1")
        .replace("value(rest(xs)) + 1", "value(rest(xs))")
        .replace(
            "record(xs), record(xs)",
            "countFromOne(record(xs)), countFromOne(record(xs))",
        );
    let proof = check(&dir, &mapped);
    assert!(proof.contains("have enough : rank (cursor x4) + 3 ≤ rank fuel"));
    audit_clean(&dir, "pkg", "audit", 1);
    let bad = mapped.replace(
        "push(countFromOne(t), v + 1)",
        "push(countFromOne(t), v - 1)",
    );
    let m = project(&dir, &bad, true, 1, &[]);
    assert_eq!(m["not_emitted"][0]["verdict"], "violated");
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn agreeing_readers_do_not_justify_a_changed_distance_length_or_final_bit() {
    let dir = scratch("m3-interleaved-mutations");
    copy_deflate(&dir);
    let src =
        fs::read_to_string(repo().join("tests/lean/verification/interleaved_runs.hl")).unwrap();
    // The BFINAL bit is at offset six of the third octet. Changing
    // either preceding field also changes the decoded command stream.
    for (from, to) in [
        ("last << 6", "last << 5"),
        ("put(2, put(2, put(last", "put(2, put(66, put(last"),
        ("put(2, put(2, put(last", "put(2, put(1, put(last"),
        (
            "afterCopy(0, stored(x, encoded(t)))",
            "put(0, stored(x, encoded(t)))",
        ),
    ] {
        assert_eq!(src.matches(from).count(), 1);
        let m = project(
            &dir,
            &src.replace(from, to),
            true,
            11,
            &[1, 3, 4, 5, 6, 7, 8, 9, 10],
        );
        assert_eq!(m["not_emitted"][0]["name"], "outcomes");
        assert_eq!(m["not_emitted"][1]["name"], "sequence");
        assert!(m["not_emitted"]
            .as_array()
            .unwrap()
            .iter()
            .all(|r| r["verdict"] == "uncertified"));
        assert_eq!(m["theorems"][0]["name"], "agreement");
    }
    let room = src.replace("inflate(send(xs), n)", "inflate(send(xs), n + 1)");
    let m = project(&dir, &room, true, 11, &[2, 3, 4, 5, 6, 7, 8, 9, 10]);
    assert_eq!(m["not_emitted"][1]["name"], "agreement");
    assert!(m["sequence_bounds"]
        .as_array()
        .unwrap()
        .iter()
        .all(|r| r["ordinal"].as_u64().unwrap() > 1));
    fs::remove_dir_all(dir).unwrap();
}
