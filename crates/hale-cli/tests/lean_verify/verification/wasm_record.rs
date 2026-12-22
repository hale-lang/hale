//! Real linked record methods, including sibling pointers, mixed
//! scalar/record storage, branch joins, and directional edits.
use super::*;

fn available() -> bool {
    lake().is_some()
        && std::process::Command::new("wasm-ld")
            .arg("--version")
            .output()
            .is_ok()
}

fn prove(dir: &Path) -> (i32, String, String) {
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
        dir,
    )
}

fn check(dir: &Path, cells: serde_json::Value, methods: usize, laws: usize) {
    let (code, out, err) = run(
        &["build", "main.hl", "--target", "wasm32", "-o", "app.wasm"],
        dir,
    );
    assert_eq!(code, 0, "{out} {err}");
    let (code, out, err) = prove(dir);
    assert_eq!(code, 0, "{out} {err}");
    let package = manifest(dir);
    let a = &package["artifact"];
    assert_eq!(a["coverage"]["whole_program"], false);
    assert_eq!(a["coverage"]["model_only_ordinals"], serde_json::json!([]));
    let entries = a["entries"].as_array().unwrap();
    assert_eq!(entries.len(), methods, "{a}");
    let module = fs::read_to_string(dir.join("pkg/Artifact.lean")).unwrap();
    for e in entries {
        assert_eq!(e["pointer_bytes"], 4);
        assert_eq!(e["cells"], cells, "{e}");
        assert_eq!(
            e["registers"],
            serde_json::json!((1..=e["arity"].as_u64().unwrap()).collect::<Vec<_>>())
        );
        for (key, ty) in [
            ("execution", "HaleTrace.Realizes .four 0 128"),
            ("ownership", "HaleWasm.Trace.Owned"),
        ] {
            let label = e[key].as_str().unwrap();
            assert!(module.contains(&format!("theorem {label} :\n    {ty}")));
        }
    }
    let bindings = a["bindings"].as_array().unwrap();
    assert_eq!(bindings.len(), laws, "{a}");
    assert!(bindings.iter().all(|b| b["observation"] == "method-run"));
}

#[test]
fn wasm_record_methods_follow_four_byte_sibling_pointers() {
    if !available() {
        return;
    }
    let dir = fixture("record.hl", "wasm-record");
    check(
        &dir,
        serde_json::json!([[4, 0], [4, 8], [8, 0], [8, 8]]),
        2,
        4,
    );
    check_examples(&dir, "wasm-record");
    let path = dir.join("app.wasm");
    let mut bytes = fs::read(&path).unwrap();
    // Redirect both reads of active to backup, keeping the Wasm types
    // and instruction widths. Both records have the very same shape.
    // The inlined copies in the caller use different result locals.
    // Restrict the edit to the two loads feeding local 5 of the method.
    let positions = bytes
        .windows(10)
        .enumerate()
        .filter_map(|(i, w)| {
            matches!(w, [0x28, 2, 4, 0x22, 4, 0x29, 3, 0, 0x21 | 0x22, 5]).then_some(i)
        })
        .collect::<Vec<_>>();
    assert_eq!(positions.len(), 2);
    for i in positions {
        bytes[i + 2] = 8;
    }
    fs::write(&path, bytes).unwrap();
    if let Ok(status) = std::process::Command::new("node")
        .args([
            "-e",
            "new WebAssembly.Module(require('fs').readFileSync(process.argv[1]))",
        ])
        .arg(&path)
        .status()
    {
        assert!(status.success());
    }
    let (code, out, err) = prove(&dir);
    assert_ne!(code, 0, "{out} {err}");
    assert!(
        format!("{out}{err}").contains("Artifact.lean"),
        "{out} {err}"
    );
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn wasm_record_methods_mix_direct_and_indirect_words() {
    if !available() {
        return;
    }
    let dir = fixture("gauge.hl", "wasm-gauge");
    check(&dir, serde_json::json!([[8], [4, 0], [4, 8], [16]]), 3, 3);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn wasm_record_methods_compute_on_all_three_fields() {
    if !available() {
        return;
    }
    let dir = fixture("tally.hl", "wasm-tally");
    check(&dir, serde_json::json!([[4, 0], [4, 8], [4, 16]]), 7, 2);
    fs::remove_dir_all(dir).unwrap();
}
