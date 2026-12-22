//! The keyed-handler monitor over real linked Wasm wrappers and
//! type-preserving edits. The unrelated retry site stays outside it.
use super::*;

fn handler(source: &str, tag: &str, changed: bool) {
    if lake().is_none()
        || std::process::Command::new("wasm-ld")
            .arg("--version")
            .output()
            .is_err()
    {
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
    if changed {
        let original = fs::read_to_string(&path).unwrap();
        fs::write(
            &path,
            original
                .replace("Worker", "Clerk")
                .replace("7", "29")
                .replace("replies", subject),
        )
        .unwrap();
    }
    let (code, out, err) = run(
        &["build", "main.hl", "--target", "wasm32", "-o", "app.wasm"],
        &dir,
    );
    assert_eq!(code, 0, "{out} {err}");
    let verify = || {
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
            &dir,
        )
    };
    let (code, out, err) = verify();
    assert_eq!(code, 0, "{out} {err}");
    let a = &manifest(&dir)["artifact"];
    assert_eq!(a["profile"], "hale-session-v1");
    assert_eq!(a["coverage"]["model_only_ordinals"], serde_json::json!([]));
    assert_eq!(a["coverage"]["whole_program"], false);
    let entry = &a["entries"][0];
    assert_eq!(entry["abi"], "keyed-handler");
    assert_eq!(entry["subject"], subject);
    assert_eq!(entry["key"], key);
    assert_eq!(entry["runtime"]["execution"], "c_0_runs");
    assert_eq!(entry["runtime"]["theorem"], "c_0_serves");
    if changed || source == "retry.hl" {
        return;
    }
    let module = dir.join("app.wasm");
    let original = fs::read(&module).unwrap();
    let refused = |needle: &[u8], index: usize, b: u8| {
        let mut bytes = original.clone();
        let at = bytes
            .windows(needle.len())
            .position(|bs| bs == needle)
            .unwrap();
        bytes[at + index] = b;
        fs::write(&module, bytes).unwrap();
        let (code, out, err) = verify();
        assert_ne!(code, 0, "{out} {err}");
        assert!(
            format!("{out}{err}").contains("Artifact.lean"),
            "{out} {err}"
        );
    };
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
fn wasm_retry_uses_the_same_worker_obligation() {
    handler("retry.hl", "wasm-retry", false);
}

#[test]
fn wasm_handler_resolves_another_owner_key_and_subject() {
    handler("session.hl", "wasm-different-route", true);
}
