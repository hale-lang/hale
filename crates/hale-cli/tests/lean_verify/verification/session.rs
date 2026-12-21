//! A keyed session's linked wrapper is followed one instruction at a
//! time on Linux x86-64. The proof needs no fixed byte sequence, so the
//! wrapper checks whatever the target CPU, and an edit that breaks the
//! handler's rules is refused wherever it sits.
use super::*;

#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
#[test]
fn session_wrappers_are_followed_on_system_v() {
    if lake().is_none() {
        return;
    }
    const DISPATCH: &str = "lotus_bus_dispatch_keyed_fallible_flat";
    for source in ["session.hl", "retry.hl"] {
        let dir = fixture(source, "session-trace");
        let (code, out, err) = run(
            &["build", "main.hl", "--target-cpu", "portable", "-o", "app"],
            &dir,
        );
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
        if source == "session.hl" {
            check_examples(&dir, "session");
        }

        let path = dir.join("app");
        let original = fs::read(&path).unwrap();
        let at = entry["offset"].as_u64().unwrap() as usize;
        let refused = |bytes: &[u8]| {
            fs::write(&path, bytes).unwrap();
            let (code, out, err) = verify();
            assert_ne!(code, 0, "{out} {err}");
            assert!(format!("{out}{err}").contains("Artifact.lean"), "{out} {err}");
        };
        // Keep the publication and clear the marker in place of setting it.
        assert_eq!(&original[at + 127..at + 131], &[0xc6, 0x43, 8, 1]);
        let mut bytes = original.clone();
        bytes[at + 130] = 0;
        refused(&bytes);
        // Publish when the marker is already set.
        assert_eq!(&original[at + 38..at + 43], &[0x80, 0x7b, 8, 1, 0x74]);
        let mut bytes = original.clone();
        bytes[at + 42] = 0x75;
        refused(&bytes);
        // Publish a second time on the way out, where a latched drain
        // would reclaim the receiver. A check of the live path alone
        // never reads these bytes.
        assert_eq!(&original[at + 189..at + 193], &[0x48, 0x89, 0xdf, 0xe8]);
        let call = entry["address"].as_u64().unwrap() + 197;
        let dispatch = entry["runtime"]["targets"][DISPATCH].as_u64().unwrap();
        let rel = (dispatch as i64 - call as i64) as i32;
        let mut bytes = original.clone();
        bytes[at + 193..at + 197].copy_from_slice(&rel.to_le_bytes());
        refused(&bytes);
    }
}
