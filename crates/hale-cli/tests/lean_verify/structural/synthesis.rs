//! Bounded backward search and intermediate lemma synthesis for ordinary
//! Hale claims whose proofs require intermediate propositions absent from
//! the source selection.
use super::{check, fs, lake, repo, run, scratch, Command};
use serde_json::{json, Value};
use std::path::Path;

fn manifest(dir: &Path) -> Value {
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
    manifest(dir)
}

fn audit_package(dir: &Path, out_name: &str) {
    if lake().is_some() {
        let (code, out, err) = run(
            &[
                "ingest-lean",
                "--fold-imports",
                "--package",
                "pkg",
                "-o",
                out_name,
            ],
            dir,
        );
        assert_eq!(code, 0, "{out} {err}");
        let coverage: Value = serde_json::from_slice(
            &fs::read(dir.join(format!("{out_name}/coverage.json"))).unwrap(),
        )
        .unwrap();
        assert_eq!(coverage["flagged_count"].as_u64().unwrap_or(0), 0, "{coverage}");
    }
}

#[test]
fn absent_agreement_lemma_in_packet_formats_replays_and_audits() {
    let dir = scratch("synth-packet-formats");
    let full = fs::read_to_string(repo().join("tests/lean/verification/packet_formats.hl")).unwrap();
    let without_agreement = full.replacen(
        "    agreement: require refines(all compact, large);\n",
        "",
        1,
    );
    assert_ne!(full, without_agreement);

    // Without `--lean-derive`, backward search does not run and `retain` stays open.
    let no_search = verify(&dir, &without_agreement, false, 1);
    assert_eq!(no_search["term_proofs"], json!([1, 2]));
    assert_eq!(no_search["not_emitted"][0]["verdict"], "uncertified");

    // Opt-in derivation synthesizes `small == large`, proves `retain` at round 2,
    // and independently replays every theorem in Lean.
    let proof = check(&dir, &without_agreement);
    let m = manifest(&dir);
    assert_eq!(m["term_proofs"], json!([0, 1, 2]));
    let rows = m["structural_projections"].as_array().unwrap();
    assert_eq!(rows[0]["closure"][0]["round"], 2);
    assert!(proof.contains("Eq.symm (Cut_"));
    audit_package(&dir, "audit-packets");

    if let Some(lake) = lake() {
        let wrong = proof.replacen(" x1 x2)) (Cut_", " x0 x2)) (Cut_", 1);
        assert_ne!(proof, wrong);
        fs::write(dir.join("Tampered.lean"), wrong).unwrap();
        let rejected = Command::new(lake)
            .current_dir(dir.join("pkg"))
            .args(["env", "lean", "../Tampered.lean"])
            .output()
            .unwrap();
        assert!(!rejected.status.success());
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn three_absent_intermediate_lemmas_in_label_printers_replay_and_audit() {
    let dir = scratch("synth-label-printers");
    let full = fs::read_to_string(repo().join("tests/lean/verification/label_printers.hl")).unwrap();
    let mut stripped = full.clone();
    for removed in [
        "    pricing: require refines(all invoices, right);\n",
        "    leftBill: require refines(all invoices, expected);\n",
        "    rightBill: require refines(all others, expected);\n",
    ] {
        let next = stripped.replacen(removed, "", 1);
        assert_ne!(stripped, next, "missing line: {removed}");
        stripped = next;
    }

    // Default verification proves only `markings` (ordinal 1) and defers `review`.
    let no_search = verify(&dir, &stripped, false, 1);
    assert_eq!(no_search["term_proofs"], json!([1]));

    // Opt-in derivation peels three nested congruence layers down to `first == second`,
    // discharges it from `markings`, and replays the 4-round proof in Lean.
    let proof = check(&dir, &stripped);
    let m = manifest(&dir);
    assert_eq!(m["term_proofs"], json!([0, 1]));
    assert_eq!(m["structural_projections"][0]["closure"][0]["round"], 4);
    assert!(proof.contains("Eq.symm (Cut_"));
    audit_package(&dir, "audit-printers");
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn multi_hop_multi_arg_and_substituted_ledger_stages_replay_and_reject_controls() {
    let dir = scratch("synth-ledger-stages");
    let source =
        fs::read_to_string(repo().join("tests/lean/verification/ledger_stages.hl")).unwrap();

    // Default verification checks only the two direct bridge claims (ordinals 4 and 5).
    let no_search = verify(&dir, &source, false, 1);
    assert_eq!(no_search["term_proofs"], json!([4, 5]));
    assert_eq!(no_search["not_emitted"].as_array().unwrap().len(), 4);

    // Opt-in derivation proves all six claims (4-hop chain, 2-level nested congruence,
    // multi-argument congruence, and `reverse(xs)` substitution) and replays in Lean.
    let proof = check(&dir, &source);
    let m = manifest(&dir);
    assert_eq!(m["term_proofs"], json!([0, 1, 2, 3, 4, 5]));
    assert!(proof.contains("Eq.symm (Cut_"));
    audit_package(&dir, "audit-ledger");

    let (code, out, err) = run(&["run", "--lean-derive", "main.hl"], &dir);
    assert_eq!(code, 0, "{out} {err}");

    if let Some(lake) = lake() {
        let wrong = proof.replacen("Eq.symm (", "(", 1);
        assert_ne!(proof, wrong);
        fs::write(dir.join("Tampered.lean"), wrong).unwrap();
        let rejected = Command::new(lake)
            .current_dir(dir.join("pkg"))
            .args(["env", "lean", "../Tampered.lean"])
            .output()
            .unwrap();
        assert!(!rejected.status.success());
    }

    // Negative controls: missing bridge, cycle, swapped arguments, and corrupted bitmask.
    for (from, to, expected_proofs, expected_verdict) in [
        (
            "secondBridge: require refines(all secondPair, normTwo);",
            "",
            json!([4]),
            "uncertified",
        ),
        (
            "secondBridge: require refines(all secondPair, normTwo);",
            "cycle: require refines(all secondPair, stageC);",
            json!([4]),
            "uncertified",
        ),
        (
            "concat(stageC(xs), stageC(ys))",
            "concat(stageC(ys), stageC(xs))",
            json!([0, 1, 3, 4, 5]),
            "violated",
        ),
        (
            "packBatches(xs, 7, 0, 0)",
            "packBatches(xs, 7, 0, 1)",
            json!([4]),
            "violated",
        ),
    ] {
        let bad = source.replacen(from, to, 1);
        assert_ne!(source, bad);
        let report = verify(&dir, &bad, true, 1);
        assert_eq!(report["term_proofs"], expected_proofs, "{from}");
        assert!(
            report["not_emitted"]
                .as_array()
                .unwrap()
                .iter()
                .all(|r| r["verdict"] == expected_verdict),
            "{report}"
        );
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn mixed_peeling_constructor_and_word_congruence_sensor_pipeline_replays_and_rejects_controls() {
    let dir = scratch("synth-sensor-pipeline");
    let source =
        fs::read_to_string(repo().join("tests/lean/verification/sensor_pipeline.hl")).unwrap();

    // Default verification proves only `attached` and `readings` (ordinals 3 and 4).
    let no_search = verify(&dir, &source, false, 1);
    assert_eq!(no_search["term_proofs"], json!([3, 4]));

    // Opt-in derivation proves constructor congruence (`framed`), right-peel + congruence
    // (`mixed`), and binary-word + function congruence + right-peel (`weighted`).
    let proof = check(&dir, &source);
    let m = manifest(&dir);
    assert_eq!(m["term_proofs"], json!([0, 1, 2, 3, 4]));
    assert!(proof.contains("Eq.symm (Cut_"));
    audit_package(&dir, "audit-sensor");

    let (code, out, err) = run(&["run", "--lean-derive", "main.hl"], &dir);
    assert_eq!(code, 0, "{out} {err}");

    for (from, to, expected_proofs, expected_verdict) in [
        (
            "Sample::Point(tag & 255, fine(xs))",
            "Sample::Point(tag & 127, fine(xs))",
            json!([1, 2, 3, 4]),
            "violated",
        ),
        (
            "(weight & 15) + checksum(prependFine(prior, xs))",
            "(weight | 15) + checksum(prependFine(prior, xs))",
            json!([0, 1, 3, 4]),
            "violated",
        ),
        (
            "attached: require refines(all fineAttachments, prependFine);",
            "",
            json!([0, 3]),
            "uncertified",
        ),
        (
            "attached: require refines(all fineAttachments, prependFine);",
            "cycle: require refines(all fineAttachments, attachCoarse);",
            json!([0, 3, 4]),
            "uncertified",
        ),
    ] {
        let bad = source.replacen(from, to, 1);
        assert_ne!(source, bad);
        let report = verify(&dir, &bad, true, 1);
        assert_eq!(report["term_proofs"], expected_proofs, "{from}");
        assert!(
            report["not_emitted"]
                .as_array()
                .unwrap()
                .iter()
                .all(|r| r["verdict"] == expected_verdict),
            "{report}"
        );
    }
    fs::remove_dir_all(dir).unwrap();
}
