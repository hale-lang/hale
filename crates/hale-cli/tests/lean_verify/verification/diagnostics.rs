use super::{fixture, fs, manifest, run};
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
            "--lean-derive",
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
