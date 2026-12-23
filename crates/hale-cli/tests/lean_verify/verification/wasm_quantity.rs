use super::*;

fn edit(source: &str, tag: &str, patch: impl FnOnce(&serde_json::Value, &mut [u8])) {
    edit_file(
        repo().join("tests/lean/regressions").join(source),
        tag,
        patch,
    );
}

fn edit_file(source: PathBuf, tag: &str, patch: impl FnOnce(&serde_json::Value, &mut [u8])) {
    edit_source(&fs::read_to_string(source).unwrap(), tag, patch);
}

fn edit_source(source: &str, tag: &str, patch: impl FnOnce(&serde_json::Value, &mut [u8])) {
    if lake().is_none()
        || std::process::Command::new("wasm-ld")
            .arg("--version")
            .output()
            .is_err()
    {
        return;
    }
    let dir = scratch(tag);
    fs::write(dir.join("main.hl"), source).unwrap();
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
    assert!(err.contains("Artifact.lean:"), "{out} {err}");
}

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
fn wasm_quantity_public_abi_requires_start_even_without_a_parent_load() {
    // Keep only the additive claim. A conversion in the same package
    // would independently check the loaded parent and mask this error.
    let source = fs::read_to_string(repo().join("tests/lean/regressions/wasm-quantity.hl"))
        .unwrap()
        .replace("rounded: require refines(all sizes, count);", "");
    edit_source(&source, "wasm-quantity-start", |a, bytes| {
        assert_eq!(a["profile"], "hale-int64-v3");
        assert_eq!(a["entries"].as_array().unwrap().len(), 1);
        assert_eq!(a["entries"][0]["export"], "total");
        // Only change the function export, leaving debug names and
        // the subtraction untouched.
        let export = b"\x0b_hale_start\0";
        let mut sites = bytes
            .windows(export.len())
            .enumerate()
            .filter_map(|(i, w)| (w == export).then_some(i));
        let i = sites.next().unwrap();
        assert!(sites.next().is_none());
        bytes[i..i + export.len()].copy_from_slice(b"\x0b_hale_stert\0");
    });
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
