//! The keyed-handler monitor over real linked Wasm wrappers and
//! type-preserving edits. Sender and worker are separate obligations.
use super::*;

fn available() -> bool {
    lake().is_some()
        && std::process::Command::new("wasm-ld")
            .arg("--version")
            .output()
            .is_ok()
}

fn build(dir: &std::path::Path) {
    let (code, out, err) = run(
        &["build", "main.hl", "--target", "wasm32", "-o", "app.wasm"],
        dir,
    );
    assert_eq!(code, 0, "{out} {err}");
}

fn prove(dir: &std::path::Path) -> (i32, String, String) {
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
            "app.wasm",
            "--check-lean",
            "pkg",
        ],
        dir,
    )
}

// A halt proof must use this worker's linked execution. A successful
// return proof in the same package cannot stand in for it.
fn check_worker_abort(dir: &Path) {
    let (code, out, err) = run(
        &[
            "ingest-lean",
            "--fold-imports",
            "--package",
            "pkg",
            "--artifact",
            "app.wasm",
            "-o",
            "audit",
        ],
        dir,
    );
    assert_eq!(code, 0, "{out} {err}");
    let roots = fs::read_to_string(dir.join("audit/roots.txt")).unwrap();
    for root in ["c_0_runs", "c_0_serves", "c_0_abort"] {
        assert!(roots.lines().any(|name| name == root), "{root}");
    }
    let graph = fs::read_to_string(dir.join("audit/declarations.jsonl")).unwrap();
    let halt = graph
        .lines()
        .map(|row| serde_json::from_str::<serde_json::Value>(row).unwrap())
        .find(|row| row["name"] == "c_0_abort")
        .unwrap();
    for (kind, name) in [
        ("type_uses", "HaleTrace.Stops"),
        ("proof_uses", "c_0_runs"),
        ("proof_uses", "HaleTrace.run_aborts"),
    ] {
        assert!(
            halt[kind].as_array().unwrap().iter().any(|d| d == name),
            "{name}"
        );
    }
}

fn handler(source: &str, tag: &str, changed: bool) {
    if !available() {
        return;
    }
    let dir = fixture(source, tag);
    let path = dir.join("main.hl");
    let key = if changed { 29 } else { 7 };
    let subject = if changed {
        "invoices.finished"
    } else {
        "replies"
    };
    let request = if changed {
        "invoice.created"
    } else {
        "requests"
    };
    if changed {
        let original = fs::read_to_string(&path).unwrap();
        fs::write(
            &path,
            original
                .replace("Worker", "Clerk")
                .replace("Gateway", "Counter")
                .replace("retry", "submit")
                .replace("requests", request)
                .replace("7", "29")
                .replace("replies", subject),
        )
        .unwrap();
    }
    build(&dir);
    let verify = || prove(&dir);
    let (code, out, err) = verify();
    assert_eq!(code, 0, "{out} {err}");
    let a = &manifest(&dir)["artifact"];
    assert_eq!(a["profile"], "hale-session-v1");
    assert_eq!(a["coverage"]["model_only_ordinals"], serde_json::json!([]));
    assert_eq!(a["coverage"]["whole_program"], false);
    let entry = &a["entries"][0];
    assert_eq!(entry["abi"], "keyed-handler");
    assert_eq!(entry["runtime"]["abort"], "c_0_abort");
    if source == "retry.hl" {
        check_worker_abort(&dir);
    }
    assert_eq!(entry["subject"], subject);
    assert_eq!(entry["key"], key);
    assert_eq!(entry["runtime"]["execution"], "c_0_runs");
    assert_eq!(entry["runtime"]["theorem"], "c_0_serves");
    let proof = fs::read_to_string(dir.join("pkg/Artifact.lean")).unwrap();
    let senders: Vec<_> = a["entries"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|e| e["abi"] == "keyed-sender")
        .collect();
    if source == "retry.hl" {
        assert_eq!(senders.len(), 1);
        let sender = senders[0];
        assert_eq!(
            sender["symbol"],
            if changed {
                "Counter.submit"
            } else {
                "Gateway.retry"
            }
        );
        assert_eq!(sender["subject"], request);
        assert_eq!(sender["key"], key);
        let name = format!("c_0_s{}", sender["function"].as_u64().unwrap());
        assert_eq!(sender["execution"], format!("{name}_paired"));
        assert_eq!(sender["runtime"]["theorem"], format!("{name}_submit"));
        assert_eq!(sender["runtime"]["execution"], format!("{name}_runs"));
        assert_eq!(sender["runtime"]["abort"], format!("{name}_stop"));
        assert!(proof.contains(&format!("theorem {name}_submit ")));
    } else {
        assert!(senders.is_empty());
    }
    if changed {
        return;
    }
    let module = dir.join("app.wasm");
    let original = fs::read(&module).unwrap();
    let refuse_edit = |needle: &[u8], index: usize, edit: &[u8]| {
        let mut bytes = original.clone();
        let at = bytes
            .windows(needle.len())
            .position(|bs| bs == needle)
            .unwrap();
        bytes[at + index..at + index + edit.len()].copy_from_slice(edit);
        fs::write(&module, bytes).unwrap();
        let (code, out, err) = verify();
        assert_ne!(code, 0, "{out} {err}");
        assert!(
            format!("{out}{err}").contains("Artifact.lean"),
            "{out} {err}"
        );
    };
    let refused = |needle: &[u8], index: usize, byte: u8| refuse_edit(needle, index, &[byte]);
    if source == "retry.hl" {
        // The sender branches on the dispatch result directly. Change
        // the key alone, then use one padding byte of the call index
        // for i32.eqz. Both edits leave the worker and queue intact.
        let calls: Vec<_> = original
            .windows(12)
            .filter(|b| {
                b[..5] == [0x42, 7, 0x42, 0, 0x10] && b[6..] == [0x80, 0x80, 0x80, 0, 0x0d, 0]
            })
            .collect();
        assert_eq!(calls.len(), 1);
        refused(calls[0], 1, 8);
        refuse_edit(calls[0], 8, &[0, 0x45]);
        // Only the request route changes. The independent worker
        // still uses the original reply subject.
        refused(b"requests\0", 0, b'x');
        // Change only the queue reload before the drain. Keep the
        // dispatch result, payload and the drain function unchanged.
        let slots: Vec<_> = original
            .windows(13)
            .filter(|b| {
                b[..5] == [0x6a, 0x28, 2, 0, 0x10] && b[6..] == [0x80, 0x80, 0x80, 0, 0x20, 0, 0x10]
            })
            .collect();
        assert_eq!(slots.len(), 1);
        refused(slots[0], 3, 4);
        return;
    }
    // Clear the marker, publish another payload, or make a failed
    // publication skip panic. The functions and argument types still fit.
    refused(&[0x41, 1, 0x3a, 0, 4], 1, 0);
    refused(&[0x42, 7, 0x37, 3, 8], 1, 8);
    refused(&[0x45, 0x0d, 1, 0x20, 0, 0x41, 1, 0x3a], 2, 0);
    refused(b"replies\0", 0, b'x');
}

#[test]
fn wasm_handler_checks_the_guard_subject_dispatch_and_commit() {
    handler("session.hl", "wasm-session", false);
}

#[test]
fn wasm_retry_checks_the_sender_and_worker_separately() {
    handler("retry.hl", "wasm-retry", false);
}

#[test]
fn wasm_retries_resolve_another_sender_worker_key_and_route() {
    handler("retry.hl", "wasm-new-sender", true);
}

#[test]
fn wasm_handler_resolves_another_owner_key_and_subject() {
    handler("session.hl", "wasm-different-route", true);
}

#[test]
fn wasm_wider_reply_keeps_the_independent_word_proof() {
    if !available() {
        return;
    }
    let dir = fixture("session.hl", "wasm-wide-reply");
    let path = dir.join("main.hl");
    let src = fs::read_to_string(&path)
        .unwrap()
        .replace("id: Int = 0;", "id: Int = 0; extra: Int = 11;")
        .replace("main locus Demo", "fn twice(x: Int) -> Int { return x + x; }\ngroup doubles = { twice };\nmain locus Demo")
        .replace("claims {", "claims {\n        doubled: require ensures(all doubles, result == x * 2);");
    fs::write(&path, src).unwrap();
    build(&dir);
    let (code, out, err) = prove(&dir);
    assert_eq!(code, 0, "{out} {err}");
    let a = &manifest(&dir)["artifact"];
    assert_eq!(a["profile"], "hale-int64-v3");
    assert_eq!(a["bindings"][0]["ordinal"], 0);
    assert_eq!(a["coverage"]["model_only_ordinals"], serde_json::json!([1]));
}

#[test]
fn wasm_conditional_request_leaves_the_worker_bound() {
    if !available() {
        return;
    }
    let dir = fixture("retry.hl", "wasm-conditional-request");
    let path = dir.join("main.hl");
    let original = fs::read_to_string(&path).unwrap();
    let send = "Requests <- Message { id: 7 } or raise;";
    fs::write(
        &path,
        original.replace(send, &format!("if true {{ {send} }}")),
    )
    .unwrap();
    build(&dir);
    let (code, out, err) = prove(&dir);
    assert_eq!(code, 0, "{out} {err}");
    let a = &manifest(&dir)["artifact"];
    assert_eq!(a["entries"].as_array().unwrap().len(), 1);
    assert_eq!(a["entries"][0]["abi"], "keyed-handler");
    assert_eq!(a["coverage"]["model_only_ordinals"], serde_json::json!([]));
}
