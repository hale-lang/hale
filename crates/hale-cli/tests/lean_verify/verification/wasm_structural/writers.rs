//! Compare complete writer output independently of its decoder. Retain
//! each original binary and command while changing only the observed law.
use super::*;

const WIRE: &str = r#"fn byteCell(v: Int, xs: Octets) -> Octets { return Octets { node: Cell::Next(v, xs) }; }
// The reference constructs complete output octets directly. It has no
// calls into the encoder, its byte helpers, or the parser.
fn wireBody(xs: Octets, s: Int, t: Int) -> Octets {
    return match xs.node {
        Cell::End -> byteCell(1, byteCell(0, byteCell(0, byteCell(255, byteCell(255, byteCell((t >> 8) & 255,
            byteCell(t & 255, byteCell((s >> 8) & 255, byteCell(s & 255, Octets { node: Cell::End }))))))))),
        Cell::Next(x, tail) -> byteCell(0, byteCell(1, byteCell(0, byteCell(254, byteCell(255,
            byteCell(x & 255, wireBody(tail, (s + (x & 255)) % 65521,
                (t + ((s + (x & 255)) % 65521)) % 65521))))))),
    };
}
fn wire(xs: Octets) -> Octets { return byteCell(120, byteCell(1, wireBody(xs, 1, 0))); }
group emitters = { encode };
claims {
    complete: require refines(all emitters, wire);
}
"#;

fn wire_source() -> String {
    let src = fs::read_to_string(repo().join("tests/lean/verification/stored.hl")).unwrap();
    let (before, rest) = src.split_once("claims {").unwrap();
    let (_, after) = rest.split_once("\n}").unwrap();
    format!("{before}{WIRE}\n{after}")
}

#[test]
fn stored_bytes_need_the_exact_header_blocks_and_big_endian_trailer() {
    let dir = scratch("stored-independent-spec");
    let path = dir.join("main.hl");
    let source = wire_source();
    fs::write(&path, &source).unwrap();
    let check = |derive: bool, success: bool| {
        let mut args = vec!["verify", "main.hl", "--lean", "pkg"];
        if derive {
            args.push("--lean-derive");
        }
        let (code, out, err) = run(&args, &dir);
        assert_eq!(code, if success { 0 } else { 1 }, "{out} {err}");
        let m = manifest(&dir);
        if success {
            assert_eq!(m["theorems"][0]["name"], "complete");
        } else {
            assert_eq!(m["not_emitted"][0]["name"], "complete");
            assert!(m.get("term_proofs").is_none());
        }
    };
    check(false, false);
    check(true, true);
    for (from, to) in [
        ("put(120, put(1, blocks", "put(119, put(1, blocks"),
        ("put(1, blocks", "put(2, blocks"),
        ("put(254, put(255,", "put(253, put(255,"),
        ("put(low(x), blocks", "put(x, blocks"),
        ("65521", "65519"),
        ("high(b)", "high(a)"),
        ("blocks(xs, 1, 0, 0)", "blocks(xs, 1, 0, 1)"),
    ] {
        let changed = source.replacen(from, to, 1);
        assert_ne!(source, changed);
        assert!(changed.contains(WIRE));
        fs::write(&path, changed).unwrap();
        check(true, false);
    }
}

#[test]
fn stored_writer_matches_the_entire_independent_wire_image() {
    if !available() {
        return;
    }
    let dir = build_stored_reader("wasm-independent-writer");
    fs::write(dir.join("main.hl"), wire_source()).unwrap();
    let (code, out, err) = verify(&dir);
    assert_eq!(code, 0, "{out} {err}");
    let m = manifest(&dir);
    let b = &m["artifact"]["bindings"][0];
    assert_eq!(b["observation"], "wrapped-recursive-image");
    assert_eq!(b["symbol"], "encode");
    assert!(b.get("prior").is_none());
    assert_eq!(b["frame"]["symbol"], "blocks");
    assert_eq!(b["frame"]["terminal_symbol"], "trailer");
    assert_eq!(b["frame"]["initial_words"], serde_json::json!([1, 0, 0]));
    let size = &m["structural_projections"][0]["writer_size"];
    assert_eq!(size["theorem"], "c_0_size");
    assert_eq!(b["writer_size"], size["theorem"]);
    assert_eq!(size["per_element"], 6);
    assert_eq!(size["overhead"], 11);
    assert_eq!(size["byte_fit"], true);
    audit_results(&dir, "app.wasm", &m, "checked", None);
    for (key, value) in [("per_element", 5), ("overhead", 12)] {
        let mut wrong = m.clone();
        wrong["structural_projections"][0]["writer_size"][key] = serde_json::json!(value);
        audit_results(
            &dir,
            "app.wasm",
            &wrong,
            key,
            Some("could not confirm linked reference or structural observations"),
        );
    }
    let mut wrong = m.clone();
    wrong["artifact"]["bindings"][0]["frame"]["initial_words"][2] = serde_json::json!(1);
    audit_results(
        &dir,
        "app.wasm",
        &wrong,
        "wrong_seed",
        Some("recursive image evidence mismatch"),
    );
    let mut wrong = m.clone();
    wrong["artifact"]["bindings"][0]["frame"]["symbol"] = serde_json::json!("encode");
    audit_results(
        &dir,
        "app.wasm",
        &wrong,
        "wrong_worker",
        Some("invalid writer or reader symbol"),
    );
}

#[test]
fn changed_writer_modulus_passes_the_command_but_loses_the_byte_law() {
    if !available() {
        return;
    }
    let dir = build_stored_reader("wasm-independent-modulus");
    fs::write(dir.join("main.hl"), wire_source()).unwrap();
    let bytes = fs::read(dir.join("app.wasm")).unwrap();
    mutate_word(&dir, &bytes, &WRITER_SUMS, 1, 0xf0);
    check_export(&dir, "0\n");
    let (code, out, err) = verify(&dir);
    assert_ne!(code, 0, "{out} {err}");
    assert_eq!(
        manifest(&dir)["artifact"]["bindings"][0]["symbol"],
        "encode"
    );
    assert!(
        format!("{out}{err}").contains("linked framed writer"),
        "{out} {err}"
    );
}

#[test]
fn archive_preserves_the_header_entries_and_receipt_without_a_reader() {
    if !available() {
        return;
    }
    let dir = fixture("settled_journal.hl", "wasm-independent-archive");
    build_derived(&dir);
    execute(&dir, 299, 0);
    let path = dir.join("main.hl");
    let s = fs::read_to_string(&path).unwrap();
    let (before, rest) = s.split_once("group entries").unwrap();
    let (_, after) = rest.split_once("fn total").unwrap();
    let law = r#"fn summary(xs: Journal) -> Journal {
    return push(9, push(6, push(4, ledger(xs, 11, 0))));
}
group journals = { archive };
claims {
    exact: require refines(all journals, summary);
}"#;
    fs::write(&path, format!("{before}{law}\nfn total{after}")).unwrap();
    let (code, out, err) = verify(&dir);
    assert_eq!(code, 0, "{out} {err}");
    let m = manifest(&dir);
    let b = &m["artifact"]["bindings"][0];
    assert_eq!(b["symbol"], "archive");
    assert_eq!(b["frame"]["symbol"], "writeLines");
    assert_eq!(b["frame"]["terminal_symbol"], "seal");
    assert_eq!(b["frame"]["initial_words"], serde_json::json!([11, 0, 7]));
    let size = &m["structural_projections"][0]["writer_size"];
    assert_eq!(b["writer_size"], "c_0_size");
    assert_eq!(size["per_element"], 1);
    assert_eq!(size["overhead"], 7);
    assert_eq!(size["byte_fit"], false);
    audit_results(&dir, "app.wasm", &m, "checked", None);
    let mut wrong = m.clone();
    wrong["structural_projections"][0]["writer_size"]["byte_fit"] = serde_json::json!(true);
    audit_results(
        &dir,
        "app.wasm",
        &wrong,
        "unconditional",
        Some("could not confirm linked reference or structural observations"),
    );
}

#[test]
fn writer_length_survives_a_wider_header_without_byte_credit() {
    if !available() {
        return;
    }
    let dir = scratch("writer-wide-header");
    // Both sides agree on the full word. Truncation would publish a
    // header identical to the old one, losing the actual high bit.
    let changed = wire_source()
        .replace("put(120, put(1, blocks", "put(376, put(1, blocks")
        .replace(
            "byteCell(120, byteCell(1, wireBody",
            "byteCell(376, byteCell(1, wireBody",
        );
    fs::write(dir.join("main.hl"), changed).unwrap();
    let (code, out, err) = run(
        &[
            "verify",
            "main.hl",
            "--lean-derive",
            "--lean",
            "pkg",
            "--check-lean",
            "pkg",
        ],
        &dir,
    );
    assert_eq!(code, 0, "{out} {err}");
    let m = manifest(&dir);
    let size = &m["structural_projections"][0]["writer_size"];
    assert_eq!(size["per_element"], 6);
    assert_eq!(size["overhead"], 11);
    assert_eq!(size["byte_fit"], false);

    // Even without an artifact, promoting Provides to Ready must fail.
    let mut promoted = m;
    promoted["structural_projections"][0]["writer_size"]["byte_fit"] = serde_json::json!(true);
    fs::write(dir.join("pkg/MANIFEST.json"), promoted.to_string()).unwrap();
    let (code, out, err) = run(
        &[
            "ingest-lean",
            "--fold-imports",
            "--package",
            "pkg",
            "-o",
            "wrong",
        ],
        &dir,
    );
    assert_ne!(code, 0);
    assert!(
        err.contains("could not confirm capacity or byte range"),
        "{out} {err}"
    );
    assert!(!dir.join("wrong/coverage.json").exists());
}

#[test]
fn all_recursive_arms_have_to_justify_the_same_growth_rate() {
    if !available() {
        return;
    }
    let dir = scratch("writer-uniform-rate");
    let uneven = r#"type Items { node: Action = Action::Empty; }
type Action = enum { Empty, Single(Int, Items), Pair(Int, Items) };
type List { node: Part = Part::End; }
type Part = enum { End, More(Int, List) };
fn add(w: Int, rest: List) -> List { return List { node: Part::More(w, rest) }; }
fn last(k: Int) -> List { return add(k, List { node: Part::End }); }
fn fill(xs: Items, k: Int) -> List {
    return match xs.node {
        Action::Empty -> last(k),
        Action::Single(w, rest) -> add(w & 15, fill(rest, k)),
        Action::Pair(w, rest) -> add(w & 15, add(0, fill(rest, k))),
    };
}
fn pack(xs: Items) -> List { return add(1, fill(xs, 2)); }
fn walk(xs: Items) -> List {
    return match xs.node {
        Action::Empty -> add(2, List { node: Part::End }),
        Action::Single(w, rest) -> add(w & 15, walk(rest)),
        Action::Pair(w, rest) -> add(w & 15, add(0, walk(rest))),
    };
}
fn expect(xs: Items) -> List { return add(1, walk(xs)); }
group bundles = { pack };
claims { complete: require refines(all bundles, expect); }
fn main() {}"#;
    let even = uneven
        .replace("add(0, fill(rest, k))", "fill(rest, k)")
        .replace("add(0, walk(rest))", "walk(rest)");
    for (source, expected) in [(even.as_str(), true), (uneven, false)] {
        fs::write(dir.join("main.hl"), source).unwrap();
        let (code, out, err) = run(
            &[
                "verify",
                "main.hl",
                "--lean-derive",
                "--lean",
                "pkg",
                "--check-lean",
                "pkg",
            ],
            &dir,
        );
        assert_eq!(code, 0, "{out} {err}");
        let m = manifest(&dir);
        assert_eq!(m["theorems"][0]["name"], "complete");
        let size = m["structural_projections"][0].get("writer_size");
        assert_eq!(size.is_some(), expected);
        if let Some(size) = size {
            assert_eq!(size["per_element"], 1);
            assert_eq!(size["overhead"], 2);
            assert_eq!(size["byte_fit"], true);
        }
    }
}
