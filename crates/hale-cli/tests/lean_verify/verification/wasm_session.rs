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

fn runtime_keys(tag: &str) -> PathBuf {
    let dir = scratch(tag);
    fs::copy(
        repo().join("tests/lean/regressions/wasm-runtime-keys.hl"),
        dir.join("main.hl"),
    )
    .unwrap();
    dir
}

#[test]
fn wasm_runtime_keys_use_the_whole_word_and_a_private_ledger() {
    if !available() {
        return;
    }
    let dir = runtime_keys("wasm-runtime-keys");
    build(&dir);
    let (code, out, err) = prove(&dir);
    assert_eq!(code, 0, "{out} {err}");
    let main = fs::read_to_string(dir.join("pkg/Main.lean")).unwrap();
    for (n, name, predicate, statement) in [
        (0, "routed", "no_silent_loss(topic Requests)", "HaleCore.Claim.holds _root_.model (.noSilentLoss _root_.HaleTopics.Requests)"),
        (1, "replies", "no_silent_loss(topic Replies)", "HaleCore.Claim.holds _root_.model (.noSilentLoss _root_.HaleTopics.Replies)"),
        (2, "once", "exactly_once(topic Requests, topic Replies, id, session)", "HaleHistory.Keyed.Checked _root_.HaleSessionRules.Requests.Replies.id.session"),
    ] {
        assert!(main.contains(&format!(
            "{name}: require {predicate};\n```\n-/\ntheorem HaleClaims.Demo.{name} : {statement} := @_root_.c_{n}"
        )), "{main}");
    }
    check_public_type(&dir, "Demo.once", 2, &["HaleHistory.Keyed.Checked", "HaleSessionRules.Requests.Replies.id.session"]);
    assert_eq!(main.matches("theorem HaleLinked.").count(), 1);
    assert!(main.contains("theorem HaleLinked.Demo.once.c_2_bytes : type_of% @_root_.c_2_bytes := @_root_.c_2_bytes"));
    let a = &manifest(&dir)["artifact"];
    assert_eq!(a["profile"], "hale-session-v1");
    assert_eq!(a["coverage"]["whole_program"], false);
    assert_eq!(
        a["coverage"]["model_only_ordinals"],
        serde_json::json!([0, 1])
    );
    assert_eq!(a["entries"][0]["execution"], "c_2_submit");
    assert_eq!(a["entries"][0]["dispatch"], "c_2_queue");
    assert_eq!(a["entries"][1]["execution"], "c_2_runs");
    assert_eq!(a["entries"][1]["invocation"], "c_2_possible");
    assert_eq!(a["entries"][1]["runtime"]["theorem"], "c_2_paired");
    assert_eq!(a["entries"][1]["ledger"]["slot"], "sent");
    assert_eq!(a["bindings"][0]["theorem"], "c_2_bytes");
    let reject = edits(&dir);
    // Change just the routed request key, keeping the payload word.
    reject(&[0x6a, 0x20, 1, 0x42, 0, 0x10], 1, &[0x42, 0]);
    // Query a single global key instead of loading the incoming ID.
    reject(
        &[0x20, 1, 0x29, 3, 0, 0x37, 3, 0, 2, 0x40, 0x20, 0],
        0,
        &[0x42, 0, 1, 1, 1],
    );
    // Publish a different ID, keeping its key and payload consistent.
    reject(
        &[0x20, 1, 0x29, 3, 0, 0x22, 5, 0x37, 3, 8],
        0,
        &[0x42, 1, 1, 1, 1],
    );
    // Pass the receiver in place of the queue copy as the insertion key.
    reject(&[0x41, 0xe0, 0, 0x6a, 0x20, 1, 0x20, 1, 0x10], 5, &[0]);
}

#[test]
fn wasm_runtime_keys_interleave_distinct_equal_and_negative_ids() {
    if !available()
        || std::process::Command::new("node")
            .arg("--version")
            .output()
            .is_err()
    {
        return;
    }
    let dir = runtime_keys("wasm-runtime-key-order");
    let path = dir.join("main.hl");
    let src = fs::read_to_string(&path).unwrap();
    for (a, b) in [(83i64, -7i64), (83, 83), (0, 1 << 32), (-1, 4294967295)] {
        fs::write(
            &path,
            src.replace("let a = 83;", &format!("let a = {a};"))
                .replace("let b = -7;", &format!("let b = {b};")),
        )
        .unwrap();
        build(&dir);
        let result = std::process::Command::new("node")
            .arg("app.mjs")
            .current_dir(&dir)
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        let expected = if a == b {
            format!("{a}\n")
        } else {
            format!("{a}\n{b}\n")
        };
        assert_eq!(String::from_utf8(result.stdout).unwrap(), expected);
    }
}

#[test]
fn wasm_runtime_keys_require_the_senders_declared_identity() {
    if !available() {
        return;
    }
    let dir = fixture("identity_wasm.hl", "wasm-nominal-sender");
    build(&dir);
    let (code, out, err) = prove(&dir);
    assert_eq!(code, 0, "{out} {err}");
    let a = &manifest(&dir)["artifact"];
    assert_eq!(a["entries"][0]["identity"], "RequestId");
    assert_eq!(a["entries"][1]["ledger"]["identity"], "RequestId");
    assert_eq!(a["bindings"][0]["theorem"], "c_2_identity");
    let proof = fs::read_to_string(dir.join("pkg/Artifact.lean")).unwrap();
    assert!(proof.contains("∀ k : Identity \"RequestId\""));

    // Reuse exactly the same bytes. A conversion inside a sender with
    // an Int parameter does not supply a RequestId at its boundary.
    let path = dir.join("main.hl");
    let original = fs::read_to_string(&path).unwrap();
    let changed = original
        .replace("send(id: RequestId)", "send(id: Int)")
        .replace("Message { id: id }", "Message { id: RequestId(id) }")
        .replace("send(self.one)", "send(Int(self.one))")
        .replace("send(self.two)", "send(Int(self.two))");
    fs::write(path, changed).unwrap();
    let (code, out, err) = prove(&dir);
    assert_eq!(code, 0, "{out} {err}");
    let a = &manifest(&dir)["artifact"];
    assert_eq!(a["bindings"], serde_json::json!([]));
    assert_eq!(
        a["coverage"]["model_only_ordinals"],
        serde_json::json!([0, 1, 2])
    );
    assert_eq!(a["entries"].as_array().unwrap().len(), 1);
    assert_eq!(a["entries"][0]["runtime"]["execution"], "c_2_receives");
    let proof = fs::read_to_string(dir.join("pkg/Artifact.lean")).unwrap();
    assert!(!proof.contains("theorem c_2_identity"));
}

fn edits(dir: &Path) -> impl Fn(&[u8], usize, &[u8]) + '_ {
    let wasm = dir.join("app.wasm");
    let original = fs::read(&wasm).unwrap();
    move |before, offset, after| {
        let mut bytes = original.clone();
        let mut positions = original
            .windows(before.len())
            .enumerate()
            .filter_map(|(i, w)| (w == before).then_some(i));
        let pos = positions.next().unwrap() + offset;
        assert!(positions.next().is_none());
        bytes[pos..pos + after.len()].copy_from_slice(after);
        fs::write(&wasm, bytes).unwrap();
        if let Ok(status) = std::process::Command::new("node")
            .args([
                "-e",
                "new WebAssembly.Module(require('fs').readFileSync('app.wasm'))",
            ])
            .current_dir(dir)
            .status()
        {
            assert!(status.success());
        }
        let (code, out, err) = prove(dir);
        assert_ne!(code, 0, "{out} {err}");
        assert!(
            format!("{out}{err}").contains("Artifact.lean"),
            "{out} {err}"
        );
    }
}

fn warehouse(name: &str, tag: &str, offset: usize, first: &str, expected: &str) -> PathBuf {
    let dir = fixture(name, tag);
    // The Wasm JS host does not supply env::arg. Only the run hook
    // changes. The delivered record remains universally quantified.
    let path = dir.join("main.hl");
    let source = fs::read_to_string(&path)
        .unwrap()
        .replace("std::str::parse_int(std::env::arg(1)) or raise", first)
        .replace("std::str::parse_int(std::env::arg(2)) or raise", "-18");
    fs::write(&path, source).unwrap();
    build(&dir);
    if let Ok(run) = std::process::Command::new("node")
        .arg("app.mjs")
        .current_dir(&dir)
        .output()
    {
        assert!(
            run.status.success(),
            "{}",
            String::from_utf8_lossy(&run.stderr)
        );
        assert_eq!(String::from_utf8(run.stdout).unwrap(), expected);
    }
    let (code, out, err) = prove(&dir);
    assert_eq!(code, 0, "{out} {err}");
    let a = &manifest(&dir)["artifact"];
    // A delivered record has evidence even with four independent
    // publications in the run hook. No sender or transport is bound.
    assert_eq!(a["bindings"], serde_json::json!([]));
    assert_eq!(
        a["coverage"]["model_only_ordinals"],
        serde_json::json!([0, 1, 2])
    );
    assert_eq!(a["entries"].as_array().unwrap().len(), 1);
    let worker = &a["entries"][0];
    assert_eq!(worker["execution"], "c_0_runs");
    assert_eq!(worker["invocation"], "c_0_accepts");
    assert_eq!(worker["runtime"]["execution"], "c_0_receives");
    assert_eq!(worker["ledger"]["key_offset"], offset);
    assert_eq!(worker["ledger"]["value_bytes"], offset + 8);
    assert_eq!(worker["ledger"]["storage"], "hashmap");
    assert_eq!(worker["reply_bytes"], 16);
    assert_eq!(worker["reply_offset"], 0);
    dir
}

#[test]
fn wasm_map_reads_the_index_on_the_copied_row() {
    if !available() {
        return;
    }
    let dir = warehouse("stamps.hl", "wasm-map-int", 8, "47", "47\n0\n");
    assert!(manifest(&dir)["artifact"]["entries"][0]["ledger"]["identity"].is_null());
}

#[test]
fn wasm_map_keeps_same_typed_fields_distinct() {
    if !available() {
        return;
    }
    let dir = warehouse("identity_session.hl", "wasm-map-id", 16, "7", "7\n-18\n");
    assert_eq!(
        manifest(&dir)["artifact"]["entries"][0]["ledger"]["identity"],
        "RequestId"
    );
    let reject = edits(&dir);
    // Load the alternate RequestId. The type, width and alignment match.
    reject(&[0x20, 1, 0x29, 3, 16, 0x22, 5, 0x37, 3, 0], 4, &[0]);
    // Preserve the request ID, reply key and insertion. Publish the
    // alternate word in the destination slot instead of the lane.
    reject(&[0x20, 1, 0x29, 3, 8, 0x37, 3, 16, 0x23], 4, &[0]);
    // Keep the guard and publication, pass the alternate key to set.
    reject(
        &[0x20, 2, 0x41, 40, 0x6a, 0x20, 2, 0x41, 24, 0x6a, 0x10],
        3,
        &[24],
    );
    // Clobber the adjacent word, leaving the first slot uninitialized.
    reject(&[0x20, 1, 0x29, 3, 0, 0x37, 3, 24, 0x20, 2], 7, &[32]);
}

#[test]
fn wasm_map_can_pass_the_original_message_and_its_interior_key() {
    if !available() {
        return;
    }
    let dir = fixture("identity_session.hl", "wasm-map-original");
    let path = dir.join("main.hl");
    let mut source = fs::read_to_string(&path)
        .unwrap()
        .replace("std::str::parse_int(std::env::arg(1)) or raise", "41")
        .replace("std::str::parse_int(std::env::arg(2)) or raise", "43");
    let begin = source.find("self.fulfilled.set(").unwrap();
    let end = source[begin..].find(");").unwrap() + begin + 2;
    source.replace_range(begin..end, "self.fulfilled.set(item);");
    fs::write(&path, source).unwrap();
    build(&dir);
    let (code, out, err) = prove(&dir);
    assert_eq!(code, 0, "{out} {err}");
    let a = &manifest(&dir)["artifact"];
    assert_eq!(a["entries"][0]["runtime"]["execution"], "c_0_receives");
    assert_eq!(a["entries"][0]["ledger"]["key_offset"], 16);
    assert_eq!(a["bindings"], serde_json::json!([]));
    // The call still passes an aligned field of the same record.
    edits(&dir)(&[0x20, 1, 0x41, 16, 0x6a, 0x20, 1, 0x10], 3, &[0]);
}

#[test]
fn wasm_set_can_copy_its_key_and_pair_a_wider_reply() {
    if !available() {
        return;
    }
    let dir = runtime_keys("wasm-set-copy");
    let path = dir.join("main.hl");
    let source = fs::read_to_string(&path)
        .unwrap()
        .replace(
            "self.sent.insert(msg);",
            "self.sent.insert(Message { id: msg.id });",
        )
        .replace(
            "topic Replies {\n    payload: Message;",
            "type Ack { receipt: Int; id: Int; }\n\ntopic Replies {\n    payload: Ack;",
        )
        .replace(
            "Replies <- Message { id: msg.id };",
            "Replies <- Ack { receipt: 19, id: msg.id };",
        )
        .replace("complete(msg: Message)", "complete(msg: Ack)");
    fs::write(&path, source).unwrap();
    build(&dir);
    let (code, out, err) = prove(&dir);
    assert_eq!(code, 0, "{out} {err}");
    let a = &manifest(&dir)["artifact"];
    let worker = &a["entries"][1];
    assert_eq!(worker["reply_offset"], 8);
    assert_eq!(worker["ledger"]["storage"], "set");
    assert_eq!(worker["runtime"]["theorem"], "c_2_paired");
    assert_eq!(a["bindings"][0]["theorem"], "c_2_bytes");
}

#[test]
fn wasm_sender_checks_the_complete_request_by_argument_position() {
    if !available() {
        return;
    }
    let dir = scratch("wasm-warehouse");
    let path = dir.join("main.hl");
    let src = fs::read_to_string(repo().join("tests/lean/regressions/wasm-warehouse.hl")).unwrap();
    fs::write(&path, &src).unwrap();
    build(&dir);
    if let Ok(run) = std::process::Command::new("node")
        .arg("app.mjs")
        .current_dir(&dir)
        .output()
    {
        assert!(
            run.status.success(),
            "{}",
            String::from_utf8_lossy(&run.stderr)
        );
        assert_eq!(String::from_utf8(run.stdout).unwrap(), "7\n-18\n");
    }
    let (code, out, err) = prove(&dir);
    assert_eq!(code, 0, "{out} {err}");
    let a = &manifest(&dir)["artifact"];
    let sender = &a["entries"][0];
    assert_eq!(sender["key_local"], 3);
    assert_eq!(sender["arity"], 3);
    assert_eq!(
        sender["words"],
        serde_json::json!([{"local":2},{"local":1},{"local":3}])
    );
    assert_eq!(sender["execution"], "c_0_submit");
    assert_eq!(sender["invocation"], "c_0_arguments");
    let worker = &a["entries"][1];
    assert_eq!(worker["ledger"]["key_offset"], 16);
    assert_eq!(worker["ledger"]["value_bytes"], 24);
    assert_eq!(worker["runtime"]["theorem"], "c_0_paired");
    assert_eq!(a["bindings"][0]["theorem"], "c_0_identity");
    assert_eq!(
        a["coverage"]["model_only_ordinals"],
        serde_json::json!([1, 2])
    );

    check_examples(&dir, "wasm-keyed");

    // Keep the linked module unchanged. Swap two RequestId arguments
    // only in the source method, without changing its signature.
    let changed = src.replace(
        "alternate: backup, lane: route, serial: ticket",
        "alternate: ticket, lane: route, serial: backup",
    );
    assert_ne!(src, changed);
    fs::write(&path, changed).unwrap();
    let (code, out, err) = prove(&dir);
    assert_ne!(code, 0, "{out} {err}");
    assert!(
        format!("{out}{err}").contains("Artifact.lean"),
        "{out} {err}"
    );

    // An unprojected method leaves the delivered worker step available.
    let unsupported = src.replace(
        "Orders <- Order { alternate: backup",
        "let saved = backup; Orders <- Order { alternate: saved",
    );
    fs::write(&path, unsupported).unwrap();
    let (code, out, err) = prove(&dir);
    assert_eq!(code, 0, "{out} {err}");
    let a = &manifest(&dir)["artifact"];
    assert_eq!(a["entries"].as_array().unwrap().len(), 1);
    assert_eq!(a["entries"][0]["runtime"]["execution"], "c_0_receives");
    assert_eq!(a["bindings"], serde_json::json!([]));
    fs::write(path, src).unwrap();

    // The queue still receives the correct routing key and the reply
    // does not use alternate. Swap only its store to the other RequestId.
    let reject = edits(&dir);
    reject(&[0x20, 4, 0x20, 2, 0x37, 3, 8, 0x23], 3, &[3]);
    // Leave every payload word intact but route by the other RequestId.
    reject(&[0x6a, 0x20, 3, 0x42, 0, 0x10], 2, &[2]);
}

#[test]
fn wasm_sender_permits_a_different_key_position_and_a_literal() {
    if !available() {
        return;
    }
    // Reorder both the signature and initializers. The key is now
    // argument one and field three. The last word has no argument.
    let dir = scratch("wasm-literal-argument");
    let path = dir.join("main.hl");
    let src = fs::read_to_string(repo().join("tests/lean/regressions/wasm-warehouse.hl"))
        .unwrap()
        .replace(
            "lane: Lane; serial: RequestId;",
            "lane: Lane; serial: RequestId; region: Int;",
        )
        .replace(
            "lane: item.lane, serial: ticket",
            "lane: item.lane, serial: ticket, region: item.region",
        )
        .replace(
            "alternate: backup, lane: route, serial: ticket",
            "serial: ticket, region: 7, lane: route, alternate: backup",
        )
        .replace(
            "route: Lane, backup: RequestId, ticket: RequestId",
            "ticket: RequestId, backup: RequestId, route: Lane",
        )
        .replace("Lane(2), backup, serial", "serial, backup, Lane(2)")
        .replace("Lane(3), backup, second", "second, backup, Lane(3)")
        .replace("Lane(9), backup, serial", "serial, backup, Lane(9)");
    fs::write(&path, &src).unwrap();
    build(&dir);
    let (code, out, err) = prove(&dir);
    assert_eq!(code, 0, "{out} {err}");
    let a = &manifest(&dir)["artifact"];
    assert_eq!(a["entries"][0]["key_local"], 1);
    assert_eq!(
        a["entries"][0]["words"],
        serde_json::json!([{"local":2},{"local":3},{"local":1},{"int":7}])
    );
    assert_eq!(a["entries"][1]["ledger"]["key_offset"], 16);
    assert_eq!(a["entries"][1]["ledger"]["value_bytes"], 32);
    assert_eq!(a["bindings"][0]["theorem"], "c_0_identity");

    // The worker does not reply with the region. Its publication
    // must still be checked against the original linked store.
    fs::write(path, src.replace("region: 7", "region: 8")).unwrap();
    let (code, out, err) = prove(&dir);
    assert_ne!(code, 0, "{out} {err}");
    assert!(
        format!("{out}{err}").contains("Artifact.lean"),
        "{out} {err}"
    );
}
