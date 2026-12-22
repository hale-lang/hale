//! Structural induction, including an accumulator unrelated to code generation.
use super::{lake, repo, run, scratch};
use std::{fs, path::Path, process::Command};

fn check(dir: &Path, source: &str) -> String {
    fs::write(dir.join("main.hl"), source).unwrap();
    let (code, out, err) = run(
        &["verify", "main.hl", "--lean", "pkg", "--lean-derive"],
        dir,
    );
    assert_eq!(code, 0, "{out} {err}");
    if lake().is_some() {
        let (code, out, err) = run(
            &["verify", "main.hl", "--lean-derive", "--check-lean", "pkg"],
            dir,
        );
        assert_eq!(code, 0, "{out} {err}");
    }
    fs::read_to_string(dir.join("pkg/Proofs.lean")).unwrap()
}

fn refuse(dir: &Path, source: &str, verdict: &str, remaining: &[u32]) -> String {
    fs::write(dir.join("main.hl"), source).unwrap();
    let (code, out, err) = run(&["verify", "main.hl", "--lean", "pkg"], dir);
    assert_ne!(code, 0, "{out} {err}");
    let manifest: serde_json::Value =
        serde_json::from_slice(&fs::read(dir.join("pkg/MANIFEST.json")).unwrap()).unwrap();
    assert_eq!(manifest["not_emitted"][0]["verdict"], verdict, "{manifest}");
    if remaining.is_empty() {
        assert!(manifest.get("term_proofs").is_none(), "{manifest}");
    } else {
        assert_eq!(
            manifest["term_proofs"],
            serde_json::json!(remaining),
            "{manifest}"
        );
    }
    format!("{out} {err}")
}

#[test]
fn continuation_and_stack_are_generalized_over_all_constructors() {
    let source = fs::read_to_string(repo().join("tests/lean/verification/expression.hl")).unwrap();
    let dir = scratch("structural-context");
    let proof = check(&dir, &source);
    assert!(proof.contains("induction x0 generalizing x1 x2"));
    assert!(proof.contains("@HaleIR.ReturnsLike"));
    if let Some(lake) = lake() {
        // Alter only the machine's subtraction in the emitted equations.
        // Direct rechecking must fail even without the package digest.
        let (prefix, rest) = proof.rsplit_once(" - ").unwrap();
        fs::write(dir.join("Changed.lean"), format!("{prefix} + {rest}")).unwrap();
        let done = Command::new(lake)
            .args(["env", "lean", "../Changed.lean"])
            .current_dir(dir.join("pkg"))
            .output()
            .unwrap();
        let log = String::from_utf8_lossy(&done.stdout);
        assert!(
            !done.status.success() && log.contains("unsolved goals"),
            "{log}"
        );
    }
    for (a, b) in [
        ("peek(pop(s)) - peek(s)", "peek(s) - peek(pop(s))"),
        ("CodeNode::Sub(k) })),", "CodeNode::Add(k) })),"),
        ("CodeNode::Push(n, k) }", "CodeNode::Push(n + 1, k) }"),
    ] {
        let bad = source.replace(a, b);
        assert_ne!(bad, source);
        let log = refuse(&dir, &bad, "violated", &[]);
        assert!(log.contains("Num(") && log.contains("returns"), "{log}");
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn ordinary_tree_folds_share_a_reference_but_need_individual_proofs() {
    let dir = scratch("structural-folds");
    let source = r#"type Load { part: Batch = Batch::Each(0); }
type Batch = enum { Wrap(Load), Split(Load, Load), Each(Int) };

fn total(t: Load) -> Int {
    return match t.part {
        Batch::Each(n) -> n,
        Batch::Wrap(inner) -> total(inner),
        Batch::Split(a, b) -> total(a) + total(b),
    };
}
fn accumulate(t: Load, carry: Int) -> Int {
    return match t.part {
        Batch::Split(a, b) -> accumulate(a, accumulate(b, carry)),
        Batch::Each(n) -> n + carry,
        Batch::Wrap(inner) -> accumulate(inner, carry),
    };
}
fn collected(t: Load) -> Int { return accumulate(t, 0); }
fn combine(x: Int, y: Int) -> Int { return x + y; }
fn recursive(t: Load) -> Int {
    return match t.part {
        Batch::Each(n) -> n,
        Batch::Split(a, b) -> combine(recursive(a), recursive(b)),
        Batch::Wrap(inner) -> recursive(inner),
    };
}
group totals = { collected, recursive };
group singles = { recursive };
claims {
    same: require refines(all totals, total);
    direct: require refines(all singles, total);
}
fn main() {
    let row = Load { part: Batch::Wrap(Load { part: Batch::Split(Load { part: Batch::Each(5) }, Load { part: Batch::Each(6) }) }) };
    std::test::assert(collected(row) == 11 && recursive(row) == total(row), "total");
}
"#;
    let proof = check(&dir, source);
    assert_eq!(proof.matches("theorem induction_").count(), 3);
    assert!(proof.contains("BitVec.add_assoc"));
    for (old, new, verdict) in [
        ("n + carry", "n - carry", "violated"),
        ("accumulate(t, 0)", "accumulate(t, 1)", "violated"),
        (
            "return accumulate(t, 0);",
            "println(0); return accumulate(t, 0);",
            "uncertified",
        ),
        (
            "return accumulate(t, 0);",
            "return collected(t);",
            "uncertified",
        ),
    ] {
        let changed = source.replace(old, new);
        assert_ne!(changed, source);
        refuse(&dir, &changed, verdict, &[1]);
    }
    fs::remove_dir_all(dir).unwrap();
}
