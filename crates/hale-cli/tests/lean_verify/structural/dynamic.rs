use super::{check, deflate_entry, deflate_library, fs, refuse, run, scratch};
use serde_json::Value;
use std::fmt::Write;

#[test]
fn dynamic_codes_bind_the_reader_and_reject_changed_policies() {
    let dir = scratch("dynamic-proof");
    let source = format!("{}\n{}", deflate_library(), deflate_entry("dynamic_block"));
    let proof = check(&dir, &source);
    for root in [
        "c_1_capacity",
        "c_1_capacity_buffer",
        "c_1_capacity_bytes",
        "c_9_capacity",
        "c_9_capacity_buffer",
        "c_1_projection",
        "c_12_projection",
        "c_13_projection",
    ] {
        assert!(proof.contains(&format!("theorem {root} ")), "{root}");
    }
    let manifest = || -> Value {
        serde_json::from_slice(&fs::read(dir.join("pkg/MANIFEST.json")).unwrap()).unwrap()
    };
    let m = manifest();
    assert_eq!(
        m["term_proofs"],
        serde_json::json!([0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13])
    );
    for (ordinal, observer) in [(12, "span"), (13, "occurrences")] {
        let batches = m["structural_projections"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["ordinal"] == ordinal)
            .unwrap();
        for name in [observer, "prepend", "copiesOf", "row64", "emit128"] {
            assert!(
                batches["functions"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|f| f["name"] == name),
                "{name}"
            );
        }
    }
    let decoder = &m["structural_projections"][0];
    assert_eq!(decoder["ordinal"], 1);
    for name in [
        "bits", "header", "reorder", "lengths", "repeated", "assign", "search", "body", "stream",
    ] {
        assert!(
            decoder["functions"]
                .as_array()
                .unwrap()
                .iter()
                .any(|f| f["name"] == name),
            "{name}"
        );
    }
    let (code, out, err) = run(&["run", "main.hl"], &dir);
    assert_eq!(code, 0, "{out} {err}");

    // Both decoders share the defect in each mutant. An omitted batch
    // affects both observations. A wrong width leaves the count intact.
    let runtime_failure = |changed: &str, diagnostic: &str| {
        // An uncertified required law prevents compilation. Run the same
        // implementation without claims to observe the concrete failure.
        let declarations = changed.split_once("group units").unwrap().0;
        let main = changed.split_once("fn main()").unwrap().1;
        fs::write(
            dir.join("main.hl"),
            format!("{declarations}fn main(){main}"),
        )
        .unwrap();
        let (code, out, err) = run(&["run", "main.hl"], &dir);
        assert_ne!(code, 0);
        assert!(format!("{out} {err}").contains(diagnostic), "{out} {err}");
    };
    let short = source.replacen("row32(w, row32(w, t))", "row32(w, t)", 1);
    refuse(
        &dir,
        &short,
        "uncertified",
        &[0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11],
    );
    runtime_failure(&short, "longest zero repeat");
    let wrong = source.replacen(
        "fn row1(w: Int, t: Octets) -> Octets { return put(w, t); }",
        "fn row1(w: Int, t: Octets) -> Octets { return put(w + 1, t); }",
        1,
    );
    refuse(
        &dir,
        &wrong,
        "uncertified",
        &[0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12],
    );
    runtime_failure(&wrong, "repeated matching width");

    // Corrupt independent policies. The streaming and scalar decoders
    // still use the same parser. Their comparison alone cannot detect
    // common parser errors. The running sum also retains its own law.
    let mut changed = source;
    for (from, to) in [
        ("power(15 - n)", "power(14 - n)"),
        ("if used > 32768 { 1 }", "if used > 32768 { 0 }"),
        ("raw + 11 <= room", "raw + 11 <= room + 1"),
        (
            "index, w, before(allWidths, w)",
            "index + 1, w, before(allWidths, w)",
        ),
        ("if start == left { c }", "if start == left { c + 1 }"),
        ("1 + ((s >> 5) & 31) > cap", "1 + ((s >> 5) & 31) >= cap"),
        ("(word >> 3) & 16383", "(word >> 3) & 8191"),
        ("take(t, n - 1)", "take(t, n)"),
    ] {
        assert_eq!(changed.matches(from).count(), 1, "{from}");
        changed = changed.replacen(from, to, 1);
    }
    fs::write(dir.join("main.hl"), changed).unwrap();
    let (code, out, err) = run(&["verify", "main.hl", "--lean", "pkg"], &dir);
    assert_ne!(code, 0, "{out} {err}");
    let m = manifest();
    assert_eq!(m["term_proofs"], serde_json::json!([1, 2, 10, 11, 12, 13]));
    assert_eq!(m["sequence_bounds"].as_array().unwrap().len(), 1);
    assert_eq!(m["sequence_bounds"][0]["ordinal"], 1);
    let rejected = m["not_emitted"].as_array().unwrap();
    assert_eq!(rejected.len(), 8);
    for ordinal in [0, 3, 5, 7, 8, 9] {
        assert!(
            rejected
                .iter()
                .any(|r| r["ordinal"] == ordinal && r["verdict"] == "violated"),
            "{rejected:?}"
        );
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn zlib_dynamic_stream_has_every_expected_prefix() {
    // A separately encoded raw DEFLATE stream from zlib. Check every
    // prefix sum and terminal status, so swapping bytes is observable.
    let input = [
        109, 136, 193, 13, 0, 48, 16, 130, 192, 253, 135, 174, 231, 187, 196, 24, 130, 30, 161, 40,
        132, 120, 235, 177, 236, 170, 153, 84, 127, 246, 0,
    ];
    let payload = [
        1, 1, 1, 1, 1, 1, 2, 0, 0, 0, 0, 1, 1, 0, 0, 2, 0, 2, 1, 0, 2, 1, 0, 1, 0, 2, 0, 1, 1, 2,
        0, 0, 1, 1, 1, 0, 0, 2, 1, 2, 0, 1, 1, 1, 0, 1, 0, 0, 1, 2, 0, 1, 1, 1, 0, 1, 0, 0, 1, 2,
        0, 1, 1, 1, 0, 1, 0, 0,
    ];
    let dir = scratch("dynamic-zlib");
    let source = format!("{}\n{}", deflate_library(), deflate_entry("dynamic_block"));
    let mut test = String::from("let end = Octets { };\n");
    let packed = input
        .iter()
        .rev()
        .fold("end".to_owned(), |t, b| format!("put({b}, {t})"));
    writeln!(test, "    let sample = {packed};").unwrap();
    for n in 0..=payload.len() {
        let total: i32 = payload[..n].iter().sum();
        let expected = if n == payload.len() { 0 } else { 5 };
        writeln!(test, "    let row{n} = dynDecode(sample, {n});").unwrap();
        writeln!(test, "    std::test::assert(status(row{n}) == {expected} && totalBytes(row{n}) == {total}, \"prefix {n}\");").unwrap();
    }
    writeln!(
        test,
        "    std::test::assert(status(dynDecode(take(sample, 30), 68)) == 1, \"short body\");"
    )
    .unwrap();
    fs::write(
        dir.join("main.hl"),
        source.replacen("let end = Octets { };", &test, 1),
    )
    .unwrap();
    let (code, out, err) = run(&["run", "main.hl"], &dir);
    assert_eq!(code, 0, "{out} {err}");
    fs::remove_dir_all(dir).unwrap();
}
