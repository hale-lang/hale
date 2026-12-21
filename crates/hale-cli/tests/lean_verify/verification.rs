use super::{lake, repo, run, scratch};

use std::{
    fs,
    path::{Path, PathBuf},
};

fn fixture(which: &str, tag: &str) -> PathBuf {
    let dir = scratch(tag);
    fs::copy(
        repo().join("tests/lean/verification").join(which),
        dir.join("main.hl"),
    )
    .unwrap();
    dir
}

fn manifest(dir: &Path) -> serde_json::Value {
    serde_json::from_slice(&fs::read(dir.join("pkg/MANIFEST.json")).unwrap()).unwrap()
}

#[test]
fn deadlock_freedom_follows_the_binding_at_the_read() {
    let dir = scratch("deadlock-read-site");
    fs::copy(
        repo().join("tests/lean/regressions/read-site.hl"),
        dir.join("main.hl"),
    )
    .unwrap();
    let (code, out, err) = run(&["verify", "main.hl", "--lean", "pkg"], &dir);
    assert_ne!(code, 0, "{out} {err}");
    let m = manifest(&dir);
    assert_eq!(m["not_emitted"].as_array().unwrap().len(), 1);
    assert_eq!(m["not_emitted"][0]["ordinal"], 0);
    assert_eq!(m["theorems"].as_array().unwrap().len(), 1);
    assert_eq!(m["theorems"][0]["ordinal"], 1);
    assert!(fs::read_to_string(dir.join("pkg/Proofs.lean"))
        .unwrap()
        .contains("theorem c_1 "));
}

#[test]
fn value_and_progress_claims_replay_the_original_terms() {
    let dir = fixture("values.hl", "values");
    let (code, out, err) = run(
        &[
            "verify",
            "main.hl",
            "--lean",
            "pkg",
            "--lean-derive",
            "--dump-topology=graph.json",
        ],
        &dir,
    );
    assert_eq!(code, 0, "{out} {err}");
    let m = manifest(&dir);
    assert_eq!(m["term_proofs"], serde_json::json!([0, 1, 2, 3, 4, 5, 6]));
    assert_eq!(m["derivation"]["runs"][0]["theorem"], "c_7_runs");
    let pr = fs::read_to_string(dir.join("pkg/Proofs.lean")).unwrap();
    for t in m["theorems"].as_array().unwrap() {
        let line = t["line"].as_u64().unwrap() as usize;
        assert!(pr
            .lines()
            .nth(line - 1)
            .unwrap()
            .starts_with(&format!("theorem {} :", t["theorem"].as_str().unwrap())));
    }
    assert!(pr.contains("(x0 + x0) = (x0 * (2 : BitVec 64))"));
    assert!(pr.contains("x0 x1 other : BitVec 64"));
    assert!(pr.contains("HaleControl.mayWait") && pr.contains("And.intro"));
    assert!(!pr.contains("native_decide") && !pr.contains("sorry"));
    let (code, _, err) = run(&["topology", "graph", "graph.json"], &dir);
    assert_eq!(code, 0, "{err}");
    let (code, _, err) = run(
        &["verify", "main.hl", "--lean-derive", "--lean-check", "pkg"],
        &dir,
    );
    assert_eq!(code, 0, "{err}");
    if lake().is_some() {
        let (code, out, err) = run(
            &["verify", "main.hl", "--lean-derive", "--check-lean", "pkg"],
            &dir,
        );
        assert_eq!(code, 0, "{out} {err}");
    }
    // Same graph, verdict and function signature. Different terms.
    let src = dir.join("main.hl");
    fs::write(
        &src,
        fs::read_to_string(&src)
            .unwrap()
            .replace("return x + x;", "return x * 2;"),
    )
    .unwrap();
    let (code, _, err) = run(
        &["verify", "main.hl", "--lean-derive", "--check-lean", "pkg"],
        &dir,
    );
    assert_ne!(code, 0);
    assert!(err.contains("stale proof inputs"), "{err}");
}

#[test]
fn a_counterexample_or_unknown_never_gets_a_theorem() {
    let dir = fixture("values.hl", "failures");
    let src = dir.join("main.hl");
    let original = fs::read_to_string(&src).unwrap();
    for (from, to, why) in [
        ("x + x", "x", "on [1] returns 1, expected 2"),
        ("x + x", "x + x + 7", "on [0] returns 7, expected 0"),
        ("x + secret - secret", "x + secret", "changes its return"),
        ("x + x", "x * x", "falsifies the contract"),
        ("x + x", "x / 2", "needs a wait graph"),
        ("result == x", "result == missing", "no parameter `missing`"),
        (
            "{ price };",
            "{ price, project };",
            "on [1, 0] returns 1, expected 2",
        ),
    ] {
        fs::write(&src, original.replace(from, to)).unwrap();
        let (code, out, err) = run(&["verify", "main.hl", "--lean", "pkg"], &dir);
        assert_ne!(code, 0, "{from} {to} {out}");
        assert!(err.contains(why), "{err}");
        let m = manifest(&dir);
        let gaps = m["not_emitted"].as_array().unwrap();
        assert!(!gaps.is_empty(), "{m}");
        for gap in gaps {
            assert!(m["theorems"]
                .as_array()
                .unwrap()
                .iter()
                .all(|t| t["ordinal"] != gap["ordinal"]));
        }
    }
}

#[test]
fn missing_evidence_names_the_obligation_and_rejects_bad_operands() {
    let dir = fixture("obligations.hl", "gaps");
    let (code, _, err) = run(&["verify", "main.hl", "--lean", "pkg"], &dir);
    assert_ne!(code, 0);
    let m = manifest(&dir);
    assert_eq!(m["theorems"], serde_json::json!([]));
    let gaps = m["not_emitted"].as_array().unwrap();
    assert_eq!(gaps.len(), 6, "{err}");
    let plans = m["obligations"].as_array().unwrap();
    assert_eq!(plans.len(), gaps.len());
    assert_eq!(plans[0]["law"]["predicate"], "exactly_once");
    assert_eq!(plans[0]["law"]["topics"].as_array().unwrap().len(), 2);
    assert_eq!(plans[2]["engine"], "timing");
    assert_eq!(plans[3]["law"]["number"], 250);
    assert_eq!(plans[4]["engine"], "value");
    for (gap, why) in gaps.iter().zip([
        "recovery",
        "linearization",
        "leakage",
        "scheduling",
        "PriceLaw",
        "induction",
    ]) {
        assert_eq!(gap["verdict"], "uncertified");
        assert!(gap["reason"].as_str().unwrap().contains(why), "{gap}");
    }
    let src = dir.join("main.hl");
    let original = fs::read_to_string(&src).unwrap();
    for (from, to, why) in [
        ("250 ns", "0 ns", "positive nanosecond"),
        ("250 ns", "250 ms", "ns"),
        ("Replies, id", "Replies, other", "must be keyed_by other"),
    ] {
        fs::write(&src, original.replace(from, to)).unwrap();
        let (code, _, err) = run(&["verify", "main.hl"], &dir);
        assert_ne!(code, 0);
        assert!(err.contains(why), "{err}");
    }
}

#[test]
fn proof_claims_do_not_require_a_special_export() {
    let dir = fixture("ordinary.hl", "ordinary");
    let p = dir.join("main.hl");
    let src = fs::read_to_string(&p).unwrap();
    fs::write(&p, src.replace("fn quote", "@export(direct) fn quote")).unwrap();
    assert_ne!(run(&["check", "main.hl"], &dir).0, 0);
    // An unsupported body remains an ordinary, well-typed function.
    // The artifact proof cannot certify a division.
    fs::write(&p, src.replace("x + x", "x / 2")).unwrap();
    let (code, _, err) = run(&["verify", "main.hl", "--lean", "pkg"], &dir);
    assert_ne!(code, 0);
    assert!(err.contains("leakage model"), "{err}");
}

#[test]
fn refinement_references_cannot_be_supplied_by_an_importer() {
    let dir = scratch("reference-seed");
    fs::create_dir(dir.join("lib")).unwrap();
    let claims = r#"
fn scale(x: Int) -> Int { return x + x; }
locus Account {
    params { balance: Int = 0; }
    fn deposit(amount: Int) { self.balance += amount; }
}
group accounts = { Account };
group scales = { scale };
claims {
    agreed: require refines(all scales, twice);
    serial: require linearizable(all accounts, next_balance);
    named: require theorem(all scales, doubled_law);
}
"#;
    fs::write(dir.join("lib/cost.hl"), claims).unwrap();
    let definitions = r#"
fn twice(x: Int) -> Int { return x * 2; }
fn next_balance(s: Int, amount: Int) -> Int { return amount + s; }
fn doubled_law(x: Int, r: Int) -> Bool { return r == x * 2; }
"#;
    // Neither a matching definition nor a contradicting one may turn
    // the missing reference into a proof or a counterexample.
    for (entry, factor) in [("lib/cost.hl", 2), ("main.hl", 2), ("main.hl", 3)] {
        let other = definitions.replace("x * 2", &format!("x * {factor}"));
        let app = format!(
            r#"
import "./lib" as cost;
{other}
main locus Runner {{ run() {{ println(cost::scale(3)); }} }}
fn main() {{ Runner {{ }}; }}
"#
        );
        fs::write(dir.join("main.hl"), app).unwrap();
        let (code, out, err) = run(&["verify", entry, "--lean", "pkg"], &dir);
        assert_ne!(code, 0, "{out} {err}");
        for name in ["twice", "next_balance", "doubled_law"] {
            assert!(err.contains(&format!("`{name}`")), "{err}");
        }
        assert!(!err.contains("__unbound$"), "{err}");
        let m = manifest(&dir);
        let open = m["not_emitted"].as_array().unwrap();
        assert_eq!(open.len(), 3, "{m}");
        assert!(
            open.iter().all(|row| row["verdict"] == "uncertified"),
            "{m}"
        );
        assert_eq!(m["term_proofs"], serde_json::json!([]), "{m}");
    }
    // A sibling file in the declaring seed can supply the definitions
    // even though the application still has the wrong multiplier.
    fs::write(dir.join("lib/spec.hl"), definitions).unwrap();
    let (code, out, err) = run(&["verify", "main.hl", "--lean", "pkg"], &dir);
    assert_eq!(code, 0, "{out} {err}");
    assert_eq!(manifest(&dir)["term_proofs"], serde_json::json!([0, 1, 2]));
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn refinement_covers_the_resolved_group_and_checks_both_bodies() {
    let dir = fixture("refinement.hl", "refinement");
    let args = [
        "verify",
        "main.hl",
        "--lean",
        "pkg",
        "--dump-topology=graph.json",
    ];
    let (code, out, err) = run(&args, &dir);
    assert_eq!(code, 0, "{out} {err}");
    assert_eq!(manifest(&dir)["term_proofs"], serde_json::json!([0, 1]));
    let (code, _, err) = run(&["topology", "graph", "graph.json"], &dir);
    assert_eq!(code, 0, "{err}");
    let proof = fs::read_to_string(dir.join("pkg/Proofs.lean")).unwrap();
    let law = proof
        .lines()
        .find(|s| s.starts_with("theorem c_0 :"))
        .unwrap();
    assert!(law.contains("@HaleIR.Refines 1 model") && law.contains("HaleIR.checked"));
    assert_eq!(law.matches("And.intro").count(), 2);
    if let Some(lake) = lake() {
        let (code, out, err) = run(&["verify", "main.hl", "--check-lean", "pkg"], &dir);
        assert_eq!(code, 0, "{out} {err}");
        // Keep the statement and generated proof synchronized while changing
        // a reference literal or removing the last implementation. Invoke
        // Lean directly so a digest failure cannot mask a weak proposition.
        let (head, tail) = law.split_once("]) := ").unwrap();
        let (one, _) = head.rsplit_once("⟩, ⟨").unwrap();
        let (proof_head, _) = tail.rsplit_once("And.intro").unwrap();
        let subset = format!("{one}⟩]) := {proof_head}trivial))");
        for bad in [law.replace(".lit (3 :", ".lit (4 :"), subset] {
            assert_ne!(bad, law);
            fs::write(
                dir.join("Changed.lean"),
                format!(
                    "import Proofs\nopen HaleCore\n{}\n",
                    bad.replace("theorem c_0", "theorem changed")
                ),
            )
            .unwrap();
            let done = std::process::Command::new(&lake)
                .args(["env", "lean", "../Changed.lean"])
                .current_dir(dir.join("pkg"))
                .output()
                .unwrap();
            let log = String::from_utf8_lossy(&done.stdout);
            assert!(
                !done.status.success() && (log.contains("failed") || log.contains("is false")),
                "{bad}\n{log}"
            );
        }
    }
    let path = dir.join("main.hl");
    let source = fs::read_to_string(&path).unwrap();
    for (from, to, verdict) in [
        ("twice(v) + v", "twice(v) - v", "violated"),
        ("x * 3", "x * 4", "violated"),
        ("x * 3", "x / 3", "uncertified"),
        (
            "all scales, triple",
            "all scales, unknown_spec",
            "uncertified",
        ),
        ("all scales, triple", "all scales, floor_at", "invalid"),
    ] {
        fs::write(&path, source.replace(from, to)).unwrap();
        let (code, out, err) = run(&["verify", "main.hl", "--lean", "pkg"], &dir);
        assert_ne!(code, 0, "{to} {out} {err}");
        let m = manifest(&dir);
        assert_eq!(m["not_emitted"][0]["verdict"], verdict, "{to} {m}");
        assert_eq!(m["term_proofs"], serde_json::json!([1]), "{m}");
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn quantified_contracts_follow_branches_and_calls_with_signed_bounds() {
    let dir = fixture("contracts.hl", "contracts");
    let source = dir.join("main.hl");
    let original = fs::read_to_string(&source).unwrap();
    let (code, out, err) = run(
        &[
            "verify",
            "main.hl",
            "--lean",
            "pkg",
            "--dump-topology=graph.json",
        ],
        &dir,
    );
    assert_eq!(code, 0, "{out} {err}");
    assert_eq!(
        manifest(&dir)["term_proofs"],
        serde_json::json!([0, 1, 2, 3, 4, 5, 6])
    );
    let proof = fs::read_to_string(dir.join("pkg/Proofs.lean")).unwrap();
    assert!(proof.contains(".toInt") && proof.contains("∀ x0 x1 x2") && proof.contains("(.branch"));
    let (code, _, err) = run(&["topology", "graph", "graph.json"], &dir);
    assert_eq!(code, 0, "{err}");
    if lake().is_some() {
        let (code, out, err) = run(&["verify", "main.hl", "--check-lean", "pkg"], &dir);
        assert_eq!(code, 0, "{out} {err}");
    }
    for (from, to, why) in [
        (
            "result == old(y)",
            "result + 1 > old(y)",
            "9223372036854775807",
        ),
        (
            "result == old(y)",
            "result == old(result)",
            "expected an Int",
        ),
        ("forall(k,", "forall(y,", "shadowed"),
        ("old(y)", "old(wrong)", "no parameter"),
        ("return plus(x, 0);", "return plus(x, 1);", "falsifies"),
        ("result == old(y)", "result == true", "expected an Int"),
    ] {
        fs::write(&source, original.replace(from, to)).unwrap();
        let (code, _, err) = run(&["verify", "main.hl", "--lean", "pkg"], &dir);
        assert_ne!(code, 0, "{to}");
        assert!(err.contains(why), "{to}: {err}");
    }
}

#[test]
fn initialized_state_and_every_write_have_distinct_obligations() {
    let dir = fixture("state.hl", "state");
    let src = dir.join("main.hl");
    let original = fs::read_to_string(&src).unwrap();
    let (code, out, err) = run(
        &[
            "verify",
            "main.hl",
            "--lean",
            "pkg",
            "--dump-topology=graph.json",
        ],
        &dir,
    );
    assert_eq!(code, 0, "{out} {err}");
    assert_eq!(manifest(&dir)["term_proofs"], serde_json::json!([0, 1]));
    let pr = fs::read_to_string(dir.join("pkg/Proofs.lean")).unwrap();
    assert!(pr.contains("HaleHistory.reachable (fun inv"));
    assert_eq!(pr.matches("And.intro").count(), 6);
    let (code, _, err) = run(&["topology", "graph", "graph.json"], &dir);
    assert_eq!(code, 0, "{err}");
    if lake().is_some() {
        let (code, out, err) = run(&["verify", "main.hl", "--check-lean", "pkg"], &dir);
        assert_eq!(code, 0, "{out} {err}");
    }
    for (from, to, why) in [
        ("balance: 3", "balance: -1", "initialization"),
        ("balance: Int = 5", "balance: Int = -1", "initialization"),
        (
            "self.balance = 5;",
            "self.balance = -1; self.balance = 5;",
            "induction step failed",
        ),
        ("self.balance = 5;", "self.balance = 1;", "falsifies"),
        ("balance >= 0", "old(balance) >= 0", "requires preserves"),
        (
            "self.balance = 0;",
            "self.balance += 1;",
            "9223372036854775807",
        ),
    ] {
        fs::write(&src, original.replace(from, to)).unwrap();
        let (code, _, err) = run(&["verify", "main.hl", "--lean", "pkg"], &dir);
        assert_ne!(code, 0, "{to}");
        assert!(err.contains(why), "{to}: {err}");
    }
}

#[test]
fn timing_requires_explicit_nonnegative_costs_and_a_supported_data_path() {
    let dir = fixture("ordinary.hl", "timing");
    let src = dir.join("main.hl");
    let original = fs::read_to_string(&src).unwrap();
    let (code, _, err) = run(
        &[
            "verify",
            "main.hl",
            "--lean",
            "pkg",
            "--dump-topology=graph.json",
        ],
        &dir,
    );
    assert_eq!(code, 0, "{err}");
    let (code, _, err) = run(&["topology", "graph", "graph.json"], &dir);
    assert_eq!(code, 0, "{err}");
    for (from, to, why) in [
        ("500 ns", "15 ns", "needs 16 ns"),
        ("cost(2, 10)", "cost(0, 10)", "positive step"),
        (", cost(2, 10)", "", "scheduling"),
        ("x + x", "x / 2", "leakage model"),
        ("quotes, x)", "quotes, secret)", "no parameter"),
    ] {
        fs::write(&src, original.replace(from, to)).unwrap();
        let (code, _, err) = run(&["verify", "main.hl", "--lean", "pkg"], &dir);
        assert_ne!(code, 0, "{to}");
        assert!(err.contains(why), "{to}: {err}");
    }
}

#[test]
fn commit_order_linearizes_all_completed_unit_updates() {
    let dir = fixture("linear.hl", "linear");
    let src = dir.join("main.hl");
    let original = fs::read_to_string(&src).unwrap();
    let (code, out, err) = run(
        &["verify", "main.hl", "--lean", "pkg", "--lean-derive"],
        &dir,
    );
    assert_eq!(code, 0, "{out} {err}");
    let proof = fs::read_to_string(dir.join("pkg/Proofs.lean")).unwrap();
    assert!(proof.contains("HaleHistory.byCommit (by grind)"));
    if lake().is_some() {
        let (code, out, err) = run(
            &["verify", "main.hl", "--check-lean", "pkg", "--lean-derive"],
            &dir,
        );
        assert_eq!(code, 0, "{out} {err}");
    }
    for (from, to, why) in [
        ("+= amount;", "-= amount;", "returns"),
        (
            "+= amount;",
            "+= amount; self.balance += 0;",
            "linearization point",
        ),
        (
            "accounts, next_balance",
            "accounts, missing",
            "sequential body",
        ),
    ] {
        fs::write(&src, original.replace(from, to)).unwrap();
        let (code, _, err) = run(&["verify", "main.hl", "--lean", "pkg"], &dir);
        assert_ne!(code, 0, "{to}");
        assert!(err.contains(why), "{to}: {err}");
    }
}

#[test]
fn named_predicates_are_proved_from_their_hale_bodies() {
    let dir = fixture("ordinary.hl", "named");
    let path = dir.join("main.hl");
    let original = fs::read_to_string(&path).unwrap();
    for (from, to, reason) in [
        ("y - x == x", "y - x == 0", "falsifies"),
        (
            "(x: Int, y: Int) -> Bool { return y - x == x;",
            "(y: Int) -> Bool { return y == y;",
            "followed by its result",
        ),
        ("y - x == x", "y / 2 == x", "checked Hale Bool body"),
    ] {
        fs::write(&path, original.replace(from, to)).unwrap();
        let (code, _, err) = run(&["verify", "main.hl", "--lean", "pkg"], &dir);
        assert_ne!(code, 0, "{to}");
        assert!(err.contains(reason), "{err}");
        assert!(manifest(&dir)["not_emitted"]
            .as_array()
            .unwrap()
            .iter()
            .any(|g| g["ordinal"] == 3));
    }
}

#[test]
fn automatic_rankings_are_independent_of_the_nonblocking_call_closure() {
    let dir = fixture("progress.hl", "countdown");
    let src = dir.join("main.hl");
    let original = fs::read_to_string(&src).unwrap();
    let (code, out, err) = run(&["verify", "main.hl", "--lean", "pkg"], &dir);
    assert_eq!(code, 0, "{out} {err}");
    let proof = fs::read_to_string(dir.join("pkg/Proofs.lean")).unwrap();
    assert!(proof.contains("WellFounded (HaleControl.decrease"));
    assert!(proof.contains("HaleControl.noWait [[1, 2]"));
    if lake().is_some() {
        let (code, out, err) = run(&["verify", "main.hl", "--check-lean", "pkg"], &dir);
        assert_eq!(code, 0, "{out} {err}");
    }
    for (from, to) in [
        ("recurse(x - 1)", "recurse(x - 0)"),
        ("x <= 0", "x < 0"),
        ("remaining -= 2", "remaining += 2"),
        ("remaining >= 2", "remaining >= 1"),
    ] {
        fs::write(&src, original.replace(from, to)).unwrap();
        let (code, _, err) = run(&["verify", "main.hl", "--lean", "pkg"], &dir);
        assert_ne!(code, 0, "{to}");
        assert!(err.contains("ranking"), "{to}: {err}");
        assert_eq!(manifest(&dir)["term_proofs"], serde_json::json!([1]));
    }
    fs::write(&src, original.replace("x - 1", "x / 2")).unwrap();
    let (code, _, err) = run(&["verify", "main.hl", "--lean", "pkg"], &dir);
    assert_ne!(code, 0);
    assert!(err.contains("wait graph"), "{err}");
}

#[test]
fn discarded_arm_tails_do_not_replace_the_continuation() {
    let dir = scratch("fallthrough");
    let src = dir.join("main.hl");
    let program = "fn f(x: Int) -> Int {
        if x > 0 { x }
        return 0;
    }
    group checks = { f };
    main locus Demo { claims { law: require ensures(all checks, result == 0); } }
    fn main() { Demo { }; }";
    fs::write(&src, program).unwrap();
    let (code, out, err) = run(&["verify", "main.hl", "--lean", "pkg"], &dir);
    assert_eq!(code, 0, "{out} {err}");
    assert!(fs::read_to_string(dir.join("pkg/Proofs.lean"))
        .unwrap()
        .contains("then (0 : BitVec 64) else (0 : BitVec 64)"));
    for (bad, reason) in [
        (
            program.replace("result == 0", "result == choose(x > 0, x, 0)"),
            "falsifies",
        ),
        (
            program.replace("{ x }", "{ x / 2 }"),
            "unsupported arithmetic",
        ),
    ] {
        fs::write(&src, bad).unwrap();
        let (code, _, err) = run(&["verify", "main.hl", "--lean", "pkg"], &dir);
        assert_ne!(code, 0);
        assert!(err.contains(reason), "{err}");
    }
}

#[test]
fn quantified_invariants_range_over_reachable_multifield_states() {
    let dir = scratch("state-quantified");
    let src = dir.join("main.hl");
    let program = "locus Account {
        params { balance: Int = 0; tag: Int = 7; }
        fn deposit(amount: Int) { self.balance += amount; }
    }
    group accounts = { Account };
    main locus Demo {
        params { account: Account = Account { }; }
        claims {
            indexed: require invariant(all accounts, forall(k, implies(k == 7, tag == k)));
            fixed: require preserves(all accounts, tag == old(tag));
        }
    }
    fn main() { Demo { }; }";
    fs::write(&src, program).unwrap();
    let (code, out, err) = run(&["verify", "main.hl", "--lean", "pkg"], &dir);
    assert_eq!(code, 0, "{out} {err}");
    let proof = fs::read_to_string(dir.join("pkg/Proofs.lean")).unwrap();
    assert!(proof.contains("HaleHistory.reachable (fun inv : BitVec 64 → BitVec 64 → Prop"));
    if lake().is_some() {
        let (code, out, err) = run(&["verify", "main.hl", "--check-lean", "pkg"], &dir);
        assert_eq!(code, 0, "{out} {err}");
    }
    fs::write(&src, program.replace("self.balance +=", "self.tag +=")).unwrap();
    let (code, _, err) = run(&["verify", "main.hl", "--lean", "pkg"], &dir);
    assert_ne!(code, 0);
    assert!(
        err.contains("falsifies") || err.contains("needs a proof"),
        "{err}"
    );
}

#[test]
fn step_bound_round_trips_and_counts_the_source_before_linking() {
    let dir = fixture("invoice.hl", "steps");
    let src = dir.join("main.hl");
    let input = fs::read_to_string(&src).unwrap();
    let single = input
        .lines()
        .filter(|s| !s.contains("deadline("))
        .collect::<Vec<_>>()
        .join("\n");
    fs::write(&src, single.replace("invoices, 64)", "invoices, 5)")).unwrap();
    let (code, out, err) = run(
        &[
            "verify",
            "main.hl",
            "--dump-topology=graph.json",
            "--lean",
            "pkg",
        ],
        &dir,
    );
    assert_eq!(code, 0, "{out} {err}");
    let (code, _, err) = run(&["topology", "graph", "graph.json"], &dir);
    assert_eq!(code, 0, "{err}");
    let text = fs::read_to_string(dir.join("pkg/Proofs.lean")).unwrap();
    assert!(text.contains("n ≤ 5") && !text.contains("cost(2, 10)"));
    for (n, why) in [(4, "needs 5 source steps"), (0, "positive step bound")] {
        fs::write(
            &src,
            single.replace("invoices, 64)", &format!("invoices, {n})")),
        )
        .unwrap();
        let (code, _, err) = run(&["verify", "main.hl"], &dir);
        assert_ne!(code, 0, "{n}");
        assert!(err.contains(why), "{err}");
    }
}

#[test]
fn scoreboard_refuses_false_and_unmodeled_transitions() {
    let dir = fixture("scoreboard.hl", "score-refusals");
    let src = dir.join("main.hl");
    let original = fs::read_to_string(&src).unwrap();
    for (old, new, missing) in [
        ("0..3", "0..4", vec![2]),
        ("0..3", "0..257", vec![2]),
        ("0..3", "0..points", vec![2]),
        ("score > self.high", "score < self.high", vec![0, 1]),
    ] {
        fs::write(&src, original.replace(old, new)).unwrap();
        let (code, out, err) = run(
            &["verify", "main.hl", "--lean", "pkg", "--lean-derive"],
            &dir,
        );
        assert_ne!(code, 0, "{out} {err}");
        let m = manifest(&dir);
        let rejected: Vec<_> = m["not_emitted"]
            .as_array()
            .unwrap()
            .iter()
            .map(|e| e["ordinal"].as_u64().unwrap())
            .collect();
        assert_eq!(rejected, missing);
        assert!(m["theorems"]
            .as_array()
            .unwrap()
            .iter()
            .all(|e| !missing.contains(&e["ordinal"].as_u64().unwrap())));
    }
}

#[test]
fn signed_projection_refuses_writes_to_framed_fields() {
    let dir = fixture("ledger.hl", "framed-write");
    let path = dir.join("main.hl");
    let source = fs::read_to_string(&path).unwrap();
    fs::write(
        path,
        source.replace("self.balance +=", "self.revision = 2; self.balance +="),
    )
    .unwrap();
    let (code, out, err) = run(
        &["verify", "main.hl", "--lean", "pkg", "--lean-derive"],
        &dir,
    );
    assert_ne!(code, 0, "{out} {err}");
    assert!(
        format!("{out}{err}").contains("writes a field outside the signed projection"),
        "{out} {err}"
    );
    assert_eq!(manifest(&dir)["theorems"].as_array().unwrap().len(), 2);
}

#[test]
fn delivery_refuses_unstable_invariants_and_invalid_algebra() {
    for (source, old, new, ordinal) in [
        (
            "delivery.hl",
            "self.accepted = 0;",
            "self.accepted = value;",
            0,
        ),
        (
            "delivery.hl",
            "let pipe = Pipeline { };",
            "let pipe = Pipeline { delivered: -1 };",
            0,
        ),
        ("delivery.hl", "total += rate;", "total += total;", 2),
        ("delivery.hl", "total += rate;", "total += i;", 2),
        ("delivery.hl", "base <= k && k <= base", "base <= k", 5),
        (
            "delivery.hl",
            "result == base * rate + rate * bonus",
            "implies(base >= 0, base + 1 >= base)",
            4,
        ),
        ("recurrence.hl", "count - 1", "count + 1", 0),
        ("recurrence.hl", "total + rate", "total + count", 0),
        ("recurrence.hl", "1, rate, total", "1, rate + 1, total", 0),
    ] {
        let dir = fixture(source, "fixed-refusal");
        let path = dir.join("main.hl");
        let text = fs::read_to_string(&path).unwrap();
        assert!(text.contains(old));
        fs::write(path, text.replace(old, new)).unwrap();
        let (code, out, err) = run(
            &["verify", "main.hl", "--lean", "pkg", "--lean-derive"],
            &dir,
        );
        assert_ne!(code, 0, "{new} {out} {err}");
        let m = manifest(&dir);
        assert!(
            m["not_emitted"]
                .as_array()
                .unwrap()
                .iter()
                .any(|r| r["ordinal"] == ordinal),
            "{new} {err}"
        );
    }
}

#[test]
fn expanded_reach_checks_library_gates_and_deliveries() {
    let dir = fixture("logging.hl", "expanded-log");
    let args = ["verify", "main.hl", "--lean", "pkg", "--lean-derive"];
    let (code, out, err) = run(&args, &dir);
    assert_eq!(code, 0, "{out} {err}");
    let m = manifest(&dir);
    assert_eq!(m["theorems"].as_array().unwrap().len(), 3, "{m}");
    assert_eq!(m["derivation"]["runs_skipped"].as_array().unwrap().len(), 3);
    let model = fs::read_to_string(dir.join("pkg/Model.lean")).unwrap();
    let expanded = model
        .split("def expanded_2_0")
        .nth(1)
        .unwrap()
        .split("def ")
        .next()
        .unwrap();
    assert!(
        expanded
            .lines()
            .any(|l| l.contains(".bus") && l.contains("Channel::send")),
        "{expanded}"
    );
    assert!(expanded.contains(".calls"));
    if let Some(lake) = lake() {
        let (code, out, err) = run(
            &["verify", "main.hl", "--check-lean", "pkg", "--lean-derive"],
            &dir,
        );
        assert_eq!(code, 0, "{out} {err}");
        // Insert a secret-use label on a reachable interior site. Keep
        // the original claim, user functions and all edges.
        let at = expanded
            .lines()
            .find(|l| l.contains(".bus") && l.contains("Channel::send"))
            .unwrap();
        let actor: usize = at.split(',').nth(1).unwrap().trim().parse().unwrap();
        let sink: usize = model
            .lines()
            .find_map(|line| {
                line.trim()
                    .strip_suffix(", -- std::http::parse_url")?
                    .parse()
                    .ok()
            })
            .expect("unreachable HTTP declaration retained in the target group");
        let probe = format!("import Proofs
open HaleCore
def forbidden : List Atom := match claim_2 with
  | .forbidReachesEffects _ xs _ _ _ => xs
  | _ => []
def changed : Model := {{ model_2 with directEffects := ⟨{actor},forbidden⟩ :: model_2.directEffects }}
example : HaleExpanded.check claim_2 model_2 = true := by decide +kernel
example : HaleExpanded.check claim_2 changed = false := by decide +kernel
def dial : Model := {{ model_1 with edges := ⟨.calls,{actor},{sink},none⟩ :: model_1.edges }}
example : HaleExpanded.check claim_1 dial = false := by decide +kernel
");
        fs::write(dir.join("Altered.lean"), probe).unwrap();
        let result = std::process::Command::new(lake)
            .args(["env", "lean", "../Altered.lean"])
            .current_dir(dir.join("pkg"))
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "{} {}",
            String::from_utf8_lossy(&result.stdout),
            String::from_utf8_lossy(&result.stderr)
        );
    }
    let path = dir.join("main.hl");
    let source = fs::read_to_string(&path).unwrap();
    fs::write(
        &path,
        source.replace("self.sent += 1;", "println(0); self.sent += 1;"),
    )
    .unwrap();
    let (code, out, err) = run(&args, &dir);
    assert_ne!(code, 0, "{out} {err}");
    assert!(err.contains("structured"), "{out} {err}");
    assert!(manifest(&dir)["not_emitted"]
        .as_array()
        .unwrap()
        .iter()
        .any(|r| r["ordinal"] == 0 && r["verdict"] == "violated"));
}

#[test]
fn a_live_session_suppresses_retries_but_does_not_imply_durability() {
    let dir = fixture("session.hl", "once");
    let src = dir.join("main.hl");
    let original = fs::read_to_string(&src).unwrap();
    let (code, out, err) = run(
        &[
            "verify",
            "main.hl",
            "--lean",
            "pkg",
            "--lean-derive",
            "--dump-topology=graph.json",
        ],
        &dir,
    );
    assert_eq!(code, 0, "{out} {err}");
    let proof = fs::read_to_string(dir.join("pkg/Proofs.lean")).unwrap();
    assert!(
        proof.contains("HaleHistory.once (7 : BitVec 64)")
            && proof.contains("HaleHistory.deduplicated")
            && proof.contains("HaleHistory.recovery_iff (7 : BitVec 64)")
    );
    let (code, _, err) = run(&["topology", "graph", "graph.json"], &dir);
    assert_eq!(code, 0, "{err}");
    if lake().is_some() {
        let (code, out, err) = run(
            &["verify", "main.hl", "--check-lean", "pkg", "--lean-derive"],
            &dir,
        );
        assert_eq!(code, 0, "{out} {err}");
    }
    for (from, to, why) in [
        ("id, session", "id", "recovery counterexample for id=7"),
        ("self.sent = true;", "self.sent = false;", "duplicate"),
        ("if self.sent", "if false", "duplicate"),
        ("sent: Bool = false", "sent: Bool = true", "suppressed"),
        (
            "Replies <- Message { id: 7",
            "Replies <- Message { id: 8",
            "reply 8",
        ),
        ("Worker { };", "Worker { sent: true };", "private ledger"),
        (
            "self.sent = true;",
            "self.sent = true; self.sent = false;",
            "private ledger",
        ),
        (
            "worker: Worker = Worker { };",
            "worker: Worker = Worker { }; another: Worker = Worker { };",
            "static receiver",
        ),
    ] {
        fs::write(&src, original.replace(from, to)).unwrap();
        let (code, _, err) = run(&["verify", "main.hl", "--lean", "pkg"], &dir);
        assert_ne!(code, 0, "{to}");
        assert!(err.contains(why), "{to}: {err}");
        let m = manifest(&dir);
        assert_eq!(m["theorems"], serde_json::json!([]));
        if to == "id" {
            assert_eq!(m["not_emitted"][0]["verdict"], "violated");
            let proof = fs::read_to_string(dir.join("pkg/Proofs.lean")).unwrap();
            assert!(proof.contains("theorem counterexample_0") && !proof.contains("theorem c_0 "));
            if let Some(lake) = lake() {
                let replay = std::process::Command::new(lake)
                    .arg("build")
                    .current_dir(dir.join("pkg"))
                    .output()
                    .unwrap();
                assert!(
                    replay.status.success(),
                    "{}\n{}",
                    String::from_utf8_lossy(&replay.stdout),
                    String::from_utf8_lossy(&replay.stderr)
                );
            }
        }
    }
}
