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
    edit_file(
        repo().join("tests/lean/regressions").join(source),
        tag,
        patch,
    );
}

fn edit_file(source: PathBuf, tag: &str, patch: impl FnOnce(&serde_json::Value, &mut [u8])) {
    if lake().is_none()
        || std::process::Command::new("wasm-ld")
            .arg("--version")
            .output()
            .is_err()
    {
        return;
    }
    let dir = scratch(tag);
    fs::copy(source, dir.join("main.hl")).unwrap();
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

// Keep the Hale and Wasm types and all section lengths unchanged.
fn quantity_edit(tag: &str, before: &[u8], after: &[u8]) {
    edit("wasm-quantity.hl", tag, |a, bytes| {
        assert_eq!(a["coverage"]["model_only_ordinals"], serde_json::json!([]));
        assert_eq!(a["entries"][0]["quantity"], "measure_0_0");
        assert_eq!(a["entries"][1]["conversion"]["denominator"], 10);
        assert_eq!(a["entries"][1]["conversion"]["rounding"], "half_even");
        assert_eq!(a["bindings"][1]["theorem"], "c_1_bytes");
        let mut sites = bytes
            .windows(before.len())
            .enumerate()
            .filter_map(|(i, w)| (w == before).then_some(i));
        let i = sites.next().unwrap();
        assert!(sites.next().is_none());
        bytes[i..i + before.len()].copy_from_slice(after);
    });
}

#[test]
fn wasm_quantity_operands_keep_their_order() {
    quantity_edit(
        "wasm-quantity-order",
        &[0x20, 0, 0x20, 1, 0x7d, 0xb],
        &[0x20, 1, 0x20, 0, 0x7d, 0xb],
    );
}

#[test]
fn wasm_quantity_checks_the_actual_divisor() {
    quantity_edit("wasm-quantity-scale", &[0x42, 10, 0x7f], &[0x42, 11, 0x7f]);
}

#[test]
fn wasm_quantity_cannot_ignore_a_division_trap() {
    quantity_edit("wasm-quantity-zero", &[0x42, 10, 0x7f], &[0x42, 0, 0x7f]);
}

#[test]
fn wasm_quantity_checks_rounding_at_ties() {
    // Mask out parity, changing 15 / 10 and -15 / 10.
    quantity_edit(
        "wasm-quantity-parity",
        &[0xa7, 0x41, 1, 0x71],
        &[0xa7, 0x41, 0, 0x71],
    );
}

#[test]
fn wasm_quantity_requires_the_actual_parent_slot() {
    // Read the queue instead of the parent. Both are i32 and arithmetic
    // results are unchanged.
    quantity_edit(
        "wasm-quantity-parent",
        &[0x6a, 0x28, 2, 0, 0x22, 1],
        &[0x6a, 0x28, 2, 4, 0x22, 1],
    );
}

#[test]
fn wasm_quantity_checks_each_of_several_exports_and_wrappers() {
    // Reassociate the subtraction, change the scale, and reverse the
    // declaration order relative to the selected FunctionIds.
    edit("wasm-denominations.hl", "wasm-denominations", |a, bytes| {
        let entries = a["entries"].as_array().unwrap();
        assert_eq!(entries.len(), 4);
        assert_eq!(a["bindings"].as_array().unwrap().len(), 4);
        for symbol in ["usd", "bill"] {
            let e = entries.iter().find(|e| e["symbol"] == symbol).unwrap();
            assert_eq!(e["conversion"]["denominator"], 100);
        }
        // Keep the same callee. Change the incoming amount and cost
        // positions in a forwarding frame, before the actual call.
        let args = [0x20, 0, 0x20, 1, 0x20, 2, 0x10];
        let i = bytes.windows(args.len()).position(|w| w == args).unwrap();
        bytes.swap(i + 1, i + 3);
    });
}

#[test]
fn wasm_quantity_private_entries_keep_normal_words_separate() {
    edit_file(
        repo().join("tests/lean/verification/denominations.hl"),
        "wasm-ordinary-money",
        |a, bytes| {
            assert_eq!(a["bindings"].as_array().unwrap().len(), 3);
            assert_eq!(a["coverage"]["model_only_ordinals"], serde_json::json!([]));
            assert_eq!(a["coverage"]["whole_program"], false);
            let entries = a["entries"].as_array().unwrap();
            for name in ["raw", "combine", "settle"] {
                let e = entries.iter().find(|e| e["symbol"] == name).unwrap();
                assert_eq!(e["abi"], "hale-arena");
                assert!(e.get("export").is_none());
                assert_eq!(e.get("quantity").is_some(), name == "combine");
            }
            // Pass the scratch child to the caller-arena setter.
            let i = bytes
                .windows(5)
                .position(|w| w == [0x21, 2, 0x20, 0, 0x10])
                .unwrap();
            bytes[i + 3] = 2;
        },
    );
}

#[test]
fn wasm_quantity_optimized_identity_still_uses_the_correct_local() {
    edit_file(
        repo().join("tests/lean/verification/revolutions.hl"),
        "wasm-ordinary-turns",
        |a, bytes| {
            assert_eq!(a["bindings"].as_array().unwrap().len(), 2);
            assert_eq!(a["coverage"]["model_only_ordinals"], serde_json::json!([]));
            let entries = a["entries"].as_array().unwrap();
            let e = entries.iter().find(|e| e["symbol"] == "turns").unwrap();
            assert_eq!(e["conversion"]["denominator"], 12);
            // The optimized entry returns x directly. Return delta instead.
            let mut sites = bytes
                .windows(7)
                .enumerate()
                .filter_map(|(i, w)| (w == [0x80, 0x80, 0x80, 0, 0x20, 1, 0x0b]).then_some(i));
            let i = sites.next().unwrap();
            assert!(sites.next().is_none());
            bytes[i + 5] = 2;
        },
    );
}
