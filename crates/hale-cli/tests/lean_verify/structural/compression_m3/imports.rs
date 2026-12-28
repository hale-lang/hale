//! Resolve imported structural equations at their actual call sites.
use super::{audit_clean, check, copy_deflate, fs, project, repo, run, scratch, Path};

#[test]
fn qualified_stored_writer_preserves_words_body_and_reader_fields() {
    let base = repo().join("tests/lean/verification");
    let dir = scratch("m3-stored-writer");
    copy_deflate(&dir);
    let src = fs::read_to_string(base.join("stored_writer.hl")).unwrap();
    let writer = fs::read_to_string(base.join("stored.hl")).unwrap();
    let imported = dir.join("stored.hl");
    fs::write(&imported, &writer).unwrap();
    check(&dir, &src);
    audit_clean(&dir, "pkg", "audit", 10);

    // Change only the imported encode. The direct blocks comparisons
    // use explicit flags and the reader still detects corrupted input.
    let wrong = writer.replace("blocks(xs, 1, 0, 0)", "blocks(xs, 1, 0, 1)");
    assert_ne!(wrong, writer);
    fs::write(&imported, wrong).unwrap();
    let m = project(&dir, &src, true, 10, &[0, 1, 2, 4, 6, 8]);
    let missing = m["not_emitted"].as_array().unwrap();
    assert!(missing.iter().all(|row| row["verdict"] == "violated"));
    assert_eq!(missing[0]["name"], "encoding");
    assert_eq!(missing[1]["name"], "fields");
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn qualified_ledger_binds_nested_aliases_without_local_fallback() {
    let base = repo().join("tests/lean/verification");
    let dir = scratch("m3-qualified-ledger");
    let src = fs::read_to_string(base.join("qualified_ledger.hl")).unwrap();
    for file in ["west/lib.hl", "south/lib.hl", "south/inner/lib.hl"] {
        let rel = std::path::Path::new("qualified_calls").join(file);
        let dest = dir.join(&rel);
        fs::create_dir_all(dest.parent().unwrap()).unwrap();
        fs::copy(base.join(rel), dest).unwrap();
    }
    check(&dir, &src);
    audit_clean(&dir, "pkg", "audit", 2);

    // Even an extensionally equivalent edit of the nested library
    // must invalidate both the source binding and the Lean equations.
    let inner = dir.join("qualified_calls/south/inner/lib.hl");
    let original = fs::read_to_string(&inner).unwrap();
    fs::write(&inner, original.replace("x + 4", "(x + 2) + 2")).unwrap();
    let (code, out, err) = run(
        &["verify", "main.hl", "--lean-derive", "--lean-check", "pkg"],
        &dir,
    );
    assert_eq!(code, 1, "{out} {err}");
    let stale = format!("{out} {err}");
    for name in ["MANIFEST.json", "Proofs.lean"] {
        assert!(
            stale.contains(&format!("differs from a fresh emission: {name}")),
            "{stale}"
        );
    }

    for (body, verdict) in [
        (original.replace("x + 4", "x + 3"), "violated"),
        (
            original
                .replace("x: Int", "x: Int, n: Int = 4")
                .replace("x + 4", "x + n"),
            "uncertified",
        ),
    ] {
        fs::write(&inner, body).unwrap();
        let m = project(&dir, &src, true, 2, &[1]);
        assert_eq!(m["not_emitted"][0]["verdict"], verdict);
    }
    fs::write(&inner, original).unwrap();
    let local = src.replace("south::adjust(x)", "adjust(x)");
    let m = project(&dir, &local, true, 2, &[1]);
    assert_eq!(m["not_emitted"][0]["verdict"], "violated");
    fs::remove_dir_all(dir).unwrap();
}

fn supplied_writers(dir: &Path) {
    let base = repo().join("tests/lean/verification");
    for file in [
        "checksum.hl",
        "distance_writer.hl",
        "grouped_blocks.hl",
        "dynamic_groups.hl",
    ] {
        fs::copy(base.join(file), dir.join(file)).unwrap();
    }
}

#[test]
fn reader_agreement_includes_the_supplied_trailer_and_capacity() {
    let dir = scratch("m3-supplied-trailer");
    let base = repo().join("tests/lean/verification");
    copy_deflate(&dir);
    supplied_writers(&dir);
    let src = fs::read_to_string(base.join("supplied_trailer.hl")).unwrap();
    let all = (0..38).collect::<Vec<_>>();
    let m = project(&dir, &src, true, 38, &all);
    let bounds = m["sequence_bounds"].as_array().unwrap();
    for (i, claim) in ["words", "agreement", "decoded", "output"]
        .iter()
        .enumerate()
    {
        assert_eq!(m["theorems"][i]["name"], *claim);
        assert!(bounds
            .iter()
            .any(|b| b["ordinal"] == i && b["argument"] == 2 && b["word_fit"].is_object()));
    }
    project(&dir, &super::reverse_laws(&src), true, 38, &all);

    // Change just one implementation. The independent comparisons
    // on the other implementation and every import must survive.
    for (from, to, lost) in [
        (
            "baseline(wrap(fixedBits(xs), w), n)",
            "baseline(wrap(fixedBits(xs), w ^ 1), n)",
            &[0, 1][..],
        ),
        (
            "inflate(wrap(dynamicBits(xs), w), n)",
            "inflate(wrap(dynamicBits(xs), w), n + 1)",
            &[1, 2, 3][..],
        ),
    ] {
        assert_eq!(src.matches(from).count(), 1);
        let keep = all
            .iter()
            .copied()
            .filter(|i| !lost.contains(i))
            .collect::<Vec<_>>();
        let m = project(&dir, &src.replace(from, to), true, 38, &keep);
        assert!(m["not_emitted"]
            .as_array()
            .unwrap()
            .iter()
            .all(|row| row["verdict"] == "uncertified"));
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn the_trailer_comparison_reaches_both_streaming_implementations() {
    let dir = scratch("m3-trailer-stream");
    let base = repo().join("tests/lean/verification");
    super::mixed_decoder(&dir);
    fs::write(
        dir.join("unaligned_widths.hl"),
        super::unaligned_widths(&dir),
    )
    .unwrap();
    supplied_writers(&dir);
    for file in ["unaligned_decoder.hl", "supplied_trailer.hl"] {
        fs::copy(base.join(file), dir.join(file)).unwrap();
    }
    let src = fs::read_to_string(base.join("trailer_stream.hl")).unwrap();
    let m = project(&dir, &src, true, 100, &(0..100).collect::<Vec<_>>());
    let bounds = m["sequence_bounds"].as_array().unwrap();
    for (ordinal, name) in [
        "boundedResult",
        "directResult",
        "boundedAgreement",
        "directAgreement",
    ]
    .iter()
    .enumerate()
    {
        assert_eq!(m["theorems"][ordinal]["name"], *name);
        assert!(bounds
            .iter()
            .any(|r| r["ordinal"] == ordinal && r["argument"] == 2 && r["word_fit"].is_object()));
    }

    // The other reader, its agreement, the comparison of arbitrary
    // frames and every imported law still use the original allowance.
    let call = "unaligned(wrap(dynamicBits(xs), w), n)";
    assert_eq!(src.matches(call).count(), 1);
    let changed = src.replace(call, "unaligned(wrap(dynamicBits(xs), w), n + 1)");
    let keep = [0, 2].into_iter().chain(4..100).collect::<Vec<_>>();
    let m = project(&dir, &changed, true, 100, &keep);
    assert_eq!(m["not_emitted"][0]["name"], "directResult");
    assert_eq!(m["not_emitted"][1]["name"], "directAgreement");
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn publication_checks_the_encoded_size_and_passes_the_original_reader_quota() {
    let dir = scratch("m3-published-groups");
    let base = repo().join("tests/lean/verification");
    copy_deflate(&dir);
    supplied_writers(&dir);
    for file in ["frame_readback.hl", "supplied_trailer.hl"] {
        fs::copy(base.join(file), dir.join(file)).unwrap();
    }
    let src = fs::read_to_string(base.join("published_groups.hl")).unwrap();
    let all = (0..53).collect::<Vec<_>>();
    let m = project(&dir, &src, true, 53, &all);
    let bounds = m["sequence_bounds"].as_array().unwrap();
    for (ordinal, (name, arg)) in [
        ("transferResult", 1),
        ("fixedCapacity", 3),
        ("dynamicCapacity", 3),
    ]
    .into_iter()
    .enumerate()
    {
        assert_eq!(m["theorems"][ordinal]["name"], name);
        assert!(bounds
            .iter()
            .any(|b| b["ordinal"] == ordinal && b["argument"] == arg && b["word_fit"].is_object()));
    }

    // Even for identical payloads the two encoded lengths can differ.
    // Changing just the fit test must preserve the other path and imports.
    let guard = "fits(dictionary(xs, w), space)";
    assert_eq!(src.matches(guard).count(), 1);
    let changed = src.replace(guard, "fits(compact(xs, w), space)");
    let keep = (0..53).filter(|&i| i != 2).collect::<Vec<_>>();
    let m = project(&dir, &changed, true, 53, &keep);
    assert_eq!(m["not_emitted"][0]["name"], "dynamicCapacity");
    fs::remove_dir_all(dir).unwrap();
}
