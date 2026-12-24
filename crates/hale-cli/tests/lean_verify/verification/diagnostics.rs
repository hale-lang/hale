use super::{fixture, fs, lake, manifest, run};
use serde_json::{json, Value};

#[test]
fn failed_alternatives_and_negative_guards_keep_the_right_assumptions() {
    let dir = fixture("diagnostics.hl", "diagnostic-path");
    let original = fs::read_to_string(dir.join("main.hl")).unwrap();
    let src = original
        .replace("p0", "cap")
        .replace("p1", "amount")
        .replace(
            "((cap - amount) <= cap)",
            "(choose(amount < 0, cap, cap - amount) <= cap)",
        );
    fs::write(dir.join("main.hl"), &src).unwrap();
    let (code, out, err) = run(&["verify", "main.hl", "--json"], &dir);
    assert_ne!(code, 0, "{out} {err}");
    let r: Value = serde_json::from_str(&out).unwrap();
    let p = &r["proof"];
    assert_eq!(p["obligation"], "((cap - amount) <= cap)", "{out}");
    assert_eq!(
        p["assumptions"],
        json!(["(0 <= amount)", "(amount <= cap)", "(!(amount < 0))"])
    );
    let src = original.replace("return 0;", "return 4 / 2;");
    fs::write(dir.join("main.hl"), &src).unwrap();
    let (code, out, err) = run(&["verify", "main.hl", "--json"], &dir);
    assert_ne!(code, 0, "{out} {err}");
    let r: Value = serde_json::from_str(out.lines().next().unwrap()).unwrap();
    assert_eq!(r["proof"]["kind"], "unsupported", "{out}");
    assert_eq!(r["proof"]["unsupported"], json!(["integer_division"]));
    assert_eq!(r["proof"]["budgets"], json!([]));
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn int64_sub_le_distinguishes_missing_order_reasoning_from_exhaustion() {
    let dir = fixture("diagnostics.hl", "diagnostic-sub-le");
    let (code, out, err) = run(
        &[
            "verify",
            "main.hl",
            "--lean",
            "pkg",
            "--json",
        ],
        &dir,
    );
    assert_ne!(code, 0, "{out} {err}");
    let rows: Vec<Value> = out
        .lines()
        .map(|s| serde_json::from_str(s).unwrap())
        .collect();
    assert_eq!(rows.len(), 1, "{out} {err}");
    let p = &rows[0]["proof"];
    assert_eq!(p["ordinal"], 0, "{out}");
    assert_eq!(p["kind"], "unsupported");
    assert_eq!(p["obligation"], "((p0 - p1) <= p0)");
    assert_eq!(p["assumptions"], json!(["(0 <= p1)", "(p1 <= p0)"]));
    assert_eq!(
        p["unsupported"],
        json!(["signed_order_over_wrapping_arithmetic"])
    );
    assert_eq!(
        p["budgets"][0],
        json!({"name":"proof_steps","configured":1024,"consumed":5,"requested":null,"exhausted":false})
    );
    let m = manifest(&dir);
    assert_eq!(m["not_emitted"][0]["proof"], *p);
    assert_eq!(m["not_emitted"][0]["verdict"], "uncertified");
    assert_eq!(m["term_proofs"], json!([1]));
    let (code, _, err) = run(&["verify", "main.hl"], &dir);
    assert_ne!(code, 0);
    for text in [
        "sub_le",
        "(0 <= p1)",
        "(p1 <= p0)",
        "((p0 - p1) <= p0)",
        "unsupported",
        "5 of 1024 proof steps",
    ] {
        assert!(err.contains(text), "{err}");
    }
    let source = fs::read_to_string(dir.join("main.hl")).unwrap();
    let revised = source
        .replace("p0 - p1", "p0 + p1")
        .replace("p1 <= p0", "p1 == 0");
    fs::write(dir.join("main.hl"), revised).unwrap();
    let (code, out, err) = run(&["verify", "main.hl", "--json"], &dir);
    assert_eq!(code, 0, "{out} {err}");
    assert!(!out.contains("\"proof\""), "{out}");
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn int64_sub_le_closes_under_lean_derive_and_flags_invalid_wrapping_order() {
    let dir = fixture("diagnostics.hl", "diagnostic-sub-le-derive");
    let mut args = vec!["verify", "main.hl", "--lean", "pkg", "--lean-derive"];
    if lake().is_some() {
        args.extend(["--check-lean", "pkg"]);
    }
    let (code, out, err) = run(&args, &dir);
    assert_eq!(code, 0, "{out} {err}");
    let m = manifest(&dir);
    assert_eq!(m["theorems"].as_array().unwrap().len(), 2);
    assert!(m["not_emitted"].as_array().unwrap().is_empty());
    assert_eq!(m["term_proofs"], json!([0, 1]));
    let proofs = fs::read_to_string(dir.join("pkg/Proofs.lean")).unwrap();
    assert!(
        proofs.contains("((((0 : BitVec 64)).toInt <= (x1).toInt) → (((x1).toInt <= (x0).toInt) → (((x0 - x1)).toInt <= (x0).toInt)))"),
        "expected original goal and both premises in Proofs.lean:\n{proofs}"
    );

    // Control 1: drop `(p1 <= p0)` — wrapping subtraction underflows at `p0 = i64::MIN, p1 = 1`!
    let original = fs::read_to_string(dir.join("main.hl")).unwrap();
    let weakened = original.replace(
        "implies((0 <= p1), implies((p1 <= p0), ((p0 - p1) <= p0)))",
        "implies((0 <= p1), ((p0 - p1) <= p0))",
    );
    assert_ne!(original, weakened);
    fs::write(dir.join("main.hl"), weakened).unwrap();
    let (code, out, err) = run(
        &["verify", "main.hl", "--lean", "pkg", "--lean-derive", "--json"],
        &dir,
    );
    assert_ne!(code, 0, "{out} {err}");
    let bad_m = manifest(&dir);
    assert_eq!(bad_m["not_emitted"][0]["verdict"], "violated");

    // Control 2: uncertified wrapping signed-order obligation without small counterexample
    // (`p0 * p0 == 2` has no root mod 2^64) still reports `signed_order_over_wrapping_arithmetic`!
    let unresolved = original.replace(
        "implies((0 <= p1), implies((p1 <= p0), ((p0 - p1) <= p0)))",
        "implies(((p0 * p0) == 2), ((p0 - p1) <= p0))",
    );
    assert_ne!(original, unresolved);
    fs::write(dir.join("main.hl"), unresolved).unwrap();
    let (code, out, err) = run(
        &["verify", "main.hl", "--lean", "pkg", "--lean-derive", "--json"],
        &dir,
    );
    assert_ne!(code, 0, "{out} {err}");
    let row: Value = serde_json::from_str(out.lines().next().unwrap()).unwrap();
    assert_eq!(row["proof"]["kind"], "unsupported", "{out}");
    assert_eq!(row["proof"]["obligation"], "((p0 - p1) <= p0)");
    assert_eq!(
        row["proof"]["unsupported"],
        json!(["signed_order_over_wrapping_arithmetic"])
    );
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn rejected_ranges_report_the_preflight_limit_or_the_missing_rule() {
    let dir = super::scratch("loop-diagnostics");
    let source = r#"
fn count(xs: [Int; 257]) -> Int {
    let mut total = 0;
    for i in 0..257 { total += xs[i] & 1; }
    return total;
}
fn offset(n: Int) -> Int {
    let mut x = 1;
    for i in 1..n { x += i; }
    return x;
}
fn last(seed: Int) -> Int {
    let mut x = seed;
    for i in 5..=260 { x = i; }
    return x;
}
group counts = { count };
group offsets = { offset };
group limits = { last };
claims {
    within: require ensures(all counts, result <= 257);
    low: require ensures(all offsets, result != 0);
    final_value: require ensures(all limits, result == 260);
}
fn main() {}
"#;
    let path = dir.join("main.hl");
    fs::write(&path, source).unwrap();
    for derive in [false, true] {
        let mut args = vec!["verify", "main.hl", "--lean", "pkg", "--json"];
        if derive {
            args.push("--lean-derive");
        }
        let (code, out, err) = run(&args, &dir);
        assert_eq!(code, 1, "{out} {err}");
        let m = manifest(&dir);
        assert_eq!(m["term_proofs"], json!([2]));
        let rows: Vec<Value> = out
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect();
        assert_eq!(rows.len(), 2, "{out}");
        for (i, row) in rows.iter().enumerate() {
            assert_eq!(row["proof"]["ordinal"], i);
            assert_eq!(m["not_emitted"][i]["verdict"], "uncertified");
            assert_eq!(row["proof"], m["not_emitted"][i]["proof"]);
            assert_eq!(row["proof"]["assumptions"], json!([]));
        }
        let limit = &rows[0]["proof"];
        assert_eq!(limit["obligation"], "evaluate count");
        assert_eq!(limit["kind"], "exhausted");
        assert_eq!(limit["unsupported"], json!([]));
        assert_eq!(
            limit["budgets"],
            json!([{"name":"loop_iterations","configured":256,"consumed":0,
                    "requested":257,"exhausted":true}])
        );
        let bound = &rows[1]["proof"];
        assert_eq!(bound["obligation"], "evaluate offset");
        assert_eq!(bound["kind"], "unsupported");
        assert_eq!(bound["unsupported"], json!(["dynamic_range_bounds"]));
        assert_eq!(bound["budgets"], json!([]));

        // A zero lower bound takes the additive path. The increment must
        // be independent of the induction variable and the accumulator.
        for (increment, why) in [
            ("i", "input_dependent_loop_update"),
            ("x", "input_dependent_loop_update"),
            ("n / 2", "integer_division"),
        ] {
            let changed = source.replace("1..n { x += i;", &format!("0..n {{ x += {increment};"));
            fs::write(&path, changed).unwrap();
            let (code, out, err) = run(&args, &dir);
            assert_eq!(code, 1, "{out} {err}");
            let m = manifest(&dir);
            let row = &m["not_emitted"][1];
            assert_eq!(row["verdict"], "uncertified", "{out}");
            let reported: Value = serde_json::from_str(out.lines().nth(1).unwrap()).unwrap();
            assert_eq!(reported["proof"], row["proof"]);
            assert_eq!(row["proof"]["ordinal"], 1);
            assert_eq!(row["proof"]["kind"], "unsupported");
            assert_eq!(row["proof"]["unsupported"], json!([why]));
            assert_eq!(row["proof"]["budgets"], json!([]));
            assert_eq!(m["term_proofs"], json!([2]));
        }
        fs::write(&path, source).unwrap();
    }
    let (_, _, err) = run(&["verify", "main.hl"], &dir);
    assert!(
        err.contains("Used 0 of 256 loop iterations (limit reached, needed 257)"),
        "{err}"
    );
    assert!(err.contains("dynamic range bounds"), "{err}");

    // An inclusive range counts both endpoints and excludes the lower prefix.
    let longer = source.replace("5..=260", "5..=261");
    fs::write(&path, longer).unwrap();
    let (_, out, _) = run(&["verify", "main.hl", "--json"], &dir);
    let row: Value = serde_json::from_str(out.lines().last().unwrap()).unwrap();
    assert_eq!(row["proof"]["ordinal"], 2);
    assert_eq!(row["proof"]["budgets"][0]["requested"], 257);
    fs::remove_dir_all(dir).unwrap();
}
