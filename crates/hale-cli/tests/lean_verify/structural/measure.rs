use super::{check, fs, lake, refuse, repo, run, scratch, Command};
use serde_json::Value;

#[test]
fn additive_observations_follow_the_actual_helpers_and_original_tail() {
    let dir = scratch("additive-observations");
    let source =
        fs::read_to_string(repo().join("tests/lean/verification/additive_events.hl")).unwrap();
    let proof = check(&dir, &source);
    let (code, out, err) = run(&["run", "main.hl"], &dir);
    assert_eq!(code, 0, "{out} {err}");
    assert_eq!(proof.matches("private theorem increment_").count(), 12);
    assert!(proof.contains("theorem route_observed_"));
    let inventory: Value =
        serde_json::from_slice(&fs::read(dir.join("pkg/MANIFEST.json")).unwrap()).unwrap();
    let rows = inventory["structural_projections"].as_array().unwrap();
    assert_eq!(rows.len(), 3);
    let selected = rows[2]["functions"].as_array().unwrap();
    for name in ["priced", "double", "debit"] {
        assert!(selected.iter().any(|f| f["name"] == name), "{name}");
    }
    for (row, observer) in rows.iter().zip(["amount", "size"]) {
        let functions = row["functions"].as_array().unwrap();
        for name in [observer, "double", "debit", "mark"] {
            assert!(functions.iter().any(|f| f["name"] == name), "{name}");
        }
    }
    if let Some(lake) = lake() {
        // Change just the early helper in the equations. The application
        // claim, its statement and the ordered execution stay unchanged.
        let functions = rows[0]["functions"].as_array().unwrap();
        let index = |name: &str| {
            functions.iter().find(|f| f["name"] == name).unwrap()["index"]
                .as_u64()
                .unwrap()
        };
        let h = index("debit");
        let helper = index("double");
        let original = format!(":= (f{h} x1 (f{h} x1 x0))");
        let short = format!(":= (f{h} x1 x0)");
        assert!(proof
            .lines()
            .any(|line| line.starts_with(&format!("def f{helper} ")) && line.ends_with(&original)));
        let bad = proof.replacen(&original, &short, 1);
        fs::write(dir.join("Changed.lean"), bad).unwrap();
        let res = Command::new(lake)
            .args(["env", "lean", "../Changed.lean"])
            .current_dir(dir.join("pkg"))
            .output()
            .unwrap();
        let log = String::from_utf8_lossy(&res.stdout);
        assert!(
            !res.status.success() && log.contains("unsolved goals") && log.contains("Runs source"),
            "{log}"
        );
    }
    // Reordering the two helpers preserves the observations.
    check(
        &dir,
        &source.replace("mark(double(xs, n))", "double(mark(xs), n)"),
    );

    let bad = source.replace("debit(n, debit(n, xs))", "debit(n, xs)");
    refuse(&dir, &bad, "violated", &[]);
    let bad = source.replace("k & 2", "k & 1");
    refuse(&dir, &bad, "violated", &[0, 2]);
    let bad = source.replace("size(t) + 1", "size(t) + 2");
    refuse(&dir, &bad, "violated", &[0, 2]);
    let bad = source.replace("amount(t) + n", "amount(t) + (n + 1)");
    refuse(&dir, &bad, "violated", &[1, 2]);
    // The additive update needs the original accumulator. Even if a
    // discarded tail happens to be empty on some inputs, refuse the law.
    let bad = source.replace("mark(double(xs, n))", "mark(double(History { }, n))");
    refuse(&dir, &bad, "uncertified", &[1, 2]);
    // Preserve the query on the original tail and every recursive
    // call. Changing the posted value can leave the size untouched.
    for (from, to) in [
        ("double(xs, cents & 15)", "double(xs, cents & 7)"),
        ("priced(t, price)", "priced(t, price + 1)"),
        ("if n == price", "if n == price + 1"),
    ] {
        let bad = source.replacen(from, to, 1);
        refuse(&dir, &bad, "violated", &[0, 1]);
    }
    let bad = source.replace("priced(xs, cents & 15) + 2", "priced(xs, cents & 7) + 2");
    refuse(&dir, &bad, "uncertified", &[0, 1]);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn width_runs_and_copy_runs_recover_the_arbitrary_original_suffix() {
    let dir = scratch("ordered-runs");
    let source = format!(
        "{}\n{}",
        super::deflate_library(),
        super::deflate_entry("repeat_runs")
    );
    fs::write(dir.join("main.hl"), &source).unwrap();
    let (code, out, err) = run(&["verify", "main.hl", "--lean", "pkg"], &dir);
    assert_eq!(code, 0, "{out} {err}");
    let manifest: Value =
        serde_json::from_slice(&fs::read(dir.join("pkg/MANIFEST.json")).unwrap()).unwrap();
    assert_eq!(manifest["term_proofs"], serde_json::json!([0, 1]));
    for (i, names) in [
        ["readWidths", "prepend", "copiesOf", "row128", "put"],
        ["readCopies", "copies", "add256", "span256", "span1"],
    ]
    .iter()
    .enumerate()
    {
        let functions = manifest["structural_projections"][i]["functions"]
            .as_array()
            .unwrap();
        for name in names {
            assert!(functions.iter().any(|f| f["name"] == *name), "{name}");
        }
    }
    let proof = fs::read_to_string(dir.join("pkg/Proofs.lean")).unwrap();
    assert_eq!(proof.matches("private theorem consume_").count(), 2);
    assert_eq!(proof.matches("theorem ordered_").count(), 2);
    assert_eq!(
        proof.matches("HaleIR.Structural.Builds.consume ").count(),
        2
    );
    assert_eq!(proof.matches("have count : ").count(), 1);
    assert!(proof.matches("theorem route_prefix_count_").count() > 2);
    let (code, out, err) = run(&["run", "main.hl"], &dir);
    assert_eq!(code, 0, "{out} {err}");

    // A count alone cannot distinguish a changed payload, a different
    // terminal, a dropped suffix or a replacement constructor.
    for (from, to, verdict, unaffected) in [
        (
            "row1(w: Int, t: Octets) -> Octets { return put(w, t); }",
            "row1(w: Int, t: Octets) -> Octets { return put(w + 1, t); }",
            "uncertified",
            1,
        ),
        ("row64(w, row64(w, t))", "row64(w, t)", "uncertified", 1),
        (
            "return readWidths(prepend(xs, cmd), (cmd >> 4) & 255, cmd & 15);",
            "return readWidths(prepend(xs, cmd), (cmd >> 4) & 127, cmd & 15);",
            "uncertified",
            1,
        ),
        (
            "return readWidths(prepend(xs, cmd),",
            "return readWidths(prepend(Octets { node: Item::End }, cmd),",
            "uncertified",
            1,
        ),
        (
            "node: Action::Copy(d, t) }; }",
            "node: Action::Literal(d, t) }; }",
            "violated",
            0,
        ),
        (
            "span128(d, span128(d, t))",
            "span128(d, span128(d + 1, t))",
            "uncertified",
            0,
        ),
        (
            "return readCopies(copies(n, d, p), n & 511, d);",
            "return readCopies(copies(n, d, p), n & 511, d + 1);",
            "violated",
            0,
        ),
        (
            "return readCopies(copies(n, d, p), n & 511, d);",
            "return readCopies(copies(n, d, p), n & 255, d);",
            "uncertified",
            0,
        ),
        (
            "readCopies(t, n - 1, d)",
            "readCopies(t, n - 2, d)",
            "violated",
            0,
        ),
        (
            "Action::Short -> if n == 0 { Inspection { node: Seen::Actions(p) } }",
            "Action::Short -> if n == 0 { Inspection { node: Seen::Wrong } }",
            "uncertified",
            0,
        ),
    ] {
        let bad = source.replacen(from, to, 1);
        assert_ne!(bad, source, "{from}");
        refuse(&dir, &bad, verdict, &[unaffected]);
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn the_builder_law_observes_fields_ignored_by_the_reader() {
    let dir = scratch("ticket-batches");
    let source =
        fs::read_to_string(repo().join("tests/lean/verification/ticket_batches.hl")).unwrap();
    let proof = check(&dir, &source);
    let (code, out, err) = run(&["run", "main.hl"], &dir);
    assert_eq!(code, 0, "{out} {err}");
    assert_eq!(proof.matches("theorem ordered_").count(), 1);
    assert!(proof.contains("HaleIR.Structural.Builds.consume "));

    if let Some(lake) = lake() {
        // Substitute the booking for the gate in just the builder
        // conclusion. Reader agreement is insufficient for this equality.
        let (_, theorem) = proof.split_once("theorem ordered_").unwrap();
        let (_, result) = theorem.split_once(" = Nat.repeat ").unwrap();
        let actual = result.lines().next().unwrap();
        let changed = actual.replace("x2", "x1");
        assert_ne!(actual, changed);
        let bad = proof.replacen(actual, &changed, 1);
        fs::write(dir.join("Changed.lean"), bad).unwrap();
        let res = Command::new(lake)
            .args(["env", "lean", "../Changed.lean"])
            .current_dir(dir.join("pkg"))
            .output()
            .unwrap();
        let log = String::from_utf8_lossy(&res.stdout);
        assert!(!res.status.success() && log.contains("mismatch"), "{log}");
    }

    // Two different gates still meet the scanner's stated contract.
    // Do not issue a homogeneous constructor equality for this builder.
    let mixed = source
        .replace(
            "printSeat(id, prior, gate), gate)",
            "printSeat(id, prior, gate), gate + 1)",
        )
        .replace("== 9,", "== 10,");
    let proof = check(&dir, &mixed);
    let (code, out, err) = run(&["run", "main.hl"], &dir);
    assert_eq!(code, 0, "{out} {err}");
    assert!(!proof.contains("theorem ordered_"));
    assert!(proof.contains("HaleIR.Structural.Advances.complete "));
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn countdowns_track_multiple_fields_and_reject_a_non_decreasing_call() {
    let dir = scratch("shelf-restock");
    let source =
        fs::read_to_string(repo().join("tests/lean/verification/shelf_restock.hl")).unwrap();
    let proof = check(&dir, &source);
    assert_eq!(proof.matches("private theorem consume_").count(), 3);
    assert_eq!(proof.matches("theorem ordered_").count(), 3);
    assert_eq!(proof.matches("have count : ").count(), 1);
    let (code, out, err) = run(&["run", "main.hl"], &dir);
    assert_eq!(code, 0, "{out} {err}");
    if let Some(lake) = lake() {
        // Force a false natural upper bound without changing the program
        // or any ordinary claim. The kernel must reject the certificate.
        let bad = proof.replacen(" 3 (by decide +kernel))", " 2 (by decide +kernel))", 1);
        assert_ne!(bad, proof);
        fs::write(dir.join("Changed.lean"), bad).unwrap();
        let res = Command::new(lake)
            .args(["env", "lean", "../Changed.lean"])
            .current_dir(dir.join("pkg"))
            .output()
            .unwrap();
        let log = String::from_utf8_lossy(&res.stdout);
        assert!(!res.status.success() && log.contains("decide"), "{log}");
    }
    for (from, to, verdict, unaffected) in [
        (
            "loadOne(code, pair(xs, colour, code), colour)",
            "loadOne(code, pair(xs, colour, code), colour + 1)",
            "violated",
            &[1, 2][..],
        ),
        (
            "bundle(xs, colour & 31, code)",
            "bundle(xs, colour & 15, code)",
            "violated",
            &[1, 2][..],
        ),
        (
            "return collect(pair(xs, colour, code), 2,",
            "return collect(pair(xs, colour, code), 1,",
            "violated",
            &[0, 2],
        ),
        (
            "collect(t, count - 1, colour, code)",
            "collect(t, count - 1, colour + 1, code)",
            "violated",
            &[],
        ),
        (
            "collect(t, count - 1, colour, code)",
            "collect(xs, count - 1, colour, code)",
            "uncertified",
            &[],
        ),
        (
            "Contents::Bare -> if count == 0 { Receipt { node: Outcome::Accepted(xs) } }",
            "Contents::Bare -> if count == 0 { Receipt { node: Outcome::Reject } }",
            "violated",
            &[],
        ),
        (
            "loadOne(code, loadOne(code, xs, colour), colour)",
            "loadOne(code, loadOne(code, Shelf { node: Contents::Bare }, colour), colour)",
            "violated",
            &[],
        ),
        ("if (n & 4) == 0", "if (n & 8) == 0", "uncertified", &[0, 1]),
        (
            "order & 5, colour, code",
            "order & 7, colour, code",
            "violated",
            &[0, 1],
        ),
        (
            "code, order), colour, code, order);",
            "code, order), colour, code, order + 1);",
            "violated",
            &[0, 1],
        ),
    ] {
        let bad = source.replacen(from, to, 1);
        assert_ne!(bad, source, "{from}");
        refuse(&dir, &bad, verdict, unaffected);
    }
    fs::remove_dir_all(dir).unwrap();
}
