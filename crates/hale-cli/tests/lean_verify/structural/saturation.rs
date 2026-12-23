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
        let ok = expected.as_array().unwrap().len() == 8;
        assert_eq!(status, if ok { 0 } else { 1 }, "{out} {err}");
        let report = manifest(&dir);
        assert_eq!(report["term_proofs"], expected);
        report
    };
    let all = json!([0, 1, 2, 3, 4, 5, 6, 7]);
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
        ("(x & 143) == 8", "(x & 127) == 8", json!([3, 4, 5, 6, 7])),
        (
            "readBytes(prefix(xs, 0, 0), n)",
            "readBytes(prefix(xs, 0, 0), n + 1)",
            json!([0, 2, 3, 4, 5, 6]),
        ),
        (
            "allBytes(prefix(xs, 0, 0)), n",
            "allBytes(prefix(xs, 0, 0)), n + 1",
            json!([1, 2, 3, 4, 5, 6]),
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
        let report = project(&changed, &envelope, json!([2, 4, 5, 6, 7]));
        if from == "ResultCode::Dictionary" {
            assert!(report["not_emitted"]
                .as_array()
                .unwrap()
                .iter()
                .any(|r| r["ordinal"] == 3 && r["verdict"] == "violated"));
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
    for ty in ["Int", "Feed"] {
        let mut src = String::new();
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
            if ty == "Int" {
                assert_eq!(code, 0, "{out} {err}");
                continue;
            }
            assert_eq!(code, 1, "{out} {err}");
            let rows: Vec<Value> = out
                .lines()
                .map(|l| serde_json::from_str(l).unwrap())
                .collect();
            assert_eq!(rows.len(), 2, "{out} {err}");
            for law in rows {
                let proof = &law["proof"];
                assert_eq!(proof["kind"], "exhausted", "{law}");
                let cap = &proof["budgets"][0];
                assert_eq!(cap["name"], "closure_pairs");
                assert_eq!(cap["configured"], 32);
                assert_eq!(cap["consumed"], 32);
                assert_eq!(cap["requested"], 33);
            }
        }
    }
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
        (
            "agreement: require refines(all compact, large);",
            "",
            json!([1, 2]),
            "uncertified",
            1,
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
