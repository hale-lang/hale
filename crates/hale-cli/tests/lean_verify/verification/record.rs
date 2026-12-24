//! A locus whose signed state sits in records is read with the
//! instruction readers of the session proof, on Linux x86-64 and macOS
//! ARM64. Each linked method's program is held to the projected
//! transition, and an edit of a linked method is refused.
use super::*;

#[cfg(any(
    all(target_os = "linux", target_arch = "x86_64"),
    all(target_os = "macos", target_arch = "aarch64")
))]
#[test]
fn a_fallible_child_is_not_lifted_as_an_ordinary_record_update() {
    let dir = fixture("lease.hl", "fallible-child");
    let mut build = vec!["build", "main.hl", "-o", "app"];
    build.extend_from_slice(tuning(true));
    let (code, out, err) = run(&build, &dir);
    assert_eq!(code, 0, "{out} {err}");

    // The invariant over Kiosk selects the dotted fields of its Vault.
    // All six source claims survive even without a linked calling convention.
    let mut source = vec!["verify", "main.hl", "--lean", "pkg", "--lean-derive"];
    if lake().is_some() {
        source.extend(["--check-lean", "pkg"]);
    }
    let (code, out, err) = run(&source, &dir);
    assert_eq!(code, 0, "{out} {err}");
    let m = manifest(&dir);
    assert_eq!(m["term_proofs"], serde_json::json!([0, 1, 2, 3, 4, 5]));
    assert_eq!(m["theorems"][5]["name"], "within_limit");
    assert!(m.get("artifact").is_none());

    // Vault.reserve has a hidden result pointer. Refuse the lift before
    // producing a candidate theorem, even without running the kernel.
    let (code, out, err) = run(
        &[
            "verify",
            "main.hl",
            "--lean",
            "linked",
            "--lean-derive",
            "--lean-artifact",
            "app",
        ],
        &dir,
    );
    assert_ne!(code, 0, "{out} {err}");
    assert!(
        err.contains("composed updates require a linked storage proof"),
        "{out} {err}"
    );
    assert!(!dir.join("linked/Artifact.lean").exists());
    fs::remove_dir_all(&dir).unwrap();
}

#[cfg(any(
    all(target_os = "linux", target_arch = "x86_64"),
    all(target_os = "macos", target_arch = "aarch64")
))]
#[test]
fn record_state_methods_are_followed_on_native_targets() {
    if lake().is_none() {
        return;
    }
    let arm = cfg!(target_arch = "aarch64");
    let dir = fixture("record.hl", "record-trace");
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
    assert_eq!(a["profile"], "hale-receiver-v1");
    assert_eq!(a["coverage"]["model_only_ordinals"], serde_json::json!([]));
    // The methods are proved. Their callers are not.
    assert_eq!(a["coverage"]["whole_program"], false);
    let bindings = a["bindings"].as_array().unwrap();
    assert_eq!(bindings.len(), 4, "{a}");
    for (ordinal, b) in bindings.iter().enumerate() {
        assert_eq!(b["observation"], "method-run");
        assert_eq!(b["theorem"], format!("c_{ordinal}_l1_bytes"));
    }
    let entries = a["entries"].as_array().unwrap();
    assert_eq!(entries.len(), 2, "{a}");
    let entry = &entries[0];
    assert_eq!(entry["abi"], "hale-record-receiver");
    assert_eq!(entry["evidence"], "instruction-semantics");
    assert_eq!(entry["symbol"], "Window.record");
    assert_eq!(entry["arity"], 1);
    assert_eq!(
        entry["fields"],
        serde_json::json!(["active.high", "active.last", "backup.high", "backup.last"])
    );
    // The receiver's pointer to each record, and the word in the record.
    assert_eq!(
        entry["cells"],
        serde_json::json!([[8, 0], [8, 8], [16, 0], [16, 8]])
    );
    // The transition is the source's. The obligation names it, the
    // representation and the method, and no instruction.
    assert_eq!(entry["transition"], "transition_l1_m0");
    assert_eq!(entry["registers"], serde_json::json!([if arm { 1 } else { 6 }]));
    assert_eq!(entry["update"], "update_l1_m0");
    assert_eq!(entry["execution"], "commit_l1_m0");
    assert_eq!(entry["ownership"], "owned_l1_m0");
    assert_eq!(entries[1]["ownership"], "owned_l1_m1");
    assert!(entry["requires"].as_str().unwrap().contains("share no byte"));
    assert_eq!(entries[1]["symbol"], "Window.reset");
    assert_eq!(entries[1]["execution"], "commit_l1_m1");
    let artifact = fs::read_to_string(dir.join("pkg/Artifact.lean")).unwrap();
    assert!(
        artifact.contains(
            "theorem commit_l1_m0 :\n    HaleTrace.Realizes"
        ),
        "{artifact}"
    );
    assert!(artifact.contains("theorem owned_l1_m0 :\n    HaleTrace.Owned"));
    assert!(artifact.contains("HaleTrace.Realizes.owned commit_l1_m1 (by decide)"));
    // Both targets' methods and their edits, whichever host runs this.
    check_examples(&dir, "record-trace");
    check_examples(&dir, "ownership");

    let path = dir.join("app");
    let original = fs::read(&path).unwrap();
    let at = entry["offset"].as_u64().unwrap() as usize;
    let refused = |bytes: &[u8]| {
        fs::write(&path, bytes).unwrap();
        let (code, out, err) = verify();
        assert_ne!(code, 0, "{out} {err}");
        assert!(
            format!("{out}{err}").contains("Artifact.lean"),
            "{out} {err}"
        );
    };
    // Keep the smaller value: the branch after the compare is reversed.
    let mut bytes = original.clone();
    if arm {
        assert_eq!(&original[at + 48..at + 52], &0xeb16013fu32.to_le_bytes());
        assert_eq!(&original[at + 52..at + 56], &0x5400008au32.to_le_bytes());
        bytes[at + 52] = 0x8b;
    } else {
        assert_eq!(&original[at + 40..at + 45], &[0x4c, 0x39, 0xe1, 0x7d, 0x0a]);
        bytes[at + 43] = 0x7c;
    }
    refused(&bytes);
    // Write the other record: `backup` in place of `active`.
    let mut bytes = original.clone();
    if arm {
        assert_eq!(&original[at + 40..at + 44], &0xf94006a8u32.to_le_bytes());
        assert_eq!(&original[at + 60..at + 64], &0xf94006a8u32.to_le_bytes());
        bytes[at + 41] = 0x0a;
        bytes[at + 61] = 0x0a;
    } else {
        assert_eq!(&original[at + 33..at + 37], &[0x49, 0x8b, 0x47, 8]);
        assert_eq!(&original[at + 48..at + 52], &[0x49, 0x8b, 0x47, 8]);
        bytes[at + 36] = 16;
        bytes[at + 51] = 16;
    }
    refused(&bytes);
    // Store half of the word.
    let mut bytes = original.clone();
    if arm {
        assert_eq!(&original[at + 56..at + 60], &0xf9000116u32.to_le_bytes());
        bytes[at + 59] = 0xb9;
    } else {
        assert_eq!(&original[at + 45..at + 48], &[0x4c, 0x89, 0x20]);
        bytes[at + 45] = 0x44;
    }
    refused(&bytes);
    fs::remove_dir_all(dir).unwrap();
}

/// Methods that compute: a register added to a word in place, a word
/// counted up in place, and the larger of two values chosen without a
/// branch.
#[cfg(any(
    all(target_os = "linux", target_arch = "x86_64"),
    all(target_os = "macos", target_arch = "aarch64")
))]
#[test]
fn record_methods_that_compute_are_followed_on_native_targets() {
    if lake().is_none() {
        return;
    }
    let arm = cfg!(target_arch = "aarch64");
    let dir = fixture("tally.hl", "record-arithmetic");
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
    assert_eq!(a["coverage"]["model_only_ordinals"], serde_json::json!([]));
    assert_eq!(a["bindings"].as_array().unwrap().len(), 2, "{a}");
    let entries = a["entries"].as_array().unwrap();
    let symbols = entries
        .iter()
        .map(|e| e["symbol"].as_str().unwrap())
        .collect::<Vec<_>>();
    assert_eq!(
        symbols,
        [
            "Meter.add",
            "Meter.raise",
            "Meter.undo",
            "Meter.clear",
            "Meter.back",
            "Meter.twice",
            "Meter.cap"
        ]
    );
    for entry in entries {
        assert_eq!(entry["abi"], "hale-record-receiver");
        assert_eq!(
            entry["cells"],
            serde_json::json!([[8, 0], [8, 8], [8, 16]])
        );
    }
    let path = dir.join("app");
    let original = fs::read(&path).unwrap();
    let refused = |bytes: &[u8]| {
        fs::write(&path, bytes).unwrap();
        let (code, out, err) = verify();
        assert_ne!(code, 0, "{out} {err}");
        assert!(
            format!("{out}{err}").contains("Artifact.lean"),
            "{out} {err}"
        );
    };
    // Count down where the source counts up.
    let at = entries[0]["offset"].as_u64().unwrap() as usize;
    let mut bytes = original.clone();
    if arm {
        assert_eq!(&original[at + 64..at + 68], &0x91000529u32.to_le_bytes());
        bytes[at + 67] = 0xd1;
    } else {
        assert_eq!(&original[at + 45..at + 48], &[0x48, 0xff, 0x00]);
        bytes[at + 47] = 0x08;
    }
    refused(&bytes);
    // Keep the smaller of the two where the source keeps the larger.
    let at = entries[1]["offset"].as_u64().unwrap() as usize;
    let mut bytes = original.clone();
    if arm {
        assert_eq!(&original[at + 52..at + 56], &0x9a93c129u32.to_le_bytes());
        bytes[at + 53] = 0xb1;
    } else {
        assert_eq!(&original[at + 44..at + 48], &[0x48, 0x0f, 0x4f, 0xd9]);
        bytes[at + 46] = 0x4c;
    }
    refused(&bytes);
    fs::remove_dir_all(dir).unwrap();
}

/// State in the receiver's own words beside a record it owns. One
/// method counts in the receiver, compares a record word with a
/// receiver word and writes both kinds.
#[cfg(any(
    all(target_os = "linux", target_arch = "x86_64"),
    all(target_os = "macos", target_arch = "aarch64")
))]
#[test]
fn state_in_the_receiver_and_in_a_record_is_followed_on_native_targets() {
    if lake().is_none() {
        return;
    }
    let arm = cfg!(target_arch = "aarch64");
    let dir = fixture("gauge.hl", "record-mixed");
    let mut build = vec!["build", "main.hl", "-o", "app"];
    if !arm {
        build.extend(["--target-cpu", "portable"]);
    }
    let (code, out, err) = run(&build, &dir);
    assert_eq!(code, 0, "{out} {err}");
    let (code, out, err) = run(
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
    );
    assert_eq!(code, 0, "{out} {err}");
    let a = manifest(&dir)["artifact"].clone();
    assert_eq!(a["coverage"]["model_only_ordinals"], serde_json::json!([]));
    assert_eq!(a["bindings"].as_array().unwrap().len(), 3, "{a}");
    let entries = a["entries"].as_array().unwrap();
    let symbols = entries
        .iter()
        .map(|e| e["symbol"].as_str().unwrap())
        .collect::<Vec<_>>();
    assert_eq!(symbols, ["Gauge.note", "Gauge.cap", "Gauge.reset"]);
    let entry = &entries[0];
    assert_eq!(entry["abi"], "hale-record-receiver");
    assert_eq!(
        entry["fields"],
        serde_json::json!(["count", "row.high", "row.last", "limit"])
    );
    // A word of the receiver is one offset. A record's word is the
    // pointer's offset and the word's.
    let cells = entry["cells"].as_array().unwrap();
    assert_eq!(cells.len(), 4, "{entry}");
    assert_eq!(cells[0].as_array().unwrap().len(), 1, "{entry}");
    assert_eq!(cells[1].as_array().unwrap().len(), 2, "{entry}");
    assert_eq!(cells[1][0], cells[2][0], "{entry}");
    assert_eq!(cells[3].as_array().unwrap().len(), 1, "{entry}");
    fs::remove_dir_all(dir).unwrap();
}
