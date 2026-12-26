//! Commands whose cells are computed by several workers, as Wasm32
//! modules. There are no threads: `main` calls one worker after another.
//! It is read up to the first time it drains the bus, for the workers it
//! starts, the words of their loci, the handler it registers and the
//! zeros of the image. The workers and the handler are read as the
//! native ones are, and the theorem is the same.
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
        "app.wasm",
        "-o",
        name,
    ];
    let (code, out, err) = run(&args, dir);
    (code, format!("{out} {err}"))
}

/// The fixture without its placement, which wasm32 refuses, built and
/// checked by the kernel and audited against the module.
fn check(name: &str, what: &str, workers: usize) -> PathBuf {
    let dir = fixture(name, what);
    let path = dir.join("main.hl");
    let source = fs::read_to_string(&path).unwrap();
    let plain: String = source
        .split_inclusive('\n')
        .filter(|l| !l.trim_start().starts_with("placement"))
        .collect();
    assert_ne!(plain, source);
    fs::write(&path, plain).unwrap();
    let target = ["main.hl", "--target", "wasm32", "--lean-derive"];
    let build = [&["build"], &target[..], &["-o", "app.wasm"]].concat();
    let (code, out, err) = run(&build, &dir);
    assert_eq!(code, 0, "{out} {err}");
    let package = [
        "--lean",
        "pkg",
        "--lean-artifact",
        "app.wasm",
        "--check-lean",
        "pkg",
    ];
    let verify = [&["verify"], &target[..], &package].concat();
    let (code, out, err) = run(&verify, &dir);
    assert_eq!(code, 0, "{out} {err}");
    let meta = manifest(&dir);
    let a = &meta["artifact"];
    let command = &a["command"];
    assert_eq!(command["theorem"], "command_rendered", "{a}");
    assert_eq!(command["observation"], "any_schedule_sampled_image");
    assert_eq!(
        command["code"]["workers"].as_array().unwrap().len(),
        workers
    );
    // What `main` does before the first drain is read, not assumed.
    let requires = command["requires"].to_string();
    for premise in [
        "one thread",
        "delivered at most once",
        "one message at a time",
        "none of the module's data",
        "successful bounded draws",
    ] {
        assert!(requires.contains(premise), "{premise}: {command}");
    }
    assert!(!requires.contains("main starts"), "{command}");
    let open = command["open"].to_string();
    for item in [
        "main_after_it_first_drains_the_bus",
        "every_message_is_delivered",
        "runtime_implementation",
    ] {
        assert!(open.contains(item), "{item}: {command}");
    }
    assert_eq!(a["coverage"]["whole_program"], false);
    let (code, text) = audit(&dir, "graph");
    assert_eq!(code, 0, "{text}");
    assert!(text.contains(" 0 flagged"), "{text}");
    dir
}

/// What a definition of the package is, as text.
fn value<'a>(artifact: &'a str, name: &str) -> &'a str {
    let (_, text) = artifact.split_once(&format!("def {name} :")).unwrap();
    let (_, text) = text.split_once(":=").unwrap();
    text.split("\n\n").next().unwrap()
}

/// The readers applied to changed modules. The comparison that accepts
/// the linked one refuses each, and two of them in the kernel too.
fn controls(dir: &Path) {
    let bytes = fs::read(dir.join("app.wasm")).unwrap();
    let artifact = fs::read_to_string(dir.join("pkg/Artifact.lean")).unwrap();
    let on = |name: &str| {
        value(&artifact, name)
            .replace("artifactBytes", "b")
            .replace("crewMain", "(launch b)")
    };
    let mut test = format!(
        "import Artifact
set_option maxRecDepth 8192
set_option maxHeartbeats 6000000
open HaleRaster.Crew
def spec {{k : Nat}} {{d : HaleIR.Sampling.Sweep k}} {{s : HaleIR.Body k}}
    (_ : HaleIR.Sampling.Rendered d s) := s
def launch (b : HaleWasm.Bytes) := {}
def first (b : HaleWasm.Bytes) : Bool :=
  ({}).any (·.matches sweep_0_0 (spec c_0_sampling_0_output) 2 sweep_0_0_crew_0)
def second (b : HaleWasm.Bytes) : Bool :=
  ({}).any (·.matches sweep_0_0 (spec c_0_sampling_0_output) 2 sweep_0_0_crew_1)
def handler (b : HaleWasm.Bytes) : Bool :=
  ({}).any (·.matches sweep_0_0 2 sweep_0_0_crew)
#guard first artifactBytes && second artifactBytes && handler artifactBytes
",
        on("crewMain"),
        on("crewThread_0"),
        on("crewThread_1"),
        on("crewCollector"),
    );
    let mut change = |what: &str, reading: &str, part: &[u8], slot: usize, to: u8, kernel: bool| {
        // The first is in `run`, the handler or `main`. The private
        // functions after them have the summand too, and nothing here
        // calls those.
        let pos = bytes
            .windows(part.len())
            .position(|w| w == part)
            .unwrap_or_else(|| panic!("no instruction for: {what}"))
            + slot;
        let mask = bytes[pos] ^ to;
        assert_ne!(mask, 0);
        let module = format!(
            "{{artifactBytes with data := artifactBytes.data ^^^ ({mask} <<< {})}}",
            pos * 8
        );
        writeln!(test, "-- {what}\n#guard !{reading} {module}").unwrap();
        if kernel {
            writeln!(
                test,
                "example : {reading} {module} = false := by decide +kernel"
            )
            .unwrap();
        }
    };
    // The worker. The operands are signed LEB128.
    change(
        "a draw has a smaller support",
        "first",
        &[0x42, 4, 0x10],
        1,
        3,
        true,
    );
    change(
        "a summand tests against another bound",
        "first",
        &[0x42, 25, 0x55],
        1,
        20,
        false,
    );
    change(
        "a column is left out",
        "first",
        &[0x42, 11, 0x52],
        1,
        9,
        false,
    );
    change(
        "the total is sent as a coordinate",
        "first",
        &[0x7c, 0x37, 3, 24],
        3,
        16,
        false,
    );
    change(
        "a send under another subject number",
        "first",
        &[0x20, 18, 0x41, 0, 0x20, 17],
        3,
        1,
        false,
    );
    // The handler.
    change(
        "the sum goes to the next cell",
        "handler",
        &[0x41, 8, 0x6a, 0x22, 5],
        1,
        16,
        true,
    );
    change(
        "the message is taken from the cell",
        "handler",
        &[0x29, 3, 0, 0x7c, 0x37, 3, 0],
        3,
        0x7d,
        false,
    );
    change(
        "the image is printed a message late",
        "handler",
        &[0x42, 0xc0, 0, 0x52],
        1,
        0xc1,
        false,
    );
    // The command.
    change(
        "the second worker has the first one's field",
        "second",
        &[0x42, 1, 0x37, 3, 8],
        1,
        0,
        false,
    );
    change(
        "the handler is registered under another number",
        "first",
        &[0x41, 0, 0x20, 8, 0x20, 6],
        1,
        1,
        false,
    );
    change(
        "another function is registered",
        "handler",
        &[0x41, 0x89, 0x80, 0x80, 0x80, 0, 0x6a],
        1,
        0x88,
        false,
    );
    change(
        "the image does not start at zero",
        "handler",
        &[0x41, 0, 0x41, 0x80, 4, 0x10],
        1,
        1,
        false,
    );
    change(
        "a text of the header is another",
        "handler",
        b"P2\0",
        1,
        b'3',
        false,
    );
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
}

/// Rows and packages that are not about the module.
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
    // The same audit without the file: a Wasm32 crew's inputs come from its
    // row, and the package holds the module.
    let bare = |name: &str, reason: &str| {
        let out = format!("{name}-bare");
        let args = [
            "ingest-lean",
            "--fold-imports",
            "--package",
            "pkg",
            "-o",
            &out,
        ];
        let (code, out_, err) = run(&args, dir);
        let text = format!("{out_} {err}");
        assert_ne!(code, 0, "{text}");
        assert!(text.contains(reason), "{name} without the file: {text}");
        assert!(!dir.join(&out).join("coverage.json").exists());
    };
    let mut m = manifest(dir);
    m["artifact"]["command"]["code"]["handler"] = "__hwrap_Other_add".into();
    refused(&m, "renamed", "linked crew input mismatch");
    bare("renamed", "linked crew input mismatch");
    let mut m: serde_json::Value = serde_json::from_slice(&original).unwrap();
    m["artifact"]["command"]["requires"]
        .as_array_mut()
        .unwrap()
        .remove(1);
    refused(&m, "shorter", "linked crew contract mismatch");
    // More than the message limit changes no reading, so the theorems
    // hold, of an application of the reader that is not the compiler's.
    let mut m: serde_json::Value = serde_json::from_slice(&original).unwrap();
    let proof = dir.join("pkg/Artifact.lean");
    let content = fs::read_to_string(&proof).unwrap();
    let limit = "sweep_0_0.domain 4 [1,0,2] 64\n";
    assert_eq!(content.matches(limit).count(), 2);
    let edited = content.replacen(limit, "sweep_0_0.domain 4 [1,0,2] 65\n", 1);
    fs::write(&proof, &edited).unwrap();
    let digest: String = openssl::sha::sha256(edited.as_bytes())
        .iter()
        .map(|x| format!("{x:02x}"))
        .collect();
    m["files"]["Artifact.lean"] = digest.into();
    refused(
        &m,
        "limit",
        "could not match the supplied Wasm file to imported artifactBytes",
    );
    bare(
        "limit",
        "could not match the Wasm crew's definitions to its row",
    );
}

fn available() -> bool {
    lake().is_some()
        && ["wasm-ld", "wasm-ld-18"]
            .iter()
            .any(|s| Command::new(s).arg("--version").output().is_ok())
}

/// Two workers share the rows of an image.
#[test]
fn workers_that_share_rows_print_only_allowed_images() {
    if available() {
        let dir = check("ray_crew.hl", "wasm-crew-rows", 2);
        // Addresses the reader forms, on words written by hand.
        check_examples(&dir, "wasm-crew-bounds");
        // Workers that shade in floating point, each cell's draws shared
        // in three ways, against the exact scene of this package's sweep.
        super::native_crew::shaded(&dir);
        check_examples(&dir, "fleet-numeric");
        controls(&dir);
        foreign(&dir);
        fs::remove_dir_all(dir).unwrap();
    }
}

/// Three workers share the draws of signed claims. The compiler unrolls
/// a loop over the cells, so they start at several places.
#[test]
fn workers_that_share_draws_print_only_allowed_images() {
    if available() {
        let dir = check("claim_crew.hl", "wasm-crew-draws", 3);
        super::native_crew::shaded(&dir);
        // The same for the source's own split of six draws, four, one and
        // one, and two others, against the claims' exact scene.
        check_examples(&dir, "fleet-numeric-claims");
        fs::remove_dir_all(dir).unwrap();
    }
}
