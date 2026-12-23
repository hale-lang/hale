use super::*;

#[test]
fn wasm_logical_shift_checks_the_count_and_high_bit() {
    if lake().is_none()
        || std::process::Command::new("wasm-ld")
            .arg("--version")
            .output()
            .is_err()
    {
        return;
    }
    let dir = scratch("wasm-sign");
    fs::copy(
        repo().join("tests/lean/regressions/wasm-sign.hl"),
        dir.join("main.hl"),
    )
    .unwrap();
    let (code, out, err) = run(
        &["build", "main.hl", "--target", "wasm32", "-o", "app.wasm"],
        &dir,
    );
    assert_eq!(code, 0, "{out} {err}");
    let file = dir.join("app.wasm");
    let mut bytes = fs::read(&file).unwrap();
    // Change a single signed LEB in the real body. The upper bits
    // of the count are ignored by Wasm, including a negative count.
    let count = bytes
        .windows(6)
        .position(|w| w == [0x20, 1, 0x42, 63, 0x88, 0x0b])
        .unwrap()
        + 3;
    for (amount, accept) in [(63, true), (0x7f, true), (62, false)] {
        bytes[count] = amount;
        fs::write(&file, &bytes).unwrap();
        let (code, out, err) = run(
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
        );
        if accept {
            assert_eq!(code, 0, "{out} {err}");
            let package = manifest(&dir);
            assert_eq!(package["artifact"]["bindings"][0]["theorem"], "c_0_bytes");
            if amount == 63 {
                check_imported_module(&dir, &bytes, count);
            }
            assert_eq!(
                package["artifact"]["entries"][0]["evidence"],
                "instruction-semantics"
            );
        } else {
            assert_ne!(code, 0, "{out} {err}");
            assert!(err.contains("artifact proof refused"), "{err}");
        }
    }
}

// Keep the proof and all its roots fixed. The other shift count has
// exactly the same layout and a different result on a high-bit input.
fn check_imported_module(dir: &Path, bytes: &[u8], count: usize) {
    let audit = |file, out| {
        run(
            &[
                "ingest-lean",
                "--fold-imports",
                "--package",
                "pkg",
                "--artifact",
                file,
                "-o",
                out,
            ],
            dir,
        )
    };
    let (code, out, err) = audit("app.wasm", "original");
    assert_eq!(code, 0, "{out} {err}");
    let mut other = bytes.to_vec();
    other[count] = 62;
    fs::write(dir.join("other.wasm"), &other).unwrap();
    let (code, out, err) = audit("other.wasm", "wrong-file");
    assert_ne!(code, 0, "{out} {err}");
    assert!(
        err.contains("linked file does not match the manifest"),
        "{err}"
    );

    // A consistent file and digest still have to match the Lean input.
    let path = dir.join("pkg/MANIFEST.json");
    let original = fs::read(&path).unwrap();
    let mut edited = manifest(dir);
    let digest: String = openssl::sha::sha256(&other)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    edited["artifact"]["sha256"] = digest.into();
    fs::write(&path, serde_json::to_vec(&edited).unwrap()).unwrap();
    let (code, out, err) = audit("other.wasm", "wrong-input");
    fs::write(&path, original).unwrap();
    assert_ne!(code, 0, "{out} {err}");
    assert!(
        err.contains("supplied Wasm file to imported artifactBytes"),
        "{err}"
    );
    assert!(
        format!("{out}{err}").contains("WasmInput.lean"),
        "{out} {err}"
    );
    assert!(!dir.join("wrong-input/coverage.json").exists());
}
