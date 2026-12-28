//! Checked facts must be reusable without relying on claim order or
//! treating the surrounding application as an extra hypothesis.
use super::{check, fs, lake, repo, run, scratch, Command};
use serde_json::{json, Value};

fn example() -> String {
    fs::read_to_string(repo().join("tests/lean/verification/packet_formats.hl")).unwrap()
}

fn manifest(dir: &std::path::Path) -> Value {
    serde_json::from_slice(&fs::read(dir.join("pkg/MANIFEST.json")).unwrap()).unwrap()
}

#[test]
fn keep_identical_calls_while_rewriting_two_other_arguments() {
    let dir = scratch("keep-prefix");
    let source =
        fs::read_to_string(repo().join("tests/lean/verification/packet_prefix.hl")).unwrap();
    fs::write(dir.join("main.hl"), &source).unwrap();
    let (status, out, err) = run(&["verify", "main.hl", "--lean", "pkg"], &dir);
    assert_eq!(status, 1, "{out} {err}");
    assert_eq!(manifest(&dir)["term_proofs"], json!([0]));
    check(&dir, &source);
    assert_eq!(manifest(&dir)["term_proofs"], json!([0, 1]));
    for changed in [
        source.replace("readings(x), readings(y)", "readings(y), readings(x)"),
        source.replace("small(prefix), join(readings", "small(x), join(readings"),
    ] {
        assert_ne!(changed, source);
        fs::write(dir.join("main.hl"), changed).unwrap();
        let (status, out, err) = run(
            &["verify", "main.hl", "--lean", "pkg", "--lean-derive"],
            &dir,
        );
        assert_eq!(status, 1, "{out} {err}");
        assert_eq!(manifest(&dir)["term_proofs"], json!([0]));
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn keep_decoder_proofs_independent_of_the_other_implementation_and_specification() {
    let dir = scratch("frame-spec");
    let base = repo().join("tests/lean/verification");
    let source = fs::read_to_string(base.join("decoder.hl")).unwrap();
    let lib = base.join("deflate");
    let local = dir.join("deflate");
    fs::create_dir_all(&local).unwrap();
    for part in ["shared.hl", "streams.hl", "dynamic.hl", "fixed.hl"] {
        fs::copy(lib.join(part), local.join(part)).unwrap();
    }
    let envelope = fs::read_to_string(lib.join("envelope.hl")).unwrap();
    let project = |src: &str, library: &str, expected: Value| {
        fs::write(dir.join("main.hl"), src).unwrap();
        fs::write(local.join("envelope.hl"), library).unwrap();
        let (status, out, err) = run(
            &["verify", "main.hl", "--lean", "pkg", "--lean-derive"],
            &dir,
        );
        let ok = expected.as_array().unwrap().len() == 10;
        assert_eq!(status, if ok { 0 } else { 1 }, "{out} {err}");
        let report = manifest(&dir);
        assert_eq!(report["term_proofs"], expected);
        report
    };
    let all = json!([0, 1, 2, 3, 4, 5, 6, 7, 8, 9]);
    project(&source, &envelope, all.clone());
    let proof = fs::read_to_string(dir.join("pkg/Proofs.lean")).unwrap();
    for ordinal in [0, 1, 7] {
        assert!(proof.contains(&format!("theorem c_{ordinal}_capacity_bytes :")));
        assert!(proof.contains(&format!("theorem c_{ordinal}_capacity :")));
        assert!(proof.contains(&format!("theorem c_{ordinal}_projection :")));
    }
    // The next block may consume the unread suffix of a dynamic
    // block. A non-bit in this position invalidates the mixed byte
    // argument while leaving every comparison and bound intact.
    let dynamic = fs::read_to_string(lib.join("dynamic.hl")).unwrap();
    let poisoned = dynamic.replace(
        "Action::Boundary(t)",
        "Action::Boundary(Tape { node: Bit::Next(2, t) })",
    );
    assert_ne!(dynamic, poisoned);
    fs::write(local.join("dynamic.hl"), poisoned).unwrap();
    let result = project(&source, &envelope, all.clone());
    let rows = result["sequence_bounds"].as_array().unwrap();
    assert_eq!(rows.len(), 6);
    for row in rows {
        assert_eq!(row["byte_output"]["conditional"], true);
        assert!(row.get("word_fit").is_none());
    }
    fs::write(local.join("dynamic.hl"), dynamic).unwrap();

    let (head, body) = source.split_once("claims {\n").unwrap();
    let (rows, tail) = body.split_once("}\n").unwrap();
    let reversed = rows.lines().rev().collect::<Vec<_>>().join("\n");
    project(
        &format!("{head}claims {{\n{reversed}\n}}\n{tail}"),
        &envelope,
        all,
    );
    for (from, to, retained) in [
        (
            "(x & 143) == 8",
            "(x & 127) == 8",
            json!([3, 4, 5, 6, 7, 8, 9]),
        ),
        (
            "readBytes(prefix(xs, 0, 0), n)",
            "readBytes(prefix(xs, 0, 0), n + 1)",
            json!([0, 2, 3, 4, 5, 6, 8, 9]),
        ),
        (
            "allBytes(prefix(xs, 0, 0)), n",
            "allBytes(prefix(xs, 0, 0)), n + 1",
            json!([1, 2, 3, 4, 5, 6, 8, 9]),
        ),
    ] {
        let altered = envelope.replacen(from, to, 1);
        assert_ne!(envelope, altered);
        project(&source, &altered, retained);
    }
    // A bad definition of the expected terminal cannot invalidate
    // agreement of the two independent readers with each other.
    for (from, to) in [
        ("ResultCode::Dictionary", "ResultCode::Header"),
        ("window), w, 1, 0", "window), w, 0, 0"),
    ] {
        let changed = source.replace(from, to);
        assert_ne!(changed, source);
        let report = project(&changed, &envelope, json!([2, 4, 5, 6, 7, 8, 9]));
        if from == "ResultCode::Dictionary" {
            assert!(report["not_emitted"]
                .as_array()
                .unwrap()
                .iter()
                .any(|r| r["ordinal"] == 3 && r["verdict"] == "violated"));
        }
    }
    // Both readers and the frame specification share the same
    // primitive. A bug there can leave all eight comparisons intact.
    let shared = fs::read_to_string(lib.join("shared.hl")).unwrap();
    for (from, to, indexed, witness) in [
        ("d == 1 { b & 255 }", "d == 2 { b & 255 }", false, true),
        ("((d - 1) & 32767)", "((d - 1) & 32766)", true, false),
        ("((d - 1) & 32767)", "((d - 1) & 65535)", true, false),
        (
            "at(h, d) } else { 256 }",
            "at(h, d - 1) } else { 256 }",
            true,
            true,
        ),
    ] {
        let changed = shared.replacen(from, to, 1);
        assert_ne!(changed, shared);
        fs::write(local.join("shared.hl"), changed).unwrap();
        let end = if indexed { 9 } else { 8 };
        let report = project(&source, &envelope, json!((0..end).collect::<Vec<_>>()));
        for row in report["not_emitted"].as_array().unwrap() {
            assert_eq!(
                row["verdict"],
                if witness { "violated" } else { "uncertified" }
            );
        }
    }
    fs::write(local.join("shared.hl"), shared).unwrap();
    for (from, to, end) in [
        ("distance > 32768", "distance > 32767", 9),
        ("distance < 1", "distance < 0", 9),
        ("offset == 0", "offset == 1", 8),
        ("    indexing: require refines(all slots, lookup);", "", 8),
    ] {
        let changed = source.replace(from, to);
        assert_ne!(changed, source);
        project(&changed, &envelope, json!((0..end).collect::<Vec<_>>()));
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn masked_offsets_keep_distinct_inputs_and_require_both_endpoints() {
    let dir = scratch("price-band");
    let source = fs::read_to_string(repo().join("tests/lean/verification/price_band.hl")).unwrap();
    fs::write(dir.join("main.hl"), &source).unwrap();
    let (code, out, err) = run(&["verify", "main.hl", "--lean", "pkg"], &dir);
    assert_eq!(code, 1, "{out} {err}");
    assert!(manifest(&dir).get("term_proofs").is_none());
    let proof = check(&dir, &source);
    assert_eq!(manifest(&dir)["term_proofs"], json!([0, 1]));
    if let Some(lake) = lake() {
        // A wrong endpoint in a replay rule must fail even with the
        // original implementation, reference and claim intact.
        let wrong = proof.replacen("31#64 71#64 5", "31#64 72#64 5", 1);
        assert_ne!(wrong, proof);
        fs::write(dir.join("Changed.lean"), wrong).unwrap();
        let rejected = Command::new(lake)
            .current_dir(dir.join("pkg"))
            .args(["env", "lean", "../Changed.lean"])
            .output()
            .unwrap();
        assert!(!rejected.status.success());
        let diagnostics = String::from_utf8_lossy(&rejected.stdout);
        assert!(diagnostics.contains("decide"), "{diagnostics}");
    }
    for (from, to, inner) in [
        ("cost > 71", "cost > 72", false),
        ("cost - waiver", "cost + waiver", false),
        ("count > 9", "count > 8", true),
        ("selected(items, waiver)", "selected(items, count)", true),
        ("count - 2", "count - 9223372036854775805", true),
    ] {
        let changed = source.replace(from, to);
        assert_ne!(changed, source);
        fs::write(dir.join("main.hl"), changed).unwrap();
        let (code, out, err) = run(
            &["verify", "main.hl", "--lean", "pkg", "--lean-derive"],
            &dir,
        );
        assert_eq!(code, 1, "{out} {err}");
        let report = manifest(&dir);
        if inner {
            assert_eq!(report["term_proofs"], json!([1]));
        } else {
            assert!(report.get("term_proofs").is_none());
        }
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn packet_formats_use_transitivity_then_congruence_in_either_order() {
    let dir = scratch("packet-order");
    let source = example();
    fs::write(dir.join("main.hl"), &source).unwrap();
    // Both original proofs still run without saturation. Unresolved
    // refines rows keep their existing gate.
    let (status, out, err) = run(&["verify", "main.hl", "--lean", "pkg"], &dir);
    assert_eq!(status, 1, "{out} {err}");
    assert_eq!(manifest(&dir)["term_proofs"], json!([2, 3]));
    // A program argument must not turn proof discovery on.
    assert_ne!(run(&["run", "main.hl", "--lean-derive"], &dir).0, 0);
    let (status, out, err) = run(&["run", "--lean-derive", "main.hl"], &dir);
    assert_eq!(status, 0, "{out} {err}");
    let original = check(&dir, &source);
    let audit = |rounds: &[u64]| {
        let m = manifest(&dir);
        assert_eq!(m["term_proofs"], json!([0, 1, 2, 3]));
        let rows = m["structural_projections"].as_array().unwrap();
        assert_eq!(rows.len(), rounds.len());
        for (i, round) in rounds.iter().enumerate() {
            assert_eq!(rows[i]["ordinal"], i);
            assert_eq!(rows[i]["closure"][0]["round"].as_u64().unwrap_or(0), *round);
        }
    };
    audit(&[2, 1, 0, 0]);
    assert!(original.contains("Eq.symm (Cut_"));
    if let Some(lake) = lake() {
        // Swap the independent history with the input. Both have
        // exactly the same inductive type.
        let wrong = original.replacen(" x1 x2)) (Cut_", " x0 x2)) (Cut_", 1);
        assert_ne!(original, wrong);
        fs::write(dir.join("Changed.lean"), wrong).unwrap();
        let rejected = Command::new(lake)
            .current_dir(dir.join("pkg"))
            .args(["env", "lean", "../Changed.lean"])
            .output()
            .unwrap();
        assert!(!rejected.status.success());
        let diagnostics = String::from_utf8_lossy(&rejected.stdout);
        assert!(diagnostics.contains("mismatch"), "{diagnostics}");
    }
    let (prefix, rest) = source.split_once("claims {\n").unwrap();
    let (rows, suffix) = rest.split_once("}\n").unwrap();
    let flipped = rows.lines().rev().collect::<Vec<_>>().join("\n");
    let reversed = format!("{prefix}claims {{\n{flipped}\n}}\n{suffix}");
    check(&dir, &reversed);
    audit(&[0, 0, 1, 2]);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn only_typed_structural_pairs_spend_the_same_selection_in_either_order() {
    use std::fmt::Write;
    let dir = scratch("packet-selection");
    let packet = example();
    for ty in ["Int", "Ignored", "Feed"] {
        let mut src = String::new();
        // A separate constructor family can fill the first selection,
        // but cannot supply any inputs to the packet format proof.
        if ty == "Ignored" {
            writeln!(src, "type Ignored {{ node: Marker = Marker::Blank; }}").unwrap();
            writeln!(src, "type Marker = enum {{ Blank, Add(Int, Ignored) }};").unwrap();
        }
        for i in 0..35 {
            writeln!(src, "fn aaa{i}(x: {ty}) -> {ty} {{ return x; }}").unwrap();
        }
        let entries = (0..34)
            .map(|i| format!("aaa{i}"))
            .collect::<Vec<_>>()
            .join(", ");
        writeln!(src, "group unrelated = {{ {entries} }};").unwrap();
        let (before, rest) = packet.split_once("claims {\n").unwrap();
        let (rows, after) = rest.split_once("}\n").unwrap();
        let extra = "    also: require refines(all unrelated, aaa34);\n";
        for laws in [format!("{extra}{rows}"), format!("{rows}{extra}")] {
            fs::write(
                dir.join("main.hl"),
                format!("{src}{before}claims {{\n{laws}}}\n{after}"),
            )
            .unwrap();
            let (code, out, err) = run(&["verify", "main.hl", "--lean-derive", "--json"], &dir);
            assert_eq!(code, 0, "{out} {err}");
            if ty == "Int" {
                continue;
            }
            let path = dir.join("main.hl");
            let input = fs::read_to_string(&path).unwrap();
            if ty == "Feed" {
                // The first selection is full, but both formats still
                // have independent comparisons to the same readings.
                let proof = check(&dir, &input);
                assert!(proof.contains("Eq.symm"));
                assert_eq!(manifest(&dir)["term_proofs"], json!([0, 1, 2, 3, 4]));
            }
            let changed = input.replace("join(oldLog, large(xs))", "join(xs, large(xs))");
            assert_ne!(input, changed);
            fs::write(path, changed).unwrap();
            let (code, out, err) = run(&["verify", "main.hl", "--lean-derive", "--json"], &dir);
            assert_eq!(code, 1, "{out} {err}");
            assert!(
                out.contains("retain") && !out.contains("closure_pairs"),
                "{out}"
            );
        }
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn competing_results_of_the_same_producer_exhaust_both_orders() {
    use std::fmt::Write;
    let dir = scratch("packet-results");
    let packet = example();
    let (before, rest) = packet.split_once("claims {\n").unwrap();
    let (rows, after) = rest.split_once("}\n").unwrap();
    // Fill the narrowed selection too. Each candidate really does
    // compare small to another result, but none relates it to large.
    let mut src = String::new();
    let mut extra = String::new();
    for i in 0..34 {
        writeln!(src, "fn aaa{i}(x: Feed) -> Feed {{ return small(x); }}").unwrap();
        writeln!(extra, "    link{i}: require refines(all compact, aaa{i});").unwrap();
    }
    for (first, laws) in [
        (34, format!("{extra}{rows}")),
        (0, format!("{rows}{extra}")),
    ] {
        fs::write(
            dir.join("main.hl"),
            format!("{src}{before}claims {{\n{laws}}}\n{after}"),
        )
        .unwrap();
        let (code, out, err) = run(&["verify", "main.hl", "--lean-derive", "--json"], &dir);
        assert_eq!(code, 1, "{out} {err}");
        let rows: Vec<Value> = out
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect();
        assert_eq!(rows.len(), 2, "{out} {err}");
        for (i, law) in rows.iter().enumerate() {
            let proof = &law["proof"];
            assert_eq!(proof["ordinal"], first + i, "{law}");
            assert_eq!(proof["kind"], "exhausted", "{law}");
            let cap = &proof["budgets"][0];
            assert_eq!(cap["name"], "closure_pairs");
            assert_eq!(cap["configured"], 32);
            assert_eq!(cap["consumed"], 32);
            assert_eq!(cap["requested"], 33);
        }
    }
    fs::remove_dir_all(dir).unwrap();
}

fn competing_readers() -> String {
    use std::fmt::Write;
    let mut src = String::from("fn buffered(xs: Feed) -> Log { return pack(xs, 5, 0, 0); }\n");
    // These comparisons fill the first batch. Their signature and
    // reader match the real goal, but only they call buffered.
    for i in 0..35 {
        writeln!(
            src,
            "fn aaa{i}(xs: Feed) -> Feed {{ return readLog(buffered(xs)); }}"
        )
        .unwrap();
    }
    let names = (0..34)
        .map(|i| format!("aaa{i}"))
        .collect::<Vec<_>>()
        .join(", ");
    writeln!(src, "group cached = {{ {names} }};").unwrap();
    src
}

#[test]
fn a_recovered_producer_exposes_the_next_comparison_in_either_order() {
    let dir = scratch("packet-reading-digits");
    let packet = example();
    let (library, _) = packet.split_once("fn afterSmall").unwrap();
    let mut src = library.to_owned() + &competing_readers();
    // The first selection is full. Narrowing recovers small = readings
    // from stamped, but only the reference mentions the input to digitsLaw.
    src += r#"
fn digits(xs: Feed) -> Int {
    return match xs.node {
        Reading::End -> 0,
        Reading::Next(x, t) -> x + 100 * digits(t),
    };
}
fn expected(xs: Feed) -> Int {
    return match xs.node {
        Reading::End -> 0,
        Reading::Next(x, t) -> (x & 31) + 100 * expected(t),
    };
}
fn compact(xs: Feed) -> Int { return digits(readings(xs)); }
fn total(xs: Feed) -> Int { return expected(xs); }
fn stamped(xs: Feed, mark: Int) -> Int { return mark + digits(small(xs)); }
fn invoice(xs: Feed, mark: Int) -> Int { return mark + expected(xs); }
group summaries = { stamped };
group formatted = { small };
group readingsSummary = { compact };
"#;
    let mut rows = [
        "    other: require refines(all cached, aaa34);",
        "    summary: require refines(all summaries, invoice);",
        "    digitsLaw: require refines(all readingsSummary, total);",
        "    compactLaw: require refines(all formatted, readings);",
    ];
    let program =
        |rows: &[&str]| format!("{src}claims {{\n{}\n}}\nfn main() {{}}\n", rows.join("\n"));
    let original = program(&rows);
    check(&dir, &original);
    rows.reverse();
    check(&dir, &program(&rows));

    for edge in [rows[0], rows[1]] {
        let omitted = original.replace(edge, "");
        fs::write(dir.join("main.hl"), omitted).unwrap();
        let (code, out, err) = run(
            &["verify", "main.hl", "--lean-derive", "--lean", "pkg"],
            &dir,
        );
        assert_eq!(code, 1, "{out} {err}");
        let m = manifest(&dir);
        assert_eq!(m["term_proofs"], json!([0, 2]));
        assert_eq!(m["not_emitted"][0]["name"], "summary");
        assert_eq!(m["not_emitted"][0]["verdict"], "uncertified");
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_shared_consumer_does_not_require_the_other_producer() {
    let dir = scratch("packet-producers");
    let mut src = competing_readers();
    src += &example().replace(
        "claims {\n",
        "claims {\n    bufferedRead: require refines(all cached, aaa34);\n",
    );
    fs::write(dir.join("main.hl"), &src).unwrap();
    let (code, out, err) = run(
        &["verify", "main.hl", "--lean-derive", "--lean", "pkg"],
        &dir,
    );
    assert_eq!(code, 0, "{out} {err}");
    assert_eq!(
        manifest(&dir)["term_proofs"],
        serde_json::json!([0, 1, 2, 3, 4])
    );

    let changed = src.replace("join(oldLog, large(xs))", "join(xs, large(xs))");
    assert_ne!(src, changed);
    fs::write(dir.join("main.hl"), changed).unwrap();
    let (code, out, err) = run(
        &["verify", "main.hl", "--lean-derive", "--lean", "pkg"],
        &dir,
    );
    assert_eq!(code, 1, "{out} {err}");
    let m = manifest(&dir);
    assert_eq!(m["term_proofs"], serde_json::json!([0, 2, 3, 4]));
    assert_eq!(m["not_emitted"][0]["name"], "retain");
    assert_eq!(m["not_emitted"][0]["verdict"], "violated");
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn unsupported_cycles_changed_context_and_missing_edges_stay_local() {
    let dir = scratch("packet-negatives");
    let source = example();
    let wide = "wide_readings: require refines(all wide, readings);";
    for (from, to, remaining, kind, count) in [
        (
            "join(oldLog, large(xs))",
            "join(xs, large(xs))",
            json!([1, 2, 3]),
            "violated",
            1,
        ),
        (wide, "", json!([2]), "uncertified", 2),
        (
            wide,
            "reverse: require refines(all wide, small);",
            json!([2]),
            "uncertified",
            3,
        ),
        (
            "pack(xs, 7, 0, 0)",
            "pack(xs, 7, 0, 1)",
            json!([2]),
            "violated",
            3,
        ),
    ] {
        let bad = source.replacen(from, to, 1);
        assert_ne!(source, bad);
        fs::write(dir.join("main.hl"), bad).unwrap();
        let (code, out, err) = run(
            &["verify", "main.hl", "--lean", "pkg", "--lean-derive"],
            &dir,
        );
        assert_eq!(code, 1, "{out} {err}");
        let m = manifest(&dir);
        assert_eq!(m["term_proofs"], remaining, "{from}");
        let missing = m["not_emitted"].as_array().unwrap();
        assert_eq!(missing.len(), count, "{from}");
        assert!(missing.iter().all(|x| x["verdict"] == kind), "{missing:?}");
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn reuse_an_equivalent_producer_before_a_consumer_duplicates_its_input() {
    let dir = scratch("packet-archive");
    let source = example();
    let (library, _) = source.split_once("fn afterSmall").unwrap();
    let operations = r#"fn archive(xs: Feed, old: Feed) -> Feed {
    return join(old, join(xs, join(xs, join(xs, old))));
}
fn brief(xs: Feed, old: Feed) -> Feed { return archive(small(xs), old); }
fn detailed(xs: Feed, old: Feed) -> Feed { return archive(large(xs), old); }
fn recorded(xs: Feed, old: Feed) -> Feed {
    return join(old, join(large(xs), join(large(xs), join(large(xs), old))));
}
group formats = { brief, detailed };
group compact = { small };
group wide = { large };
"#;
    let report = "report: require refines(all formats, recorded);";
    let compact = "compact_readings: require refines(all compact, readings);";
    let wide = "wide_readings: require refines(all wide, readings);";
    let program = |rows: [&str; 3]| {
        format!(
            "{library}{operations}claims {{\n    {}\n}}\nfn main() {{}}\n",
            rows.join("\n    ")
        )
    };
    let src = program([report, compact, wide]);
    let proof = check(&dir, &src);
    assert_eq!(manifest(&dir)["term_proofs"], json!([0, 1, 2]));
    assert!(proof.contains("theorem c_0_projection"));
    let project = |input: &str, expected: i32| {
        fs::write(dir.join("main.hl"), input).unwrap();
        let (code, out, err) = run(
            &["verify", "main.hl", "--lean-derive", "--lean", "pkg"],
            &dir,
        );
        assert_eq!(code, expected, "{out} {err}");
        manifest(&dir)
    };
    let reversed = project(&program([wide, compact, report]), 0);
    assert_eq!(reversed["term_proofs"], json!([0, 1, 2]));
    assert_eq!(reversed["theorems"][2]["name"], "report");
    // Neither lower equation is an assumption. Both have to replay.
    for edge in [wide, compact] {
        let m = project(&src.replace(edge, ""), 1);
        assert_eq!(m["term_proofs"], json!([1]));
        assert_eq!(m["not_emitted"][0]["name"], "report");
        assert_eq!(m["not_emitted"][0]["verdict"], "uncertified");
    }
    for change in [
        "archive(small(old), old)",
        "archive(small(xs), xs)",
        "archive(small(old), xs)",
    ] {
        let bad = src.replace("archive(small(xs), old)", change);
        assert_ne!(bad, src);
        let m = project(&bad, 1);
        assert_eq!(m["term_proofs"], json!([1, 2]));
        assert_eq!(m["not_emitted"][0]["name"], "report");
        assert_eq!(m["not_emitted"][0]["verdict"], "violated");
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_tagged_archive_can_use_the_signature_inside_the_wrapper_on_overflow() {
    use std::fmt::Write;
    let dir = scratch("tagged-archive");
    let source = example();
    let (library, _) = source.split_once("fn afterSmall").unwrap();
    let mut src = library.to_owned();
    src += "fn archive(xs: Feed, old: Feed) -> Feed { return join(old, join(xs, join(xs, join(xs, old)))); }\n";
    // Same two inputs as the archive, but each forwards independently
    // of the caller that takes an extra tag.
    for i in 0..35 {
        writeln!(
            src,
            "fn aaa{i}(xs: Feed, old: Feed) -> Feed {{ return archive(xs, old); }}"
        )
        .unwrap();
    }
    let copies = (0..34)
        .map(|i| format!("aaa{i}"))
        .collect::<Vec<_>>()
        .join(", ");
    writeln!(src, "group copies = {{ {copies} }};").unwrap();
    src += r#"fn brief(xs: Feed, old: Feed, tag: Int) -> Feed { return archive(small(xs), add(tag, old)); }
fn detailed(xs: Feed, old: Feed, tag: Int) -> Feed { return archive(large(xs), add(tag, old)); }
fn recorded(xs: Feed, old: Feed, tag: Int) -> Feed {
    return join(add(tag, old), join(large(xs), join(large(xs), join(large(xs), add(tag, old)))));
}
group formats = { brief, detailed };
group compact = { small };
group wide = { large };
"#;
    let copies = "copiesAgree: require refines(all copies, aaa34);";
    let cases = "    report: require refines(all formats, recorded);\n    compact_readings: require refines(all compact, readings);\n    wide_readings: require refines(all wide, readings);";
    let original = format!("{src}claims {{\n    {copies}\n{cases}\n}}\nfn main() {{}}\n");
    let reversed = format!("{src}claims {{\n{cases}\n    {copies}\n}}\nfn main() {{}}\n");
    check(&dir, &original);
    let m = manifest(&dir);
    assert_eq!(m["term_proofs"], json!([0, 1, 2, 3]));
    let project = |input: &str, expected: i32| {
        fs::write(dir.join("main.hl"), input).unwrap();
        let (code, out, err) = run(
            &["verify", "main.hl", "--lean-derive", "--lean", "pkg"],
            &dir,
        );
        assert_eq!(code, expected, "{out} {err}");
        manifest(&dir)
    };
    assert_eq!(project(&reversed, 0)["term_proofs"], json!([0, 1, 2, 3]));
    let wrong = original.replace("small(xs), add(tag, old)", "small(xs), add(tag + 1, old)");
    assert_ne!(original, wrong);
    let m = project(&wrong, 1);
    assert_eq!(m["term_proofs"], json!([0, 2, 3]));
    assert_eq!(m["not_emitted"][0]["name"], "report");
    assert_eq!(m["not_emitted"][0]["verdict"], "violated");
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn specialized_calls_do_not_displace_unrelated_packet_history() {
    use std::fmt::Write;
    let dir = scratch("packet-specializations");
    // The initial comparisons concern a different family. The remaining
    // helpers share the packet encoder, with a fixed width that neither
    // history uses. Each list alone can fill the selection limit.
    let mut src = String::from(
        "type Note { node: Mark = Mark::Blank; }\ntype Mark = enum { Blank, Put(Int, Note) };\n",
    );
    let mut claims = String::new();
    for (group, prefix, signature) in [
        ("notes", "aaa", "(x: Note) -> Note { return x; }"),
        (
            "samples",
            "aab",
            "(x: Feed) -> Log { return pack(add(0, x), 4, 0, 0); }",
        ),
    ] {
        for i in 0..35 {
            writeln!(src, "fn {prefix}{i}{signature}").unwrap();
        }
        let entries = (0..34)
            .map(|i| format!("{prefix}{i}"))
            .collect::<Vec<_>>()
            .join(", ");
        writeln!(src, "group {group} = {{ {entries} }};").unwrap();
        writeln!(
            claims,
            "    {group}Law: require refines(all {group}, {prefix}34);"
        )
        .unwrap();
    }
    src += &example().replace("claims {\n", &format!("claims {{\n{claims}"));
    check(&dir, &src);
    assert_eq!(manifest(&dir)["term_proofs"], json!([0, 1, 2, 3, 4, 5]));

    let changed = src.replace("join(oldLog, large(xs))", "join(xs, large(xs))");
    assert_ne!(changed, src);
    fs::write(dir.join("main.hl"), changed).unwrap();
    let (code, out, err) = run(
        &["verify", "main.hl", "--lean-derive", "--lean", "pkg"],
        &dir,
    );
    assert_eq!(code, 1, "{out} {err}");
    let m = manifest(&dir);
    assert_eq!(m["term_proofs"], json!([0, 1, 3, 4, 5]));
    assert_eq!(m["not_emitted"][0]["name"], "retain");
    assert_eq!(m["not_emitted"][0]["verdict"], "violated");
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn an_unrelated_producer_type_does_not_crowd_out_packet_agreement() {
    use std::fmt::Write;
    let dir = scratch("packet-intermediate-type");
    // The comparison with pack is genuine, but the compact and wide
    // readers never construct a Holder. Their shared signature alone
    // cannot distinguish the extra equations from useful dependencies.
    let mut src = String::from(
        r#"type Holder { item: Wrap = Wrap::Empty; }
type Wrap = enum { Empty, Has(Feed) };
fn enclose(xs: Feed) -> Holder { return Holder { item: Wrap::Has(xs) }; }
fn packet(h: Holder, width: Int, n: Int, p: Int) -> Log {
    return match h.item {
        Wrap::Empty -> Log { node: Packet::End },
        Wrap::Has(xs) -> pack(xs, width, n, p),
    };
}
"#,
    );
    let mut entries = vec![];
    for i in 0..34 {
        entries.push(format!("adapt{i}"));
        writeln!(src, "fn adapt{i}(xs: Feed, width: Int, n: Int, p: Int) -> Log {{ return packet(enclose(xs), width, n, p); }}").unwrap();
    }
    writeln!(src, "group wrapped = {{ {} }};", entries.join(", ")).unwrap();
    let source = example().replace(
        "claims {\n",
        &format!("{src}claims {{\n    samePackets: require refines(all wrapped, pack);\n"),
    );
    check(&dir, &source);
    assert_eq!(manifest(&dir)["term_proofs"], json!([0, 1, 2, 3, 4]));

    for (from, to, keep, lost) in [
        (
            "packet(enclose(xs), width, n, p)",
            "packet(enclose(xs), width, n, p + 1)",
            [1, 2, 3, 4],
            "samePackets",
        ),
        (
            "join(oldLog, large(xs))",
            "join(xs, large(xs))",
            [0, 2, 3, 4],
            "retain",
        ),
    ] {
        let changed = source.replacen(from, to, 1);
        assert_ne!(changed, source);
        fs::write(dir.join("main.hl"), changed).unwrap();
        let (code, out, err) = run(
            &["verify", "main.hl", "--lean-derive", "--lean", "pkg"],
            &dir,
        );
        assert_eq!(code, 1, "{out} {err}");
        let m = manifest(&dir);
        assert_eq!(m["term_proofs"], json!(keep));
        assert_eq!(m["not_emitted"][0]["name"], lost);
        assert_eq!(m["not_emitted"][0]["verdict"], "violated");
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_failed_peer_does_not_spend_the_search_on_its_callees() {
    use std::fmt::Write;
    let dir = scratch("packet-prerequisites");
    let packet = example();
    let (library, _) = packet.split_once("fn afterSmall").unwrap();
    let mut src = library.to_owned();
    src += r#"
fn bad(x: Feed) -> Feed { return add(0, x); }
fn invoice(x: Feed, y: Feed, n: Int) -> Feed { return if n == 0 { readings(x) } else { readings(y) }; }
fn charged(x: Feed, y: Feed, n: Int) -> Feed { return if n == 0 { large(x) } else { large(y) }; }
fn issued(x: Feed, y: Feed, n: Int) -> Feed { return if n == 0 { small(x) } else { small(y) }; }
group packet = { small };
group other = { large };
group summary = { issued };
group order = { charged };
"#;
    // Each alternative has a valid first arm and a wrong second arm.
    // Neither its result comparison nor the bad callee is a premise.
    let mut names = Vec::new();
    for i in 0..30 {
        names.push(format!("alt{i}"));
        writeln!(src, "fn alt{i}(x: Feed, y: Feed, n: Int) -> Feed {{ return if n == 0 {{ readings(x) }} else {{ bad(y) }}; }}").unwrap();
    }
    writeln!(src, "group samples = {{ {} }};", names.join(", ")).unwrap();
    let mut laws = [
        "    samplesLaw: require refines(all samples, charged);",
        "    compare: require refines(all summary, charged);",
        "    billed: require refines(all summary, invoice);",
        "    fixed: require refines(all order, invoice);",
        "    first: require refines(all packet, readings);",
        "    second: require refines(all other, readings);",
        "    incorrect: require refines(all packet, bad);",
    ];
    for _ in 0..2 {
        let program = format!(
            "{src}\nclaims {{\n{}\n}}\nfn main() {{}}\n",
            laws.join("\n")
        );
        fs::write(dir.join("main.hl"), program).unwrap();
        let (code, out, err) = run(
            &["verify", "main.hl", "--lean-derive", "--lean", "pkg"],
            &dir,
        );
        assert_eq!(code, 1, "{out} {err}");
        let m = manifest(&dir);
        assert_eq!(m["term_proofs"], json!([1, 2, 3, 4, 5]));
        let missing = m["not_emitted"].as_array().unwrap();
        assert_eq!(missing.len(), 2);
        for row in missing {
            assert_eq!(row["verdict"], "violated");
            assert!(row["name"] == "samplesLaw" || row["name"] == "incorrect");
        }
        if let Some(lake) = lake() {
            let built = Command::new(lake)
                .current_dir(dir.join("pkg"))
                .arg("build")
                .output()
                .unwrap();
            assert!(built.status.success(), "{built:?}");
        }
        laws.reverse();
    }
    fs::remove_dir_all(dir).unwrap();
}
