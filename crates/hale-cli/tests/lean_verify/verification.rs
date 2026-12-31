#[path = "verification/algebra.rs"]
mod algebra;
#[path = "verification/bounded.rs"]
mod bounded;
#[path = "verification/build_record.rs"]
mod build_record;
#[path = "verification/bits.rs"]
mod bits;
#[path = "verification/diagnostics.rs"]
mod diagnostics;
#[path = "verification/handlers.rs"]
mod handlers;
#[path = "verification/buffer_calls.rs"]
mod buffer_calls;
#[path = "verification/linked_buffers.rs"]
mod linked_buffers;
#[path = "verification/device.rs"]
mod device;
#[path = "verification/interval.rs"]
mod interval;
#[path = "verification/quantized_m4b.rs"]
mod quantized_m4b;
#[path = "verification/python_mapped_accelerator.rs"]
mod python_mapped_accelerator;
#[path = "verification/commands.rs"]
mod commands;
#[path = "verification/programs.rs"]
mod programs;
#[path = "verification/publication.rs"]
mod publication;
#[path = "verification/compression.rs"]
mod compression;
#[path = "verification/projection.rs"]
mod projection;
#[path = "verification/identity_session.rs"]
mod identity_session;
#[path = "verification/quantity.rs"]
mod quantity;
#[path = "verification/wasm_quantity.rs"]
mod wasm_quantity;
#[path = "verification/record.rs"]
mod record;
#[path = "verification/scratch.rs"]
mod scratch_entries;
#[path = "verification/wasm_record.rs"]
mod wasm_record;
#[path = "verification/finite_entries.rs"]
mod finite_entries;
#[path = "verification/table_entries.rs"]
mod table_entries;
#[path = "verification/wasm_crew.rs"]
mod wasm_crew;
#[path = "verification/native_crew.rs"]
mod native_crew;
#[path = "verification/native_render.rs"]
mod native_render;
#[path = "verification/native_frame.rs"]
mod native_frame;
#[path = "verification/native_output.rs"]
mod native_output;
#[path = "verification/native_prior.rs"]
mod native_prior;
#[path = "verification/native_spine.rs"]
mod native_spine;
#[path = "verification/word_bits.rs"]
mod word_bits;
#[path = "verification/session.rs"]
mod session;
#[path = "verification/wasm_session.rs"]
mod wasm_session;
#[path = "verification/wasm_service.rs"]
mod wasm_service;
#[path = "verification/setter.rs"]
mod setter;
#[path = "verification/subjects.rs"]
mod subjects;
#[path = "verification/system_linker.rs"]
mod system_linker;
#[path = "verification/wasm_shift.rs"]
mod wasm_shift;
#[path = "verification/wasm_calls.rs"]
mod wasm_calls;
#[path = "verification/wasm_reference.rs"]
mod wasm_reference;
#[path = "verification/wasm_structural.rs"]
mod wasm_structural;
#[path = "verification/wasm_output.rs"]
mod wasm_output;
#[path = "verification/wasm_render.rs"]
mod wasm_render;
#[path = "verification/wasm_quantized.rs"]
mod wasm_quantized;
use super::{lake, repo, run, scratch};
use std::{
    fs,
    path::{Path, PathBuf},
};

/// Whether this host's native target reads an entry that works in a
/// scratch subregion. The others leave a claim over one to its model
/// theorem.
const READS_SCRATCH: bool = cfg!(any(
    all(target_os = "linux", target_arch = "x86_64"),
    all(target_os = "macos", target_arch = "aarch64")
));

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
/// tuning of the build machine.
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

fn audit_methods(
    dir: &Path,
    app: &str,
    m: &serde_json::Value,
    dest: &str,
) -> (i32, String, String) {
    fs::write(dir.join("pkg/MANIFEST.json"), m.to_string()).unwrap();
    run(
        &[
            "ingest-lean",
            "--fold-imports",
            "--package",
            "pkg",
            "--artifact",
            app,
            "-o",
            dest,
        ],
        dir,
    )
}

// Both targets can bind the two members of calibration in wasm-knob.hl.
// Keep the same ordinal, source and artifact for every control.
fn audit_method_group(dir: &Path, app: &str) {
    let path = dir.join("pkg/MANIFEST.json");
    let bytes = fs::read(&path).unwrap();
    let original = manifest(dir);
    let mut m = original.clone();
    m["artifact"]["bindings"].as_array_mut().unwrap().reverse();
    let (code, out, err) = audit_methods(dir, app, &m, "reversed");
    assert_eq!(code, 0, "{out} {err}");
    for (case, reason) in [
        ("swapped", "method binding mismatch"),
        ("partial", "incomplete method bindings"),
        ("receipt", "method observation mismatch"),
        ("step", "method binding mismatch"),
    ] {
        let mut m = original.clone();
        let rows = m["artifact"]["bindings"].as_array_mut().unwrap();
        let mut pair = rows.iter_mut().filter(|b| b["ordinal"] == 2);
        let (one, two) = (pair.next().unwrap(), pair.next().unwrap());
        match case {
            "swapped" => std::mem::swap(&mut one["theorem"], &mut two["theorem"]),
            "partial" => {
                let removed = two["function"].clone();
                rows.retain(|r| r["ordinal"] != 2 || r["function"] != removed);
            }
            "receipt" => one["observation"] = "method-commit-and-receipt".into(),
            "step" => one["theorem"] = format!("handles_{}", one["function"]).into(),
            _ => unreachable!(),
        }
        let (code, out, err) = audit_methods(dir, app, &m, case);
        assert_ne!(code, 0, "{case}: {out} {err}");
        assert!(err.contains(reason), "{case}: {out} {err}");
        assert!(!dir.join(case).join("coverage.json").exists());
    }
    fs::write(path, bytes).unwrap();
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

fn audit_results(
    dir: &Path,
    module: &str,
    m: &serde_json::Value,
    dest: &str,
    refusal: Option<&str>,
) {
    let path = dir.join("pkg/MANIFEST.json");
    let original = fs::read(&path).unwrap();
    fs::write(&path, m.to_string()).unwrap();
    let (code, out, err) = run(
        &[
            "ingest-lean", "--fold-imports", "--package", "pkg", "--artifact", module, "-o", dest,
        ],
        dir,
    );
    fs::write(path, original).unwrap();
    let coverage = dir.join(dest).join("coverage.json");
    if let Some(reason) = refusal {
        assert_ne!(code, 0, "{out} {err}");
        assert!(format!("{out}{err}").contains(reason), "{out} {err}");
        assert!(!coverage.exists());
    } else {
        assert_eq!(code, 0, "{out} {err}");
        let report: serde_json::Value = serde_json::from_slice(&fs::read(coverage).unwrap()).unwrap();
        let bound = m["artifact"]["bindings"]
            .as_array()
            .unwrap()
            .iter()
            .map(|b| b["ordinal"].as_u64().unwrap())
            .collect::<std::collections::BTreeSet<_>>();
        let model_only: Vec<_> = m["theorems"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["ordinal"].as_u64().unwrap())
            .filter(|n| !bound.contains(n))
            .collect();
        assert_eq!(report["package"]["linked_claims"], bound.len());
        assert_eq!(report["package"]["model_only_ordinals"], serde_json::json!(model_only));
    }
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
        audit_results(&dir, module, &m, "accepted", None);
        // The same entry is used in the exact, quantified and named laws.
        // Neither the ABI nor the word refinement is one of those laws.
        for role in ["invoke", "refine"] {
            let mut other = m.clone();
            let row = &mut other["artifact"]["bindings"][1];
            row["theorem"] = format!("{role}_{}", row["function"]).into();
            audit_results(&dir, module, &other, role, Some("incorrect linked result group"));
        }
        if !wasm {
            // Even keeping both direct dependencies and a kernel-checked
            // proof does not license a weaker postcondition.
            let altered = pr
                .replace(
                    "((x0 = x1) → (x2 = (x0 + x1))) :=",
                    "(((x0 = x1) → (x2 = (x0 + x1))) ∨ True) :=",
                )
                .replace("c_1 x0 x1⟩", "Or.inl (c_1 x0 x1)⟩");
            assert_ne!(altered, pr);
            let path = dir.join("pkg/Artifact.lean");
            fs::write(&path, &altered).unwrap();
            let mut weaker = m.clone();
            let digest: String = openssl::sha::sha256(altered.as_bytes())
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect();
            weaker["files"]["Artifact.lean"] = digest.into();
            audit_results(&dir, module, &weaker, "weaker", Some("linked postcondition mismatch"));
            fs::write(path, &pr).unwrap();
        }
    }
    // The source costs three abstract steps. The Wasm shift uses four
    // instructions including the end opcode.
    if wasm && lake().is_some() {
        check_examples(&dir, "wasm-calls");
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
fn refinement_references_cannot_be_supplied_by_an_importer() {
    let dir = scratch("reference-seed");
    fs::create_dir(dir.join("lib")).unwrap();
    let source = repo().join("tests/lean/regressions/reference-seed");
    fs::copy(source.join("lib/cost.hl"), dir.join("lib/cost.hl")).unwrap();
    let app = fs::read_to_string(source.join("main.hl")).unwrap();
    // Withhold the library's sibling definition file. Neither an
    // agreeing nor a disagreeing importer can supply the missing bodies.
    for (entry, factor) in [("lib/cost.hl", 2), ("main.hl", 2), ("main.hl", 3)] {
        let app = app.replace("x * 2", &format!("x * {factor}"));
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
        for (row, name) in open.iter().zip(["twice", "next_balance", "doubled_law"]) {
            let report = &row["proof"];
            assert!(!report.to_string().contains("__unbound$"), "{report}");
            assert!(report["obligation"].as_str().unwrap().ends_with(name), "{report}");
        }
        assert!(
            open.iter().all(|row| row["verdict"] == "uncertified"),
            "{m}"
        );
        assert_eq!(m["theorems"], serde_json::json!([]), "{m}");
    }
    // A sibling file in the declaring seed can supply the definitions
    // even though the application still has the wrong multiplier.
    fs::copy(source.join("lib/spec.hl"), dir.join("lib/spec.hl")).unwrap();
    let (code, out, err) = run(&["verify", "main.hl", "--lean", "pkg"], &dir);
    assert_eq!(code, 0, "{out} {err}");
    assert_eq!(manifest(&dir)["term_proofs"], serde_json::json!([0, 1, 2]));
    let main = fs::read_to_string(dir.join("pkg/Main.lean")).unwrap();
    assert!(main.contains("agreed: require refines(all scales, twice);"));
    assert!(main.contains("theorem HaleClaims.cost.agreed : type_of% @_root_.c_0 := @_root_.c_0"));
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
    let (_,member_proofs)=law.split_once("HaleIR.checked").unwrap();
    assert_eq!(member_proofs.matches("And.intro").count(), 2);
    assert!(law.contains("HaleIR.SameWord"));
    assert!(law.contains("HaleIR.Projects"));
    if let Some(lake) = lake() {
        let (code, out, err) = run(&["verify", "main.hl", "--check-lean", "pkg"], &dir);
        assert_eq!(code, 0, "{out} {err}");
        // Keep the statement and generated proof synchronized while changing
        // a reference literal or removing the last implementation. Invoke
        // Lean directly so a digest failure cannot mask a weak proposition.
        let (head, tail) = law.split_once("]) := ").unwrap();
        let (one, _) = head.rsplit_once("⟩, ⟨").unwrap();
        let (proof_head, _) = tail.rsplit_once("And.intro").unwrap();
        let subset = format!("{one}⟩]) := {proof_head}trivial)))");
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

    // Two-member nonlinear + branch refinement exercises the `--lean-derive`
    // algebraic fallback while preserving `HaleIR.Refines` and `HaleIR.checked`
    // over `model.groupFns` (including the missing-member kernel control).
    let nonlinear = source
        .replace("x * 3", "(x * x) - 1")
        .replace(
            "return twice(v) + v;",
            "if v > 0 && (v - 1) > v { return 0; }\n    return (v + 1) * (v - 1);",
        )
        .replace(
            "let mut total = 0;\n    for i in 0..3 { total += v; }\n    return total;",
            "if (3 * v) == ((3 * v) + 1) { return 0; }\n    return ((v - 2) * (v + 2)) + 3;",
        );
    assert_ne!(nonlinear, source);
    fs::write(&path, &nonlinear).unwrap();
    let (code, _, _) = run(&["verify", "main.hl", "--lean", "pkg"], &dir);
    assert_ne!(code, 0);
    assert_eq!(manifest(&dir)["not_emitted"][0]["verdict"], "uncertified");

    let (code, out, err) = run(
        &["verify", "main.hl", "--lean", "pkg", "--lean-derive"],
        &dir,
    );
    assert_eq!(code, 0, "{out} {err}");
    assert_eq!(manifest(&dir)["term_proofs"], serde_json::json!([0, 1]));
    let nl_proof = fs::read_to_string(dir.join("pkg/Proofs.lean")).unwrap();
    assert!(
        nl_proof.contains("theorem algebra_refines_0_0 :")
            && nl_proof.contains("theorem algebra_refines_0_1 :")
    );
    let nl_law = nl_proof
        .lines()
        .find(|s| s.starts_with("theorem c_0 :"))
        .unwrap();
    assert!(nl_law.contains("@HaleIR.Refines 1 model") && nl_law.contains("HaleIR.checked"));
    let (_, member_proofs) = nl_law.split_once("HaleIR.checked").unwrap();
    assert_eq!(member_proofs.matches("And.intro").count(), 2);
    assert!(nl_law.contains("HaleIR.SameWord"));
    assert!(nl_law.contains("HaleIR.Projects"));
    if let Some(lake) = lake() {
        let (code, out, err) = run(
            &[
                "verify",
                "main.hl",
                "--check-lean",
                "pkg",
                "--lean-derive",
            ],
            &dir,
        );
        assert_eq!(code, 0, "{out} {err}");
        let (head, tail) = nl_law.split_once("]) := ").unwrap();
        let (one, _) = head.rsplit_once("⟩, ⟨").unwrap();
        let (proof_head, _) = tail.rsplit_once("And.intro").unwrap();
        let subset = format!("{one}⟩]) := {proof_head}trivial)))");
        for bad in [nl_law.replacen(".lit (1 :", ".lit (2 :", 1), subset] {
            assert_ne!(bad, nl_law);
            fs::write(
                dir.join("ChangedNonlinear.lean"),
                format!(
                    "import Proofs\nopen HaleCore\n{}\n",
                    bad.replace("theorem c_0", "theorem changed_nl")
                ),
            )
            .unwrap();
            let done = std::process::Command::new(&lake)
                .args(["env", "lean", "../ChangedNonlinear.lean"])
                .current_dir(dir.join("pkg"))
                .output()
                .unwrap();
            let log = format!(
                "{}{}",
                String::from_utf8_lossy(&done.stdout),
                String::from_utf8_lossy(&done.stderr)
            );
            let lower = log.to_ascii_lowercase();
            assert!(
                !done.status.success()
                    && log.contains("ChangedNonlinear.lean:3:")
                    && (lower.contains("failed")
                        || lower.contains("is false")
                        || lower.contains("type mismatch")),
                "{bad}\n{log}"
            );
        }
    }
    fs::remove_dir_all(dir).unwrap();
}

// Check the public display after importing the built package. Make Lean
// compare the public type to the ordinal in both directions too.
fn check_public_type(dir: &Path, name: &str, n: u32, expected: &[&str]) {
    let Some(lake) = lake() else { return };
    let src = format!("import Main\n#check HaleClaims.{name}\n#check (@HaleClaims.{name} : type_of% @c_{n})\n#check (@c_{n} : type_of% @HaleClaims.{name})\n");
    fs::write(dir.join("Display.lean"), src).unwrap();
    let check = std::process::Command::new(lake)
        .args(["env", "lean", "../Display.lean"])
        .current_dir(dir.join("pkg"))
        .output()
        .unwrap();
    let out = String::from_utf8_lossy(&check.stdout);
    assert!(
        check.status.success(),
        "{out}\n{}",
        String::from_utf8_lossy(&check.stderr)
    );
    let first = out.split("HaleClaims.").nth(1).unwrap();
    for word in expected {
        assert!(first.contains(word), "{word}: {out}");
    }
}

#[test]
fn word_names_follow_result_slots_with_keywords_and_overlapping_parameters() {
    let dir = fixture("word_names.hl", "claim-words");
    let mut args = vec!["verify", "main.hl", "--lean", "pkg", "--lean-derive"];
    if lake().is_some() {
        args.extend(["--check-lean", "pkg"]);
    }
    let (code, out, err) = run(&args, &dir);
    assert_eq!(code, 0, "{out} {err}");
    let m = fs::read_to_string(dir.join("pkg/Main.lean")).unwrap();
    let sum = m
        .lines()
        .find(|s| s.starts_with("theorem HaleClaims.c_0 :"))
        .unwrap();
    for f in ["theorem", "combine"] {
        assert!(
            sum.contains(&format!(
                "(_root_.HaleFunctions.{f} «x1» «by») = («x1» + «by»)"
            )),
            "{m}"
        );
    }
    assert!(sum.ends_with(":= @_root_.c_0"));
    assert!(
        m.contains("theorem HaleClaims.copies_input : type_of% @_root_.c_1 := @_root_.c_1"),
        "{m}"
    );
    assert!(!m.contains("HaleFunctions.shadow"));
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
    let main = fs::read_to_string(dir.join("pkg/Main.lean")).unwrap();
    assert_eq!(main.matches("abbrev HaleFunctions.larger ").count(), 1, "{main}");
    assert!(main.contains("theorem HaleClaims.Demo.bounds : (∀ x y : BitVec 64,"), "{main}");
    assert!(main.contains("∀ x y k : BitVec 64"), "{main}");
    check_public_type(&dir, "Demo.bounds", 2, &["x y : BitVec 64", "HaleFunctions.larger x y", "toInt"]);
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
fn signed_record_and_scalar_overrides_follow_the_imported_locus() {
    let dir = scratch("constructor-seed");
    fs::create_dir(dir.join("lib")).unwrap();
    let source = repo().join("tests/lean/regressions/constructor-seed");
    fs::copy(source.join("lib/cost.hl"), dir.join("lib/cost.hl")).unwrap();
    let app = fs::read_to_string(source.join("main.hl")).unwrap();
    for (from, to, count) in [
        ("high: 5", "high: 5", 0),
        ("high: 5", "high: -5", 1),
        ("high: 8", "high: -8", 1),
    ] {
        fs::write(dir.join("main.hl"), app.replace(from, to)).unwrap();
        let (code, out, err) = run(&["verify", "main.hl", "--lean", "pkg"], &dir);
        assert_eq!(code == 0, count == 0, "{out} {err}");
        let m = manifest(&dir);
        let open = m["not_emitted"].as_array().unwrap();
        assert_eq!(open.len(), count, "{m}");
        assert_eq!(m["term_proofs"].as_array().unwrap().len(), 3 - count, "{m}");
        if count > 0 {
            assert_eq!(open[0]["verdict"], "violated", "{m}");
            assert!(!err.contains("claim `separate`"), "{err}");
        }
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn signed_record_paths_cover_all_constructors_and_writes() {
    let dir = fixture("record.hl", "record-state");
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
        serde_json::json!([0, 1, 2, 3])
    );
    let (code, _, err) = run(&["topology", "graph", "graph.json"], &dir);
    assert_eq!(code, 0, "{err}");
    if lake().is_some() {
        let (code, out, err) = run(&["verify", "main.hl", "--check-lean", "pkg"], &dir);
        assert_eq!(code, 0, "{out} {err}");
    }
    let path = dir.join("main.hl");
    let source = fs::read_to_string(&path).unwrap();
    // Negative literals are unary negations in the checked constructor.
    let signed = source.replace("high: 3, last: 2", "high: 3, last: -2");
    fs::write(&path, signed).unwrap();
    let (code, out, err) = run(&["verify", "main.hl", "--lean", "pkg"], &dir);
    assert_eq!(code, 0, "{out} {err}");
    assert_eq!(
        manifest(&dir)["term_proofs"],
        serde_json::json!([0, 1, 2, 3])
    );
    if lake().is_some() {
        let (code, out, err) = run(&["verify", "main.hl", "--check-lean", "pkg"], &dir);
        assert_eq!(code, 0, "{out} {err}");
    }
    for (from, to, ordinal, expected) in [
        ("last: 1, high: 5", "last: 6, high: 5", 1, "violated"),
        (
            "self.active.last = 0;",
            "self.backup.last = 0;",
            3,
            "violated",
        ),
        ("active.high >= 0", "active.missing >= 0", 0, "invalid"),
        (
            "self.live.record(13);",
            "self.live.active.high = -1;",
            0,
            "uncertified",
        ),
        (
            "self.active.last = 0;",
            "self.active = Mark { high: 2, last: 1 };",
            0,
            "uncertified",
        ),
    ] {
        assert!(source.contains(from), "{from}");
        fs::write(&path, source.replace(from, to)).unwrap();
        let (code, out, err) = run(&["verify", "main.hl", "--lean", "pkg"], &dir);
        assert_ne!(code, 0, "{to} {out} {err}");
        let m = manifest(&dir);
        assert!(
            m["not_emitted"]
                .as_array()
                .unwrap()
                .iter()
                .any(|law| { law["ordinal"] == ordinal && law["verdict"] == expected }),
            "{to} {m}"
        );
        if expected != "uncertified" {
            assert!(
                m["term_proofs"]
                    .as_array()
                    .unwrap()
                    .contains(&serde_json::json!(2)),
                "{m}"
            );
        }
    }
    // A record passed as an argument can still alias the receiver.
    let aliased = source.replace("self.live.record(13);", "damage(self.live.active);");
    fs::write(
        &path,
        format!("{aliased}\nfn damage(m: Mark) {{ m.high = -1; }}\n"),
    )
    .unwrap();
    let (code, _, err) = run(&["verify", "main.hl", "--lean", "pkg"], &dir);
    assert_ne!(code, 0);
    assert!(
        err.contains("possible write through a borrowed record"),
        "{err}"
    );
    assert_eq!(manifest(&dir)["theorems"], serde_json::json!([]));
    fs::remove_dir_all(dir).unwrap();
}

/// A locus that holds another: the parent has a word of its own, a
/// seam into the child's method and a method that calls it.
const GAUGE: &str = r#"locus Meter {
    params { peak: Int = 0; }
    fn feed(value: Int) {
        if self.peak < value { self.peak = value; }
    }
}
locus Gauge {
    params { observed: Int = 0; probe: Meter = Meter { }; }
    seam forward(value: Int) { value -> self.probe.feed; }
    fn record(value: Int) {
        self.forward(value);
        self.observed = self.probe.peak;
    }
}
group gauges = { Gauge };
main locus Console {
    params { gauge: Gauge = Gauge { }; }
    claims {
        ordered: require invariant(all gauges, observed <= probe.peak);
        warm: require invariant(all gauges, observed >= 0);
        growing: require preserves(all gauges, probe.peak >= old(probe.peak));
    }
    run() {
        self.gauge.record(8);
        self.gauge.record(3);
        std::test::assert(self.gauge.observed == 8, "monotone");
    }
}
fn main() { Console { }; }
"#;

/// The same parent with no word of its own: its only state is the child's.
fn childs_words_only() -> String {
    let only = GAUGE
        .replace("observed: Int = 0; probe:", "probe:")
        .replace("        self.observed = self.probe.peak;\n", "")
        .replace("        ordered: require invariant(all gauges, observed <= probe.peak);\n", "")
        .replace("        warm: require invariant(all gauges, observed >= 0);\n", "")
        .replace("        std::test::assert(self.gauge.observed == 8, \"monotone\");\n", "");
    assert!(!only.contains("observed"));
    only
}

/// And with no method of its own either: the child's is called directly.
fn childs_alone() -> String {
    let alone = childs_words_only()
        .replace("    seam forward(value: Int) { value -> self.probe.feed; }\n", "")
        .replace("    fn record(value: Int) {\n        self.forward(value);\n    }\n", "")
        .replace("self.gauge.record(", "self.gauge.probe.feed(");
    assert!(!alone.contains("forward") && !alone.contains("record("));
    alone
}

/// Wasm uses four-byte links. A child entry still has to implement the
/// parent's transition even when the parent has no entry of its own.
#[test]
fn wasm_parent_with_only_child_methods_checks_the_link_and_owned_update() {
    if lake().is_none()
        || std::process::Command::new("wasm-ld")
            .arg("--version")
            .output()
            .is_err()
    {
        return;
    }
    let dir = scratch("child-alone-wasm");
    // The parent with nothing of its own, and one unrelated claim over
    // a free function.
    let source = childs_alone()
        .replace(
            "group gauges = { Gauge };",
            "fn quote(x: Int) -> Int { return x + x; }\ngroup quotes = { quote };\ngroup gauges = { Gauge };",
        )
        .replace(
            "        growing:",
            "        doubled: require ensures(all quotes, result == x * 2);\n        growing:",
        );
    assert!(source.contains("doubled:") && source.contains("fn quote("));
    let build = |program: &str| {
        fs::write(dir.join("main.hl"), program).unwrap();
        let (code, out, err) = run(
            &["build", "main.hl", "--target", "wasm32", "-o", "a.wasm"],
            &dir,
        );
        assert_eq!(code, 0, "{out} {err}");
    };
    let verify = || {
        fs::write(dir.join("main.hl"), &source).unwrap();
        run(
            &[
                "verify",
                "main.hl",
                "--target",
                "wasm32",
                "--lean",
                "pkg",
                "--lean-derive",
                "--lean-artifact",
                "a.wasm",
                "--check-lean",
                "pkg",
            ],
            &dir,
        )
    };
    build(&source);
    let (code, out, err) = verify();
    assert_eq!(code, 0, "{out} {err}");
    let m = manifest(&dir);
    let ordinal = |name: &str| {
        m["theorems"]
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["name"] == name)
            .unwrap_or_else(|| panic!("no theorem `{name}`: {m}"))["ordinal"]
            .clone()
    };
    let a = &m["artifact"];
    assert_eq!(a["coverage"]["model_only_ordinals"], serde_json::json!([]));
    let bindings = a["bindings"].as_array().unwrap();
    for name in ["doubled", "growing"] {
        assert!(
            bindings.iter().any(|r| r["ordinal"] == ordinal(name)),
            "{a}"
        );
    }
    let child = a["entries"]
        .as_array()
        .unwrap()
        .iter()
        .find(|entry| entry["symbol"] == "Meter.feed")
        .unwrap();
    assert_eq!(child["pointer_bytes"], 4);
    assert_eq!(child["cells"], serde_json::json!([[4, 8]]));
    assert_eq!(child["under"]["positions"], serde_json::json!([0]));
    assert_eq!(child["under"]["field"], 4);
    assert_eq!(child["under"]["child"], "Meter");
    assert!(child["ownership"].is_string());
    let artifact = fs::read_to_string(dir.join("pkg/Artifact.lean")).unwrap();
    assert!(artifact.contains("HaleTrace.RealizesUnder .four 4 scope_l1"));
    assert!(artifact.contains("HaleWasm.Trace.OwnedUnder 4 scope_l1"));

    // Keep the same link, layout and signature. Change only which
    // signed operand the child keeps. Give this build the matching
    // monotonicity claim so it reaches the linker. Verify the resulting
    // Wasm against the original source and claim.
    let changed = source
        .replace("self.peak < value", "self.peak > value")
        .replace("probe.peak >= old", "probe.peak <= old");
    assert_ne!(changed, source);
    build(&changed);
    let (code, out, err) = verify();
    assert_ne!(code, 0, "{out} {err}");
    assert!(
        format!("{out}{err}").contains("Artifact.lean"),
        "{out} {err}"
    );
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn child_updates_support_inference_across_an_expanded_seam() {
    let dir = scratch("child-induction");
    let source = GAUGE;
    let verify = |src: &str, expected| {
        fs::write(dir.join("main.hl"), src).unwrap();
        let (code, out, err) = run(&["verify", "main.hl", "--lean", "pkg", "--lean-derive"], &dir);
        assert_eq!(code, expected, "{out}\n{err}");
        (manifest(&dir), err)
    };
    let (m, _) = verify(source, 0);
    let (code, out, err) = run(&["run", "main.hl"], &dir);
    assert_eq!(code, 0, "{out} {err}");
    assert_eq!(m["theorems"].as_array().unwrap().len(), 3);
    let state = m["saturation"]["states"].as_array().unwrap().iter()
        .find(|s| s["locus"] == "Gauge").unwrap();
    assert_eq!(state["fixed_point"], true);
    assert_eq!(state["writes"], 2);
    assert_eq!(state["commits"], 2);
    assert!(state["inferred"].as_array().unwrap().iter().any(|p| p == "(observed <= probe.peak)"));
    assert_eq!(m["saturation"]["strengthened"][0]["ordinal"], 1);
    if lake().is_some() {
        let (code, out, err) = run(&["verify", "main.hl", "--lean-derive", "--check-lean", "pkg"], &dir);
        assert_eq!(code, 0, "{out} {err}");
    }
    // Even a child method absent from the parent's call sites must
    // preserve the invariant. The lower bound survives independently.
    let reset = source.replace("fn feed(", "fn clear() { self.peak = 0; } fn feed(");
    let (m, err) = verify(&reset, 1);
    assert!(err.contains("Gauge.probe.clear"), "{err}");
    assert_eq!(m["theorems"].as_array().unwrap().len(), 1);
    assert_eq!(m["theorems"][0]["name"], "warm");
    assert_eq!(m["not_emitted"][1]["verdict"], "violated");
    let wrong = source.replace("Gauge = Gauge { }", "Gauge = Gauge { probe: Meter { peak: -1 } }");
    let (m, err) = verify(&wrong, 1);
    assert!(err.contains("Gauge initialization"), "{err}");
    assert_eq!(m["not_emitted"][0]["verdict"], "violated");
    assert_eq!(m["theorems"][0]["name"], "growing");

    // The linked check. A child's field is named like a record's and is
    // not laid out like one: the child's own header comes first. Its
    // words are placed from the child's own layout, behind the parent's
    // pointer to it. The parent's methods are followed with the child's
    // inlined in them, and the child's own method is a case of the
    // parent's claims too, in the parent's words.
    let child_only = childs_words_only();
    // A parent with no method of its own still has the child's: the
    // claim has a transition to check, and the linked check must read
    // it instead of finding the parent has nothing to bind.
    let alone = childs_alone();
    if !READS_SCRATCH || lake().is_none() {
        let _ = fs::remove_dir_all(&dir);
        return;
    }
    let arm = cfg!(target_arch = "aarch64");
    let linked = |src: &str| {
        fs::write(dir.join("main.hl"), src).unwrap();
        let mut build = vec!["build", "main.hl", "-o", "app"];
        if !arm {
            build.extend(["--target-cpu", "portable"]);
        }
        let (code, out, err) = run(&build, &dir);
        assert_eq!(code, 0, "{out} {err}");
    };
    let check = || {
        run(
            &[
                "verify",
                "main.hl",
                "--lean",
                "pkg",
                "--lean-derive",
                "--lean-artifact",
                "app",
                "--check-lean",
                "pkg",
            ],
            &dir,
        )
    };
    let path = dir.join("app");
    for (src, theorems, cells, own) in [
        (source.to_owned(), 3, serde_json::json!([[16], [8, 8]]), 2),
        (child_only, 1, serde_json::json!([[8, 8]]), 2),
        (alone, 1, serde_json::json!([[8, 8]]), 0),
    ] {
        linked(&src);
        let (code, out, err) = check();
        assert_eq!(code, 0, "{out} {err}");
        let a = manifest(&dir)["artifact"].clone();
        assert_eq!(a["coverage"]["model_only_ordinals"], serde_json::json!([]));
        assert_eq!(a["bindings"].as_array().unwrap().len(), theorems);
        let entries = a["entries"].as_array().unwrap();
        let symbols: Vec<_> = entries.iter().map(|e| e["symbol"].as_str().unwrap()).collect();
        let expected: &[&str] = if own == 0 {
            &["Meter.feed"]
        } else {
            &["Gauge.forward", "Gauge.record", "Meter.feed"]
        };
        assert_eq!(symbols, expected, "{a}");
        for e in entries {
            assert_eq!(e["cells"], cells, "{e}");
        }
        // The parent's own methods owe `Realizes`. The child's owes the
        // parent's state the lifted update, and says whose child it is.
        assert!(entries[..own].iter().all(|e| e["under"].is_null()));
        let feed = &entries[own];
        assert_eq!(feed["under"]["child"], "Meter");
        assert_eq!(feed["under"]["field"], 8);
        assert_eq!(feed["under"]["cells"], serde_json::json!([[8]]));
        assert_eq!(
            feed["under"]["positions"],
            serde_json::json!([theorems / 3])
        );
        let artifact = fs::read_to_string(dir.join("pkg/Artifact.lean")).unwrap();
        assert!(
            artifact.contains("    HaleTrace.RealizesUnder .eight 8 scope_l1 "),
            "{artifact}"
        );
        assert_eq!(artifact.matches("    HaleTrace.Realizes .eight ").count(), own);
        if theorems != 1 {
            continue;
        }
        // An edit of the child's linked method is refused: keep the
        // smaller value in place of the larger.
        let at = feed["offset"].as_u64().unwrap() as usize;
        let mut bytes = fs::read(&path).unwrap();
        if arm {
            assert_eq!(&bytes[at + 8..at + 12], &0x5400004au32.to_le_bytes());
            bytes[at + 8] = 0x4b;
        } else {
            // cmp [rdi+8],rsi ; jge
            let jge = (at..at + 16)
                .find(|i| bytes[*i] == 0x7d)
                .expect("the comparison's branch");
            bytes[jge] = 0x7c;
        }
        fs::write(&path, &bytes).unwrap();
        let (code, out, err) = check();
        assert_ne!(code, 0, "{out} {err}");
        assert!(format!("{out}{err}").contains("Artifact.lean"), "{out} {err}");
    }
    let _ = fs::remove_dir_all(&dir);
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

/// GH #2520. The rejected claim has no emitted theorem. Ask Lean about
/// that claim on the full generated model, with its honest empty closure.
#[test]
fn a_shared_root_is_a_path_even_without_a_selected_edge() {
    let dir = scratch("reach-roots");
    fs::copy(
        repo().join("tests/lean/regressions/reach-roots.hl"),
        dir.join("main.hl"),
    )
    .unwrap();
    let (code, out, err) = run(
        &["verify", "main.hl", "--lean", "pkg", "--lean-derive"],
        &dir,
    );
    assert_eq!(code, 1, "{out} {err}");
    let m = manifest(&dir);
    assert_eq!(m["not_emitted"].as_array().unwrap().len(), 1, "{m}");
    assert_eq!(m["not_emitted"][0]["name"], "shared");
    assert_eq!(m["not_emitted"][0]["verdict"], "violated");
    assert_eq!(m["theorems"][0]["name"], "guarded");
    assert_eq!(m["derivation"]["runs"][0]["ordinal"], 1);
    let Some(lake) = lake() else {
        eprintln!("lake unavailable, skipping kernel checks");
        return;
    };

    let pkg = dir.join("pkg");
    let model = fs::read_to_string(pkg.join("Model.lean")).unwrap();
    let group = |name: &str| -> usize {
        let row = model
            .lines()
            .find(|line| line.ends_with(&format!(" ({name})")))
            .unwrap();
        row.split_once("L_group_")
            .unwrap()
            .1
            .split_whitespace()
            .next()
            .unwrap()
            .parse()
            .unwrap()
    };
    let probe = format!(
        "import Derivation
open HaleCore
example : packageSchema = {} := rfl
def shared : Claim := .forbidReaches {} {} ⟨false, true⟩ [] none
example : check shared full (.closure []) = false := by decide +kernel
example : check claim_1 full cert_1 = true := by decide +kernel
-- The gate matters. Dropping the mask makes the same certificate incomplete.
example : check (.forbidReaches {} {} ⟨true, true⟩ [] none) full cert_1 = false := by decide +kernel
-- The denotation must also reject the root without appealing to the checker.
example : ¬ shared.holds full := by
  intro h
  let a := (full.groupFns {})[0]!
  exact h a (by decide +kernel) a (by decide +kernel) (.refl _)
",
        m["schema"],
        group("origins"),
        group("peers"),
        group("origins"),
        group("sinks"),
        group("origins"),
    );
    fs::write(dir.join("Root.lean"), probe).unwrap();
    for args in [&["build"][..], &["env", "lean", "../Root.lean"][..]] {
        let done = std::process::Command::new(&lake)
            .args(args)
            .current_dir(&pkg)
            .output()
            .unwrap();
        assert!(
            done.status.success(),
            "{args:?}\n{}{}",
            String::from_utf8_lossy(&done.stdout),
            String::from_utf8_lossy(&done.stderr)
        );
    }
    fs::remove_dir_all(dir).unwrap();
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
fn retry_exercises_the_repository_seam_and_preserves_independent_evidence() {
    let dir = fixture("settings.hl", "retry");
    let (code, out, err) = run(&["run", "main.hl"], &dir);
    assert_eq!(code, 0, "{out} {err}");

    let (code, out, err) = run(
        &["verify", "main.hl", "--lean", "pkg", "--lean-derive"],
        &dir,
    );
    assert_eq!(code, 0, "{out} {err}");
    let m = manifest(&dir);
    assert_eq!(m["theorems"].as_array().unwrap().len(), 6);
    assert_eq!(m["term_proofs"], serde_json::json!([2, 3, 4, 5]));
    assert_eq!(m["derivation"]["runs"].as_array().unwrap().len(), 2);
    if lake().is_some() {
        let (code, out, err) = run(
            &["verify", "main.hl", "--lean-derive", "--check-lean", "pkg"],
            &dir,
        );
        assert_eq!(code, 0, "{out} {err}");
    }

    let path = dir.join("main.hl");
    let source = fs::read_to_string(&path).unwrap();
    fs::write(
        &path,
        source.replace("effects(deletes(Setting))", "effects(mutates(Setting))"),
    )
    .unwrap();
    let (code, _, err) = run(&["verify", "main.hl", "--lean", "pkg"], &dir);
    assert_ne!(code, 0);
    assert!(
        err.contains("Panel::commit") && err.contains("Register::install"),
        "{err}"
    );
    let m = manifest(&dir);
    assert_eq!(m["not_emitted"][0]["verdict"], "violated");
    assert_eq!(m["theorems"][0]["ordinal"], 1);
    fs::remove_dir_all(dir).unwrap();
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

// The same source exceeds both native register profiles. Losing the
// caller must neither erase its call site nor bind a fraction of a group.
#[test]
#[cfg(any(
    all(target_os = "macos", target_arch = "aarch64"),
    all(target_os = "linux", target_arch = "x86_64")
))]
fn an_unbound_caller_keeps_the_callee_and_the_full_claim_inventory() {
    for wasm in [false, true] {
        if wasm && std::process::Command::new("wasm-ld").arg("--version").output().is_err() {
            continue;
        }
        let dir = fixture("relay.hl", if wasm { "relay-wasm" } else { "relay-native" });
        let target: &[&str] = if wasm { &["--target", "wasm32"] } else { &[] };
        let module = if wasm { "relay.wasm" } else { "relay" };
        let args = [&["build", "main.hl", "-o", module][..], target, tuning(!wasm)].concat();
        let (code, out, err) = run(&args, &dir);
        assert_eq!(code, 0, "{out} {err}");
        let check: &[&str] = if lake().is_some() { &["--check-lean", "pkg"] } else { &[] };
        let args = [
            &["verify", "main.hl", "--lean", "pkg", "--lean-derive", "--lean-artifact", module][..],
            target,
            check,
        ].concat();
        let (code, out, err) = run(&args, &dir);
        assert_eq!(code, 0, "{out} {err}");
        let m = manifest(&dir);
        assert_eq!(m["theorems"].as_array().unwrap().len(), 3);
        let a = &m["artifact"];
        let coverage = &a["coverage"];
        let open: Vec<usize> = if wasm { vec![] } else { vec![1, 2] };
        assert_eq!(coverage["model_only_ordinals"], serde_json::json!(open));
        let sites = coverage["call_sites"].as_array().unwrap();
        assert_eq!(sites.len(), 1);
        assert_eq!(sites[0]["caller"], "relay");
        assert_eq!(sites[0]["callee"], "offset");
        assert_eq!(sites[0]["enclosing_theorem"].is_string(), wasm);
        let bindings = a["bindings"].as_array().unwrap();
        let mut ordinals: Vec<_> = bindings.iter().map(|b| b["ordinal"].as_u64().unwrap()).collect();
        ordinals.sort_unstable();
        assert_eq!(ordinals, if wasm { vec![0, 1, 2, 2] } else { vec![0] });
        if !wasm && lake().is_some() {
            audit_results(&dir, module, &m, "unbound", None);
            // The caller has no linked entry. Borrowing the callee's
            // invocation cannot turn "forwarded" into a linked result.
            let mut forged = m.clone();
            let caller = serde_json::json!({
                "ordinal": 1, "function": 2, "symbol": sites[0]["caller"],
                "theorem": a["entries"][0]["invocation"]
            });
            forged["artifact"]["bindings"].as_array_mut().unwrap().push(caller);
            audit_results(
                &dir,
                module,
                &forged,
                "borrowed",
                Some("incorrect linked result group for c_1"),
            );
            // Obligations are optional. Dropping one or all cannot
            // supply the missing proof or lose an unbound model claim.
            forged["obligations"]
                .as_array_mut()
                .unwrap()
                .retain(|row| row["ordinal"] != 1);
            let refusal = Some("invalid binding for c_1");
            audit_results(&dir, module, &forged, "missing-row", refusal);
            forged.as_object_mut().unwrap().remove("obligations");
            audit_results(&dir, module, &forged, "missing-array", refusal);
            forged["artifact"]["bindings"].as_array_mut().unwrap().pop();
            audit_results(&dir, module, &forged, "unbound-no-array", None);
        }
        if wasm && lake().is_some() {
            let mut reordered = m.clone();
            let links = reordered["artifact"]["bindings"].as_array_mut().unwrap();
            links.reverse();
            audit_results(&dir, module, &reordered, "reverse", None);
            let mut swapped = reordered.clone();
            let mut pair: Vec<_> = swapped["artifact"]["bindings"]
                .as_array_mut()
                .unwrap()
                .iter_mut()
                .filter(|row| row["ordinal"] == 2)
                .collect();
            let [first, second] = &mut pair[..] else {
                panic!("expected a pair");
            };
            std::mem::swap(&mut first["theorem"], &mut second["theorem"]);
            audit_results(&dir, module, &swapped, "swapped", Some("wrong linked result member"));
            let mut partial = reordered.clone();
            let links = partial["artifact"]["bindings"].as_array_mut().unwrap();
            let i = links.iter().position(|r| r["ordinal"] == 2).unwrap();
            links.remove(i);
            audit_results(&dir, module, &partial, "partial", Some("incorrect linked result group"));
            // With no binding for the pair, both singleton laws survive.
            partial["artifact"]["bindings"]
                .as_array_mut()
                .unwrap()
                .retain(|r| r["ordinal"] != 2);
            audit_results(&dir, module, &partial, "singles", None);
        }
    }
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
    // `triple` uses a scratch subregion. A native target with no reader
    // for one leaves its claim to the model theorem. The other claims and
    // the command are still bound.
    let open: Vec<u64> = if wasm || READS_SCRATCH { vec![] } else { vec![2] };
    assert_eq!(a["bindings"].as_array().unwrap().len(), 4 - open.len());
    assert_eq!(a["coverage"]["whole_program"], false);
    assert_eq!(a["coverage"]["model_only_ordinals"], serde_json::json!(open));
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
    assert_eq!(
        entries
            .iter()
            .any(|e| e["symbol"] == "triple" && e["regions"]["theorem"].is_string()),
        wasm || READS_SCRATCH
    );
    let methods: Vec<_> = entries
        .iter()
        .filter(|e| e["abi"] == "hale-receiver")
        .collect();
    assert_eq!(methods.len(), 7);
    for method in &methods {
        assert_eq!(method["runtime"]["symbol"], "lotus_set_caller_arena");
        assert_eq!(method["runtime"]["evidence"], "instruction-semantics");
        // Both System V and Wasm prove the setter on every state.
        let sysv = !wasm && cfg!(all(target_os = "linux", target_arch = "x86_64"));
        assert_eq!(method["runtime"]["execution"].is_string(), wasm || sysv);
        assert!(method["dispatch"].is_string());
    }
    if check.is_empty() {
        return;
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
    // `accumulate` in delivery uses a scratch subregion. A native target
    // with no reader for one leaves its two claims to their model theorems.
    let open: Vec<usize> = if !wasm && !READS_SCRATCH && source == "delivery.hl" {
        vec![2, 7]
    } else {
        vec![]
    };
    assert_eq!(ordinals, (0..n).filter(|i| !open.contains(i)).collect());
    // One binding per subject. Both progress laws in values cover four functions.
    let extra = match source {
        "progress.hl" => 1,
        "values.hl" => 6,
        _ => 0,
    };
    assert_eq!(bindings.len(), n + extra - open.len());
    assert_eq!(a["coverage"]["model_only_ordinals"], serde_json::json!(open));
    assert_eq!(a["coverage"]["whole_program"], false);
    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    if !wasm && source == "recurrence.hl" && !check.is_empty() {
        check_examples(&dir, "x86");
    }
    #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
    if !wasm && source == "recurrence.hl" && !check.is_empty() {
        check_examples(&dir, "arm-command");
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
            // The setter decoders are in every native package.
            if !wasm {
                check_examples(&dir, "setter");
            }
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
    // Where it is read, the subregion function has a linked entry of
    // its own.
    let fold = a["entries"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["symbol"] == "accumulate");
    assert_eq!(
        fold.is_some_and(|e| e["regions"]["theorem"].is_string()),
        wasm || READS_SCRATCH
    );
    if check.is_empty() || !wasm {
        return;
    }
    // Change the signed branch. A fresh proof of the changed bytes fails.
    let mut bytes = fs::read(dir.join(module)).unwrap();
    let pat = [
        0x20, 2, 0x20, 1, 0x7e, 0x42, 0, 0x20, 1, 0x42, 0, 0x55, 0x1b,
    ];
    let start = bytes.windows(pat.len()).position(|w| w == pat).unwrap();
    bytes[start + 11] = 0x57;
    fs::write(dir.join(module), bytes).unwrap();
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

fn exercise_control_and_layout(wasm: bool) {
    check_saturation(wasm, "ledger.hl", 3, Some("22"));
    check_saturation(wasm, "progress.hl", 2, None);
    check_saturation(wasm, "values.hl", 8, None);
    check_saturation(wasm, "packed.hl", 4, Some("9\n7\n18446744073709551615"));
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
    assert_eq!(m["derivation"]["runs"].as_array().unwrap().len(), 3);
    assert_eq!(m["derivation"]["runs_skipped"], serde_json::json!([]));
    let derived = fs::read_to_string(dir.join("pkg/Derivation.lean")).unwrap();
    for id in 0..3 {
        assert!(derived.contains(&format!("theorem c_{id}_combined ")));
        assert!(derived.contains(&format!("theorem c_{id}_runs ")));
    }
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
-- No incoming edge can reveal the shared root. Test both group checkers
-- with a phase filter, a masked root and an edge leaving the masked root.
def roots : Model := {{
  groups := [⟨0,[2,3],[]⟩,⟨1,[2],[]⟩]
  phaseOf := [⟨2,0⟩,⟨3,1⟩]
  edges := [⟨.calls,2,4,none⟩] }}
def agree (p : Phase) (av : List Fn) (expected : Bool) : Bool :=
  let c := Claim.forbidReaches 0 1 ⟨true,true⟩ av (some p)
  HaleExpanded.check c roots == expected && check c roots (.closure [4]) == expected
example : agree 0 [] false := by decide +kernel
example : agree 1 [] true := by decide +kernel
example : agree 0 [2] true := by decide +kernel
example : check (.forbidReaches 0 1 ⟨true,true⟩ [2] (some 0)) roots (.closure []) = true := by decide +kernel
example : InScope ⟨false,true⟩ [] 2 (.root 2 none) := ⟨rfl, Or.inl rfl⟩
example : ¬ InScope ⟨true,true⟩ [2] 2 (.call (.root 2 none) 4 none) := fun h => Bool.noConfusion h.1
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
    // The direct delivery can bypass the masked library vertex. It is
    // unsound to reuse the expanded certificate on the contracted graph.
    let noisy = source.replace("self.sent += 1;", "println(0); self.sent += 1;");
    fs::write(&path, noisy.replace("reaches(program,", "reaches(writers,")).unwrap();
    let (code, out, err) = run(&args, &dir);
    assert_eq!(code, 0, "{out} {err}");
    let partial = manifest(&dir);
    assert_eq!(partial["theorems"].as_array().unwrap().len(), 3);
    assert_eq!(partial["derivation"]["runs"].as_array().unwrap().len(), 2);
    let skipped = partial["derivation"]["runs_skipped"].as_array().unwrap();
    assert_eq!(skipped.len(), 1);
    assert_eq!(skipped[0]["ordinal"], 0);
    assert!(skipped[0]["reason"].as_str().unwrap().contains("contracted edge"));
    let proof = fs::read_to_string(dir.join("pkg/Derivation.lean")).unwrap();
    assert!(!proof.contains("theorem c_0_runs"));
    assert!(proof.contains("theorem c_2_runs"));
    if lake().is_some() {
        let (code, out, err) = run(
            &["verify", "main.hl", "--check-lean", "pkg", "--lean-derive"],
            &dir,
        );
        assert_eq!(code, 0, "{out} {err}");
    }
    let (code, out, err) = run(
        &["verify", "main.hl", "--lean", "pkg", "--lean-derive", "--lean-runs-budget", "0"],
        &dir,
    );
    assert_eq!(code, 0, "{out} {err}");
    let limited = manifest(&dir);
    assert_eq!(limited["theorems"].as_array().unwrap().len(), 3);
    assert_eq!(limited["derivation"]["runs"], serde_json::json!([]));
    assert_eq!(limited["derivation"]["runs_skipped"].as_array().unwrap().len(), 3);

    fs::write(&path, noisy).unwrap();
    let (code, out, err) = run(&args, &dir);
    assert_ne!(code, 0, "{out} {err}");
    assert!(err.contains("structured"), "{out} {err}");
    assert!(manifest(&dir)["not_emitted"]
        .as_array()
        .unwrap()
        .iter()
        .any(|r| r["ordinal"] == 0 && r["verdict"] == "violated"));
}
