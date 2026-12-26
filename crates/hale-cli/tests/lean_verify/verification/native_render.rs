//! A command that renders by sampling, on Linux x86-64 and macOS ARM64.
//! The source proof is the one a Wasm32 package has: the sweep, its
//! trace and the projection of `main` onto it. Here the linked `main`
//! is read by the native rendering reader. The start of the runtime,
//! the header lines and the teardown run on numbers. A cell is read
//! once, with its draws as inputs, and the code between cells once, as
//! the tests it makes on the loop counters. The theorem is that this
//! reading prints the header and, for every cell and every value of a
//! draw, the same summand as the source.
//!
//! The standalone members are separate roots: `main` has them inlined,
//! and its bytes are changed below with theirs left as they are.
use super::*;
use std::fmt::Write;
use std::process::Command;

fn audit(dir: &Path, name: &str) -> (i32, String, String) {
    run(
        &[
            "ingest-lean",
            "--fold-imports",
            "--package",
            "pkg",
            "--artifact",
            "app",
            "-o",
            name,
        ],
        dir,
    )
}

/// Build the fixture and have the kernel check its linked package.
fn verify(dir: &Path) {
    let mut build = vec!["build", "main.hl", "--lean-derive", "-o", "app"];
    build.extend(tuning(true));
    let (code, out, err) = run(&build, dir);
    assert_eq!(code, 0, "{out} {err}");
    let (code, out, err) = run(
        &[
            "verify",
            "main.hl",
            "--lean-derive",
            "--lean",
            "pkg",
            "--lean-artifact",
            "app",
            "--check-lean",
            "pkg",
        ],
        dir,
    );
    assert_eq!(code, 0, "{out} {err}");
}

fn check(dir: &Path) {
    verify(dir);
    let meta = manifest(dir);
    let a = &meta["artifact"];
    let command = &a["command"];
    assert_eq!(command["theorem"], "command_rendered", "{a}");
    assert_eq!(command["sampling"], meta["sampling"][0]["theorem"]);
    assert_eq!(command["evidence"], "instruction-semantics");
    // What the reading is conditional on is in the row: the runtime's
    // guard words read zero, and the draws and the lines succeed.
    let requires = command["requires"].to_string();
    for premise in ["quiescent runtime", "successful bounded draws", "successful puts"] {
        assert!(requires.contains(premise), "{command}");
    }
    assert_eq!(
        command["open"],
        serde_json::json!([
            "generator_distribution",
            "host_implementation",
            "runtime_implementation"
        ])
    );
    assert!(command["draw"].is_u64() && command["cell"].is_u64(), "{command}");
    assert_eq!(a["coverage"]["whole_program"], false);
    assert!(a["coverage"]["open_command"].is_null(), "{a}");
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

/// The reader applied to an image with changed bytes of `main`, and to
/// changed read-only data, in the package the compiler wrote. Each
/// change is one the source does not make, and the same comparison that
/// accepts the linked file refuses it.
fn controls(dir: &Path) {
    let pkg = dir.join("pkg");
    let artifact = fs::read_to_string(pkg.join("Artifact.lean")).unwrap();
    let (_, rhs) = artifact
        .split_once("def renderedMachine : Option HaleRaster.Execution :=")
        .unwrap();
    let (rhs, _) = rhs.split_once("theorem command_rendered").unwrap();
    assert_eq!(rhs.matches("commandImage").count(), 1);
    assert_eq!(rhs.matches("renderData").count(), 1);
    // The bytes of `main` are the image's third field: a number whose
    // lowest byte is the first.
    let (_, image) = artifact
        .split_once("def commandImage : HaleCommand.Image := ⟨")
        .unwrap();
    let mut fields = image.splitn(4, ',');
    let size: usize = fields.nth(1).unwrap().trim().parse().unwrap();
    let hex = fields.next().unwrap().trim().strip_prefix("0x").unwrap();
    let code: Vec<u8> = (0..size)
        .map(|i| {
            let end = hex.len() - 2 * i;
            u8::from_str_radix(&hex[end - 2..end], 16).unwrap()
        })
        .collect();
    let mut test = format!(
        "import Artifact
set_option maxRecDepth 8192
open HaleRaster
def readImage (im : HaleCommand.Image) (data : List (Nat × Nat × Nat)) := {}
def valid {{k : Nat}} {{d : HaleIR.Sampling.Sweep k}} {{s : HaleIR.Body k}}
    (_ : HaleIR.Sampling.Rendered d s) (im : HaleCommand.Image) (data : List (Nat × Nat × Nat)) :=
  (readImage im data).any (agrees d s)
/-- The data with one byte changed in a text, wherever a block of it
    covers that byte. The text is found as the start of a block. -/
def retext (text bytes slot mask : Nat) (data : List (Nat × Nat × Nat)) :=
  match data.find? fun (_, _, v) => v % 2^(8*bytes) == text with
  | some (a0, _, _) => data.map fun (a, n, v) =>
      if a ≤ a0 + slot && a0 + slot < a + n then (a, n, v ^^^ (mask <<< (8 * (a0 + slot - a))))
      else (a, n, v)
  | none => []
example : valid c_0_sampling_0_output commandImage renderData = true := by decide +kernel
example : (retext 0x3250 3 1 1 renderData).length = renderData.length := by decide +kernel
example : (retext 0x0a646c6c25 6 3 0x11 renderData).length = renderData.length := by decide +kernel
-- `P2` becomes `P3`, and the format's signed decimal an unsigned one.
example : valid c_0_sampling_0_output commandImage (retext 0x3250 3 1 1 renderData) = false := by
  decide +kernel
example : valid c_0_sampling_0_output commandImage (retext 0x0a646c6c25 6 3 0x11 renderData) = false := by
  decide +kernel
",
        rhs.replace("commandImage", "im").replace("renderData", "data")
    );
    let mut change = |part: &[u8], slot: usize, value: u8, what: &str| {
        let pos = code
            .windows(part.len())
            .rposition(|w| w == part)
            .unwrap_or_else(|| panic!("no instruction for: {what}"))
            + slot;
        let mask = code[pos] ^ value;
        assert_ne!(mask, 0);
        writeln!(
            test,
            "-- {what}
example : valid c_0_sampling_0_output
    {{commandImage with code := commandImage.code ^^^ ({mask} <<< {shift})}} renderData = false := by
  decide +kernel",
            shift = pos * 8
        )
        .unwrap();
    };
    if cfg!(target_arch = "aarch64") {
        // MOV W0,#4 before the last draw.
        change(&[0x80, 0, 0x80, 0x52], 0, 0x60, "the last draw has a smaller support");
        // CMP X10,#16.
        change(&[0x5f, 0x41, 0, 0xf1], 1, 0x45, "a summand tests against another bound");
        // CMP X21,#8.
        change(&[0xbf, 0x22, 0, 0xf1], 1, 0x1e, "a row is left out");
        // ADD X23,X8,X23 after the last draw.
        change(&[0x17, 1, 0x17, 0x8b], 2, 0x08, "the sum loses the earlier draws");
        // STR X23,[SP].
        change(&[0xf7, 3, 0, 0xf9], 1, 0x07, "the sum is stored where the print does not read");
    } else {
        // MOV EDI,4.
        change(&[0xbf, 4, 0, 0, 0], 1, 3, "every draw has a smaller support");
        // CMP RDI,17.
        change(&[0x48, 0x83, 0xff, 0x11], 3, 0x12, "a summand tests against another bound");
        // CMP R12,8.
        change(&[0x49, 0x83, 0xfc, 0x08], 3, 7, "a row is left out");
        // ADD R14,RSI.
        change(&[0x49, 0x01, 0xf6], 0, 0x4d, "the sum loses the draw it adds");
        // MOV RSI,R14.
        change(&[0x4c, 0x89, 0xf6], 2, 0xfe, "the print is given the counter of the draws");
    }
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

/// A row that names another first instruction of the cell. With the
/// linked file, the audit finds the cell again there and the row does
/// not agree. Without it, the audit rebuilds the reader's application
/// from the row, and the theorem in the package is not about that
/// application.
fn foreign_cell(dir: &Path) {
    let original = fs::read(dir.join("pkg/MANIFEST.json")).unwrap();
    let mut m = manifest(dir);
    let cell = m["artifact"]["command"]["cell"].as_u64().unwrap();
    m["artifact"]["command"]["cell"] = serde_json::json!(cell + 4);
    fs::write(
        dir.join("pkg/MANIFEST.json"),
        serde_json::to_vec(&m).unwrap(),
    )
    .unwrap();
    let (code, out, err) = audit(dir, "moved");
    assert_ne!(code, 0, "{out} {err}");
    assert!(
        format!("{out}{err}").contains("linked sampling input mismatch"),
        "{out} {err}"
    );
    let (code, out, err) = run(
        &["ingest-lean", "--fold-imports", "--package", "pkg", "-o", "unbound"],
        dir,
    );
    assert_ne!(code, 0, "{out} {err}");
    assert!(
        format!("{out}{err}").contains("could not confirm sampling inventory"),
        "{out} {err}"
    );
    assert!(!dir.join("moved/coverage.json").exists());
    assert!(!dir.join("unbound/coverage.json").exists());
    fs::write(dir.join("pkg/MANIFEST.json"), original).unwrap();
}

/// A package whose read-only data is not the linked file's. The last
/// block of the data is cut by a byte, which no line of the header
/// reads, so the theorem still holds of the package's own data and
/// every dependency is as it was. The audit finds the data again in
/// the file and refuses the package.
fn foreign_data(dir: &Path) {
    let digest = |bytes: &[u8]| -> String {
        openssl::sha::sha256(bytes)
            .iter()
            .map(|x| format!("{x:02x}"))
            .collect()
    };
    let proof = dir.join("pkg/Artifact.lean");
    let content = fs::read_to_string(&proof).unwrap();
    let (head, data) = content
        .split_once("def renderData : List (Nat × Nat × Nat) := ")
        .unwrap();
    let (data, tail) = data.split_once('\n').unwrap();
    let cut = data.rfind(",256,0x0").expect("a block of 256 bytes");
    let edited = format!(
        "{head}def renderData : List (Nat × Nat × Nat) := {},255,0x0{}\n{tail}",
        &data[..cut],
        &data[cut + 8..]
    );
    fs::write(proof, &edited).unwrap();
    let mut m = manifest(dir);
    m["files"]["Artifact.lean"] = digest(edited.as_bytes()).into();
    fs::write(
        dir.join("pkg/MANIFEST.json"),
        serde_json::to_vec(&m).unwrap(),
    )
    .unwrap();
    let (code, out, err) = audit(dir, "foreign");
    assert_ne!(code, 0, "{out} {err}");
    assert!(
        format!("{out}{err}")
            .contains("could not match the supplied linked file to the imported command image"),
        "{out} {err}"
    );
    assert!(!dir.join("foreign/coverage.json").exists());
}

/// The ray tracer: read, audited, and the audit's refusals.
fn read_and_audited() {
    let dir = fixture("rays.hl", "native-render");
    check(&dir);
    // The reader's own steps on code written by hand: what a cell is
    // taken to have written to the stack, and where the reading of the
    // code between cells ends.
    check_examples(
        &dir,
        if cfg!(target_arch = "aarch64") {
            "native-raster-arm"
        } else {
            "native-raster-sys"
        },
    );
    // The numerical contract of a cell, on shades written by hand,
    // against the exact scene of this package's own sweep.
    check_examples(&dir, "raster-numeric");
    foreign_cell(&dir);
    foreign_data(&dir);
}

/// The ray tracer with changed bytes, each a reading by the kernel.
fn changed() {
    let dir = fixture("rays.hl", "native-render-changes");
    verify(&dir);
    controls(&dir);
}

/// An unrelated example: signed payouts, three draws a cell, thirteen
/// rows of nine. A row bound to another sweep is refused.
fn payouts() {
    let dir = fixture("../regressions/wasm-payouts.hl", "native-payouts");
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

// On Linux the three are tests of their own: the runner there ends a
// test at eight minutes, and each has several readings by the kernel.
#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
#[test]
fn a_linked_render_is_read_cell_by_cell_and_held_to_the_source_sweep() {
    if lake().is_none() {
        return;
    }
    read_and_audited();
}

#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
#[test]
fn a_changed_linked_render_is_refused_by_the_reading_that_accepts_the_file() {
    if lake().is_none() {
        return;
    }
    changed();
}

#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
#[test]
fn a_linked_render_of_signed_payouts_is_bound_to_its_own_sweep() {
    if lake().is_none() {
        return;
    }
    payouts();
}

// On macOS ARM64 they are one test, one after another. The job that
// checks ARM64 packages runs this binary's tests as threads of one
// process on a machine with 7 GB, and at its peak each of the three has
// the kernel hold about 4 GB. No limit ends a long test there.
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
#[test]
fn a_linked_render_is_read_cell_by_cell_and_held_to_the_source_sweep() {
    if lake().is_none() {
        return;
    }
    read_and_audited();
    changed();
    payouts();
    // The commands with workers hold about 3 GB each.
    super::native_crew::linked();
}
