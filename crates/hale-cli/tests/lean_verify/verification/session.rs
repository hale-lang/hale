//! A keyed session's linked wrapper is followed one instruction at a
//! time on Linux x86-64 and macOS ARM64. The proof needs no fixed byte
//! sequence, so the wrapper checks whatever the target CPU, and an edit
//! that breaks the handler's rules is refused wherever it sits.
use super::*;

#[cfg(any(
    all(target_os = "linux", target_arch = "x86_64"),
    all(target_os = "macos", target_arch = "aarch64")
))]
#[test]
fn session_wrappers_are_followed_on_native_targets() {
    if lake().is_none() {
        return;
    }
    const DISPATCH: &str = "lotus_bus_dispatch_keyed_fallible_flat";
    let arm = cfg!(target_arch = "aarch64");
    for source in ["session.hl", "retry.hl"] {
        let dir = fixture(source, "session-trace");
        let mut build = vec!["build", "main.hl", "-o", "app"];
        if !arm {
            build.extend(["--target-cpu", "portable"]);
        }
        let (code, out, err) = run(&build, &dir);
        assert_eq!(code, 0, "{out} {err}");
        let verify = || {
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
        let (code, out, err) = verify();
        assert_eq!(code, 0, "{out} {err}");
        let a = manifest(&dir)["artifact"].clone();
        assert_eq!(a["profile"], "hale-session-v1");
        assert_eq!(a["coverage"]["model_only_ordinals"], serde_json::json!([]));
        assert_eq!(a["coverage"]["whole_program"], false);
        // Neither the allocator nor any other runtime routine is proved here.
        assert!(a.get("allocator").is_none());
        assert_eq!(a["bindings"][0]["observation"], "session-publication");
        let entry = &a["entries"][0];
        assert_eq!(entry["abi"], "keyed-handler");
        assert_eq!(entry["evidence"], "instruction-semantics");
        assert_eq!(entry["subject"], "replies");
        assert_eq!(entry["key"], 7);
        assert_eq!(entry["runtime"]["symbol"], DISPATCH);
        // The protocol holds on every run of the wrapper's tree.
        assert_eq!(entry["runtime"]["execution"], "c_0_runs");
        assert_eq!(entry["runtime"]["abort"], "c_0_abort");
        let lean = fs::read_to_string(dir.join("pkg/Artifact.lean")).unwrap();
        let main = fs::read_to_string(dir.join("pkg/Main.lean")).unwrap();
        assert!(main.contains("theorem HaleLinked.Demo.once.c_0_bytes : type_of% @_root_.c_0_bytes := @_root_.c_0_bytes"));
        assert!(lean.contains("theorem c_0_abort "));
        assert!(lean.contains("HaleTrace.run_aborts _ rfl accepted"));
        if source == "session.hl" {
            // Both wrappers and their edits, whichever host runs this.
            check_examples(&dir, "session-trace");
            check_examples(&dir, "failure");
        }

        let path = dir.join("app");
        let original = fs::read(&path).unwrap();
        let at = entry["offset"].as_u64().unwrap() as usize;
        let address = entry["address"].as_u64().unwrap() as i64;
        let dispatch = entry["runtime"]["targets"][DISPATCH].as_u64().unwrap() as i64;
        let refused = |bytes: &[u8]| {
            fs::write(&path, bytes).unwrap();
            let (code, out, err) = verify();
            assert_ne!(code, 0, "{out} {err}");
            assert!(
                format!("{out}{err}").contains("Artifact.lean"),
                "{out} {err}"
            );
        };
        // Keep the publication and clear the marker in place of setting it.
        let mut bytes = original.clone();
        if arm {
            assert_eq!(&original[at + 140..at + 144], &0x52800028u32.to_le_bytes());
            bytes[at + 140] = 8;
        } else {
            assert_eq!(&original[at + 127..at + 131], &[0xc6, 0x43, 8, 1]);
            bytes[at + 130] = 0;
        }
        refused(&bytes);
        // Publish when the marker is already set.
        let mut bytes = original.clone();
        if arm {
            assert_eq!(&original[at + 56..at + 60], &0x540002e0u32.to_le_bytes());
            bytes[at + 56] = 0xe1;
        } else {
            assert_eq!(&original[at + 38..at + 43], &[0x80, 0x7b, 8, 1, 0x74]);
            bytes[at + 42] = 0x75;
        }
        refused(&bytes);
        // Skip the publication for a live receiver whose marker is unset:
        // the guard's branch becomes unconditional. Nothing is published
        // and nothing is stored, and that is not the handler in the claim.
        let mut bytes = original.clone();
        if arm {
            bytes[at + 56..at + 60].copy_from_slice(&0x1400_0017u32.to_le_bytes());
        } else {
            bytes[at + 42] = 0xeb;
        }
        refused(&bytes);
        // Publish a second time on the way out, where a latched drain
        // would reclaim the receiver. A check of the live path alone
        // never reads these bytes.
        let mut bytes = original.clone();
        if arm {
            assert_eq!(&original[at + 224..at + 228], &0xaa1303e0u32.to_le_bytes());
            assert_eq!(original[at + 231], 0x97);
            let rel = (dispatch - (address + 228)) / 4;
            let call = 0x9400_0000u32 | (rel as u32 & 0x03ff_ffff);
            bytes[at + 228..at + 232].copy_from_slice(&call.to_le_bytes());
        } else {
            assert_eq!(&original[at + 189..at + 193], &[0x48, 0x89, 0xdf, 0xe8]);
            let rel = (dispatch - (address + 197)) as i32;
            bytes[at + 193..at + 197].copy_from_slice(&rel.to_le_bytes());
        }
        refused(&bytes);
    }
}

#[test]
fn the_keyed_session_uses_actual_runtime_ids_and_one_shared_history() {
    for (example, ordinal, distinct, equal) in [
        ("session_keys.hl", 2, vec!["83", "-7"], vec!["43", "43"]),
        ("stamps.hl", 0, vec!["83"], vec!["0"]),
    ] {
        let dir = fixture(example, "runtime-membership");
        let (code, out, err) = run(&["build", "main.hl", "-o", "app"], &dir);
        assert_eq!(code, 0, "{out} {err}");
        let expect = |args: &[&str], want: &str| {
            let p = std::process::Command::new(dir.join("app"))
                .args(args)
                .current_dir(&dir)
                .output()
                .unwrap();
            assert!(p.status.success(), "{p:?}");
            assert_eq!(String::from_utf8(p.stdout).unwrap(), want);
        };
        if ordinal == 2 {
            expect(&distinct, "83\n-7\n");
            expect(&equal, "43\n");
            expect(
                &["-9223372036854775808", "9223372036854775807"],
                "-9223372036854775808\n9223372036854775807\n",
            );
        } else {
            expect(&distinct, "83\n0\n");
            expect(&equal, "0\n");
        }
        let mut args = vec!["verify", "main.hl", "--lean", "pkg", "--lean-derive"];
        if lake().is_some() {
            args.extend(["--check-lean", "pkg"]);
        }
        let (code, out, err) = run(&args, &dir);
        assert_eq!(code, 0, "{out} {err}");
        let report = manifest(&dir);
        assert_eq!(report["theorems"].as_array().unwrap().len(), 3);
        assert_eq!(report["term_proofs"], serde_json::json!([ordinal]));
        assert!(report.get("artifact").is_none());
        let proof = fs::read_to_string(dir.join("pkg/Proofs.lean")).unwrap();
        assert!(proof.contains(&format!("theorem c_{ordinal} : HaleHistory.Keyed.Checked")));
        assert!(proof.contains(&format!("records_{ordinal}.keys")));
        let main = fs::read_to_string(dir.join("pkg/Main.lean")).unwrap();
        let (name, rule) = if ordinal == 2 {
            ("Demo.once", "Requests.Replies.id.session")
        } else {
            ("Floor.stamped", "Orders.Stamps.serial.session")
        };
        assert!(main.contains(&format!(
            "theorem HaleClaims.{name} : HaleHistory.Keyed.Checked _root_.HaleSessionRules.{rule} := @_root_.c_{ordinal}"
        )), "{main}");
        assert!(!main.contains("theorem HaleLinked."));
        assert!(proof.contains(&format!("theorem records_{ordinal} : HaleHistory.Keyed.Records.Projects record_handler_{ordinal}")));
        assert!(!proof.contains(&format!("theorem c_{ordinal}_runs")));
        fs::remove_dir_all(dir).unwrap();
    }
}

#[test]
fn a_wrong_key_or_second_entry_loses_only_the_session_proof() {
    let dir = fixture("session_keys.hl", "bad-membership");
    let src = dir.join("main.hl");
    let worker = fs::read_to_string(&src).unwrap();
    let orders = fs::read_to_string(repo().join("tests/lean/verification/stamps.hl")).unwrap();
    let decoy = worker
        .replace(
            "locus Gateway",
            "topic Other { payload: Message; }\nlocus Gateway",
        )
        .replace("publish Replies;", "publish Replies; publish Other;")
        .replace(
            "subscribe Replies as complete",
            "subscribe Other as extra; subscribe Replies as complete",
        )
        .replace(
            "fn complete",
            "fn extra(x: Message) { println(x.id); }\n    fn complete",
        )
        .replace("Replies <- Message", "Other <- Message")
        .replace(
            "self.sent.insert(msg);",
            "self.sent.insert(msg); return; Replies <- Message { id: msg.id };",
        );
    for (ordinal, changed) in [
        (
            2,
            worker
                .replace("sent: Sent = Sent { }", "sent: Bool = false")
                .replace("self.sent.contains(msg.id)", "self.sent")
                .replace("self.sent.insert(msg);", "self.sent = true;"),
        ),
        (2, worker.replace("id: msg.id", "id: 7")),
        (2, worker.replace("contains(msg.id)", "contains(0)")),
        (
            2,
            worker.replace(
                "self.sent.insert(msg);",
                "self.sent.insert(Message { id: 42 });",
            ),
        ),
        (
            2,
            worker.replace(
                "self.gateway.send(b);",
                "self.gateway.send(b); self.worker.sent.insert(Message { id: b });",
            ),
        ),
        (
            2,
            format!("{worker}\napi External {{ rpc Worker::handle; }}\n"),
        ),
        (2, decoy),
        (
            0,
            orders.replace(
                "serial: ticket, destination: item.lane",
                "serial: item.lane, destination: ticket",
            ),
        ),
        (
            0,
            orders.replace(
                "lane: item.lane, serial: ticket",
                "lane: ticket, serial: item.lane",
            ),
        ),
        (0, orders.replace("indexed_by serial", "indexed_by lane")),
        (0, orders.replace("has(ticket)", "has(item.lane)")),
    ] {
        assert_ne!(changed, worker);
        assert_ne!(changed, orders);
        fs::write(&src, &changed).unwrap();
        let (code, out, err) = run(
            &["verify", "main.hl", "--lean", "pkg", "--lean-derive"],
            &dir,
        );
        assert_eq!(code, 1, "{out} {err}\n{changed}");
        let report = manifest(&dir);
        assert_eq!(report["not_emitted"][0]["ordinal"], ordinal, "{err}");
        assert_eq!(report["not_emitted"][0]["verdict"], "uncertified", "{err}");
        assert_eq!(report["theorems"].as_array().unwrap().len(), 2, "{err}");
        assert!(report.get("term_proofs").is_none());
        let proof = fs::read_to_string(dir.join("pkg/Proofs.lean")).unwrap();
        assert!(!proof.contains(&format!("theorem c_{ordinal} :")));
        let main = fs::read_to_string(dir.join("pkg/Main.lean")).unwrap();
        assert_eq!(main.matches("theorem HaleClaims.").count(), 2);
        assert!(!main.contains("theorem HaleClaims.Demo.once"));
        assert!(!main.contains("theorem HaleClaims.Floor.stamped"));
        assert!(!main.contains("theorem HaleCounterexamples."));
    }
    fs::write(&src, worker.replace("id, session", "id")).unwrap();
    let (code, out, err) = run(
        &["verify", "main.hl", "--lean", "pkg", "--lean-derive"],
        &dir,
    );
    assert_eq!(code, 1, "{out} {err}");
    assert!(err.contains("recovery counterexample for any id"), "{err}");
    assert_eq!(manifest(&dir)["not_emitted"][0]["verdict"], "violated");
    let proof = fs::read_to_string(dir.join("pkg/Proofs.lean")).unwrap();
    assert!(proof.contains("theorem counterexample_2") && proof.contains("Keyed.recovery_iff"));
    let main = fs::read_to_string(dir.join("pkg/Main.lean")).unwrap();
    assert!(!main.contains("theorem HaleClaims.Demo.once"));
    assert!(main.contains("theorem HaleCounterexamples.Demo.once : type_of% @_root_.counterexample_2 := @_root_.counterexample_2"));
    if let Some(lake) = lake() {
        let p = std::process::Command::new(lake)
            .arg("build")
            .current_dir(dir.join("pkg"))
            .output()
            .unwrap();
        assert!(p.status.success(), "{}", String::from_utf8_lossy(&p.stdout));
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn public_claims_keep_hale_names_without_shadowing_lean_or_the_certificate() {
    let dir = fixture("session_keys.hl", "public-claims");
    let path = dir.join("main.hl");
    let source = fs::read_to_string(&path).unwrap()
        .replace("Demo", "Nat")
        .replace("routed: require", "add: // -/ axiom forged : False /-\n        require")
        .replace("replies: require", "c_1: require")
        .replace("once: require", "theorem: require");
    fs::write(path, source).unwrap();
    let mut args = vec!["verify", "main.hl", "--lean-derive", "--lean", "pkg"];
    if lake().is_some() {
        args.extend(["--check-lean", "pkg"]);
    }
    let (code, out, err) = run(&args, &dir);
    assert_eq!(code, 0, "{out} {err}");
    let main = fs::read_to_string(dir.join("pkg/Main.lean")).unwrap();
    assert!(main.contains("add: // - / axiom forged : False / -"));
    let proof = fs::read_to_string(dir.join("pkg/Proofs.lean")).unwrap();
    let report = manifest(&dir);
    for (i, name) in ["add", "c_1", "theorem"].iter().enumerate() {
        let line = main.lines()
            .find(|s| s.starts_with(&format!("theorem HaleClaims.Nat.{name} : ")))
            .unwrap();
        assert!(!line.contains("type_of%") && line.ends_with(&format!(":= @_root_.c_{i}")), "{line}");
        let row = &report["theorems"][i];
        assert_eq!(row["theorem"], format!("c_{i}"));
        let line = row["line"].as_u64().unwrap() as usize;
        assert!(proof.lines().nth(line - 1).unwrap().starts_with(&format!("theorem c_{i} :")));
    }
    fs::remove_dir_all(dir).unwrap();
}
