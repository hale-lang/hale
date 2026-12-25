//! Hold the source routine fixed and change instructions in the actual
//! linked image. No reference values are supplied to the array checker.
use super::*;
use std::{fmt::Write, process::Command};

fn available() -> bool {
    lake().is_some()
        && ["wasm-ld", "wasm-ld-18"]
            .iter()
            .any(|name| Command::new(name).arg("--version").output().is_ok())
}

fn checked(name: &str, tag: &str, symbols: &[&str]) -> PathBuf {
    let dir = fixture(name, tag);
    let (code, out, err) = run(
        &[
            "build",
            "main.hl",
            "--target",
            "wasm32",
            "--lean-derive",
            "-o",
            "app.wasm",
        ],
        &dir,
    );
    assert_eq!(code, 0, "{out} {err}");
    let (code, out, err) = run(
        &[
            "verify",
            "main.hl",
            "--target",
            "wasm32",
            "--lean-derive",
            "--lean",
            "pkg",
            "--lean-artifact",
            "app.wasm",
            "--check-lean",
            "pkg",
        ],
        &dir,
    );
    assert_eq!(code, 0, "{out} {err}");
    let m = manifest(&dir);
    let a = &m["artifact"];
    assert_eq!(a["coverage"]["whole_program"], false);
    assert_eq!(
        a["coverage"]["model_only_ordinals"],
        serde_json::json!([0, 1])
    );
    let rows = a["buffers"].as_array().unwrap();
    assert_eq!(rows.len(), symbols.len());
    let (code, out, err) = audit_methods(&dir, "app.wasm", &m, "graph");
    assert_eq!(code, 0, "{out} {err}");
    assert!(format!("{out}{err}").contains(" 0 flagged"), "{out} {err}");
    let coverage: serde_json::Value =
        serde_json::from_slice(&fs::read(dir.join("graph/coverage.json")).unwrap()).unwrap();
    let roots = coverage["roots"].as_array().unwrap();
    assert_eq!(
        a["quantized_transfers"].as_array().unwrap().len(),
        symbols.len()
    );
    assert_eq!(a["mapped_weights"].as_array().unwrap().len(), symbols.len());
    for symbol in symbols {
        let row = rows.iter().find(|r| r["symbol"] == *symbol).unwrap();
        let id = row["function"].as_u64().unwrap();
        assert_eq!(row["status"], "linked");
        assert_eq!(row["abi"], "wasm32");
        assert!(roots.contains(&row["theorem"]));
        for role in [
            "trajectory",
            "linked_transfer_buffer",
            "linked_mapped_transfer_buffer",
        ] {
            assert!(roots.contains(&serde_json::json!(format!("{role}_{id}"))));
        }
        let linked = a["quantized_transfers"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["function"] == id)
            .unwrap();
        assert_eq!(linked["write_confinement"], "proved");
        assert!(linked["requires"]
            .as_array()
            .unwrap()
            .iter()
            .any(|p| p == "declared_bytes_inside_initial_wasm_memory"));
    }
    dir
}

fn mutations(dir: &Path, symbol: &str, edit: impl FnOnce(&[u8], &mut dyn FnMut(usize, u8, bool))) {
    let m = manifest(dir);
    let row = m["artifact"]["buffers"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["symbol"] == symbol)
        .unwrap();
    let id = row["function"].as_u64().unwrap();
    let name = symbol
        .as_bytes()
        .iter()
        .map(u8::to_string)
        .collect::<Vec<_>>()
        .join(", ");
    let bytes = fs::read(dir.join("app.wasm")).unwrap();
    let mut test = format!(
        "import Artifact
set_option maxRecDepth 8192
set_option maxHeartbeats 6000000
def linkedArray (b : HaleWasm.Bytes) :=
  HaleWasm.Trace.arrayEntry b [{name}] shape_{id}.widths
def agreesWithSource (b : HaleWasm.Bytes) :=
  let code := linkedArray b
  HaleTrace.Arrays.settles code.quiet [1,2,3] source_{id} code.tree
def withinOutput (b : HaleWasm.Bytes) :=
  let code := linkedArray b
  HaleTrace.Quantized.storesOnly code.quiet [1,2,3] assign_{id}.port source_{id} code.tree
example : agreesWithSource artifactBytes = true := by decide +kernel
example : withinOutput artifactBytes = true := by decide +kernel
example : HaleTrace.Quantized.LinkedScatterTransfer linked_run_{id} execution_{id}
    transfer_buffer_{id} := linked_transfer_buffer_{id}
"
    );
    test.push_str(
        "
-- A private (i32, i32) -> i64 function. Save a narrow load in
-- local 2 inside an empty-result block and return it after the end.
def blockLoad (op align off : Nat) : Option Nat :=
  let body := [1,1,0x7e, 2,0x40, 0x20,1, op,align,off, 0x21,2, 0x0b, 0x20,2, 0x0b]
  let b := [0,97,115,109,1,0,0,0, 1,7,1,0x60,2,127,127,1,126, 3,2,1,0,
    5,3,1,0,1, 7,1,0, 10,body.length+2,1,body.length] ++ body ++
    [0,11,4,110,97,109,101,1,4,1,0,1,120]
  let image : HaleWasm.Bytes := ⟨b.length,b.foldr (fun x y => x + 256*y) 1⟩
  match (HaleWasm.Trace.arrayEntry image [120] [some 1]).tree with
  | .step (.load (.arg 1) n) (.ret (.read 0)) => some n
  | _ => none

example : blockLoad 0x29 3 0 = some 8 := by decide +kernel
example : blockLoad 0x31 0 0 = some 1 := by decide +kernel
example : blockLoad 0x33 1 0 = some 2 := by decide +kernel
example : blockLoad 0x35 2 0 = some 4 := by decide +kernel
example : blockLoad 0x31 1 0 = none := by decide +kernel
example : blockLoad 0x33 1 11 = none := by decide +kernel
",
    );
    edit(&bytes, &mut |pos, value, bad_destination| {
        let mask = bytes[pos] ^ value;
        assert_ne!(mask, 0);
        let altered = format!(
            "{{artifactBytes with data := artifactBytes.data ^^^ ({mask} <<< {})}}",
            pos * 8
        );
        writeln!(
            test,
            "example : agreesWithSource {altered} = false := by decide +kernel"
        )
        .unwrap();
        if bad_destination {
            writeln!(
                test,
                "example : withinOutput {altered} = false := by decide +kernel"
            )
            .unwrap();
        }
    });
    fs::write(dir.join("Changes.lean"), test).unwrap();
    let check = Command::new(lake().unwrap())
        .args(["env", "lean", "../Changes.lean"])
        .current_dir(dir.join("pkg"))
        .output()
        .unwrap();
    assert!(
        check.status.success(),
        "{} {}",
        String::from_utf8_lossy(&check.stdout),
        String::from_utf8_lossy(&check.stderr)
    );
}

#[test]
fn wasm_quantized_channels_check_width_and_store_destinations() {
    if !available() {
        return;
    }
    let dir = checked(
        "spectral_filter_bank.hl",
        "wasm-filter",
        &["stage1_subbands", "stage2_mixer"],
    );
    let m = manifest(&dir);
    let pipeline = &m["artifact"]["buffer_pipelines"][0];
    assert_eq!(
        pipeline["independent_stage2"]["scope"],
        "any_intermediate_heap"
    );
    assert_eq!(pipeline["status"], "conditional");
    mutations(&dir, "stage2_mixer", |bytes, change| {
        // First zero-extended byte from the intermediate port.
        let load = bytes
            .windows(5)
            .position(|w| w == [0x20, 1, 0x31, 0, 0])
            .unwrap()
            + 2;
        change(load, 0x33, false); // load16_u
        change(load, 0x30, false); // sign extension
        change(load + 2, 1, false); // nonzero memarg offset
        let base = bytes[..load]
            .windows(5)
            .rposition(|w| w == [0x20, 3, 0x41, 8, 0x6a])
            .unwrap();
        change(base + 1, 2, true); // redirect the store to weights
        change(base + 3, 16, true); // one past the two-word output
    });
    fs::remove_dir_all(dir).unwrap();
}

// Each change still lets the package build. The first excludes callers,
// the second makes execution vacuous when the first register is zero.
// Check both projections independently against the original module.
fn altered_runs(dir: &Path) {
    let file = dir.join("pkg/Artifact.lean");
    let original = fs::read_to_string(&file).unwrap();
    let narrowed = original
        .replace("∧ WasmFits s v code", "∧ WasmFits s v code ∧ e.reg 0 = 0")
        .replace(
            "obtain ⟨placed,fits⟩ := ready",
            "obtain ⟨placed,fits,_⟩ := ready",
        );
    let weakened = original
        .replace(
            "Exec e R Wset m post := MeetsRW R Wset code.quiet",
            "Exec e R Wset m post := e.reg 0 ≠ 0 → MeetsRW R Wset code.quiet",
        )
        .replace("mono h ok := ok.mono h", "mono h ok nz := (ok nz).mono h")
        .replace(
            "frame sub ok := ok.frame sub",
            "frame sub ok nz := (ok nz).frame sub",
        )
        .replace(
            "congr same ok := ok.congr same",
            "congr same ok nz := (ok nz).congr same",
        )
        .replace(
            "source,(meets_and_meetsRW ok masked)",
            "source,fun _ => (meets_and_meetsRW ok masked)",
        );
    let m = manifest(dir);
    for (label, field, edited) in [
        ("narrowed", ".Ready", narrowed),
        ("weakened", ".Exec", weakened),
    ] {
        assert_ne!(edited, original);
        fs::write(&file, &edited).unwrap();
        let digest: String = openssl::sha::sha256(edited.as_bytes())
            .iter()
            .map(|x| format!("{x:02x}"))
            .collect();
        let mut rehashed = m.clone();
        rehashed["files"]["Artifact.lean"] = digest.into();
        let (code, out, err) = audit_methods(dir, "app.wasm", &rehashed, label);
        let text = format!("{out}{err}");
        assert_ne!(code, 0, "{label} was accepted");
        assert!(
            text.contains("Build completed successfully")
                && text.contains(field)
                && text.contains("could not confirm component coverage"),
            "{label}: {text}"
        );
    }
}

#[test]
fn wasm_quantized_helper_checks_the_callee_and_actual_arguments() {
    if !available() {
        return;
    }
    let dir = checked("rounded_layer.hl", "wasm-rounded", &["apply"]);
    mutations(&dir, "apply", |bytes, change| {
        // The private helper shifts the packed weights by 24.
        let shift = bytes
            .windows(3)
            .position(|w| w == [0x42, 24, 0x88])
            .unwrap();
        change(shift + 1, 23, false);
        // Only the first call changes its quantization bias.
        let args = bytes
            .windows(7)
            .position(|w| w == [0x42, 0, 0x42, 4, 0x42, 0x78, 0x10])
            .unwrap();
        change(args + 3, 3, false);
    });
    altered_runs(&dir);
    fs::remove_dir_all(dir).unwrap();
}
