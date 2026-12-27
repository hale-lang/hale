//! The source distribution, standalone members and linked command are
//! separate roots. Change only main, leaving those member bytes intact.
use super::*;
use std::fmt::Write;
use std::process::Command;

fn available() -> bool {
    lake().is_some()
        && ["wasm-ld", "wasm-ld-18"]
            .iter()
            .any(|s| Command::new(s).arg("--version").output().is_ok())
}

fn audit(dir: &Path, name: &str) -> (i32, String, String) {
    run(
        &[
            "ingest-lean",
            "--fold-imports",
            "--package",
            "pkg",
            "--artifact",
            "app.wasm",
            "-o",
            name,
        ],
        dir,
    )
}

fn check(dir: &Path) {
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
        dir,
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
        dir,
    );
    assert_eq!(code, 0, "{out} {err}");
    let meta = manifest(dir);
    let a = &meta["artifact"];
    assert_eq!(a["command"]["theorem"], "command_rendered");
    assert_eq!(a["command"]["sampling"], meta["sampling"][0]["theorem"]);
    assert_eq!(a["coverage"]["whole_program"], false);
    assert_eq!(a["bindings"].as_array().unwrap().len(), 2);
    let (code, out, err) = audit(dir, "graph");
    assert_eq!(code, 0, "{out} {err}");
    assert!(format!("{out}{err}").contains(" 0 flagged"), "{out} {err}");
    let report: serde_json::Value =
        serde_json::from_slice(&fs::read(dir.join("graph/coverage.json")).unwrap()).unwrap();
    let roots = report["roots"].as_array().unwrap();
    for t in [
        "command_rendered",
        "c_0_sampling_0_command",
        "c_0_sampling_0_output",
        "c_0_sampling_0_trace",
        "c_0_bytes",
        "c_1_bytes",
    ] {
        assert!(roots.iter().any(|r| r == t), "{t}");
    }
}

// Check the same function of linked bytes the compiler supplied to the
// theorem. Share the compiled modules across independent mutations.
fn controls(dir: &Path) {
    let bytes = fs::read(dir.join("app.wasm")).unwrap();
    let pkg = dir.join("pkg");
    let artifact = fs::read_to_string(pkg.join("Artifact.lean")).unwrap();
    let (_, rhs) = artifact
        .split_once("def renderedMachine : Option HaleWasm.Raster.Execution :=")
        .unwrap();
    let (rhs, _) = rhs.split_once("theorem command_rendered").unwrap();
    assert_eq!(rhs.matches("artifactBytes").count(), 1);
    let mut test = format!(
        "import Artifact
set_option maxRecDepth 8192
set_option maxHeartbeats 6000000
open HaleWasm.Raster
def readImage (b : HaleWasm.Bytes) := {}
def valid {{k : Nat}} {{d : HaleIR.Sampling.Sweep k}} {{s : HaleIR.Body k}}
    (_ : HaleIR.Sampling.Rendered d s) (b : HaleWasm.Bytes) :=
  (readImage b).any (agrees d s)
example : valid c_0_sampling_0_output artifactBytes = true := by decide +kernel
",
        rhs.replace("artifactBytes", "b")
    );
    let mut change = |part: &[u8], slot: usize, value: u8| {
        let pos = bytes
            .windows(part.len())
            .rposition(|w| w == part)
            .expect("linked instruction or data")
            + slot;
        let mask = bytes[pos] ^ value;
        assert_ne!(mask, 0);
        writeln!(test,"example : valid c_0_sampling_0_output
    {{artifactBytes with data := artifactBytes.data ^^^ ({mask} <<< {shift})}} = false := by decide +kernel", shift=pos*8).unwrap();
    };
    change(b"P2\0", 1, b'3');
    change(b"%lld\n\0", 3, b'u');
    change(&[0x42, 4, 0x10], 1, 3); // the last draw has a smaller support
    change(&[0x42, 25, 0x55, 0x1b], 1, 20); // only the last inlined test
                                            // Duplicate one operand of the final sum. Even if both values are
                                            // equal for some tapes, this loses the other draw slots.
    let sum = bytes
        .windows(8)
        .find(|w| w[0] == 0x20 && w[2] == 0x20 && w[4..] == [0x7c, 0x37, 3, 0])
        .unwrap();
    change(sum, 3, sum[1]);
    change(sum, 7, 8); // write to a different slot than the one consumed by printf
    change(&[0x42, 8, 0x52, 0x0d], 1, 7); // omit a row
    change(&[0x24, 0x80, 0x80, 0x80, 0x80, 0, 0x41, 0, 0x0b], 7, 1);
    fs::write(dir.join("Changes.lean"), test).unwrap();
    let result = Command::new(lake().unwrap())
        .args(["env", "lean", "../Changes.lean"])
        .current_dir(pkg)
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{} {}",
        String::from_utf8_lossy(&result.stdout),
        String::from_utf8_lossy(&result.stderr)
    );
}

// Supply P3 everywhere except the reader's data. The current size
// still occurs in its argument, so all original dependency edges and
// the independent equality of artifactBytes to the file are intact.
fn stale_image(dir: &Path) {
    let digest = |bytes: &[u8]| -> String {
        openssl::sha::sha256(bytes)
            .iter()
            .map(|x| format!("{x:02x}"))
            .collect()
    };
    let numeral = |bytes: &[u8]| -> String {
        let mut n = String::from("0x01");
        for b in bytes.iter().rev() {
            write!(n, "{b:02x}").unwrap();
        }
        n
    };
    let file = dir.join("app.wasm");
    let mut bytes = fs::read(&file).unwrap();
    let old = numeral(&bytes);
    let i = bytes.windows(3).position(|w| w == b"P2\0").unwrap();
    bytes[i + 1] = b'3';
    fs::write(&file, &bytes).unwrap();

    let proof = dir.join("pkg/Artifact.lean");
    let content = fs::read_to_string(&proof).unwrap();
    let call = "HaleWasm.Raster.readCommand artifactBytes";
    assert_eq!(content.matches(&old).count(), 1);
    assert_eq!(content.matches(call).count(), 1);
    let edited = content.replace(&old, &numeral(&bytes)).replace(
        call,
        &format!("HaleWasm.Raster.readCommand ⟨artifactBytes.size, {old}⟩"),
    );
    fs::write(proof, &edited).unwrap();
    let mut m = manifest(dir);
    m["files"]["Artifact.lean"] = digest(edited.as_bytes()).into();
    m["artifact"]["sha256"] = digest(&bytes).into();
    m["build"]["sha256"] = digest(&bytes).into();
    fs::write(
        dir.join("pkg/MANIFEST.json"),
        serde_json::to_vec(&m).unwrap(),
    )
    .unwrap();
    let (code, out, err) = audit(dir, "stale");
    assert_ne!(code, 0, "{out} {err}");
    assert!(
        format!("{out}{err}").contains("could not confirm sampling inventory"),
        "{out} {err}"
    );
    assert!(!dir.join("stale/coverage.json").exists());
}

/// The ray tracer's scene shaded in binary64, as Wasm32. The integer
/// source is verified against the module built from `rays-shaded.hl`,
/// whose `main` keeps binary64 locals and is read as the numbers its
/// cells compute. Changed bytes of that `main` are each refused by the
/// reading that accepts the module.
fn shaded(dir: &Path) {
    fs::copy(
        repo().join("tests/lean/verification/rays-shaded.hl"),
        dir.join("shaded.hl"),
    )
    .unwrap();
    let (code, out, err) = run(
        &["build", "shaded.hl", "--target", "wasm32", "--lean-derive", "-o", "app.wasm"],
        dir,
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
        dir,
    );
    assert_eq!(code, 0, "{out} {err}");
    let meta = manifest(dir);
    let command = &meta["artifact"]["command"];
    assert_eq!(command["theorem"], "command_rendered", "{command}");
    assert_eq!(command["arithmetic"], "binary64", "{command}");
    assert!(
        command["requires"].to_string().contains("rounds each result to the nearest value"),
        "{command}"
    );
    let (code, out, err) = audit(dir, "graph");
    assert_eq!(code, 0, "{out} {err}");
    assert!(format!("{out}{err}").contains(" 0 flagged"), "{out} {err}");
    // Without the file the audit holds the row to the package's own
    // module.
    let alone = |name: &str| {
        run(&["ingest-lean", "--fold-imports", "--package", "pkg", "-o", name], dir)
    };
    let (code, out, err) = alone("alone");
    assert_eq!(code, 0, "{out} {err}");
    assert!(format!("{out}{err}").contains(" 0 flagged"), "{out} {err}");
    // Without the arithmetic the row is the integer one, and the audit
    // finds the module's binary64 locals, in the file and in the package.
    let mut m = meta.clone();
    m["artifact"]["command"]
        .as_object_mut()
        .unwrap()
        .remove("arithmetic");
    fs::write(dir.join("pkg/MANIFEST.json"), serde_json::to_vec(&m).unwrap()).unwrap();
    let (code, out, err) = audit(dir, "unnamed");
    assert_ne!(code, 0, "{out} {err}");
    assert!(format!("{out}{err}").contains("linked sampling input mismatch"), "{out} {err}");
    let (code, out, err) = alone("unnamed-alone");
    assert_ne!(code, 0, "{out} {err}");
    assert!(format!("{out}{err}").contains("linked sampling input mismatch"), "{out} {err}");
    fs::write(dir.join("pkg/MANIFEST.json"), serde_json::to_vec(&meta).unwrap()).unwrap();

    let bytes = fs::read(dir.join("app.wasm")).unwrap();
    let pkg = dir.join("pkg");
    let artifact = fs::read_to_string(pkg.join("Artifact.lean")).unwrap();
    let (_, rhs) = artifact
        .split_once("def renderedMachine : Option HaleRaster.Float.Execution :=")
        .unwrap();
    let (rhs, _) = rhs.split_once("theorem command_rendered").unwrap();
    assert_eq!(rhs.matches("artifactBytes").count(), 1);
    let mut test = format!(
        "import Artifact
set_option maxRecDepth 8192
def readImage (b : HaleWasm.Bytes) := {}
def valid {{k : Nat}} {{d : HaleIR.Sampling.Sweep k}} {{s : HaleIR.Body k}}
    (_ : HaleIR.Sampling.Rendered d s) (b : HaleWasm.Bytes) :=
  (readImage b).any (HaleRaster.Float.agrees d s)
example : valid c_0_sampling_0_output artifactBytes = true := by decide +kernel
",
        rhs.replace("artifactBytes", "b")
    );
    let mut change = |part: &[u8], slot: usize, value: u8, what: &str| {
        let pos = bytes
            .windows(part.len())
            .rposition(|w| w == part)
            .unwrap_or_else(|| panic!("no instruction for: {what}"))
            + slot;
        let mask = bytes[pos] ^ value;
        assert_ne!(mask, 0);
        writeln!(
            test,
            "-- {what}
example : valid c_0_sampling_0_output
    {{artifactBytes with data := artifactBytes.data ^^^ ({mask} <<< {shift})}} = false := by
  decide +kernel",
            shift = pos * 8
        )
        .unwrap();
    };
    // f64.const 0.5 becomes 0.25.
    change(&[0x44, 0, 0, 0, 0, 0, 0, 0xe0, 0x3f], 7, 0xd0, "the print adds a quarter");
    // f64.const 16.0 then f64.le becomes f64.lt.
    change(&[0x44, 0, 0, 0, 0, 0, 0, 0x30, 0x40, 0x65], 9, 0x63, "the nearest test is strict");
    // f64.const 10.0 then f64.mul becomes f64.add.
    change(&[0x44, 0, 0, 0, 0, 0, 0, 0x24, 0x40, 0xa2], 9, 0xa0, "the total is added to the scale");
    // The bits of 22.4 change.
    change(
        &[0x44, 0x67, 0x66, 0x66, 0x66, 0x66, 0x66, 0x36, 0x40],
        7,
        0x37,
        "the nearest sphere's radiance changes",
    );
    // i64.const 2 then i64.div_s divides by four.
    change(&[0x42, 2, 0x7f], 1, 4, "the draw's row half divides by four");
    // local.get 7; local.get 6; f64.add adds the first value twice.
    change(&[0x20, 7, 0x20, 6, 0xa0], 3, 7, "a draw's value is added twice");
    fs::write(dir.join("FloatChanges.lean"), test).unwrap();
    let result = Command::new(lake().unwrap())
        .args(["env", "lean", "../FloatChanges.lean"])
        .current_dir(pkg)
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{} {}",
        String::from_utf8_lossy(&result.stdout),
        String::from_utf8_lossy(&result.stderr)
    );
}

#[test]
fn wasm_render_in_binary64_is_held_to_the_integer_sweep() {
    if !available() {
        return;
    }
    let dir = fixture("rays.hl", "wasm-render-shaded");
    shaded(&dir);
}

#[test]
fn wasm_render_checks_linked_draws_stores_and_status() {
    if !available() {
        return;
    }
    let dir = fixture("rays.hl", "wasm-render");
    check(&dir);
    controls(&dir);
    stale_image(&dir);
}

#[test]
fn wasm_render_signed_payouts_and_source_binding() {
    if !available() {
        return;
    }
    let dir = fixture("../regressions/wasm-payouts.hl", "wasm-payouts");
    check(&dir);
    let mut m = manifest(&dir);
    m["artifact"]["command"]["sampling"] = serde_json::json!("c_0_sampling_1");
    fs::write(
        dir.join("pkg/MANIFEST.json"),
        serde_json::to_vec(&m).unwrap(),
    )
    .unwrap();
    let (code, out, err) = audit(&dir, "changed");
    assert_ne!(code, 0);
    assert!(format!("{out}{err}").contains("sampling"), "{out} {err}");
}
