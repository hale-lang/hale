//! Compare the allowance and exact suffix throughout an entire reader run.
use super::{
    audit_clean, check, copy_deflate, equation_sources, fs, lake, project, repo, reverse_laws, run,
    scratch, Command, Path,
};

fn stored(dir: &Path) -> String {
    let base = repo().join("tests/lean/verification");
    copy_deflate(dir);
    for file in ["stored.hl", "stored_writer.hl", "checksum.hl"] {
        fs::copy(base.join(file), dir.join(file)).unwrap();
    }
    fs::read_to_string(base.join("stored_sequence.hl")).unwrap()
}

#[test]
fn the_actual_stored_stream_round_trips_in_both_readers_at_every_capacity() {
    let dir = scratch("m3-stored-sequence");
    let src = stored(&dir);
    let m = project(&dir, &src, true, 27, &(0..27).collect::<Vec<_>>());
    let bounds = m["sequence_bounds"].as_array().unwrap();
    assert_eq!(bounds.len(), 11);
    for (ordinal, argument) in [
        (0, 1),
        (1, 2),
        (2, 2),
        (4, 1),
        (5, 1),
        (7, 1),
        (8, 2),
        (9, 1),
        (10, 1),
        (19, 1),
        (20, 1),
    ] {
        let b = bounds.iter().find(|b| b["ordinal"] == ordinal).unwrap();
        assert_eq!(b["argument"], argument);
        assert_eq!(b["byte_output"]["scope"], "model");
        assert_eq!(b["byte_output"]["conditional"], true);
        assert_eq!(b["word_fit"].is_object(), !(7..=9).contains(&ordinal));
    }
    let equations = equation_sources(&dir, &m);
    for step in [
        "theorem induction_invariant0",
        "theorem route_cursor_",
        "0 + 40 ≤ rank fuel",
        "rank (cursor x2) + 48 ≤ rank fuel",
    ] {
        assert!(equations.contains(step), "{step}");
    }

    // The intermediate parsed = commands law may follow its consumers.
    check(&dir, &reverse_laws(&src));
    audit_clean(&dir, "pkg", "audit", 27);
    let (code, out, err) = run(&["run", "--lean-derive", "main.hl"], &dir);
    assert_eq!(code, 0, "{out} {err}");
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn continuation_alignment_length_and_capacity_affect_only_dependent_laws() {
    let dir = scratch("m3-wrong-suffix");
    let src = stored(&dir);
    let check_missing = |src: &str, open: &[usize], violated: &[usize]| {
        let expected = (0..27)
            .filter(|i| !open.contains(i) && !violated.contains(i))
            .collect::<Vec<_>>();
        let m = project(&dir, src, true, 27, &expected);
        for row in m["not_emitted"].as_array().unwrap() {
            let i = row["ordinal"].as_u64().unwrap() as usize;
            let verdict = if open.contains(&i) {
                "uncertified"
            } else {
                assert!(violated.contains(&i));
                "violated"
            };
            assert_eq!(row["verdict"], verdict, "{row}");
        }
    };
    // Agreement between readers sharing the same bad continuation
    // still holds. It cannot serve as evidence for the round trip.
    for (file, from, to, violated) in [
        (
            "deflate/streams.hl",
            "blocks(t, suffix(one(xs)))",
            "blocks(t, suffix(one(t)))",
            &[][..],
        ),
        (
            "deflate/streams.hl",
            "(offset(t) + 1) & 7",
            "(offset(t) + 2) & 7",
            &[],
        ),
        (
            "stored_writer.hl",
            "put(0, put(1, put(0, put(254,",
            "put(1, put(1, put(0, put(254,",
            &[23, 24, 25, 26],
        ),
        (
            "stored_writer.hl",
            "put(254, put(255,",
            "put(253, put(255,",
            &[23, 24, 25, 26],
        ),
    ] {
        let file = dir.join(file);
        let original = fs::read_to_string(&file).unwrap();
        assert_eq!(original.matches(from).count(), 1);
        fs::write(&file, original.replace(from, to)).unwrap();
        check_missing(&src, &[0, 1, 3, 4], violated);
        fs::write(file, original).unwrap();
    }
    let extra = src.replace("inflate(sent(xs), n)", "inflate(sent(xs), n + 1)");
    check_missing(&extra, &[4, 5], &[]);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn ledger_cursor_uses_the_actual_tail_and_cannot_read_its_allowance_as_data() {
    let dir = scratch("m3-journal-cursor");
    let src = fs::read_to_string(repo().join("tests/lean/verification/journal_cursor.hl")).unwrap();
    project(&dir, &src, false, 1, &[]);
    let proof = check(&dir, &src);
    audit_clean(&dir, "pkg", "audit", 1);
    let (code, out, err) = run(&["run", "--lean-derive", "main.hl"], &dir);
    assert_eq!(code, 0, "{out} {err}");

    // Alter the proposed decrease alone, bypassing source freshness.
    // An overestimate must fail at the proof of the rank equation.
    if let Some(lake) = lake() {
        let budget = "rank (cursor x2) + 2 ≤ rank fuel := budget";
        assert!(proof.contains(budget));
        let changed = proof.replacen(budget, &budget.replace("+ 2", "+ 3"), 1);
        fs::write(dir.join("Overdrawn.lean"), changed).unwrap();
        let output = Command::new(lake)
            .args(["env", "lean", "../Overdrawn.lean"])
            .current_dir(dir.join("pkg"))
            .output()
            .unwrap();
        let log = String::from_utf8_lossy(&output.stdout);
        assert!(
            !output.status.success()
                && log.contains("error: Type mismatch")
                && log.contains("rank fuel"),
            "{log}"
        );
    }
    for (from, to) in [
        ("drop(drop(xs))", "drop(xs)"),
        ("x), 2)", "x), 1)"),
        (
            "walk(publish(xs), publish(xs))",
            "walk(Log { row: Event::End }, publish(xs))",
        ),
        ("1 { first(drop(xs)) }", "1 { first(drop(xs)) + y }"),
    ] {
        assert_eq!(src.matches(from).count(), 1);
        let m = project(&dir, &src.replace(from, to), true, 1, &[]);
        assert_eq!(m["not_emitted"][0]["verdict"], "violated");
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn malformed_endings_keep_the_correct_prefix_and_the_first_observed_failure() {
    let dir = scratch("m3-stored-faults");
    copy_deflate(&dir);
    let src = fs::read_to_string(repo().join("tests/lean/verification/stored_faults.hl")).unwrap();
    let m = project(&dir, &src, true, 11, &(0..11).collect::<Vec<_>>());
    let bounds = m["sequence_bounds"].as_array().unwrap();
    for i in [0, 1] {
        assert!(bounds
            .iter()
            .any(|b| b["ordinal"] == i && b["argument"] == 2 && b["word_fit"].is_object()));
    }
    check(&dir, &reverse_laws(&src));
    audit_clean(&dir, "pkg", "audit", 11);
    let (code, out, err) = run(&["run", "--lean-derive", "main.hl"], &dir);
    assert_eq!(code, 0, "{out} {err}");

    // Each repair changes one malformed terminal into a valid empty
    // final block. Both readers still agree with each other.
    for (from, to) in [
        ("put(254, put(255, Octets", "put(255, put(255, Octets"),
        (
            "put(255, put(x, Octets { node: Item::End }))",
            "put(255, Octets { node: Item::End })",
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
        let missing = m["not_emitted"].as_array().unwrap();
        assert!(missing.iter().all(|row| row["verdict"] == "uncertified"));
        assert_eq!(missing[0]["name"], "outcomes");
        assert_eq!(missing[1]["name"], "sequence");
    }

    // Change the independent specification only. In particular a
    // reserved block type and a reserved symbol are distinct statuses.
    let (before, spec) = src.split_once("fn prefixSpec").unwrap();
    for (from, to) in [
        ("ResultCode::Full", "ResultCode::Short"),
        (
            "Segment::IllegalType -> Output { node: ResultCode::Header }",
            "Segment::IllegalType -> Output { node: ResultCode::Reserved }",
        ),
        (
            "Segment::Broken(t) -> Output { node: ResultCode::Header }",
            "Segment::Broken(t) -> prefixSpec(t, n)",
        ),
    ] {
        assert_eq!(spec.matches(from).count(), 1);
        let altered = format!("{before}fn prefixSpec{}", spec.replace(from, to));
        let m = project(&dir, &altered, true, 11, &[1, 2, 3, 4, 5, 6, 7, 8, 9]);
        assert_eq!(m["not_emitted"][0]["verdict"], "uncertified");
        assert_eq!(m["not_emitted"][1]["name"], "bound");
        assert_eq!(m["not_emitted"][1]["verdict"], "violated");
    }
    fs::remove_dir_all(dir).unwrap();
}
