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
