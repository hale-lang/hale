use super::{emit, lake, receiver, repo, run, scratch};
use serde_json::{json, Value};
use std::{fs, path::Path, process::Command};

fn sample() -> String {
    fs::read_to_string(repo().join("tests/lean/verification/parcel_slots.hl")).unwrap()
}

fn hops(m: &Value) -> &[Value] {
    receiver(m, "Pickup")["induction"]["transfers"]
        .as_array()
        .unwrap()
}

#[test]
fn independent_receivers_keep_the_retry_receipt_and_all_calls() {
    let dir = scratch("routed-delivery");
    let source = sample();
    assert!(!source.contains("@idempotent") && !source.contains("invariant("));
    let m = emit(&dir, &source, true, 0);
    assert_eq!(m["term_proofs"], json!([0, 1]));
    let links = hops(&m);
    assert_eq!(links.len(), 3);
    let leaf = &links[0]["callee"];
    for hop in links {
        let id = &hop["function"];
        let retry = &hop["retry"];
        assert_eq!(
            hop["rejections"],
            json!(["Denied::AlreadyHeld", "Denied::NoSpace"])
        );
        assert_eq!(retry["projection"], format!("frame_projection_{id}"));
        assert_eq!(retry["theorem"], format!("frame_retry_{id}"));
        assert_eq!(retry["lost_retry"], format!("lost_retry_{id}"));
        assert_eq!(retry["source"], "composition");
        let session = &retry["session"];
        assert_eq!(session["status"], "conditional");
        assert_eq!(session["operation"], *leaf);
        assert_eq!(session["provider"], format!("reports_{id}"));
        assert_eq!(session["agreement"], format!("retry_view_{id}"));
        assert_eq!(session["theorem"], format!("frame_session_{id}"));
    }
    let (status, out, err) = run(&["run", "main.hl"], &dir);
    assert_eq!(status, 0, "{out} {err}");
    if let Some(lake) = lake() {
        let (status, out, err) = run(
            &["verify", "main.hl", "--lean-derive", "--check-lean", "pkg"],
            &dir,
        );
        assert_eq!(status, 0, "{out} {err}");
        let (status, out, err) = run(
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
        assert_eq!(status, 0, "{out} {err}");
        let graph: Value =
            serde_json::from_slice(&fs::read(dir.join("graph/coverage.json")).unwrap()).unwrap();
        let roots = graph["roots"].as_array().unwrap();
        for hop in links {
            assert!(roots.contains(&hop["retry"]["theorem"]));
            assert!(roots.contains(&hop["retry"]["session"]["theorem"]));
        }
        assert_eq!(graph["package"]["linked_claims"], 0);
        mutations(&lake, &dir.join("pkg"), &links[2]["function"]);
    }
    for (changed, assertion) in [
        (
            source.replace("let right = Pickup { };", "let right = left;"),
            "second pickup",
        ),
        (
            source.replace(
                "let retry = left.receive(parcel);",
                "let retry = left.receive(Parcel { tag: 5 });",
            ),
            "held pickup",
        ),
    ] {
        assert_ne!(changed, source);
        fs::write(dir.join("main.hl"), changed).unwrap();
        let (status, out, err) = run(&["run", "main.hl"], &dir);
        assert_ne!(status, 0);
        assert!(format!("{out}{err}").contains(assertion), "{out} {err}");
    }
    fs::remove_dir_all(dir).unwrap();
}

fn mutations(lake: &Path, pkg: &Path, id: &Value) {
    let source = fs::read_to_string(pkg.join("Proofs.lean")).unwrap();
    let start = source
        .find(&format!(
            "open HaleCore.Retry.Partition in\ntheorem frame_session_{id} "
        ))
        .unwrap();
    let body = source[start..].split_once(" routing\n").unwrap().0;
    let original = format!("{body} routing");
    let mut file = String::from("import Proofs\nopen HaleCore\n");
    let mut spans = Vec::new();
    for (name, bad) in [
        // Keep the source action and routing contract fixed. Observe the
        // wrong cell, replace executed effects by refusal effects, or
        // change the public ticket without changing its post-state.
        (
            "Alias",
            original
                .replace("[DecidableEq Key]", "[DecidableEq Key] (fixed : Key)")
                .replace("(read t k)", "(read t fixed)"),
        ),
        (
            "Events",
            original.replace(
                &format!("events_{id} events ∘"),
                &format!("events_{id} stopped ∘"),
            ),
        ),
        (
            "Changed",
            original.replace("=> some r.1)", "=> some (r.1 + 1))"),
        ),
    ] {
        assert_ne!(bad, original);
        let line = file.lines().count() + 2;
        file.push_str(&format!("namespace {name}\n{bad}\nend {name}\n"));
        spans.push((name, line..file.lines().count()));
    }
    // Observe the entry state while replaying the labels actually
    // attached to the post-state of this exact execution.
    let vars = source
        .lines()
        .find(|l| l.starts_with("variable {K S I R "))
        .unwrap();
    let begin = source.find("def stamp (read :").unwrap();
    let code = source[begin..]
        .split_once("/-- An actual invocation")
        .unwrap()
        .0;
    let stale = code.replacen("entry.2 = read t", "entry.2 = read s", 1);
    assert_ne!(stale, code);
    let line = file.lines().count() + 3;
    file.push_str(&format!("namespace HaleCore.Retry.Partition.Stale\n{vars}\n{stale}\nend HaleCore.Retry.Partition.Stale\n"));
    spans.push(("StaleLabel", line..file.lines().count()));
    fs::write(pkg.join("Altered.lean"), file).unwrap();
    let result = Command::new(lake)
        .args(["env", "lean", "Altered.lean"])
        .current_dir(pkg)
        .output()
        .unwrap();
    let log = String::from_utf8_lossy(&result.stdout);
    assert!(
        !result.status.success() && !log.contains("timeout"),
        "{log}"
    );
    for (name, mut range) in spans {
        assert!(
            range.any(|line| log
                .lines()
                .any(|msg| msg.starts_with(&format!("Altered.lean:{line}:"))
                    && msg.contains("error")
                    && msg.to_lowercase().contains("mismatch"))),
            "{name}: {log}"
        );
    }
}

#[test]
fn repeated_restricted_input_can_survive_a_failed_leaf_law() {
    let dir = scratch("routed-unstable");
    // A non-idempotent operation, followed by a caller that supplies
    // only its fixed point. Retain the original false receipt claim.
    let change = sample()
        .replace("if self.held != 0 { fail Denied::AlreadyHeld; }", "")
        .replace("if label < 1", "if label < 0")
        .replace("self.label = label;", "self.label = self.label + label;");
    let restricted = change.replace("self.bin.claim(ticket)", "self.bin.claim(ticket - ticket)");
    for (program, usable) in [(&change, false), (&restricted, true)] {
        let m = emit(&dir, program, false, 1);
        assert_eq!(m["term_proofs"], json!([0]));
        assert_eq!(m["not_emitted"][0]["verdict"], "violated");
        assert_eq!(hops(&m).len(), 3);
        for link in hops(&m) {
            if usable {
                assert_eq!(link["retry"]["source"], "direct");
                assert!(link["retry"].get("session").is_none());
            } else {
                assert!(link.get("retry").is_none());
            }
        }
    }
    fs::remove_dir_all(dir).unwrap();
}
