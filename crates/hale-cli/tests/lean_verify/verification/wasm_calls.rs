//! Change the code of a real linked function without changing its type,
//! section sizes, function index, or the source that produced the model.
use super::*;

#[test]
fn wasm_scratch_handle_follows_locals_and_the_actual_release_operand() {
    if lake().is_none()
        || std::process::Command::new("wasm-ld")
            .arg("--version")
            .output()
            .is_err()
    {
        return;
    }
    let dir = fixture("scoreboard.hl", "wasm-scratch");
    let file = dir.join("app.wasm");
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
    // Reclaim the padding of two call indices to declare a temporary
    // i32, spill the child and reload it. Both calls fit one-byte indices.
    let mut bytes = fs::read(&file).unwrap();
    let start = bytes
        .windows(21)
        .position(|b| {
            b[..4] == [0, 32, 0, 16]
                && b[5..10] == [128, 128, 128, 0, 16]
                && b[11..] == [128, 128, 128, 0, 32, 1, 66, 3, 126, 11]
        })
        .unwrap();
    let create = bytes[start + 4] & 127;
    let destroy = bytes[start + 10] & 127;
    let spill = [
        1, 1, 127, 32, 0, 16, create, 33, 2, 32, 2, 16, destroy, 1, 1,
    ];
    bytes[start..start + spill.len()].copy_from_slice(&spill);
    fs::write(&file, &bytes).unwrap();
    let (code, out, err) = verify();
    assert_eq!(code, 0, "{out} {err}");
    assert!(manifest(&dir)["artifact"]["entries"]
        .as_array()
        .unwrap()
        .iter()
        .any(|e| e["symbol"] == "triple" && e["regions"]["theorem"].is_string()));

    // The parent has the same type as the child. All arithmetic is unchanged.
    bytes[start + 10] = 0;
    fs::write(&file, &bytes).unwrap();
    let (code, out, err) = verify();
    assert_ne!(code, 0, "{out} {err}");
    assert!(err.contains("artifact proof refused"), "{err}");
}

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
