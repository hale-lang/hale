//! Commands whose cells are computed by pinned workers, on Linux x86-64
//! and macOS ARM64. The source proof has a crew: tasks, a collector and
//! a reference. Here the code of each thread and of the collector's
//! handler is read from the linked file. The theorem is that every image
//! the threads and the handler can print, in any order of their steps,
//! is one the reference allows. What starts the threads and carries the
//! messages is named in the row as an assumption.
use super::*;
use std::fmt::Write;
use std::process::Command;

fn audit(dir: &Path, name: &str) -> (i32, String) {
    let args = [
        "ingest-lean",
        "--fold-imports",
        "--package",
        "pkg",
        "--artifact",
        "app",
        "-o",
        name,
    ];
    let (code, out, err) = run(&args, dir);
    (code, format!("{out} {err}"))
}

/// Build the fixture, have the kernel check its linked package, and
/// audit the package against the file.
fn check(dir: &Path, workers: usize) {
    // For the portable CPU, so the bytes that are changed below are there
    // on every machine.
    let build = [
        "build",
        "main.hl",
        "--lean-derive",
        "--target-cpu",
        "portable",
        "-o",
        "app",
    ];
    let (code, out, err) = run(&build, dir);
    assert_eq!(code, 0, "{out} {err}");
    let verify = [
        "verify",
        "main.hl",
        "--lean-derive",
        "--lean",
        "pkg",
        "--lean-artifact",
        "app",
        "--check-lean",
        "pkg",
    ];
    let (code, out, err) = run(&verify, dir);
    assert_eq!(code, 0, "{out} {err}");
    let meta = manifest(dir);
    let a = &meta["artifact"];
    let command = &a["command"];
    assert_eq!(command["theorem"], "command_rendered", "{a}");
    assert_eq!(command["observation"], "any_schedule_sampled_image");
    assert_eq!(
        command["code"]["threads"].as_array().unwrap().len(),
        workers
    );
    let requires = command["requires"].to_string();
    assert!(command["code"]["subject"].is_u64(), "{command}");
    for premise in [
        "under the named subject number",
        "starts each named thread once",
        "delivered at most once",
        "one message at a time",
        "with the arguments they are given",
        "successful bounded draws",
    ] {
        assert!(requires.contains(premise), "{premise}: {command}");
    }
    let open = command["open"].to_string();
    for item in [
        "entry_that_starts_the_workers",
        "thread_after_its_last_message",
        "every_message_is_delivered",
        "runtime_implementation",
    ] {
        assert!(open.contains(item), "{item}: {command}");
    }
    assert_eq!(a["coverage"]["whole_program"], false);
    assert!(a["coverage"]["open_command"].is_null(), "{a}");
    let (code, text) = audit(dir, "graph");
    assert_eq!(code, 0, "{text}");
    assert!(text.contains(" 0 flagged"), "{text}");
}

/// The bytes of a definition that is an image.
fn code(artifact: &str, name: &str) -> Vec<u8> {
    let (_, image) = artifact
        .split_once(&format!("def {name} : HaleCommand.Image :="))
        .unwrap();
    let mut fields = image.trim_start().trim_start_matches('⟨').splitn(4, ',');
    let size: usize = fields.nth(1).unwrap().trim().parse().unwrap();
    let hex = fields.next().unwrap().trim().strip_prefix("0x").unwrap();
    (0..size)
        .map(|i| {
            let end = hex.len() - 2 * i;
            u8::from_str_radix(&hex[end - 2..end], 16).unwrap()
        })
        .collect()
}

/// What a definition of the package is, as text.
fn value<'a>(artifact: &'a str, name: &str) -> &'a str {
    let (_, text) = artifact.split_once(&format!("def {name} :")).unwrap();
    let (_, text) = text.split_once(":=").unwrap();
    text.split("\n\n").next().unwrap()
}

/// The readers applied to changed code, in the package the compiler
/// wrote. The comparison that accepts the linked file refuses each. The
/// readings are evaluated, and the first of each list by the kernel too.
fn controls(dir: &Path) {
    let artifact = fs::read_to_string(dir.join("pkg/Artifact.lean")).unwrap();
    let mut test = format!(
        "import Artifact
open HaleRaster.Crew
def spec {{k : Nat}} {{d : HaleIR.Sampling.Sweep k}} {{s : HaleIR.Body k}}
    (_ : HaleIR.Sampling.Rendered d s) := s
def thread (enters runs : HaleCommand.Image) (order : List Nat) : Bool :=
  ({}).any (·.matches sweep_0_0 (spec c_0_sampling_0_output) 2 sweep_0_0_crew_0)
def handler (im : HaleCommand.Image) (order : List Nat) : Bool :=
  ({}).any (·.matches sweep_0_0 2 sweep_0_0_crew)
#guard thread crewEntry_0 crewRun_0 crewOrder
#guard handler crewHandler crewOrder
-- The other worker's thread: it has the same code and other fields.
#guard !thread crewEntry_1 crewRun_0 crewOrder
-- The words of a message in another order.
#guard !thread crewEntry_0 crewRun_0 crewOrder.reverse
#guard !handler crewHandler crewOrder.reverse
",
        value(&artifact, "crewThread_0")
            .replace("crewEntry_0", "enters")
            .replace("crewRun_0", "runs")
            .replace("crewOrder", "order"),
        value(&artifact, "crewCollector")
            .replace("crewHandler", "im")
            .replace("crewOrder", "order"),
    );
    let mut change = |name: &str, part: &[u8], slot: usize, to: u8, kernel: bool, what: &str| {
        let bytes = code(&artifact, name);
        let pos = bytes
            .windows(part.len())
            .rposition(|w| w == part)
            .unwrap_or_else(|| panic!("no instruction for: {what}"))
            + slot;
        let mask = bytes[pos] ^ to;
        assert_ne!(mask, 0);
        let image = format!(
            "{{{name} with code := {name}.code ^^^ ({mask} <<< {})}}",
            pos * 8
        );
        let reading = match name {
            "crewHandler" => format!("handler {image} crewOrder"),
            "crewRun_0" => format!("thread crewEntry_0 {image} crewOrder"),
            _ => format!("thread {image} crewRun_0 crewOrder"),
        };
        writeln!(test, "-- {what}\n#guard !{reading}").unwrap();
        if kernel {
            writeln!(test, "example : {reading} = false := by decide +kernel").unwrap();
        }
    };
    let (run, entry, handler) = ("crewRun_0", "crewEntry_0", "crewHandler");
    if cfg!(target_arch = "aarch64") {
        // ADD X9,X10,X9 and STR X9,[X8,#8].
        change(
            handler,
            &[0x49, 1, 9, 0x8b],
            2,
            0x1f,
            true,
            "the cell loses what it held",
        );
        change(
            handler,
            &[9, 5, 0, 0xf9],
            1,
            9,
            false,
            "the sum goes to the next cell",
        );
        // CMP X8,#64.
        change(
            handler,
            &[0x1f, 1, 1, 0xf1],
            1,
            5,
            false,
            "the image is printed a message late",
        );
        // MOV W0,#4.
        change(
            run,
            &[0x80, 0, 0x80, 0x52],
            0,
            0x60,
            true,
            "a draw has a smaller support",
        );
        // CMP X8,#25.
        change(
            run,
            &[0x1f, 0x65, 0, 0xf1],
            1,
            0x61,
            false,
            "a summand tests against another bound",
        );
        // CMP X23,#7.
        change(
            run,
            &[0xff, 0x1e, 0, 0xf1],
            1,
            0x1a,
            false,
            "a column is left out",
        );
        // STR X28,[SP,#56].
        change(
            run,
            &[0xfc, 0x1f, 0, 0xf9],
            1,
            0x1b,
            false,
            "the total is sent as a coordinate",
        );
        // MOV W1,WZR.
        change(
            run,
            &[0xe1, 3, 0x1f, 0x2a],
            0,
            0xe2,
            false,
            "a send under no known subject",
        );
        // STR XZR,[X19,#8].
        change(
            entry,
            &[0x7f, 6, 0, 0xf9],
            1,
            0x0a,
            false,
            "the worker's field is not stored",
        );
    } else {
        // ADD [RBX+RAX*8+8],RCX.
        change(
            handler,
            &[0x48, 1, 0x4c, 0xc3, 8],
            4,
            0x10,
            true,
            "the sum goes to the next cell",
        );
        // CMP RAX,64.
        change(
            handler,
            &[0x48, 0x83, 0xf8, 0x40],
            3,
            0x41,
            false,
            "the image is printed a message late",
        );
        // MOV EDI,4.
        change(
            run,
            &[0xbf, 4, 0, 0, 0],
            1,
            3,
            true,
            "a draw has a smaller support",
        );
        // CMP RDI,17.
        change(
            run,
            &[0x48, 0x83, 0xff, 0x11],
            3,
            0x12,
            false,
            "a summand tests against another bound",
        );
        // CMP R14,7.
        change(
            run,
            &[0x49, 0x83, 0xfe, 7],
            3,
            6,
            false,
            "a column is left out",
        );
        // MOV [RSP+64],RBX.
        change(
            run,
            &[0x48, 0x89, 0x5c, 0x24, 0x40],
            4,
            0x38,
            false,
            "the total is sent as a coordinate",
        );
        // XOR ESI,ESI.
        change(
            run,
            &[0x31, 0xf6],
            1,
            0xff,
            false,
            "a send under no known subject",
        );
        // MOV QWORD [RBX+8],0.
        change(
            entry,
            &[0x48, 0xc7, 0x43, 8, 0, 0, 0, 0],
            4,
            1,
            false,
            "the worker has the other's field",
        );
    }
    // The entry writes again after it set the field `first`: a narrower
    // store into the field's upper half, and a store that is not to the
    // locus. Each leaves the field unknown to the reading.
    let bytes = self::code(&artifact, entry);
    let mut rewrite = |part: &[u8], at: usize, to: &[u8], what: &str| {
        let pos = bytes
            .windows(part.len())
            .position(|w| w == part)
            .unwrap_or_else(|| panic!("no instruction for: {what}"))
            + at;
        let mask: String = (0..to.len())
            .map(|i| format!("({} <<< {})", bytes[pos + i] ^ to[i], (pos + i) * 8))
            .collect::<Vec<_>>()
            .join(" + ");
        let reading =
            format!("thread {{{entry} with code := {entry}.code ^^^ ({mask})}} {run} crewOrder");
        writeln!(test, "-- {what}\n#guard !{reading}").unwrap();
        writeln!(test, "example : {reading} = false := by decide +kernel").unwrap();
    };
    if cfg!(target_arch = "aarch64") {
        // STP X0,X8,[X19,#0x98] after STR XZR,[X19,#8], with W8 = 1.
        let stp = [0x60, 0xa2, 0x09, 0xa9];
        rewrite(
            &stp,
            0,
            &[0x68, 0x0e, 0, 0xb9],
            "STR W8,[X19,#12]: one in the field's upper half",
        );
        rewrite(
            &stp,
            0,
            &[0x88, 2, 0, 0xf9],
            "STR X8,[X20]: a store that is not to the locus",
        );
    } else {
        // MOV RDI,R14 after MOV QWORD [RBX+8],0.
        let set = [0x48, 0xc7, 0x43, 8, 0, 0, 0, 0, 0x4c, 0x89, 0xf7];
        rewrite(
            &set,
            8,
            &[0x89, 0x43, 0x0c],
            "MOV [RBX+12],EAX: into the field's upper half",
        );
        rewrite(
            &set,
            8,
            &[0x41, 0x89, 6],
            "MOV [R14],EAX: a store that is not to the locus",
        );
    }
    fs::write(dir.join("Changes.lean"), test).unwrap();
    let result = Command::new(lake().unwrap())
        .args(["env", "lean", "-M", "8000", "-j1", "../Changes.lean"])
        .current_dir(dir.join("pkg"))
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{} {}",
        String::from_utf8_lossy(&result.stdout),
        String::from_utf8_lossy(&result.stderr)
    );
}

/// Rows and packages that are not about the linked file.
fn foreign(dir: &Path) {
    let path = dir.join("pkg/MANIFEST.json");
    let original = fs::read(&path).unwrap();
    let refused = |m: &serde_json::Value, name: &str, reason: &str| {
        fs::write(&path, serde_json::to_vec(m).unwrap()).unwrap();
        let (code, text) = audit(dir, name);
        assert_ne!(code, 0, "{text}");
        assert!(text.contains(reason), "{name}: {text}");
        assert!(!dir.join(name).join("coverage.json").exists());
    };
    let mut m = manifest(dir);
    let cell = &mut m["artifact"]["command"]["code"]["threads"][0]["cells"][0];
    *cell = (cell.as_u64().unwrap() + 4).into();
    refused(&m, "moved", "linked crew input mismatch");
    // A row that leaves out an assumption.
    let mut m: serde_json::Value = serde_json::from_slice(&original).unwrap();
    m["artifact"]["command"]["requires"]
        .as_array_mut()
        .unwrap()
        .remove(1);
    refused(&m, "shorter", "linked crew contract mismatch");
    // Read-only data that is not the file's. No line reads the last byte,
    // so the theorems hold of the package's own data.
    let mut m: serde_json::Value = serde_json::from_slice(&original).unwrap();
    let proof = dir.join("pkg/Artifact.lean");
    let content = fs::read_to_string(&proof).unwrap();
    let (head, data) = content.split_once("def crewPrints :").unwrap();
    let (data, tail) = data.split_once("\n\n").unwrap();
    let cut = data.rfind(",256,0x0").expect("a block of 256 bytes");
    let edited = format!(
        "{head}def crewPrints :{},255,0x0{}\n\n{tail}",
        &data[..cut],
        &data[cut + 8 + 2..]
    );
    fs::write(&proof, &edited).unwrap();
    let digest: String = openssl::sha::sha256(edited.as_bytes())
        .iter()
        .map(|x| format!("{x:02x}"))
        .collect();
    m["files"]["Artifact.lean"] = digest.into();
    refused(
        &m,
        "data",
        "could not match the supplied linked file to the imported command image",
    );
}

/// A crew whose sweep has a visibility theorem carries the statement for
/// workers that shade in floating point. Both fixtures have one. The
/// statement is the same on every target: the Wasm tests check it on
/// shades written by hand.
pub(super) fn shaded(dir: &Path) {
    let m = manifest(dir);
    let crewed = m["sampling"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["output"]["crew"]["status"] == "checked")
        .unwrap();
    assert_eq!(crewed["output"]["visibility"]["status"], "checked");
    let artifact = fs::read_to_string(dir.join("pkg/Artifact.lean")).unwrap();
    assert!(artifact.contains("theorem rendered_shaded"));
}

/// The workers of `ray_crew.hl` shading each draw in binary64: the
/// integer source is verified against the linked file of a program that
/// keeps its members and its crew and computes each message's total in a
/// Float, scaled back and rounded with a half. Each message is then the
/// source's integer total of its draws, so the image is one the
/// reference allows, as for integer workers.
fn binary64() {
    let dir = fixture("ray_crew.hl", "native-crew-binary64");
    fs::copy(
        repo().join("tests/lean/verification/ray_crew_shaded.hl"),
        dir.join("shaded.hl"),
    )
    .unwrap();
    let build = [
        "build",
        "shaded.hl",
        "--lean-derive",
        "--target-cpu",
        "portable",
        "-o",
        "app",
    ];
    let (code, out, err) = run(&build, &dir);
    assert_eq!(code, 0, "{out} {err}");
    let verify = [
        "verify",
        "main.hl",
        "--lean-derive",
        "--lean",
        "pkg",
        "--lean-artifact",
        "app",
        "--check-lean",
        "pkg",
    ];
    let (code, out, err) = run(&verify, &dir);
    assert_eq!(code, 0, "{out} {err}");
    let meta = manifest(&dir);
    let command = &meta["artifact"]["command"];
    assert_eq!(command["theorem"], "command_rendered", "{command}");
    assert_eq!(command["arithmetic"], "binary64", "{command}");
    assert_eq!(command["code"]["arithmetic"], "binary64", "{command}");
    assert!(
        command["requires"]
            .to_string()
            .contains("binary64 arithmetic rounds each result to the nearest value"),
        "{command}"
    );
    let (status, text) = audit(&dir, "graph");
    assert_eq!(status, 0, "{text}");
    assert!(text.contains(" 0 flagged"), "{text}");
    package_arithmetic(&dir);
    shaded(&dir);
    // The joins the worker's reading needs, on states written by hand.
    check_examples(&dir, "native-raster-join");
    // Changed instructions of the worker, each refused.
    let artifact = fs::read_to_string(dir.join("pkg/Artifact.lean")).unwrap();
    let mut test = format!(
        "import Artifact
open HaleRaster.Crew
def spec {{k : Nat}} {{d : HaleIR.Sampling.Sweep k}} {{s : HaleIR.Body k}}
    (_ : HaleIR.Sampling.Rendered d s) := s
def thread (runs : HaleCommand.Image) : Bool :=
  ({}).any (·.matches sweep_0_0 (spec c_0_sampling_0_output) 2 sweep_0_0_crew_0)
#guard thread crewRun_0
",
        value(&artifact, "crewThread_0").replace("crewRun_0", "runs"),
    );
    let bytes = self::code(&artifact, "crewRun_0");
    let mut change = |part: &[u8], slot: usize, to: u8, kernel: bool, what: &str| {
        let pos = bytes
            .windows(part.len())
            .rposition(|w| w == part)
            .unwrap_or_else(|| panic!("no instruction for: {what}"))
            + slot;
        let mask = bytes[pos] ^ to;
        assert_ne!(mask, 0);
        let reading = format!(
            "thread {{crewRun_0 with code := crewRun_0.code ^^^ ({mask} <<< {})}}",
            pos * 8
        );
        writeln!(test, "-- {what}\n#guard !{reading}").unwrap();
        if kernel {
            writeln!(test, "example : {reading} = false := by decide +kernel").unwrap();
        }
    };
    if cfg!(target_arch = "aarch64") {
        // FMOV D1,#0.5 and FMOV D0,#10 before FCVTZS.
        change(
            &[1, 0x10, 0x6c, 0x1e],
            2,
            0x6a,
            true,
            "the print adds a quarter",
        );
        change(
            &[0, 0x90, 0x64, 0x1e],
            1,
            0x50,
            false,
            "the print scales by nine",
        );
        // FADD D10,D10,D2: the running total.
        change(
            &[0x4a, 0x29, 0x62, 0x1e],
            1,
            0x39,
            false,
            "a draw's value is taken off",
        );
        // FMOV D11,#16: the near sphere's squared radius.
        change(
            &[0x0b, 0x10, 0x66, 0x1e],
            1,
            0x30,
            false,
            "the near sphere is larger",
        );
        // LDP D9,D8,[SP,#0x70] in the epilogue becomes LDP D1,D8: `run`
        // returns with the caller's D9 not given back.
        change(
            &[0xe9, 0x23, 0x47, 0x6d],
            0,
            0xe1,
            true,
            "d9 is not given back to the caller",
        );
    } else {
        // VMULSD and VADDSD of the print's constants, then VCVTTSD2SI.
        change(
            &[0xc5, 0xfb, 0x58, 0x05],
            2,
            0x5c,
            true,
            "the print takes the half off",
        );
        change(
            &[0xc5, 0xfb, 0x59, 0x05],
            2,
            0x58,
            false,
            "the print adds ten",
        );
        // VADDSD %xmm2,%xmm0,%xmm0: the running total.
        change(
            &[0xc5, 0xfb, 0x58, 0xc2],
            2,
            0x5c,
            false,
            "a draw's value is taken off",
        );
        change(
            &[0xc4, 0xe1, 0xfb, 0x2c],
            3,
            0x2d,
            false,
            "the print rounds instead of truncating",
        );
    }
    fs::write(dir.join("Changes.lean"), test).unwrap();
    let result = Command::new(lake().unwrap())
        .args(["env", "lean", "-M", "9000", "-j1", "../Changes.lean"])
        .current_dir(dir.join("pkg"))
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{} {}",
        String::from_utf8_lossy(&result.stdout),
        String::from_utf8_lossy(&result.stderr)
    );
    fs::remove_dir_all(dir).unwrap();
}

#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
#[test]
fn threads_that_shade_in_binary64_print_only_allowed_images() {
    if lake().is_some() {
        binary64();
    }
}

/// Two threads share the rows of an image.
fn rows() {
    let dir = fixture("ray_crew.hl", "native-crew-rows");
    check(&dir, 2);
    shaded(&dir);
    controls(&dir);
    foreign(&dir);
    fs::remove_dir_all(dir).unwrap();
}

/// Three threads share the draws of signed claims. The compiler unrolls
/// the loop over the cells, so they start at several places.
fn draws() {
    let dir = fixture("claim_crew.hl", "native-crew-draws");
    check(&dir, 3);
    shaded(&dir);
    let m = manifest(&dir);
    let code = &m["artifact"]["command"]["code"]["threads"][0];
    assert!(code["cells"].as_array().unwrap().len() > 1, "{code}");
    fs::remove_dir_all(dir).unwrap();
}

#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
#[test]
fn threads_that_share_rows_print_only_allowed_images() {
    if lake().is_some() {
        rows();
    }
}

#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
#[test]
fn threads_that_share_draws_print_only_allowed_images() {
    if lake().is_some() {
        draws();
    }
}

/// The macOS ARM64 cases. `native_render` runs them after its own, one
/// after another: the runner there has 7 GB.
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
pub(super) fn linked() {
    rows();
    draws();
    binary64();
}

/// The package alone names its arithmetic: audited without the linked
/// file, a binary64 crew is accepted with its premise and refused as an
/// integer one, whose workers' theorems would have to show that no cell
/// computes in binary64.
fn package_arithmetic(dir: &Path) {
    let path = dir.join("pkg/MANIFEST.json");
    let original = fs::read(&path).unwrap();
    let bare = |name: &str| {
        let args = [
            "ingest-lean",
            "--fold-imports",
            "--package",
            "pkg",
            "-o",
            name,
        ];
        let (code, out, err) = run(&args, dir);
        (code, format!("{out} {err}"))
    };
    let (code, text) = bare("package-only");
    assert_eq!(code, 0, "{text}");
    assert!(text.contains(" 0 flagged"), "{text}");
    let mut m = manifest(dir);
    let command = &mut m["artifact"]["command"];
    command.as_object_mut().unwrap().remove("arithmetic");
    command["code"]
        .as_object_mut()
        .unwrap()
        .remove("arithmetic");
    let requires = command["requires"].as_array_mut().unwrap();
    let before = requires.len();
    requires.retain(|r| !r.to_string().contains("binary64 arithmetic rounds"));
    assert_eq!(requires.len() + 1, before, "{command}");
    fs::write(&path, serde_json::to_vec(&m).unwrap()).unwrap();
    let (code, text) = bare("integer-package");
    assert_ne!(code, 0, "{text}");
    assert!(text.contains("linked crew dependency mismatch"), "{text}");
    assert!(!dir.join("integer-package/coverage.json").exists());
    // With the file, the code it was read from says binary64 as well.
    let (code, text) = audit(dir, "integer-file");
    assert_ne!(code, 0, "{text}");
    assert!(text.contains("linked crew input mismatch"), "{text}");
    fs::write(&path, original).unwrap();
}
