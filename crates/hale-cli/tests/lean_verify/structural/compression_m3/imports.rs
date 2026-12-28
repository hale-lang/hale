//! Resolve imported structural equations at their actual call sites.
use super::{audit_clean, check, copy_deflate, fs, project, repo, run, scratch};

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
