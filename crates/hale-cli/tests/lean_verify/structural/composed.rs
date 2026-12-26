use super::{check, deflate_entry, deflate_library, fs, repo, run, scratch};
use serde_json::{json, Value};
use std::path::Path;

fn inventory(dir: &Path) -> Value {
    serde_json::from_slice(&fs::read(dir.join("pkg/MANIFEST.json")).unwrap()).unwrap()
}

fn verify(dir: &Path, source: &str, derive: bool, expected: i32) -> Value {
    fs::write(dir.join("main.hl"), source).unwrap();
    let mut args = vec!["verify", "main.hl", "--lean", "pkg"];
    if derive {
        args.push("--lean-derive");
    }
    let (code, out, err) = run(&args, dir);
    assert_eq!(code, expected, "{out} {err}");
    inventory(dir)
}

fn rounds(m: &Value) {
    let rows = m["structural_projections"].as_array().unwrap();
    for (row, round) in rows.iter().zip([2, 1]) {
        assert_eq!(row["closure"][0]["round"], round);
    }
    for row in &rows[2..] {
        assert!(row.get("closure").is_none(), "{row:?}");
    }
}

#[test]
fn observations_use_independent_raw_and_framed_round_trips() {
    let dir = scratch("nested-scalar");
    let source = format!(
        "{}\n{}",
        deflate_library(),
        deflate_entry("scalar_agreement")
    );
    let no_search = verify(&dir, &source, false, 1);
    assert_eq!(no_search["term_proofs"], json!([2, 3, 4, 5, 6, 7, 8]));
    let m = verify(&dir, &source, true, 0);
    assert_eq!(m["term_proofs"], json!([0, 1, 2, 3, 4, 5, 6, 7, 8]));
    rounds(&m);
    for name in [
        "rawScalar",
        "frameScalar",
        "encode",
        "compress",
        "scalar",
        "baseline",
        "normalized",
    ] {
        assert!(
            m["structural_projections"][0]["functions"]
                .as_array()
                .unwrap()
                .iter()
                .any(|f| f["name"] == name),
            "{name}"
        );
    }
    // The status observer must use identical arguments. A different
    // capacity changes the returned tag on some input lengths.
    let changed = source.replace(
        "status(frameScalar(xs, n))",
        "status(frameScalar(xs, n + 1))",
    );
    let m = verify(&dir, &changed, true, 1);
    assert_eq!(m["term_proofs"], json!([1, 2, 3, 4, 5, 6, 7, 8]));
    assert_eq!(m["not_emitted"][0]["verdict"], "violated");
    // The earlier substitution steps are proved inside the composed
    // evidence. A damaged writer leaves only genuinely independent laws.
    let changed = source.replace(
        "wrap(encode(xs), adler(xs, 1, 0))",
        "wrap(encode(xs), adler(xs, 0, 0))",
    );
    let m = verify(&dir, &changed, true, 1);
    assert_eq!(m["term_proofs"], json!([2, 3, 4, 5, 6, 7]));
    assert!(m["not_emitted"]
        .as_array()
        .unwrap()
        .iter()
        .all(|x| x["verdict"] == "violated"));
    // Replacing the framed equation with a circular equality loses
    // the same proofs, but does not supply a counterexample.
    let cycle = source.replace(
        "frameRound: require refines(all framed, observed);",
        "cycle: require refines(all framed, rawScalar);",
    );
    let m = verify(&dir, &cycle, true, 1);
    assert_eq!(m["term_proofs"], json!([2, 3, 4, 5, 6, 7]));
    assert!(m["not_emitted"]
        .as_array()
        .unwrap()
        .iter()
        .all(|x| x["verdict"] == "uncertified"));
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn nested_proofs_preserve_word_operations_and_the_previous_input() {
    let dir = scratch("nested-printers");
    let source =
        fs::read_to_string(repo().join("tests/lean/verification/label_printers.hl")).unwrap();
    let no_search = verify(&dir, &source, false, 1);
    assert_eq!(no_search["term_proofs"], json!([2, 3, 4]));
    let proof = check(&dir, &source);
    let m = inventory(&dir);
    assert_eq!(m["term_proofs"], json!([0, 1, 2, 3, 4]));
    rounds(&m);
    assert!(proof.contains("Eq.symm (Cut_"));
    let (code, out, err) = run(&["run", "--lean-derive", "main.hl"], &dir);
    assert_eq!(code, 0, "{out} {err}");
    // With `markings` intact (`first == labels` and `second == labels`), replacing
    // `rightBill` with `reverse` remains derivable via synthesized congruence lemmas.
    let derivable = source.replacen(
        "rightBill: require refines(all others, expected);",
        "reverse: require refines(all others, left);",
        1,
    );
    let m = verify(&dir, &derivable, true, 0);
    assert_eq!(m["term_proofs"], json!([0, 1, 2, 3, 4]));

    for (from, to, remaining) in [
        (
            "second(xs)), rate & 255",
            "second(xs)), rate | 255",
            json!([2, 4]),
        ),
        (
            "append(prior, first(xs))",
            "append(xs, first(xs))",
            json!([3, 4]),
        ),
        (
            "mark((x >> 4) & 15, second(t))",
            "mark((x >> 3) & 15, second(t))",
            json!([2]),
        ),
    ] {
        let bad = source.replacen(from, to, 1);
        assert_ne!(bad, source);
        let m = verify(&dir, &bad, true, 1);
        assert_eq!(m["term_proofs"], remaining, "{from}");
    }
    // Without `second` in `printers`, `pricing` and `reverse` form an ungrounded cycle.
    let ungrounded_cycle = derivable.replacen(
        "group printers = { first, second };",
        "group printers = { first };",
        1,
    );
    let m = verify(&dir, &ungrounded_cycle, true, 1);
    assert_eq!(m["term_proofs"], json!([2, 4]));
    assert!(m["not_emitted"]
        .as_array()
        .unwrap()
        .iter()
        .all(|x| x["verdict"] == "uncertified"));
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn shared_state_inside_a_larger_context_keeps_the_public_argument() {
    let dir = scratch("journal-state");
    let source = fs::read_to_string(repo().join("tests/lean/verification/fee_journal.hl")).unwrap();
    let plain = verify(&dir, &source, false, 1);
    assert_eq!(plain["not_emitted"][0]["verdict"], "uncertified");
    assert!(plain.get("term_proofs").is_none());

    let proof = check(&dir, &source);
    assert_eq!(super::comparisons_generalizing(&proof, "x1 x2 x3"), 1);
    assert!(proof.contains("theorem c_0_projection"));

    // Swapping the increments preserves the printed sum. Neither the
    // balance nor the count in the complete returned journal is correct.
    for (before, after) in [
        ("balance + x, count + 1", "balance + 1, count + x"),
        ("fee, balance + x", "fee + 1, balance + x"),
        ("7, 11, 0, tax", "7, 12, 0, tax"),
        ("balance + fee + tax", "balance + fee + 1"),
        ("readLines(rest, 1)", "readLines(rest, 0)"),
    ] {
        let changed = source.replacen(before, after, 1);
        assert_ne!(source, changed);
        super::loses_comparison(&dir, &changed, &[]);
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn stored_writer_preserves_the_complete_big_endian_checksum_suffix() {
    let dir = scratch("stored-trailer");
    let stored = fs::read_to_string(repo().join("tests/lean/verification/stored.hl")).unwrap();
    let (writer, _) = stored.split_once("fn after(").unwrap();
    // Observe the wire bytes directly. The ordinary decoder shares the
    // writer's checksum helpers and would miss a coordinated change.
    let source = format!(
        r#"{writer}// Extract the complete suffix of the stored writer. The two header bytes
// precede a sequence of one-octet blocks, then an empty final block.
fn tail(xs: Octets) -> Octets {{
    return match xs.node {{
        Cell::End -> Octets {{ node: Cell::End }},
        Cell::Next(x, rest) -> rest,
    }};
}}
fn suffix(xs: Octets, skip: Int) -> Octets {{
    return match xs.node {{
        Cell::End -> Octets {{ node: Cell::End }},
        Cell::Next(x, rest) -> if skip == 0 {{
            if x == 1 {{ tail(tail(tail(tail(rest)))) }} else {{ suffix(rest, 5) }}
        }} else {{ suffix(rest, skip - 1) }},
    }};
}}
fn wireTrailer(xs: Octets) -> Octets {{ return suffix(encode(xs), 2); }}
fn checksumOctets(xs: Octets, s: Int, t: Int) -> Octets {{
    return match xs.node {{
        Cell::End -> put((t >> 8) & 255, put(t & 255,
            put((s >> 8) & 255, put(s & 255, Octets {{ node: Cell::End }})))),
        Cell::Next(x, rest) -> checksumOctets(rest, (s + (x & 255)) % 65521,
            (t + ((s + (x & 255)) % 65521)) % 65521),
    }};
}}
fn expected(xs: Octets) -> Octets {{ return checksumOctets(xs, 1, 0); }}
group encoded = {{ wireTrailer }};
claims {{
    exactTrailer: require refines(all encoded, expected);
}}
fn main() {{ }}
"#
    );
    let plain = verify(&dir, &source, false, 1);
    assert_eq!(plain["not_emitted"][0]["verdict"], "uncertified");
    let proof = check(&dir, &source);
    assert_eq!(super::comparisons_generalizing(&proof, "x1 x2"), 1);
    assert!(proof.contains("BitVec.srem"));
    for (before, after) in [
        ("blocks(xs, 1, 0, 0)", "blocks(xs, 1, 0, 1)"),
        ("b + nextA(a, x)", "b + a"),
        ("high(b)", "high(a)"),
        ("65521", "65519"),
        ("nextB(b, a, x), flip", "nextB(b, a, x), 1"),
    ] {
        let changed = source.replacen(before, after, 1);
        assert_ne!(source, changed);
        super::loses_comparison(&dir, &changed, &[]);
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn constructor_fields_keep_their_own_arguments_and_family() {
    let dir = scratch("enclosed-journal");
    let original =
        fs::read_to_string(repo().join("tests/lean/verification/settled_journal.hl")).unwrap();
    let (prefix, _) = original.split_once("group entries").unwrap();
    let statement = r#"type Parcel { data: Status = Status::Empty; }
type Status = enum { Empty, Ok(Int, Journal), Pending(Int, Journal) };
fn publish(xs: Journal, day: Int, opening: Int) -> Parcel {
    return Parcel { data: Status::Ok(day, writeLines(xs, opening, 0, 7)) };
}
fn expected(xs: Journal, day: Int, opening: Int) -> Parcel {
    return Parcel { data: Status::Ok(day, ledger(xs, opening, 0)) };
}
group reports = { publish };
claims {
    allDays: require refines(all reports, expected);
}
fn main() {}"#;
    let source = format!("{prefix}{statement}\n");
    let proof = check(&dir, &source);
    assert!(proof.contains("using congrArg (fun x3 :"));
    for (before, after) in [
        (
            "Status::Ok(day, writeLines",
            "Status::Pending(day, writeLines",
        ),
        (
            "Status::Ok(day, writeLines",
            "Status::Ok(opening, writeLines",
        ),
        ("writeLines(xs, opening", "writeLines(xs, day"),
        ("opening, 0, 7", "opening, 0, 8"),
    ] {
        let changed = source.replacen(before, after, 1);
        assert_ne!(source, changed);
        super::loses_comparison(&dir, &changed, &[]);
    }
    fs::remove_dir_all(dir).unwrap();
}
