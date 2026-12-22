use super::{fs, lake, manifest, repo, run, scratch};

#[test]
fn bounded_lists_keep_the_live_prefix_and_prove_the_length_premise() {
    let dir = scratch("bounded-state");
    let source = fs::read_to_string(repo().join("tests/lean/verification/lists.hl")).unwrap();
    let verify_source = |s: &str, ok: bool| {
        fs::write(dir.join("main.hl"), s).unwrap();
        let (code, out, err) = run(
            &["verify", "main.hl", "--lean", "pkg", "--lean-derive"],
            &dir,
        );
        assert_eq!(code == 0, ok, "{out} {err}");
        manifest(&dir)
    };
    let m = verify_source(&source, true);
    assert_eq!(m["term_proofs"], serde_json::json!([0, 1, 2, 3, 4, 5, 6]));
    if lake().is_some() {
        let (code, out, err) = run(
            &["verify", "main.hl", "--lean-derive", "--check-lean", "pkg"],
            &dir,
        );
        assert_eq!(code, 0, "{out} {err}");
    }

    for (old, new, missing, verdict) in [
        (
            "self.items.push(x)",
            "self.items.push(x + 1)",
            5,
            "violated",
        ),
        // The old first element need not be 43.
        (
            "self.items.set(i, self.items.at(0) or 17)",
            "self.items.set(0, 43)",
            2,
            "violated",
        ),
        ("items.at(4) or 8", "items.at(4) or 9", 3, "violated"),
        // The length proof must not constrain an unrelated signed word.
        // MAX + 1 wraps at a perfectly legal list length.
        (
            "items.count() <= old(items.count()) + 1",
            "old(old_size) <= old(old_size) + 1",
            4,
            "violated",
        ),
        ("items.count() <= 4", "items.count() <= 3", 0, "uncertified"),
    ] {
        let changed = source.replace(old, new);
        assert_ne!(changed, source);
        let m = verify_source(&changed, false);
        assert_eq!(m["not_emitted"][0]["verdict"], verdict, "{m}");
        assert_eq!(m["not_emitted"][0]["ordinal"], missing, "{m}");
        let expected: Vec<_> = (0..7).filter(|&x| x != missing).collect();
        assert_eq!(m["term_proofs"], serde_json::json!(expected), "{m}");
    }

    // A potentially aliasing mutation outside the analyzed methods
    // invalidates the list projection, even when the caller is main.
    let external = source.replace("s.append(31);", "s.items.push(31) or discard;");
    let m = verify_source(&external, false);
    assert!(
        m["not_emitted"]
            .as_array()
            .unwrap()
            .iter()
            .all(|r| r["verdict"] == "uncertified"),
        "{m}"
    );
    fs::remove_dir_all(dir).unwrap();
}
