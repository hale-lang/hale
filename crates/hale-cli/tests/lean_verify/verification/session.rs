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
