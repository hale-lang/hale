//! A parser may return the unexamined part of a long prefix argument.
//! Every use must retain the exact input and remaining allowance.
use super::{
    audit_clean, check, copy_deflate, fs, lake, project, repo, reverse_laws, run, scratch, Command,
    Path,
};

fn groups(dir: &Path) -> String {
    let base = repo().join("tests/lean/verification");
    copy_deflate(dir);
    fs::copy(
        base.join("distance_writer.hl"),
        dir.join("distance_writer.hl"),
    )
    .unwrap();
    fs::read_to_string(base.join("dynamic_groups.hl")).unwrap()
}

#[test]
fn a_dynamic_match_between_stored_blocks_returns_the_actual_unread_bits() {
    let dir = scratch("m3-dynamic-groups");
    let src = groups(&dir);
    let proof = check(&dir, &src);
    assert!(proof.contains("have consumed : rank (cursor x2) + 192 ≤ rank fuel"));
    assert!(proof.contains("have enough : rank (cursor x2) + 3 ≤ rank fuel"));
    assert!(proof.contains("simp only [prefix_2]"));
    // Six local inductions use the same eight word rewrites at each
    // of eight nonempty prefix lengths. Only the word lemmas are shared.
    assert_eq!(proof.matches("theorem route_prefix_").count(), 64);
    assert_eq!(
        proof
            .lines()
            .filter(|l| l.starts_with("theorem prefix_") && l.contains(" (ih :"))
            .count(),
        6
    );
    audit_clean(&dir, "pkg", "audit", 23);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn reader_agreement_survives_a_wrong_dynamic_continuation() {
    let dir = scratch("m3-dynamic-boundary");
    let src = groups(&dir);
    let m = project(
        &dir,
        &reverse_laws(&src),
        true,
        23,
        &(0..23).collect::<Vec<_>>(),
    );
    let bounds = m["sequence_bounds"].as_array().unwrap();
    assert_eq!(bounds.len(), 13);
    assert_eq!(
        bounds.iter().filter(|b| b["word_fit"].is_object()).count(),
        9
    );
    let output = m["theorems"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["name"] == "output")
        .unwrap();
    assert!(bounds.iter().any(|b| b["ordinal"] == output["ordinal"]
        && b["argument"] == 1
        && b["word_fit"].is_object()));
    let (code, out, err) = run(&["run", "--lean-derive", "main.hl"], &dir);
    assert_eq!(code, 0, "{out} {err}");

    for (from, to) in [
        ("put(12, put(192", "put(13, put(192"),
        (
            "put(25, put(0, zeroLength(t)))",
            "put(17, put(0, zeroLength(t)))",
        ),
        (
            "put(25, put(0, zeroLength(t)))",
            "put(25, put(0, put(0, zeroLength(t))))",
        ),
    ] {
        assert_eq!(src.matches(from).count(), 1);
        let m = project(
            &dir,
            &src.replace(from, to),
            true,
            23,
            &(3..23).collect::<Vec<_>>(),
        );
        assert_eq!(m["theorems"][0]["name"], "agreement");
        assert!(m["not_emitted"]
            .as_array()
            .unwrap()
            .iter()
            .all(|t| t["verdict"] == "uncertified"));
    }
    let bad = src.replace("inflate(send(xs), n)", "inflate(send(xs), n + 1)");
    let keep = (0..2).chain(4..23).collect::<Vec<_>>();
    project(&dir, &bad, true, 23, &keep);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn streaming_readers_keep_the_limit_after_a_dynamic_copy() {
    let dir = scratch("m3-groups-stream");
    let file = "groups_stream.hl";
    super::check_streaming_readers(
        &dir,
        &["distance_writer.hl", "dynamic_groups.hl"],
        file,
        85,
        43,
        29,
    );

    // Only receive gets extra room. Preserve the unaligned reader law,
    // the single-pass result and all imported proofs.
    let src = fs::read_to_string(dir.join(file)).unwrap();
    let call = "unaligned(send(xs), n)";
    assert_eq!(src.matches(call).count(), 1);
    fs::write(
        dir.join(file),
        src.replace(call, "unaligned(send(xs), n + 1)"),
    )
    .unwrap();
    let keep = [0, 3].into_iter().chain(5..85).collect::<Vec<_>>();
    let changed = super::project_entry(&dir, file, true, 85, &keep);
    for (i, name) in ["output", "online", "batch"].iter().enumerate() {
        assert_eq!(changed["not_emitted"][i]["name"], *name);
        assert_eq!(changed["not_emitted"][i]["verdict"], "uncertified");
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_calibration_row_cannot_discard_or_inspect_the_unread_sample() {
    let dir = scratch("m3-calibration-stream");
    let base = repo().join("tests/lean/verification");
    fs::copy(base.join("meter_page.hl"), dir.join("meter_page.hl")).unwrap();
    let src = fs::read_to_string(base.join("meter_stream.hl")).unwrap();
    project(&dir, &src, false, 2, &[]);
    let proof = check(&dir, &src);
    let (code, out, err) = run(&["run", "--lean-derive", "main.hl"], &dir);
    assert_eq!(code, 0, "{out} {err}");
    audit_clean(&dir, "pkg", "audit", 2);

    // Keep the helper input and the correction 124. Replace only
    // the returned suffix with an empty page in the generated lemma.
    let rule = proof
        .lines()
        .find(|l| l.starts_with("private theorem prefix_1 "))
        .unwrap();
    let (left, right) = rule.split_once(" = ").unwrap();
    let sort = left
        .split_once("(x0 : ")
        .unwrap()
        .1
        .split_once(')')
        .unwrap()
        .0;
    assert!(right.contains("(124#64) x0"));
    if let Some(lake) = lake() {
        let empty = right.replace("x0", &format!("({sort}.c0)"));
        let changed = proof.replacen(rule, &format!("{left} = {empty}"), 1);
        fs::write(dir.join("Discard.lean"), changed).unwrap();
        let output = Command::new(lake)
            .args(["env", "lean", "../Discard.lean"])
            .current_dir(dir.join("pkg"))
            .output()
            .unwrap();
        let log = String::from_utf8_lossy(&output.stdout);
        assert!(
            !output.status.success() && log.contains("error:") && log.contains("x0"),
            "{log}"
        );
    }
    for (from, to) in [
        ("scan(xs, -4)", "scan(xs, -3)"),
        ("Mark::Offset(sum, t)", "Mark::Offset(sum + head(t), t)"),
        ("Mark::Offset(sum, t)", "Mark::Offset(sum, tail(t))"),
        (
            "correction(calibration(xs))",
            "correction(calibration(xs)) + spare",
        ),
        ("readNext(left, tail(tail(xs)))", "readNext(left, tail(xs))"),
    ] {
        assert_eq!(src.matches(from).count(), 1);
        let m = project(&dir, &src.replace(from, to), true, 2, &[1]);
        assert_eq!(m["not_emitted"][0]["name"], "corrected");
        assert_eq!(m["not_emitted"][0]["verdict"], "uncertified");
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_cursor_of_the_same_length_must_still_match_the_produced_cells() {
    let dir = scratch("m3-suffix-identity");
    let base = repo().join("tests/lean/verification");
    fs::copy(base.join("meter_page.hl"), dir.join("meter_page.hl")).unwrap();
    let src = fs::read_to_string(base.join("meter_stream.hl")).unwrap();
    let call = "readNext(left, tail(tail(xs)))";
    assert_eq!(src.matches(call).count(), 1);
    // Both continuations replace exactly one cell. Only -3 restores
    // the first value of the calibration page.
    let replace = |value| {
        src.replace(
            call,
            &format!("readNext(left, word(tail(tail(tail(xs))), {value}))"),
        )
    };
    check(&dir, &replace(-3));
    let m = project(&dir, &replace(5), true, 2, &[1]);
    assert_eq!(m["not_emitted"][0]["verdict"], "uncertified");
    fs::remove_dir_all(dir).unwrap();
}
