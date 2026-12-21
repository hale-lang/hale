#[path = "verification/build_record.rs"]
mod build_record;
#[path = "verification/commands.rs"]
mod commands;
#[path = "verification/system_linker.rs"]
mod system_linker;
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

/// A linked proof is about the instructions the compiler selected, and a
/// default build selects them for the machine it runs on. Build native
/// cases for the portable CPU on Linux x86-64, so a case passes or
/// fails the same way on every runner. `scripts/verification-cpu-matrix.sh`
/// is where tuned builds are checked. The ARM64 cases keep the host
/// tuning their recognized sequences were written for.
fn tuning(native: bool) -> &'static [&'static str] {
    if native && cfg!(all(target_os = "linux", target_arch = "x86_64")) {
        &["--target-cpu", "portable"]
    } else {
        &[]
    }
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

// Two small valid modules with the same exported signature and a host
// function at index zero. Only the second wrapper enters the host.
fn wasm(host: bool) -> Vec<u8> {
    let mut bytes=b"\0asm\x01\0\0\0\x01\x0a\x02\x60\x01\x7c\x01\x7c\x60\x01\x7c\x00\x02\x0e\x01\x03env\x06notify\x00\x01\x03\x02\x01\x00\x07\x09\x01\x05quote\x00\x01".to_vec();
    if host {
        bytes.extend([10, 10, 1, 8, 0, 32, 0, 16, 0, 32, 0, 11])
    } else {
        bytes.extend([10, 6, 1, 4, 0, 32, 0, 11])
    }
    bytes
}

#[test]
fn linked_bytes_and_execution_proofs_have_separate_gates() {
    let dir = fixture("quote.hl", "artifact");
    let source = [
        "verify",
        "main.hl",
        "--target",
        "wasm32",
        "--lean-derive",
        "--lean-artifact",
        "a.wasm",
    ];
    let invoke = |args: &[&str]| run(&[&source[..], args].concat(), &dir);
    fs::write(dir.join("a.wasm"), wasm(false)).unwrap();
    let (code, out, err) = invoke(&["--lean", "pkg"]);
    assert_eq!(code, 0, "{out} {err}");
    let m = manifest(&dir);
    assert_eq!(m["artifact"]["bindings"][0]["export"], "quote");
    assert_eq!(m["derivation"]["runs"][0]["theorem"], "c_0_runs");
    if lake().is_some() {
        let (code, out, err) = invoke(&["--check-lean", "pkg"]);
        assert_eq!(code, 0, "{out} {err}");
    }
    fs::write(dir.join("a.wasm"), wasm(true)).unwrap();
    let (code, _, err) = invoke(&["--check-lean", "pkg"]);
    assert_ne!(code, 0);
    assert!(err.contains("stale proof inputs"), "{err}");
    if lake().is_some() {
        let (code, out, err) = invoke(&["--lean", "pkg", "--check-lean", "pkg"]);
        assert_ne!(code, 0, "{out}");
        assert!(err.contains("artifact proof refused"), "{err}");
    }
    let (code, _, err) = run(&["verify", "main.hl", "--lean", "pkg"], &dir);
    assert_eq!(code, 0, "{err}");
    assert!(!dir.join("pkg/Artifact.lean").exists());
    // Unproved source obligations cannot become linked theorems.
    let dir = fixture("obligations.hl", "native");
    let (code, _, err) = run(
        &[
            "verify",
            "main.hl",
            "--lean",
            "pkg",
            "--lean-artifact",
            "a.wasm",
        ],
        &dir,
    );
    assert_ne!(code, 0);
    assert!(err.contains("no artifact proof profile"), "{err}");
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

fn linked_ordinary(wasm: bool) {
    let dir = fixture(
        "ordinary.hl",
        if wasm {
            "ordinary-wasm"
        } else {
            "ordinary-native"
        },
    );
    let target: &[&str] = if wasm { &["--target", "wasm32"] } else { &[] };
    let original = fs::read_to_string(dir.join("main.hl")).unwrap();
    let wrong = original
        .replace("x + x", "x")
        .replace("x * 2", "x * 1")
        .replace("old(x) + k", "old(x)")
        .replace("y - x == x", "y == x");
    let effects = original
        .lines()
        .filter(|s| !s.contains("ensures(") && !s.contains("named:"))
        .collect::<Vec<_>>()
        .join("\n");
    fs::write(dir.join("other.hl"), wrong).unwrap();
    fs::write(dir.join("effects.hl"), effects).unwrap();
    let module = if wasm { "quote.wasm" } else { "quote" };
    let build = |src| {
        let (code, out, err) = run(&[&["build", src, "-o", module][..], target, tuning(target.is_empty())].concat(), &dir);
        assert_eq!(code, 0, "{out}\n{err}");
    };
    let verify = |src, args: &[&str]| {
        run(
            &[
                &["verify", src, "--lean-artifact", module, "--lean-derive"][..],
                target,
                args,
            ]
            .concat(),
            &dir,
        )
    };
    build("main.hl");
    let (code, out, err) = verify("main.hl", &["--lean", "pkg"]);
    assert_eq!(code, 0, "{out}\n{err}");
    let m = manifest(&dir);
    let a = &m["artifact"];
    assert_eq!(a["profile"], "hale-int64-v3");
    assert_eq!(a["bindings"].as_array().unwrap().len(), 6);
    assert_eq!(a["bindings"][0]["function"], a["bindings"][1]["function"]);
    assert_eq!(a["bindings"][0]["symbol"], "quote");
    assert_eq!(a["entries"][0]["abi"], "hale-arena");
    assert!(a["entries"][0].get("export").is_none());
    assert_eq!(a["sha256"].as_str().unwrap().len(), 64);
    let pr = fs::read_to_string(dir.join("pkg/Artifact.lean")).unwrap();
    assert!(pr.contains("theorem c_0_bytes") && pr.contains("theorem c_1_bytes"));
    assert!(pr.contains("c_4_bytes : secure entry_") && pr.contains("c_5_bytes : within entry_"));
    assert!(pr.contains("∃ x2 : W") && pr.contains("theorem c_2_bytes"));
    assert!(pr.contains("congrArg some (c_0 x0)"));
    if lake().is_some() {
        let (code, out, err) = verify("main.hl", &["--check-lean", "pkg"]);
        assert_eq!(code, 0, "{out}\n{err}");
    }
    // The source costs three abstract steps. The Wasm shift uses four
    // instructions including the end opcode.
    if wasm && lake().is_some() {
        fs::write(
            dir.join("tight.hl"),
            original.replace("500 ns, cost(2, 10)", "3 ns, cost(1, 0)"),
        )
        .unwrap();
        let (code, out, err) = verify("tight.hl", &["--lean", "tight", "--check-lean", "tight"]);
        assert_ne!(code, 0, "{out}");
        assert!(err.contains("artifact proof refused"), "{err}");
    }
    // A real, separately linked replacement with the same ABI, symbol,
    // and absence of host calls. Only the arithmetic is wrong.
    build("other.hl");
    let (code, _, err) = verify("main.hl", &["--check-lean", "pkg"]);
    assert_ne!(code, 0);
    assert!(err.contains("stale proof inputs"), "{err}");
    if lake().is_some() {
        let (code, out, err) = verify("main.hl", &["--lean", "pkg", "--check-lean", "pkg"]);
        assert_ne!(code, 0, "{out}");
        assert!(err.contains("artifact proof refused"), "{err}");
        let (code, out, err) = verify("effects.hl", &["--lean", "pkg", "--check-lean", "pkg"]);
        assert_eq!(code, 0, "{out}\n{err}");
    }
}

#[test]
#[cfg(all(
    any(target_os = "macos", target_os = "linux"),
    any(target_arch = "x86_64", target_arch = "aarch64")
))]
fn native_value_and_effect_are_proved_on_the_same_linked_entry() {
    linked_ordinary(false);
}

#[test]
fn wasm_value_and_effect_are_proved_on_the_same_linked_entry() {
    if std::process::Command::new("wasm-ld")
        .arg("--version")
        .output()
        .is_err()
    {
        eprintln!("wasm-ld unavailable, skipping the real link");
        return;
    }
    linked_ordinary(true);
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

fn paired_entries(wasm: bool) {
    let dir = fixture("paired.hl", if wasm { "pair-wasm" } else { "pair-native" });
    let target: &[&str] = if wasm { &["--target", "wasm32"] } else { &[] };
    let module = if wasm { "both.wasm" } else { "both" };
    let build = |src| {
        let (code, out, err) = run(&[&["build", src, "-o", module][..], target, tuning(target.is_empty())].concat(), &dir);
        assert_eq!(code, 0, "{out} {err}");
    };
    let check = |options: &[&str]| {
        run(
            &[
                &[
                    "verify",
                    "main.hl",
                    "--lean-artifact",
                    module,
                    "--lean",
                    "pkg",
                ][..],
                target,
                options,
            ]
            .concat(),
            &dir,
        )
    };
    build("main.hl");
    let options: &[&str] = if lake().is_some() {
        &["--check-lean", "pkg"]
    } else {
        &[]
    };
    let (code, out, err) = check(options);
    assert_eq!(code, 0, "{out} {err}");
    let m = manifest(&dir);
    let artifact = &m["artifact"];
    assert_eq!(artifact["entries"].as_array().unwrap().len(), 2);
    assert_eq!(artifact["bindings"][1]["other_symbol"], "zero");
    let program = fs::read_to_string(dir.join("main.hl")).unwrap();
    if lake().is_some() {
        let mutated = program
            .replace("return 0;", "return x;")
            .lines()
            .map(|s| {
                if s.contains("same:") {
                    "        total: require terminates(all reference);"
                } else {
                    s
                }
            })
            .collect::<Vec<_>>()
            .join("\n");
        fs::write(dir.join("other.hl"), mutated).unwrap();
        build("other.hl");
        let (code, _, err) = check(options);
        assert_ne!(code, 0);
        assert!(err.contains("artifact proof refused"), "{err}");
    }
}

#[test]
#[cfg(all(
    any(target_os = "macos", target_os = "linux"),
    any(target_arch = "x86_64", target_arch = "aarch64")
))]
fn native_relational_claims_check_both_symbols() {
    paired_entries(false)
}

#[test]
fn wasm_relational_claims_check_both_entries() {
    if std::process::Command::new("wasm-ld")
        .arg("--version")
        .output()
        .is_ok()
    {
        paired_entries(true)
    }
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

fn check_application_run(dir: &Path, module: &str, script: Option<&str>, expected: &str) {
    let execution = if let Some(name) = script {
        std::process::Command::new("node")
            .arg(name)
            .current_dir(dir)
            .output()
    } else {
        std::process::Command::new(dir.join(module))
            .current_dir(dir)
            .output()
    };
    match execution {
        Ok(run) => {
            assert!(
                run.status.success(),
                "{}",
                String::from_utf8_lossy(&run.stderr)
            );
            assert_eq!(String::from_utf8_lossy(&run.stdout).trim(), expected);
        }
        Err(e) if script.is_some() && e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => panic!("{e}"),
    }
}

fn invoice(wasm: bool) {
    let dir = fixture(
        "invoice.hl",
        if wasm {
            "invoice-wasm"
        } else {
            "invoice-native"
        },
    );
    let target: &[&str] = if wasm { &["--target", "wasm32"] } else { &[] };
    let module = if wasm { "bill.wasm" } else { "bill" };
    let build = |src| {
        let (code, out, err) = run(&[&["build", src, "-o", module][..], target, tuning(target.is_empty())].concat(), &dir);
        assert_eq!(code, 0, "{out}\n{err}");
    };
    let verify = |check: &[&str]| {
        run(
            &[
                &[
                    "verify",
                    "main.hl",
                    "--lean-derive",
                    "--lean-artifact",
                    module,
                    "--lean",
                    "pkg",
                ][..],
                target,
                check,
            ]
            .concat(),
            &dir,
        )
    };
    build("main.hl");
    // A host call in main must not taint the invoice root. The Wasm
    // linker includes a printf import ahead of the private functions.
    check_application_run(&dir, module, wasm.then_some("bill.mjs"), "47");
    let check: &[&str] = if lake().is_some() {
        &["--check-lean", "pkg"]
    } else {
        &[]
    };
    let (code, out, err) = verify(check);
    assert_eq!(code, 0, "{out}\n{err}");
    let m = manifest(&dir);
    let a = &m["artifact"];
    assert_eq!(a["bindings"].as_array().unwrap().len(), 6);
    assert_eq!(a["bindings"][5]["cost_theorem"], "c_5_cost");
    assert_eq!(a["command"]["theorem"], "command_checked");
    assert_eq!(a["command"]["commits"], 0);
    assert_eq!(a["coverage"]["whole_program"], false);
    for e in a["entries"].as_array().unwrap() {
        assert_eq!(e["arity"], if e["symbol"] == "invoice" { 3 } else { 2 });
    }
    let proof = fs::read_to_string(dir.join("pkg/Artifact.lean")).unwrap();
    assert!(proof.contains("[x0, x1, x2] = some") && proof.contains("[x0, other]"));
    if !check.is_empty() {
        if !wasm {
            fs::copy(
                repo().join("tests/lean/verification/native.lean"),
                dir.join("NativeCheck.lean"),
            )
            .unwrap();
            let replay = std::process::Command::new(lake().unwrap())
                .args(["env", "lean", "../NativeCheck.lean"])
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
        if wasm {
            // Five abstract nodes fit, but even the six-instruction
            // Wasm implementation without its wrapper exceeds five.
            let original = fs::read_to_string(dir.join("main.hl")).unwrap();
            fs::write(
                dir.join("main.hl"),
                original.replace("invoices, 64)", "invoices, 5)"),
            )
            .unwrap();
            let (code, _, err) = verify(check);
            assert_ne!(code, 0);
            assert!(err.contains("artifact proof refused"), "{err}");
            fs::write(dir.join("main.hl"), original).unwrap();
        }
        // The claimed callee bodies are identical. Only the constant
        // folded into the caller changed. Rebuild the proof from scratch.
        let original = fs::read_to_string(dir.join("main.hl")).unwrap();
        let changed = original.replace("invoice(6, 7, 5)", "invoice(7, 7, 5)");
        assert_ne!(changed, original);
        fs::write(dir.join("caller.hl"), changed).unwrap();
        build("caller.hl");
        check_application_run(&dir, module, wasm.then_some("bill.mjs"), "54");
        let (code, _, err) = verify(check);
        assert_ne!(code, 0);
        assert!(err.contains("artifact proof refused"), "{err}");
        // Real replacement has the same exported names, arity and
        // effect trace. Only the mapping from registers to operands changed.
        let swapped = fs::read_to_string(dir.join("main.hl"))
            .unwrap()
            .replace("* rate + fee", "* fee + rate");
        fs::write(dir.join("swapped.hl"), swapped).unwrap();
        build("swapped.hl");
        let (code, _, err) = verify(check);
        assert_ne!(code, 0);
        assert!(err.contains("artifact proof refused"), "{err}");
    }
    // A second host operation makes the command projection incomplete.
    // Keep the independent function proofs and leave main uncovered.
    let source = fs::read_to_string(dir.join("main.hl")).unwrap();
    fs::write(
        dir.join("main.hl"),
        source.replace("println(invoice", "println(0); println(invoice"),
    )
    .unwrap();
    build("main.hl");
    let (code, out, err) = verify(&[]);
    assert_eq!(code, 0, "{out} {err}");
    let m = manifest(&dir);
    assert!(m["artifact"]["command"].is_null());
    assert!(m["artifact"]["coverage"]["call_sites"]
        .as_array()
        .unwrap()
        .iter()
        .any(|s| s["caller"] == "main" && s["enclosing_theorem"].is_null()));
}

#[test]
#[cfg(all(
    any(target_os = "macos", target_os = "linux"),
    any(target_arch = "x86_64", target_arch = "aarch64")
))]
fn native_invoice_binds_the_abi_and_proves_products() {
    invoice(false);
}

#[test]
fn wasm_invoice_binds_the_abi_and_proves_products() {
    if std::process::Command::new("wasm-ld")
        .arg("--version")
        .output()
        .is_ok()
    {
        invoice(true);
    }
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

fn callback(wasm: bool) {
    let dir = fixture(
        "invoice.hl",
        if wasm {
            "callback-wasm"
        } else {
            "callback-native"
        },
    );
    let p = dir.join("main.hl");
    let source = fs::read_to_string(&p).unwrap();
    // Exercise the same linked entry that Lean checks. Calling invoice
    // directly from Hale would skip the callback wrapper on native.
    let mut program = source
        .replace("fn invoice(", "@export fn invoice(")
        .replace("fn redact(", "@export fn redact(");
    if wasm {
        fs::write(
            dir.join("invoke-host.mjs"),
            r#"import { readFileSync } from "node:fs";
import assert from "node:assert/strict";
const wasm = readFileSync("callback.wasm");
const {instance} = await WebAssembly.instantiate(wasm, {env: {printf: () => 0}});
const api = instance.exports;
api._hale_start();
assert.equal(api.invoice(1n << 62n, 4n, 9n), 9n);
const bill = api.invoice(6n, 7n, 5n);
assert.equal(api.redact(bill, -23n), bill);
console.log(bill.toString());"#,
        )
        .unwrap();
    } else {
        let lib = dir.join("vendor/bill");
        fs::create_dir_all(&lib).unwrap();
        fs::write(dir.join("hale.toml"), "").unwrap();
        fs::write(
            lib.join("hale.toml"),
            "[ffi]\ncsrc = [\"driver.c\"]\nlink = []\n",
        )
        .unwrap();
        fs::write(
            lib.join("driver.c"),
            r#"#include <stdint.h>
int64_t invoice(int64_t q, int64_t r, int64_t f);
int64_t redact(int64_t value, int64_t secret);
int64_t bill_from_c(int64_t q) {
    int64_t bill = invoice(q, 7, 5);
    if (invoice(INT64_C(1) << 62, 4, 9) != 9) return -1;
    return redact(bill, -23);
}"#,
        )
        .unwrap();
        fs::write(
            lib.join("bill.hl"),
            r#"@ffi("c") fn bill_from_c(q: Int) -> Int;
fn run_bill(q: Int) -> Int { return bill_from_c(q); }"#,
        )
        .unwrap();
        program.insert_str(0, "import \"vendor/bill\" as bill;\n");
        program = program.replace("println(invoice(6, 7, 5))", "println(bill::run_bill(6))");
        assert!(program.contains("println(bill::run_bill(6))"));
    }
    fs::write(&p, program).unwrap();
    let target: &[&str] = if wasm { &["--target", "wasm32"] } else { &[] };
    let module = if wasm { "callback.wasm" } else { "callback" };
    let (code, out, err) = run(
        &[&["build", "main.hl", "-o", module][..], target, tuning(target.is_empty())].concat(),
        &dir,
    );
    assert_eq!(code, 0, "{out} {err}");
    check_application_run(&dir, module, wasm.then_some("invoke-host.mjs"), "47");
    let check: &[&str] = if lake().is_some() {
        &["--check-lean", "pkg"]
    } else {
        &[]
    };
    let verify = || {
        run(
            &[
                &[
                    "verify",
                    "main.hl",
                    "--lean",
                    "pkg",
                    "--lean-derive",
                    "--lean-artifact",
                    module,
                ][..],
                target,
                check,
            ]
            .concat(),
            &dir,
        )
    };
    let (code, out, err) = verify();
    assert_eq!(code, 0, "{out} {err}");
    let m = manifest(&dir);
    let e = &m["artifact"]["entries"][0];
    assert_eq!(
        e["abi"],
        if wasm {
            "wasm-export"
        } else {
            "native-callback"
        }
    );
    assert_eq!(e["export"], "invoice");
    if wasm {
        assert_eq!(m["artifact"]["command"]["theorem"], "command_checked");
    }
    if check.is_empty() {
        return;
    }
    if wasm {
        // The public wrapper's signature is missing the hidden arena.
        // A function-name match alone must never certify a private call.
        fs::write(&p, source).unwrap();
    } else {
        // Keep the wrapper and its arithmetic intact. Replay must also
        // check the linked re-entry routine, including the TLS lookup.
        let runtime = &e["runtime"];
        assert_eq!(runtime["symbol"], "lotus_reentry_arena");
        let mut bytes = fs::read(dir.join(module)).unwrap();
        bytes[runtime["offset"].as_u64().unwrap() as usize] ^= 1;
        fs::write(dir.join(module), bytes).unwrap();
    }
    let (code, _, err) = verify();
    assert_ne!(code, 0);
    assert!(err.contains("artifact proof refused"), "{err}");
}

#[test]
#[cfg(any(
    all(target_os = "linux", target_arch = "x86_64"),
    all(target_os = "macos", target_arch = "aarch64")
))]
fn native_callback_tracks_the_reentry_routine() {
    callback(false);
}

#[test]
fn wasm_callback_checks_startup_and_rejects_a_missing_arena() {
    if std::process::Command::new("wasm-ld")
        .arg("--version")
        .output()
        .is_ok()
    {
        callback(true);
    }
}

#[test]
#[cfg(all(
    any(target_os = "macos", target_os = "linux"),
    any(target_arch = "x86_64", target_arch = "aarch64")
))]
fn one_claim_checks_every_private_entry_in_its_group() {
    let dir = scratch("ordinary-group");
    let source = "
fn twice(x: Int) -> Int { return x + x; }
fn second(pad: Int, x: Int) -> Int { return twice(x); }
group both = { second, twice };
main locus Demo {
    claims {
        doubled: require ensures(all both, result == x * 2);
        offline: forbid reaches(both, effects(syscall));
    }
}
fn main() { Demo { }; }";
    fs::write(dir.join("main.hl"), source).unwrap();
    let (code, out, err) = run(
        &[&["build", "main.hl", "-o", "program"][..], tuning(true)].concat(),
        &dir,
    );
    assert_eq!(code, 0, "{out} {err}");
    let check: &[&str] = if lake().is_some() {
        &["--check-lean", "pkg"]
    } else {
        &[]
    };
    let (code, out, err) = run(
        &[
            &[
                "verify",
                "main.hl",
                "--lean-artifact",
                "program",
                "--lean",
                "pkg",
                "--lean-derive",
            ][..],
            check,
        ]
        .concat(),
        &dir,
    );
    assert_eq!(code, 0, "{out} {err}");
    let m = manifest(&dir);
    let bindings = m["artifact"]["bindings"].as_array().unwrap();
    assert_eq!(bindings.len(), 4);
    for i in 0..2 {
        assert_eq!(bindings.iter().filter(|r| r["ordinal"] == i).count(), 2);
    }
    let proofs = fs::read_to_string(dir.join("pkg/Artifact.lean")).unwrap();
    assert!(proofs.contains("c_0.1 ") && proofs.contains("c_0.2 "));
    assert!(proofs.contains("theorem invoke_") && proofs.contains("ABI.live .hale64"));
}

fn scoreboard(wasm: bool) {
    let dir = fixture(
        "scoreboard.hl",
        if wasm { "score-wasm" } else { "score-native" },
    );
    let target: &[&str] = if wasm { &["--target", "wasm32"] } else { &[] };
    let module = if wasm { "scores.wasm" } else { "scores" };
    let build = |src| {
        let (code, out, err) = run(&[&["build", src, "-o", module][..], target, tuning(target.is_empty())].concat(), &dir);
        assert_eq!(code, 0, "{out} {err}");
    };
    let check: &[&str] = if lake().is_some() {
        &["--check-lean", "pkg"]
    } else {
        &[]
    };
    let verify = || {
        run(
            &[
                &[
                    "verify",
                    "main.hl",
                    "--lean-derive",
                    "--lean-artifact",
                    module,
                    "--lean",
                    "pkg",
                ][..],
                target,
                check,
            ]
            .concat(),
            &dir,
        )
    };
    build("main.hl");
    check_application_run(&dir, module, wasm.then_some("scores.mjs"), "13");
    let (code, out, err) = verify();
    assert_eq!(code, 0, "{out} {err}");
    let m = manifest(&dir);
    let a = &m["artifact"];
    assert_eq!(a["bindings"].as_array().unwrap().len(), 4);
    assert_eq!(a["coverage"]["whole_program"], false);
    assert_eq!(a["coverage"]["model_only_ordinals"], serde_json::json!([]));
    let sites = a["coverage"]["call_sites"].as_array().unwrap();
    assert_eq!(a["command"]["commits"], 6);
    assert_eq!(a["command"]["offsets"], serde_json::json!([[8, 16]]));
    for caller in ["best", "Scores::submit", "Scores::record"] {
        assert!(sites.iter().any(|s| s["caller"] == caller
            && s["callee"] == "larger"
            && s["enclosing_theorem"].is_string()));
    }
    assert!(sites
        .iter()
        .any(|s| s["caller"] == "main" && s["enclosing_theorem"] == "command_checked"));
    let entries = a["entries"].as_array().unwrap();
    assert!(entries
        .iter()
        .any(|e| e["symbol"] == "triple" && e["regions"]["theorem"].is_string()));
    let methods: Vec<_> = entries
        .iter()
        .filter(|e| e["abi"] == "hale-receiver")
        .collect();
    assert_eq!(methods.len(), 7);
    for method in &methods {
        assert_eq!(method["runtime"]["symbol"], "lotus_set_caller_arena");
        assert!(method["dispatch"].is_string());
    }
    if check.is_empty() {
        return;
    }
    if !wasm {
        // Take the actual kernel-checked linked invariant through the
        // same importer as a mathematical proof. Keep every edge in
        // the report even though replay folds the imported library.
        let law = a["bindings"]
            .as_array()
            .unwrap()
            .iter()
            .find(|b| b["ordinal"] == 0)
            .unwrap()["theorem"]
            .as_str()
            .unwrap();
        let (code, out, err) = run(
            &[
                "ingest-lean",
                "--fold-imports",
                "--module",
                "Artifact",
                law,
                "-o",
                "../audit",
            ],
            &dir.join("pkg"),
        );
        assert_eq!(code, 0, "{out} {err}");
        let summary: serde_json::Value =
            serde_json::from_slice(&fs::read(dir.join("audit/coverage.json")).unwrap()).unwrap();
        assert_eq!(summary["root"], law);
        assert_eq!(summary["closed_over_dump"], true);
        assert_eq!(summary["flagged"], serde_json::json!([]));
        assert!(summary["proof_edges"].as_u64().unwrap() > 0);
        assert!(
            summary["projected_nodes"].as_u64().unwrap()
                < summary["reachable_symbols"].as_u64().unwrap()
        );
        let (code, out, err) = run(&["verify", "audit/main.hl"], &dir);
        assert_eq!(code, 0, "{out} {err}");
    }
    // Keep the source fixed. Change the receiver's guard in Wasm or
    // break the native TLS setter. Generate fresh manifests in both cases.
    let mut bytes = fs::read(dir.join(module)).unwrap();
    if wasm {
        let guard = [0x59, 0x0d, 0, 0x20, 0, 0x20, 1, 0x37, 3, 8];
        let at = bytes.windows(guard.len()).position(|w| w == guard).unwrap();
        bytes[at] = 0x57; // i64.le_s
    } else {
        let at = methods[0]["runtime"]["offset"].as_u64().unwrap() as usize;
        bytes[at] ^= 1;
    }
    fs::write(dir.join(module), bytes).unwrap();
    let (code, out, err) = verify();
    assert_ne!(code, 0, "{out} {err}");
    assert!(
        format!("{out}{err}").contains("Artifact.lean"),
        "{out} {err}"
    );

    // The standalone larger function is still correct. The optimized
    // enclosing caller must be checked independently.
    let src = fs::read_to_string(dir.join("main.hl")).unwrap();
    fs::write(dir.join("other.hl"), src.replace(" + bonus;", " - bonus;")).unwrap();
    build("other.hl");
    let (code, out, err) = verify();
    assert_ne!(code, 0, "{out} {err}");
    assert!(
        format!("{out}{err}").contains("Artifact.lean"),
        "{out} {err}"
    );
}

#[cfg(any(
    all(target_os = "macos", target_arch = "aarch64"),
    all(target_os = "linux", target_arch = "x86_64")
))]
#[test]
fn native_scoreboard_checks_the_receiver_runtime_and_enclosing_calls() {
    scoreboard(false);
}

#[test]
fn wasm_scoreboard_checks_the_receiver_guard_and_enclosing_calls() {
    if std::process::Command::new("wasm-ld")
        .arg("--version")
        .output()
        .is_ok()
    {
        scoreboard(true);
    }
}

#[test]
fn declaration_import_keeps_holes_and_rejects_duplicates() {
    let dir = scratch("ingest-open");
    let row = r#"{"name":"T","module":"E","kind":"theorem","signature":"True","body_bytes":0,"sorry":false,"unsafe":false,"native_decide":false,"type_uses":["Missing"],"proof_uses":[]}"#;
    fs::write(dir.join("open.jsonl"), row).unwrap();
    let args = ["ingest-lean", "open.jsonl", "T", "-o", "seed"];
    let (code, out, err) = run(&args, &dir);
    assert_eq!(code, 0, "{out} {err}");
    let coverage: serde_json::Value =
        serde_json::from_slice(&fs::read(dir.join("seed/coverage.json")).unwrap()).unwrap();
    assert_eq!(coverage["closed_over_dump"], false);
    assert_eq!(coverage["holes"], serde_json::json!(["Missing", "T"]));
    let (code, out, err) = run(&["verify", "seed/main.hl"], &dir);
    assert_ne!(code, 0, "{out} {err}");
    assert!(err.contains("no_hole"), "{err}");
    assert_ne!(run(&args, &dir).0, 0);
    fs::write(dir.join("open.jsonl"), format!("{row}\n{row}")).unwrap();
    assert!(run(&args, &dir).2.contains("duplicate declaration"));
}

#[test]
fn declaration_ingestion_follows_a_proof_only_axiom() {
    let Some(lake) = lake() else {
        return;
    };
    let dir = scratch("ingest-module");
    fs::copy(
        repo().join("tests/lean/verification/mathematics.lean"),
        dir.join("Example.lean"),
    )
    .unwrap();
    fs::copy(
        repo().join("lean/HaleCore/lean-toolchain"),
        dir.join("lean-toolchain"),
    )
    .unwrap();
    fs::write(
        dir.join("lakefile.toml"),
        "name = \"importCheck\"\n[[lean_lib]]\nname = \"Example\"\n",
    )
    .unwrap();
    assert!(std::process::Command::new(lake)
        .args(["build", "Example"])
        .current_dir(&dir)
        .status()
        .unwrap()
        .success());
    let (code, out, err) = run(
        &[
            "ingest-lean",
            "--module",
            "Example",
            "Example.headline",
            "-o",
            "seed",
        ],
        &dir,
    );
    assert_eq!(code, 0, "{out} {err}");
    let (code, out, err) = run(
        &[
            "verify",
            "seed/main.hl",
            "--lean",
            "pkg",
            "--lean-derive",
            "--check-lean",
            "pkg",
        ],
        &dir,
    );
    assert_eq!(code, 0, "{out} {err}");
    assert_eq!(manifest(&dir)["theorems"].as_array().unwrap().len(), 5);
    let (code, out, err) = run(
        &[
            "ingest-lean",
            "--fold-imports",
            "--module",
            "Example",
            "Example.unsound",
            "-o",
            "bad",
        ],
        &dir,
    );
    assert_eq!(code, 0, "{out} {err}");
    let coverage: serde_json::Value =
        serde_json::from_slice(&fs::read(dir.join("bad/coverage.json")).unwrap()).unwrap();
    let root = coverage["declarations"]
        .as_array()
        .unwrap()
        .iter()
        .find(|d| d["name"] == "Example.unsound")
        .unwrap();
    for edge in ["type_uses", "proof_uses"] {
        assert_eq!(
            root[edge]
                .as_array()
                .unwrap()
                .iter()
                .any(|v| v == "Example.onlyInProof"),
            edge == "proof_uses"
        );
    }
    let (code, out, err) = run(&["verify", "bad/main.hl"], &dir);
    assert_ne!(code, 0, "{out} {err}");
    assert!(err.contains("no_custom_axiom"), "{err}");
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

fn check_examples(dir: &Path, name: &str) {
    fs::copy(
        repo().join(format!("tests/lean/verification/{name}.lean")),
        dir.join("Examples.lean"),
    )
    .unwrap();
    let replay = std::process::Command::new(lake().unwrap())
        .args(["env", "lean", "../Examples.lean"])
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

fn check_saturation(wasm: bool, source: &str, n: usize, expected: Option<&str>) {
    let dir = fixture(source, &format!("fixed-{wasm}-{source}"));
    let target: &[&str] = if wasm { &["--target", "wasm32"] } else { &[] };
    let module = if wasm { "linked.wasm" } else { "linked" };
    let (code, out, err) = run(
        &[&["build", "main.hl", "-o", module][..], target, tuning(target.is_empty())].concat(),
        &dir,
    );
    assert_eq!(code, 0, "{out} {err}");
    if let Some(expected) = expected {
        assert!(!err.contains("function signature mismatch"), "{err}");
        check_application_run(&dir, module, wasm.then_some("linked.mjs"), expected);
    }
    let check: &[&str] = if lake().is_some() {
        &["--check-lean", "pkg"]
    } else {
        &[]
    };
    let verify = || {
        run(
            &[
                &[
                    "verify",
                    "main.hl",
                    "--lean-derive",
                    "--lean",
                    "pkg",
                    "--lean-artifact",
                    module,
                ][..],
                target,
                check,
            ]
            .concat(),
            &dir,
        )
    };
    let (code, out, err) = verify();
    // A refused command proof is about bytes only the failing machine
    // has. Put the image it was checked against in the report.
    let image = if code == 0 {
        String::new()
    } else {
        fs::read_to_string(dir.join("pkg/Artifact.lean"))
            .unwrap_or_default()
            .lines()
            .filter(|l| l.starts_with("def commandImage"))
            .collect()
    };
    assert_eq!(code, 0, "{out} {err}\n{image}");
    let m = manifest(&dir);
    let a = &m["artifact"];
    assert_eq!(m["theorems"].as_array().unwrap().len(), n);
    let bindings = a["bindings"].as_array().unwrap();
    let ordinals = bindings
        .iter()
        .map(|b| b["ordinal"].as_u64().unwrap() as usize)
        .collect::<std::collections::BTreeSet<_>>();
    assert_eq!(ordinals, (0..n).collect());
    // One binding per subject. Both progress laws in values cover four functions.
    let extra = match source {
        "progress.hl" => 1,
        "values.hl" => 6,
        _ => 0,
    };
    assert_eq!(bindings.len(), n + extra);
    assert_eq!(a["coverage"]["model_only_ordinals"], serde_json::json!([]));
    assert_eq!(a["coverage"]["whole_program"], false);
    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    if !wasm && source == "recurrence.hl" && !check.is_empty() {
        check_examples(&dir, "x86");
    }
    if matches!(source, "session.hl" | "retry.hl") {
        assert_eq!(a["profile"], "hale-session-v1");
        assert_eq!(bindings[0]["observation"], "session-publication");
        let entry = &a["entries"][0];
        assert_eq!(entry["subject"], "replies");
        assert_eq!(entry["key"], 7);
        assert_eq!(
            entry["runtime"]["symbol"],
            "lotus_bus_dispatch_keyed_fallible_flat"
        );
        let alloc = &a["allocator"];
        assert_eq!(alloc["theorem"], "arena_private_chunk");
        assert_eq!(alloc["growth"]["theorem"], "arena_growth");
        assert_eq!(alloc["growth"]["provider"], "lotus_arena_new_chunk_for");
        assert_eq!(alloc["serialization"]["theorem"], "arena_serialized");
        if wasm {
            assert!(alloc["serialization"].get("reader").is_none());
        } else {
            assert_eq!(
                alloc["serialization"]["reader"]["linked_reader_checked"],
                false
            );
            assert_eq!(alloc["serialization"]["mutex_offset"], 88);
            assert_ne!(
                alloc["serialization"]["lock"],
                alloc["serialization"]["unlock"]
            );
        }
        // The existing roots recognize a fixed instruction sequence.
        // Only the x86-64 reservation path is interpreted so far.
        assert_eq!(alloc["evidence"], "template");
        assert_eq!(alloc["growth"]["evidence"], "template");
        assert_eq!(alloc["serialization"]["evidence"], "template");
        if cfg!(all(target_os = "linux", target_arch = "x86_64")) && !wasm {
            assert_eq!(alloc["reservation"]["theorem"], "arena_reservation");
            assert_eq!(alloc["reservation"]["evidence"], "instruction-semantics");
        } else {
            assert!(alloc.get("reservation").is_none());
        }
        let word = if wasm { 4 } else { 8 };
        assert_eq!(alloc["chunk"]["header_bytes"], 5 * word);
        assert_eq!(alloc["chunk"]["used"], word);
        assert_eq!(alloc["chunk"]["capacity"], 2 * word);
        if source == "session.hl" && !check.is_empty() {
            // Exercise both gate models against the generated module,
            // including an actual blocked contender and budget boundaries.
            check_examples(&dir, "arena");
            #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
            if !wasm {
                check_examples(&dir, "machine");
            }
            // Preserve the existing-chunk path and redirect only the
            // publication of a newly acquired head.
            let path = dir.join(module);
            let original = fs::read(&path).unwrap();
            let mut bytes = original.clone();
            if wasm {
                let store = [0x20, 3, 0x28, 2, 8, 0x21, 2, 0x20, 0, 0x20, 3, 0x36, 2, 0];
                let at = bytes.windows(store.len()).position(|b| b == store).unwrap();
                bytes[at + 13] = 4;
            } else {
                let at = alloc["core"]["offset"].as_u64().unwrap() as usize;
                if cfg!(target_arch = "aarch64") {
                    assert_eq!(&bytes[at + 220..at + 224], &0xc89ffec0u32.to_le_bytes());
                    bytes[at + 220] ^= 1;
                } else {
                    assert_eq!(&bytes[at + 196..at + 200], &[0x49, 0x89, 4, 0x24]);
                    bytes[at + 198] = 0x0c;
                }
            }
            fs::write(&path, bytes).unwrap();
            let (code, out, err) = verify();
            assert_ne!(code, 0, "{out} {err}");
            assert!(err.contains("Artifact.lean"), "{out} {err}");
            fs::write(&path, original).unwrap();
            // Change the alignment mask without changing the session wrapper.
            let mut bytes = fs::read(dir.join(module)).unwrap();
            if wasm {
                let mask = [
                    0x41, 0x7f, 0x6a, 0x41, 0, 0x20, 1, 0x6b, 0x71, 0x20, 5, 0x6b, 0x22, 5,
                ];
                let at = bytes.windows(mask.len()).position(|b| b == mask).unwrap();
                bytes[at + 8] = 0x72; // i32.or
            } else {
                let at = alloc["core"]["offset"].as_u64().unwrap() as usize;
                if cfg!(target_arch = "aarch64") {
                    assert_eq!(bytes[at + 79], 0x8a);
                    bytes[at + 79] = 0xaa; // orr
                } else {
                    assert_eq!(bytes[at + 71], 0x21);
                    bytes[at + 71] = 9; // or
                }
            }
            fs::write(dir.join(module), bytes).unwrap();
            let (code, out, err) = verify();
            assert_ne!(code, 0, "{out} {err}");
            assert!(
                format!("{out}{err}").contains("Artifact.lean"),
                "{out} {err}"
            );
        }
        if source == "retry.hl" && !check.is_empty() {
            // Alter only the shared path. On native unlock a different
            // address, on Wasm pass size in place of alignment.
            let path = dir.join(module);
            let original = fs::read(&path).unwrap();
            let mut bytes = original.clone();
            if wasm {
                let shared = [
                    0x28, 2, 76, 0x45, 0x0d, 0, 0x20, 0, 0x20, 1, 0xa7, 0x20, 2, 0xa7, 0x10,
                ];
                let at = bytes
                    .windows(shared.len())
                    .position(|b| b == shared)
                    .unwrap();
                bytes[at + 12] = 1;
            } else {
                let at = alloc["entry"]["offset"].as_u64().unwrap() as usize;
                if cfg!(target_arch = "aarch64") {
                    assert_eq!(&bytes[at + 88..at + 92], &0x910162c0u32.to_le_bytes());
                    bytes[at + 89] ^= 0x20;
                } else {
                    assert_eq!(&bytes[at + 70..at + 73], &[0x4c, 0x89, 0xe7]);
                    bytes[at + 72] = 0xef;
                }
            }
            fs::write(&path, bytes).unwrap();
            let (code, out, err) = verify();
            assert_ne!(code, 0, "{out} {err}");
            assert!(err.contains("Artifact.lean"), "{out} {err}");
            fs::write(&path, original).unwrap();
            // Keep the publish but clear the marker instead of committing it.
            // Regenerate the package so the kernel sees the changed bytes.
            let mut bytes = fs::read(dir.join(module)).unwrap();
            if wasm {
                let store = [0x45, 0x0d, 1, 0x20, 0, 0x41, 1, 0x3a, 0, 4, 0x0b];
                let at = bytes.windows(store.len()).position(|b| b == store).unwrap();
                bytes[at + 6] = 0;
            } else {
                let at = entry["offset"].as_u64().unwrap() as usize;
                if cfg!(target_arch = "aarch64") {
                    assert_eq!(bytes[at + 140], 0x28);
                    bytes[at + 140] = 8;
                } else {
                    assert_eq!(bytes[at + 130], 1);
                    bytes[at + 130] = 0;
                }
            }
            fs::write(dir.join(module), bytes).unwrap();
            let (code, out, err) = verify();
            assert_ne!(code, 0, "{out} {err}");
            assert!(
                format!("{out}{err}").contains("Artifact.lean"),
                "{out} {err}"
            );
        }
        return;
    }
    if source == "normalize.hl" {
        let entry = &a["entries"][0];
        assert_eq!(entry["abi"], "hale-string-v1");
        assert_eq!(entry["symbol"], "normalize");
        assert_eq!(entry["operations"], serde_json::json!(["trim", "lower"]));
        assert_eq!(a["command"]["theorem"], "command_checked");
        let sites = a["coverage"]["call_sites"].as_array().unwrap();
        assert_eq!(sites.len(), 1);
        assert_eq!(sites[0]["enclosing_theorem"], "command_checked");
        if !check.is_empty() {
            check_examples(&dir, "string");
            #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
            if !wasm {
                check_examples(&dir, "sysv");
            }
            // Even when the same bytes would be printed, a different
            // source literal must invalidate the optimized caller proof.
            let path = dir.join("main.hl");
            let original = fs::read_to_string(&path).unwrap();
            let changed = original.replace("  TEST  ", "  test  ");
            assert_ne!(original, changed);
            fs::write(&path, changed).unwrap();
            let (code, out, err) = verify();
            assert_ne!(code, 0, "{out} {err}");
            assert!(err.contains("Artifact.lean"), "{out} {err}");
            fs::write(path, original).unwrap();

            // Keep the inlined caller and all the call targets intact.
            // Change a clone operand at the private entry only.
            let mut bytes = fs::read(dir.join(module)).unwrap();
            if wasm {
                let pat = [0x20, 0, 0x20, 1, 0x10];
                let at = bytes.windows(pat.len()).position(|w| w == pat).unwrap();
                bytes[at + 1] = 2; // target the child instead of the parent
            } else {
                let start = entry["offset"].as_u64().unwrap() as usize;
                let n = entry["size"].as_u64().unwrap() as usize;
                let code = &mut bytes[start..start + n];
                if cfg!(target_arch = "aarch64") {
                    let at = code
                        .chunks_exact(4)
                        .position(|b| b == 0xaa0003e1u32.to_le_bytes())
                        .unwrap()
                        * 4;
                    code[at + 2] = 19; // skip the second transformation
                } else {
                    let at = code
                        .windows(3)
                        .position(|b| b == [0x48, 0x89, 0xc6])
                        .unwrap();
                    code[at + 2] = 0xde;
                }
            }
            fs::write(dir.join(module), bytes).unwrap();
            let (code, out, err) = verify();
            assert_ne!(code, 0, "{out} {err}");
            assert!(err.contains("Artifact.lean"), "{out} {err}");
        }
        return;
    }
    if source == "ledger.hl" {
        let entry = &a["entries"][0];
        let off = if wasm { 8 } else { 16 };
        let version = if wasm { 4 } else { 8 };
        assert_eq!(entry["symbol"], "Account.deposit");
        assert_eq!(entry["offsets"], serde_json::json!([off]));
        assert_eq!(entry["storage"], "storage_l0_m0");
        assert_eq!(entry["exchange"], "exchange_l0_m0");
        assert_eq!(
            a["command"]["storage"],
            serde_json::json!([[[off, 8], [off + 8, 1], [off + 10, 2], [version, 4]]])
        );
        for (field, offset) in [("revision", version), ("category", off + 10)] {
            assert!(bindings
                .iter()
                .any(|b| b["field"] == field && b["byte_offset"] == offset));
        }
        if !check.is_empty() {
            check_examples(&dir, "storage");
            // Same methods, print, exit and signed final state. Only
            // the read-only initializer differs from the linked image.
            let path = dir.join("main.hl");
            let source = fs::read_to_string(&path).unwrap();
            let changed = source.replace("category: U16 = 11", "category: U16 = 12");
            assert_ne!(source, changed);
            fs::write(&path, changed).unwrap();
            let (code, out, err) = verify();
            assert_ne!(code, 0, "{out} {err}");
            assert!(err.contains("Artifact.lean"), "{out} {err}");
            fs::write(&path, source).unwrap();

            // The inlined caller still returns 22. Redirect only the
            // separately callable method's store to a neighboring field.
            let mut bytes = fs::read(dir.join(module)).unwrap();
            if wasm {
                let pat = [0x29, 3, 8, 0x20, 1, 0x7c, 0x37, 3, 8, 0x0b];
                let at = bytes.windows(pat.len()).position(|b| b == pat).unwrap();
                bytes[at + 8] = 16;
            } else {
                let at = entry["offset"].as_u64().unwrap() as usize;
                if cfg!(target_arch = "aarch64") {
                    assert_eq!(&bytes[at + 8..at + 12], &[8, 8, 0, 0xf9]);
                    bytes[at + 9] = 12;
                } else {
                    assert_eq!(&bytes[at..at + 4], &[0x48, 1, 0x77, 16]);
                    bytes[at + 3] = 24;
                }
            }
            fs::write(dir.join(module), bytes).unwrap();
            let (code, out, err) = verify();
            assert_ne!(code, 0, "{out} {err}");
            assert!(err.contains("Artifact.lean"), "{out} {err}");
        }
        return;
    }
    if source == "packed.hl" || source == "progress.hl" {
        let packed = source == "packed.hl";
        if packed {
            for (field, width, offset) in [
                ("sequence", 64, 8),
                ("version", 8, 17),
                ("tag", 16, 18),
                ("size", 32, 20),
            ] {
                assert!(bindings.iter().any(|b| b["bits"] == width
                    && b["field"] == field
                    && b["byte_offset"] == offset));
            }
        } else {
            assert!(a["entries"]
                .as_array()
                .unwrap()
                .iter()
                .any(|e| e["symbol"] == "use_both" && e["control"] == "nonblocking-closure"));
            let sites = a["coverage"]["call_sites"].as_array().unwrap();
            assert_eq!(sites.len(), 3);
            assert!(sites.iter().all(|s| s["enclosing_theorem"]
                .as_str()
                .unwrap()
                .starts_with("refine_")));
            if !check.is_empty() {
                // The new outcome preserves termination and the wait graph.
                // Value refinement of the old image must still reject it.
                let path = dir.join("main.hl");
                let original = fs::read_to_string(&path).unwrap();
                let changed = original.replace("return 0;", "return 9;");
                assert_ne!(original, changed);
                fs::write(&path, changed).unwrap();
                let (code, out, err) = verify();
                assert_ne!(code, 0, "{out} {err}");
                assert!(err.contains("Artifact.lean"), "{out} {err}");
                fs::write(&path, original).unwrap();
            }
        }
        if !check.is_empty() {
            let mut bytes = fs::read(dir.join(module)).unwrap();
            if wasm {
                let pat: &[u8] = if packed {
                    &[0x20, 0, 0x33, 1, 18, 0x0b]
                } else {
                    &[0x83, 0x7d, 0x0b]
                };
                let at = bytes.windows(pat.len()).position(|w| w == pat).unwrap();
                if packed {
                    bytes[at + 4] = 16;
                } else {
                    bytes[at] = 0;
                }
            } else {
                let entry = if packed {
                    bindings.iter().find(|b| b["field"] == "tag")
                } else {
                    a["entries"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .find(|e| e["symbol"] == "loop_down")
                }
                .unwrap();
                let at = entry["offset"].as_u64().unwrap() as usize;
                if packed {
                    let disp = if cfg!(target_arch = "aarch64") { 1 } else { 3 };
                    bytes[at + disp] ^= if cfg!(target_arch = "aarch64") { 4 } else { 2 };
                } else {
                    bytes[at..at + 4].fill(0);
                }
            }
            fs::write(dir.join(module), bytes).unwrap();
            let (code, out, err) = verify();
            assert_ne!(code, 0, "{out} {err}");
            assert!(
                format!("{out}{err}").contains("Artifact.lean"),
                "{out} {err}"
            );
        }
        return;
    }
    if source != "delivery.hl" {
        return;
    }
    let s = m["saturation"]["states"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["locus"] == "Pipeline")
        .unwrap();
    assert_eq!(s["fixed_point"], true);
    assert_eq!(s["limited"], false);
    assert_eq!(s["inferred"].as_array().unwrap().len(), 3);
    assert_eq!(
        s["removed_per_round"],
        serde_json::json!([3, 2, 2, 1, 1, 0])
    );
    assert_eq!(m["saturation"]["strengthened"][0]["ordinal"], 0);
    let fold = a["entries"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["symbol"] == "accumulate")
        .unwrap();
    let scope = fold["regions"]["theorem"].as_str().unwrap();
    if check.is_empty() {
        return;
    }
    let audit = |out| {
        run(
            &[
                "ingest-lean",
                "--fold-imports",
                "--package",
                "pkg",
                "--artifact",
                module,
                "-o",
                out,
            ],
            &dir,
        )
    };
    let (code, out, err) = audit("audit");
    assert_eq!(code, 0, "{out} {err}");
    let report: serde_json::Value =
        serde_json::from_slice(&fs::read(dir.join("audit/coverage.json")).unwrap()).unwrap();
    let summary = &report["package"];
    assert_eq!(summary["artifact_digest_checked"], true);
    assert_eq!(summary["claims"], n);
    assert_eq!(summary["linked_claims"], n);
    assert_eq!(summary["model_theorems"], n);
    assert_eq!(report["closed_over_dump"], true);
    assert_eq!(report["flagged"], serde_json::json!([]));
    // Every linked record states its evidence. A package emitted before
    // the label existed has none, and the audit must not credit those
    // records as interpreted.
    assert_eq!(summary["evidence"]["unknown"], 0);
    assert_ne!(summary["evidence"]["instruction_semantics"], 0);
    {
        fn strip(v: &mut serde_json::Value) {
            match v {
                serde_json::Value::Object(m) => {
                    m.remove("evidence");
                    m.values_mut().for_each(strip);
                }
                serde_json::Value::Array(a) => a.iter_mut().for_each(strip),
                _ => {}
            }
        }
        let path = dir.join("pkg/MANIFEST.json");
        let original = fs::read(&path).unwrap();
        let mut unlabeled: serde_json::Value = serde_json::from_slice(&original).unwrap();
        strip(&mut unlabeled["artifact"]);
        fs::write(&path, format!("{unlabeled:#}\n")).unwrap();
        let (code, out, err) = audit("unlabeled");
        fs::write(&path, original).unwrap();
        assert_eq!(code, 0, "{out} {err}");
        let old: serde_json::Value =
            serde_json::from_slice(&fs::read(dir.join("unlabeled/coverage.json")).unwrap())
                .unwrap();
        let evidence = &old["package"]["evidence"];
        assert_eq!(evidence["instruction_semantics"], 0);
        assert_eq!(evidence["template"], 0);
        assert_ne!(evidence["unknown"], 0);
    }
    let sites = summary["call_sites"].as_array().unwrap();
    assert!(sites
        .iter()
        .any(|s| s["caller"] == "charge" && s["enclosing_theorem"].is_string()));
    assert!(sites
        .iter()
        .any(|s| s["caller"] == "main" && s["enclosing_theorem"] == "command_checked"));
    let roots = fs::read_to_string(dir.join("audit/roots.txt")).unwrap();
    assert_eq!(summary["command"]["commits"], 5);
    let methods = summary["receivers"].as_array().unwrap();
    assert!(!methods.is_empty());
    for method in methods {
        for key in ["storage", "exchange"] {
            assert!(roots.lines().any(|r| r == method[key].as_str().unwrap()));
        }
    }
    assert_eq!(summary["whole_program"], false);
    for t in [
        scope,
        "derivation_checked",
        "c_3_l1_bytes",
        "c_7_bytes",
        "command_checked",
    ] {
        assert!(roots.lines().any(|name| name == t), "{t} in {roots}");
    }
    let (code, out, err) = run(&["fmt", "--check", "audit/main.hl"], &dir);
    assert_eq!(code, 0, "{out} {err}");
    let (code, out, err) = run(&["verify", "audit/main.hl"], &dir);
    assert_eq!(code, 0, "{out} {err}");
    // Change the signed branch or the child arena release. Detect stale
    // metadata first, then try a fresh proof of the changed linked bytes.
    let mut bytes = fs::read(dir.join(module)).unwrap();
    if wasm {
        let pat = [
            0x20, 2, 0x20, 1, 0x7e, 0x42, 0, 0x20, 1, 0x42, 0, 0x55, 0x1b,
        ];
        let start = bytes.windows(pat.len()).position(|w| w == pat).unwrap();
        bytes[start + 11] = 0x57;
    } else {
        let start = fold["offset"].as_u64().unwrap() as usize;
        bytes[start
            + if cfg!(target_arch = "aarch64") {
                32
            } else {
                31
            }] ^= 1;
    }
    fs::write(dir.join(module), bytes).unwrap();
    let (code, out, err) = audit("stale");
    assert_ne!(code, 0, "{out} {err}");
    assert!(err.contains("does not match the manifest"), "{err}");
    let (code, out, err) = verify();
    assert_ne!(code, 0, "{out} {err}");
    assert!(
        format!("{out}{err}").contains("Artifact.lean"),
        "{out} {err}"
    );
}

#[cfg(any(
    all(target_os = "macos", target_arch = "aarch64"),
    all(target_os = "linux", target_arch = "x86_64")
))]
#[test]
fn linked_string_native() {
    check_saturation(false, "normalize.hl", 2, Some("test"));
}

#[test]
fn linked_string_wasm() {
    if std::process::Command::new("wasm-ld")
        .arg("--version")
        .output()
        .is_ok()
    {
        check_saturation(true, "normalize.hl", 2, Some("test"));
    }
}

#[cfg(any(
    all(target_os = "macos", target_arch = "aarch64"),
    all(target_os = "linux", target_arch = "x86_64")
))]
#[test]
fn delivery_and_recurrence_native() {
    check_saturation(false, "recurrence.hl", 2, Some("17"));
    check_saturation(false, "delivery.hl", 8, Some("29"));
    check_saturation(false, "contracts.hl", 7, None);
}

#[test]
fn delivery_and_recurrence_wasm() {
    if std::process::Command::new("wasm-ld")
        .arg("--version")
        .output()
        .is_ok()
    {
        check_saturation(true, "recurrence.hl", 2, Some("17"));
        check_saturation(true, "delivery.hl", 8, Some("29"));
        check_saturation(true, "contracts.hl", 7, None);
        // No call from main keeps the real TLS setter alive here.
        check_saturation(true, "linear.hl", 1, None);
    }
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
fn recurrence_package_keeps_missing_and_model_only_claims() {
    if lake().is_none() {
        return;
    }
    let dir = fixture("recurrence.hl", "missing-claim");
    let path = dir.join("main.hl");
    let text = fs::read_to_string(&path)
        .unwrap()
        .replace("count * rate, 0", "count * rate, 1");
    fs::write(path, text).unwrap();
    let (code, out, err) = run(
        &["verify", "main.hl", "--lean", "pkg", "--lean-derive"],
        &dir,
    );
    assert_ne!(code, 0, "{out} {err}");
    let ingest = |out| {
        run(
            &[
                "ingest-lean",
                "--fold-imports",
                "--package",
                "pkg",
                "-o",
                out,
            ],
            &dir,
        )
    };
    let (code, out, err) = ingest("audit");
    assert_eq!(code, 0, "{out} {err}");
    let report: serde_json::Value =
        serde_json::from_slice(&fs::read(dir.join("audit/coverage.json")).unwrap()).unwrap();
    let p = &report["package"];
    assert_eq!(p["open_ordinals"], serde_json::json!([0]));
    assert_eq!(p["model_only_ordinals"], serde_json::json!([1]));
    assert_eq!(p["linked_claims"], 0);
    assert_eq!(p["artifact_digest_checked"], false);
    fs::write(dir.join("pkg/Proofs.lean"), "-- changed").unwrap();
    let (code, out, err) = ingest("stale");
    assert_ne!(code, 0, "{out} {err}");
    assert!(err.contains("stale package file"), "{err}");
}

fn exercise_control_and_layout(wasm: bool) {
    check_saturation(wasm, "ledger.hl", 3, Some("22"));
    check_saturation(wasm, "progress.hl", 2, None);
    check_saturation(wasm, "values.hl", 8, None);
    check_saturation(wasm, "packed.hl", 4, Some("9\n7\n18446744073709551615"));
    check_saturation(wasm, "session.hl", 1, None);
    check_saturation(wasm, "retry.hl", 1, Some("7"));
}

#[cfg(any(
    all(target_os = "macos", target_arch = "aarch64"),
    all(target_os = "linux", target_arch = "x86_64")
))]
#[test]
fn native_control_and_layout() {
    exercise_control_and_layout(false);
}

#[test]
fn wasm_control_and_layout() {
    if std::process::Command::new("wasm-ld")
        .arg("--version")
        .output()
        .is_ok()
    {
        exercise_control_and_layout(true);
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
