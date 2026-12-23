//! Change the code of a real linked function without changing its type,
//! section sizes, function index, or the source that produced the model.
use super::*;

#[test]
fn wasm_wrapping_product_can_use_a_negative_coefficient() {
    if lake().is_none()
        || std::process::Command::new("wasm-ld")
            .arg("--version")
            .output()
            .is_err()
    {
        return;
    }
    let dir = scratch("wasm-deltas");
    fs::copy(
        repo().join("tests/lean/regressions/wasm-deltas.hl"),
        dir.join("main.hl"),
    )
    .unwrap();
    let (code, out, err) = run(
        &["build", "main.hl", "--target", "wasm32", "-o", "app.wasm"],
        &dir,
    );
    assert_eq!(code, 0, "{out} {err}");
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
    assert_eq!(code, 0, "{out} {err}");
    let a = &manifest(&dir)["artifact"];
    assert_eq!(a["coverage"]["model_only_ordinals"], serde_json::json!([]));
    assert_eq!(a["bindings"][0]["symbol"], "balance");
}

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
        .any(|e| e["symbol"] == "triple"
            && e["regions"]["theorem"].is_string()
            && e["regions"]["execution"].is_string()));

    // The parent has the same type as the child. All arithmetic is unchanged.
    bytes[start + 10] = 0;
    fs::write(&file, &bytes).unwrap();
    let (code, out, err) = verify();
    assert_ne!(code, 0, "{out} {err}");
    assert!(err.contains("artifact proof refused"), "{err}");
}

fn edit(source: &str, tag: &str, patch: impl FnOnce(&serde_json::Value, &mut [u8])) {
    if lake().is_none()
        || std::process::Command::new("wasm-ld")
            .arg("--version")
            .output()
            .is_err()
    {
        return;
    }
    let dir = scratch(tag);
    fs::copy(
        repo().join("tests/lean/regressions").join(source),
        dir.join("main.hl"),
    )
    .unwrap();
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
    let file = dir.join("app.wasm");
    let mut bytes = fs::read(&file).unwrap();
    patch(&manifest(&dir)["artifact"], &mut bytes);
    fs::write(&file, bytes).unwrap();
    let (code, out, err) = verify();
    assert_ne!(code, 0, "{out} {err}");
    assert!(err.contains("Artifact.lean"), "{out} {err}");
}

#[test]
fn wasm_branches_refine_the_function_and_its_caller() {
    edit("wasm-rebate.hl", "wasm-branches", |a, bytes| {
        assert_eq!(a["coverage"]["model_only_ordinals"], serde_json::json!([]));
        assert!(a["entries"]
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e["symbol"] == "invoice" && e["refinement"].is_string()));
        // A strict comparison changes the answer exactly at equality.
        // The advertised range still holds, so this tests refinement.
        let comparison = [0x20, 1, 0x20, 2, 0x57, 0x0d, 0];
        let mut sites = bytes
            .windows(comparison.len())
            .enumerate()
            .filter(|(_, w)| *w == comparison);
        let (pos, _) = sites.next().unwrap();
        assert!(sites.next().is_none());
        bytes[pos + 4] = 0x53;
    });
}

#[test]
fn wasm_receiver_continues_after_a_conditional_store() {
    edit("wasm-basin.hl", "wasm-receiver-block", |a, bytes| {
        assert_eq!(a["coverage"]["model_only_ordinals"], serde_json::json!([]));
        let entry = a["entries"]
            .as_array()
            .unwrap()
            .iter()
            .find(|e| e["symbol"] == "Basin.observe")
            .unwrap();
        for key in ["update", "storage", "exchange", "dispatch"] {
            assert!(entry[key].is_string(), "{entry}");
        }
        // Keep the guard, peak, and the advertised monotonicity. The
        // accumulated total after the block must agree on both paths.
        let add_store = [0x7c, 0x37, 3, 24, 0x0b];
        let mut hits = bytes
            .windows(add_store.len())
            .enumerate()
            .filter(|(_, w)| *w == add_store);
        let (i, _) = hits.next().unwrap();
        assert!(hits.next().is_none());
        bytes[i] = 0x7d;
    });
}
