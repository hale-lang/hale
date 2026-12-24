#[path = "inferred/partition.rs"]
mod partition;

use super::{lake, manifest, repo, run, scratch};
use serde_json::{json, Value};
use std::{fs, path::Path, process::Command};

fn emit(dir: &Path, source: &str, derive: bool, expected: i32) -> Value {
    fs::write(dir.join("main.hl"), source).unwrap();
    let mut args = vec!["verify", "main.hl", "--lean", "pkg"];
    if derive {
        args.push("--lean-derive");
    }
    let (code, out, err) = run(&args, dir);
    assert_eq!(code, expected, "{out} {err}");
    manifest(&dir.join("pkg"))
}

fn receiver<'a>(m: &'a Value, name: &str) -> &'a Value {
    m["saturation"]["states"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["locus"] == name)
        .unwrap()
}

fn check_transfers(m: &Value, owner: &str, calls: &[&str], errors: Value) {
    let proof = &receiver(m, owner)["induction"];
    let hops = proof["transfers"].as_array().unwrap();
    assert_eq!(hops.len(), calls.len());
    let mut prior = &proof["prefixes"][0]["theorem"];
    for (hop, name) in hops.iter().zip(calls) {
        let row = m["method_projections"]
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["method"] == *name)
            .unwrap();
        let id = &row["function"];
        assert_eq!(hop["function"], *id);
        assert_eq!(hop["site"], row["site"]);
        assert_eq!(hop["callee"], row["callee"]);
        assert_eq!(hop["prior"], *prior);
        assert_eq!(
            hop["theorem"],
            format!("frame_transfer_{id}_{}_{}", row["site"], row["callee"])
        );
        assert_eq!(hop["rejections"], errors);
        if !errors.is_null() {
            assert_eq!(hop["admission"], format!("frame_rejection_{id}"));
            assert_eq!(hop["recovery"], format!("frame_recovery_{id}"));
        }
        prior = &hop["theorem"];
    }
}

// Recheck only the outer transfer against the already compiled prefix,
// inner call and method proofs, so failures cannot come from a new input.
fn reject_forged_transfers(lake: &Path, pkg: &Path, proof: &str, hop: &Value) {
    let id = &hop["function"];
    let site = format!("[({id}, {}, {})]", hop["site"], hop["callee"]);
    let start = proof.find(&format!("def frame_sites_{id} ")).unwrap();
    let body = proof[start..]
        .split_once("\ntheorem c_")
        .unwrap()
        .0
        .split("\n\n")
        .next()
        .unwrap();
    // Change only the argument used to rewrite the nested invocation.
    // Keep later applications of the state lemma well typed even after
    // Lean recovers from the failed rewrite.
    let prior = body
        .lines()
        .find_map(|line| line.strip_prefix("  have prior := "))
        .unwrap();
    let shifted = prior.replace(&format!("(request_{id} (()) a)"), "(a.1 + 1, ())");
    assert_ne!(prior, shifted);
    let reply = format!("frame_recovery_{id} s a e, ()");
    let mut file = String::from("import Proofs\nopen HaleCore\n");
    let mut sections = vec![];
    for (name, bad) in [
        ("ForgeSite", body.replacen(&site, "[]", 1)),
        (
            "ShiftRequest",
            body.replacen("rw [prior.2.1]", &format!("rw [({shifted}).2.1]"), 1),
        ),
        (
            "ChangeReceipt",
            body.replacen(&reply, &format!("frame_recovery_{id} s a e + 1, ()"), 1),
        ),
        (
            "OmitError",
            body.replacen(
                "[\"Failure::Full\", \"Failure::Missing\"]",
                "[\"Failure::Full\"]",
                1,
            ),
        ),
    ] {
        assert_ne!(bad, body);
        let theorem = bad.lines().position(|l| l.starts_with("theorem ")).unwrap();
        let from = file.lines().count() + theorem + 2;
        file.push_str(&format!("namespace {name}\n{bad}\nend {name}\n"));
        sections.push((name, from..file.lines().count()));
    }
    fs::write(pkg.join("Changed.lean"), file).unwrap();
    let result = Command::new(lake)
        .args(["env", "lean", "Changed.lean"])
        .current_dir(pkg)
        .output()
        .unwrap();
    let log = String::from_utf8_lossy(&result.stdout);
    assert!(
        !result.status.success() && !log.contains("timeout"),
        "{log}"
    );
    for (name, mut lines) in sections {
        assert!(
            lines.any(|line| log.lines().any(|msg| msg
                .starts_with(&format!("Changed.lean:{line}:"))
                && [
                    "Application type mismatch",
                    "Tactic `rewrite` failed",
                    "Tactic `rfl` failed"
                ]
                .iter()
                .any(|reason| msg.contains(reason)))),
            "{name}: {log}"
        );
    }
}

#[test]
fn inferred_induction_covers_all_constructors_and_lifted_writes() {
    let dir = scratch("inferred-state");
    let source =
        fs::read_to_string(repo().join("tests/lean/verification/peak_summary.hl")).unwrap();
    let pair = json!("(cached <= source.highest)");
    assert!(!source.contains("invariant("));
    let m = emit(&dir, &source, true, 0);
    assert_eq!(m["term_proofs"], json!([0]));
    assert_eq!(m["saturation"]["strengthened"], json!([]));
    let state = receiver(&m, "Dashboard");
    assert_eq!(state["writes"], 2);
    assert!(state["inferred"].as_array().unwrap().contains(&pair));
    let induction = &state["induction"];
    assert_eq!(
        induction["fields"],
        json!(["scale", "source.highest", "cached"])
    );
    assert_eq!(induction["status"], "emitted");
    assert_eq!(induction["boundary"], "extracted_transition_table");
    assert!(receiver(&m, "Station").get("induction").is_none());
    let root = induction["theorem"].as_str().unwrap();
    let proof = fs::read_to_string(dir.join("pkg/Proofs.lean")).unwrap();
    let theorem = format!("theorem {root} :");
    let line = proof.lines().find(|l| l.starts_with(&theorem)).unwrap();
    assert!(line.contains("HaleHistory.reachable") && line.contains("((x2).toInt <= (x1).toInt)"));
    if let Some(lake) = lake() {
        let (code, out, err) = run(
            &["verify", "main.hl", "--lean-derive", "--check-lean", "pkg"],
            &dir,
        );
        assert_eq!(code, 0, "{out} {err}");
        let (code, out, err) = run(
            &[
                "ingest-lean",
                "--fold-imports",
                "--package",
                "pkg",
                "-o",
                "graph",
            ],
            &dir,
        );
        assert_eq!(code, 0, "{out} {err}");
        let graph: Value =
            serde_json::from_slice(&fs::read(dir.join("graph/coverage.json")).unwrap()).unwrap();
        assert!(graph["roots"]
            .as_array()
            .unwrap()
            .contains(&induction["theorem"]));
        assert_eq!(graph["package"]["claims"], 1);
        assert_eq!(graph["package"]["linked_claims"], 0);
        // Corrupt just the initial vector in the induction table, leaving
        // the declared preservation law and the proposed facts untouched.
        let bad = line.replacen(
            "(inv (8 : BitVec 64) (0 : BitVec 64) (0 : BitVec 64))",
            "(inv (8 : BitVec 64) (0 : BitVec 64) (1 : BitVec 64))",
            1,
        );
        assert_ne!(line, bad);
        fs::write(dir.join("BadInitial.lean"), proof.replace(line, &bad)).unwrap();
        let result = Command::new(lake)
            .args(["env", "lean", "../BadInitial.lean"])
            .current_dir(dir.join("pkg"))
            .output()
            .unwrap();
        let n = proof.lines().position(|l| l == line).unwrap() + 1;
        let log = String::from_utf8_lossy(&result.stdout);
        assert!(
            !result.status.success() && log.contains(&format!("BadInitial.lean:{n}:")),
            "{log}"
        );
    }

    // A bad explicit claim stays refuted. The independent proof of
    // reachable bounds must work even without any certified claim.
    let false_law = source.replace("scale == old(scale)", "scale < old(scale)");
    let failed = emit(&dir, &false_law, false, 1);
    assert_eq!(failed["theorems"], json!([]));
    assert_eq!(failed["not_emitted"][0]["verdict"], "violated");
    assert_eq!(receiver(&failed, "Dashboard")["induction"], *induction);
    assert!(fs::read_to_string(dir.join("pkg/Proofs.lean"))
        .unwrap()
        .contains(&theorem));

    // Both an explicit override and an independently callable child
    // reset invalidate the order. Calibration still has a separate proof.
    for (source, initial, writes) in [
        (
            source.replace(
                "let panel = Dashboard { };",
                "let panel = Dashboard { cached: 3 };",
            ),
            2,
            2,
        ),
        (
            source.replace(
                "fn sample",
                "fn reset(n: Int) { self.highest = n; } fn sample",
            ),
            1,
            3,
        ),
    ] {
        let m = emit(&dir, &source, false, 0);
        assert_eq!(m["term_proofs"], json!([0]));
        let state = receiver(&m, "Dashboard");
        assert_eq!(state["initial_vectors"], initial);
        assert_eq!(state["writes"], writes);
        assert!(!state["inferred"].as_array().unwrap().contains(&pair));
        assert_eq!(state["induction"]["status"], "emitted");
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn an_ordinary_replacement_checks_the_child_at_its_own_offset() {
    let dir = scratch("frame-prefix-rotation");
    let source = fs::read_to_string(repo().join("tests/lean/verification/rotation.hl")).unwrap();
    let m = emit(&dir, &source, false, 0);
    let state = receiver(&m, "Display");
    assert_eq!(m["term_proofs"], json!([0, 1, 2]));
    assert!(state["inferred"]
        .as_array()
        .unwrap()
        .contains(&json!("(buffer.live <= slots)")));
    let link = &state["induction"]["prefixes"][0];
    assert_eq!(link["offset"], 2);
    assert_eq!(link["child"], "buffer");
    assert_eq!(link["write_rows"], json!([null, 0, 1, 2]));
    let (code, out, err) = run(&["run", "main.hl"], &dir);
    assert_eq!(code, 0, "{out} {err}");
    if lake().is_some() {
        let (code, out, err) = run(&["verify", "main.hl", "--check-lean", "pkg"], &dir);
        assert_eq!(code, 0, "{out} {err}");
        let (code, out, err) = run(
            &[
                "ingest-lean",
                "--fold-imports",
                "--package",
                "pkg",
                "-o",
                "audit",
            ],
            &dir,
        );
        assert_eq!(code, 0, "{out} {err}");
        let graph: Value =
            serde_json::from_slice(&fs::read(dir.join("audit/coverage.json")).unwrap()).unwrap();
        let roots = graph["roots"].as_array().unwrap();
        for key in ["correspondence", "prefix", "theorem"] {
            assert!(roots.contains(&link[key]), "{key}");
        }
        assert_eq!(graph["package"]["claims"], 3);
        assert_eq!(graph["package"]["linked_claims"], 0);
    }
    // An identity assignment needs no fresh old-value witness in the
    // transition table. The narrow rule must decline the mismatch.
    let unchanged = source.replace("self.last = n;", "self.last = self.last; self.last = n;");
    let skipped = emit(&dir, &unchanged, false, 0);
    assert_eq!(skipped["term_proofs"], m["term_proofs"]);
    let basis = &receiver(&skipped, "Display")["induction"];
    assert_eq!(basis["theorem"], state["induction"]["theorem"]);
    assert!(basis.get("prefixes").is_none());
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_bounded_child_commits_on_the_last_install_only() {
    let dir = scratch("bounded-prefixes");
    for (example, owner, ranges, commits, count, claims) in [
        (
            "catalog",
            "Gauge",
            json!([[4, 10], [10, 16], [16, 22]]),
            vec![(1, 6), (2, 7), (3, 8), (9, 9), (15, 10), (21, 11)],
            22,
            7,
        ),
        (
            "reservations",
            "Desk",
            json!([[3, 9], [9, 15]]),
            vec![(1, 0), (2, 1), (8, 2), (14, 3)],
            15,
            6,
        ),
    ] {
        let source =
            fs::read_to_string(repo().join(format!("tests/lean/verification/{example}.hl")))
                .unwrap();
        let m = emit(&dir, &source, false, 0);
        let link = &receiver(&m, owner)["induction"]["prefixes"][0];
        let mut writes = vec![Value::Null; count];
        for (index, row) in commits {
            writes[index] = json!(row);
        }
        assert_eq!(link["write_rows"], json!(writes));
        assert_eq!(link["list_writes"], ranges);
        if owner == "Desk" {
            check_transfers(
                &m,
                owner,
                &["Desk::submit", "Desk::send", "Desk::reserve"],
                json!(["Fault::Busy", "Fault::Negative"]),
            );
        }
        let target = m["method_projections"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["function"] == link["callee"])
            .unwrap();
        assert_eq!(target["list_writes"], ranges);
        assert_eq!(target["instruction_count"], count);
        let proof = fs::read_to_string(dir.join("pkg/Proofs.lean")).unwrap();
        assert!(proof.contains("HaleIR.Batches frame_reachable_"));
        assert!(proof.contains("HaleIR.PrivateChange "));
        assert!(proof.contains(".complete, List.take_length] at result"));
        assert_eq!(m["term_proofs"].as_array().unwrap().len(), claims);
    }
    fs::remove_dir_all(dir).unwrap();
}

fn audit_frame(dir: &Path, output: &str) -> (i32, String, String) {
    run(
        &[
            "ingest-lean",
            "--fold-imports",
            "--package",
            "pkg",
            "-o",
            output,
        ],
        dir,
    )
}

fn reject_frame(dir: &Path, edited: &Value, output: &str) {
    fs::write(
        dir.join("pkg/MANIFEST.json"),
        serde_json::to_vec(edited).unwrap(),
    )
    .unwrap();
    let (code, out, err) = audit_frame(dir, output);
    assert_ne!(code, 0, "{out} {err}");
    assert!(
        err.contains("commit boundaries do not match the imported frame"),
        "{err}"
    );
    assert!(!dir.join(output).join("coverage.json").exists());
}

#[test]
fn nested_thresholds_preserve_the_reply_claim_even_when_repetition_fails() {
    let dir = scratch("nested-thresholds");
    let source =
        fs::read_to_string(repo().join("tests/lean/verification/fallback_reading.hl")).unwrap();
    // A first call clips 12 to 7. Moving the backup guard to 7 changes
    // the second post-state to 4. Both replies and the claim are unchanged.
    let changed = source
        .replace("self.reading == 0", "self.reading == 7")
        .replace("gauge.meter.reading == 7", "gauge.meter.reading == 4")
        .replace("one stored value", "changed on retry");
    for (text, repeats) in [(&source, true), (&changed, false)] {
        let m = emit(&dir, text, true, 0);
        assert_eq!(m["term_proofs"], json!([0]));
        let rows = m["inferred_repetition"].as_array().unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0]["method"], "Meter::calibrate");
        assert_eq!(rows[1]["method"], "Gauge::sample");
        let caller = m["method_projections"]
            .as_array()
            .unwrap()
            .iter()
            .find(|p| p["method"] == "Gauge::sample")
            .unwrap();
        if repeats {
            assert_eq!(rows[0]["status"], "proved");
            assert_eq!(rows[1]["status"], "proved");
            assert_eq!(rows[1]["storage"]["history"]["status"], "conditional");
            assert!(caller["retry"].is_object());
        } else {
            assert_eq!(rows[0]["status"], "refuted");
            assert_eq!(rows[1]["status"], "unresolved");
            assert_eq!(caller["direct_repetition"]["status"], "refuted");
            assert!(caller["retry"].is_null());
        }
        let (code, out, err) = run(&["run", "main.hl"], &dir);
        assert_eq!(code, 0, "{out} {err}");
        if lake().is_some() {
            let (code, out, err) = run(
                &["verify", "main.hl", "--lean-derive", "--check-lean", "pkg"],
                &dir,
            );
            assert_eq!(code, 0, "{out} {err}");
        }
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_premature_commit_or_wrong_list_slot_fails_the_frame_proof() {
    let dir = scratch("bounded-install");
    let source = fs::read_to_string(repo().join("tests/lean/verification/list_commit.hl")).unwrap();
    assert!(!source.contains("invariant("));
    let m = emit(&dir, &source, true, 0);
    check_transfers(
        &m,
        "Monitor",
        &["Monitor::record", "Monitor::forward", "Monitor::measure"],
        Value::Null,
    );
    // The repeat guard reads the first call's push and truncate
    // decisions. Check the leaf, its parent, the seam and the caller.
    let retries = m["inferred_repetition"].as_array().unwrap();
    assert_eq!(retries.len(), 4);
    assert_eq!(retries[0]["method"], "Recorder::replace");
    assert_eq!(retries[3]["method"], "Monitor::measure");
    for row in retries {
        assert_eq!(row["status"], "proved", "{row}");
        assert_eq!(row["storage"]["history"]["status"], "conditional");
    }
    let state = receiver(&m, "Monitor");
    let link = &state["induction"]["prefixes"][0];
    assert_eq!(link["list_writes"], json!([[1, 5], [5, 7], [7, 11]]));
    assert_eq!(
        link["write_rows"],
        json!([null, null, null, null, 0, null, 1, null, null, null, 2, 3])
    );
    assert!(state["inferred"]
        .as_array()
        .unwrap()
        .contains(&json!("(log.values.count() <= limit)")));
    let (code, out, err) = run(&["run", "main.hl"], &dir);
    assert_eq!(code, 0, "{out} {err}");
    if let Some(lake) = lake() {
        let (code, out, err) = run(
            &["verify", "main.hl", "--lean-derive", "--check-lean", "pkg"],
            &dir,
        );
        assert_eq!(code, 0, "{out} {err}");
        let pkg = dir.join("pkg");
        let (code, out, err) = audit_frame(&dir, "real");
        assert_eq!(code, 0, "{out} {err}");
        // Both lengths are legal at capacity one. Preserve all source
        // digests, the total instruction count and the transition order.
        let file = pkg.join("MANIFEST.json");
        let original = fs::read(&file).unwrap();
        let mut edited = m.clone();
        let target = edited["method_projections"]
            .as_array_mut()
            .unwrap()
            .iter_mut()
            .find(|t| t["function"] == link["callee"])
            .unwrap();
        target["list_writes"] = json!([[1, 3], [3, 7], [7, 11]]);
        let state = edited["saturation"]["states"]
            .as_array_mut()
            .unwrap()
            .iter_mut()
            .find(|s| s["locus"] == "Monitor")
            .unwrap();
        let prefix = &mut state["induction"]["prefixes"][0];
        prefix["list_writes"] = json!([[1, 3], [3, 7], [7, 11]]);
        prefix["write_rows"][2] = json!(0);
        prefix["write_rows"][4] = Value::Null;
        reject_frame(&dir, &edited, "premature");

        // Deleting both inventories cannot turn an imported Batches
        // witness into Covers, even at the original commit positions.
        for (output, mut stripped) in [("disguised", edited), ("unlisted", m.clone())] {
            let target = stripped["method_projections"]
                .as_array_mut()
                .unwrap()
                .iter_mut()
                .find(|t| t["function"] == link["callee"])
                .unwrap()
                .as_object_mut()
                .unwrap();
            target.remove("lists").unwrap();
            target.remove("list_writes").unwrap();
            let monitor = stripped["saturation"]["states"]
                .as_array_mut()
                .unwrap()
                .iter_mut()
                .find(|s| s["locus"] == "Monitor")
                .unwrap();
            monitor["induction"]["prefixes"][0]
                .as_object_mut()
                .unwrap()
                .remove("list_writes")
                .unwrap();
            reject_frame(&dir, &stripped, output);
        }
        fs::write(file, original).unwrap();
        let proof = fs::read_to_string(pkg.join("Proofs.lean")).unwrap();
        let start = proof
            .find(&format!("def frame_steps_{} ", link["function"]))
            .unwrap();
        let end = proof
            .find(&format!("theorem {} ", link["prefix"].as_str().unwrap()))
            .unwrap();
        let actual = proof[start..end]
            .replace("frame_steps_", "test_steps_")
            .replace("frame_checked_", "test_checked_");
        // Keep the machine, the complete endpoint and the total number of
        // instructions. Move the first commit one put earlier, or move the
        // observed list one slot past its actual count.
        let premature = actual.replacen("(4, fun t =>", "(3, fun t =>", 1).replacen(
            "(2, fun t =>",
            "(3, fun t =>",
            1,
        );
        let shifted = actual.replacen("[(0, 1)]", "[(1, 1)]", 1);
        // Keep every actual instruction, batch and commit position,
        // but try to authorize the push with the rule for a set.
        let wrong_rule = actual.replacen("none, some 0, some 1", "none, some 1, some 0", 1);
        for (name, change) in [
            ("Premature", premature),
            ("Shifted", shifted),
            ("WrongRule", wrong_rule),
        ] {
            assert_ne!(change, actual);
            let file = format!("{name}.lean");
            let failed_line = change
                .lines()
                .position(|line| line.starts_with("  refine "))
                .unwrap()
                + 2;
            fs::write(pkg.join(&file), format!("import Proofs\n{change}")).unwrap();
            let result = Command::new(&lake)
                .args(["env", "lean", &file])
                .current_dir(&pkg)
                .output()
                .unwrap();
            let log = String::from_utf8_lossy(&result.stdout);
            let first = log.lines().find(|l| l.contains("error:")).unwrap_or("");
            assert!(
                !result.status.success()
                    && !log.contains("timeout")
                    && first.contains(&format!("{file}:{failed_line}:")),
                "{name}: {first}"
            );
        }
    }
    // A second call invalidates the wrapper, regardless of whether its
    // reply is read. Both independent method claims remain available.
    let multiple = source.replace("let shifted = n + 4;", "let shifted = self.forward(n);");
    let unsupported = emit(&dir, &multiple, false, 1);
    assert_eq!(unsupported["term_proofs"], json!([0, 1]));
    assert!(unsupported["method_projections"]
        .as_array()
        .unwrap()
        .iter()
        .all(|row| row["method"] != "Monitor::measure"));
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn stale_order_or_child_slice_fails_even_when_the_endpoint_proof_survives() {
    let dir = scratch("frame-prefix-lease");
    let source = fs::read_to_string(repo().join("tests/lean/verification/lease.hl")).unwrap();
    let m = emit(&dir, &source, true, 0);
    check_transfers(
        &m,
        "Kiosk",
        &["Kiosk::open", "Kiosk::forward", "Kiosk::submit"],
        json!(["Failure::Full", "Failure::Missing"]),
    );
    let link = &receiver(&m, "Kiosk")["induction"]["prefixes"][0];
    assert_eq!(link["offset"], 1);
    assert_eq!(link["write_rows"], json!([null, 5, 6, 7]));
    let pkg = dir.join("pkg");
    let proof = fs::read_to_string(pkg.join("Proofs.lean")).unwrap();
    let proof_line = |name: &str| {
        let start = format!("theorem {} ", link[name].as_str().unwrap());
        proof.lines().position(|l| l.starts_with(&start)).unwrap() + 1
    };
    let at = proof_line("correspondence");
    let end = proof_line("prefix");
    // Swap two independent stores. Final state, reply and guard are
    // unchanged, so the existing whole-method proof should still check.
    let writes = format!("def writes_{} : List", link["callee"]);
    let index = proof.rfind(&writes).unwrap();
    let mut lines = proof[index..].split_inclusive('\n').collect::<Vec<_>>();
    assert!(lines[2].contains("⟨⟨0,") && lines[3].contains("⟨⟨1,"));
    lines.swap(2, 3);
    let reordered = format!("{}{}", &proof[..index], lines.concat());
    let wrong_slot = proof.replacen(
        "then (s.1, t ⟨0, by decide⟩, t ⟨1, by decide⟩,",
        "then (t ⟨0, by decide⟩, s.2.1, t ⟨1, by decide⟩,",
        1,
    );
    assert_ne!(proof, wrong_slot);
    if let Some(lake) = lake() {
        let (code, out, err) = run(
            &["verify", "main.hl", "--lean-derive", "--check-lean", "pkg"],
            &dir,
        );
        assert_eq!(code, 0, "{out} {err}");
        let (code, out, err) = audit_frame(&dir, "scalar");
        assert_eq!(code, 0, "{out} {err}");
        let mut early = m.clone();
        let kiosk = early["saturation"]["states"]
            .as_array_mut()
            .unwrap()
            .iter_mut()
            .find(|s| s["locus"] == "Kiosk")
            .unwrap();
        kiosk["induction"]["prefixes"][0]["write_rows"] = json!([5, null, 6, 7]);
        let file = pkg.join("MANIFEST.json");
        let original = fs::read(&file).unwrap();
        reject_frame(&dir, &early, "local");
        // Keep the legal commit mask and substitute a different in-range,
        // consecutive run from the same table. No Lean file has changed.
        let mut shifted = m.clone();
        let kiosk = shifted["saturation"]["states"]
            .as_array_mut()
            .unwrap()
            .iter_mut()
            .find(|s| s["locus"] == "Kiosk")
            .unwrap();
        kiosk["induction"]["prefixes"][0]["write_rows"] = json!([null, 0, 1, 2]);
        reject_frame(&dir, &shifted, "different-rows");
        fs::write(file, original).unwrap();
        reject_forged_transfers(
            &lake,
            &pkg,
            &proof,
            &receiver(&m, "Kiosk")["induction"]["transfers"][2],
        );
        for (name, body) in [("OutOfOrder", reordered), ("WrongChild", wrong_slot)] {
            fs::write(dir.join(format!("{name}.lean")), body).unwrap();
            let result = Command::new(&lake)
                .args(["env", "lean", &format!("../{name}.lean")])
                .current_dir(&pkg)
                .output()
                .unwrap();
            let log = String::from_utf8_lossy(&result.stdout);
            let first = log.lines().find(|l| l.contains("error:")).unwrap_or("");
            assert!(
                !result.status.success()
                    && (at..end).any(|n| first.contains(&format!("{name}.lean:{n}:"))),
                "{name}: {first}"
            );
        }
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_method_only_service_keeps_inference_when_a_different_receiver_is_unsupported() {
    let dir = scratch("inferred-service");
    let lease = fs::read_to_string(repo().join("tests/lean/verification/lease.hl")).unwrap();
    let source = lease
        .lines()
        .filter(|s| !s.contains("group leases =") && !s.contains("within_limit:"))
        .collect::<Vec<_>>()
        .join("\n");
    assert!(!source.contains("invariant("));
    let m = emit(&dir, &source, false, 0);
    let kiosk = receiver(&m, "Kiosk");
    assert_eq!(kiosk["induction"]["status"], "emitted");
    assert!(kiosk["inferred"]
        .as_array()
        .unwrap()
        .contains(&json!("(store.present <= capacity)")));
    assert_eq!(m["term_proofs"], json!([0, 1, 2, 3, 4]));
    // An unmodeled writer on the same receiver must prevent any whole-
    // state result. Method postconditions remain available separately.
    let looping = source.replace(
        "    fn open",
        "    fn rebase(n: Int) { for i in 0..n { self.bias = i; } }\n    fn open",
    );
    let blocked = emit(&dir, &looping, false, 0);
    assert_eq!(blocked["term_proofs"], m["term_proofs"]);
    assert!(!blocked["saturation"]["states"]
        .as_array()
        .unwrap()
        .iter()
        .any(|s| s["locus"] == "Kiosk"));
    assert!(!fs::read_to_string(dir.join("pkg/Proofs.lean"))
        .unwrap()
        .contains("theorem inferred_state_"));
    let other =
        fs::read_to_string(repo().join("tests/lean/regressions/partial_receiver.hl")).unwrap();
    let partial = source
        .replace("group changes", &format!("{other}\ngroup changes"))
        .replace(
            "    answer:",
            "    label_safe: require invariant(all partial, id >= 0);\n    answer:",
        );
    let m = emit(&dir, &partial, false, 1);
    assert_eq!(m["term_proofs"], json!([1, 2, 3, 4, 5]));
    assert_eq!(m["not_emitted"][0]["name"], "label_safe");
    assert_eq!(m["not_emitted"][0]["verdict"], "uncertified");
    let accepted = receiver(&m, "Kiosk");
    assert_eq!(accepted["induction"]["status"], "emitted");
    assert_eq!(accepted["inferred"], kiosk["inferred"]);
    assert!(!m["saturation"]["states"]
        .as_array()
        .unwrap()
        .iter()
        .any(|s| s["locus"] == "Partial"));
    fs::remove_dir_all(dir).unwrap();
}
