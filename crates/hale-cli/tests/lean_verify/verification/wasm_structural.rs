//! Keep the closed command and the all-input member separate. The
//! whole printed word can be right even when a decoded input is wrong.
use super::*;

#[path = "wasm_structural/writers.rs"]
mod writers;
#[path = "wasm_structural/comparison.rs"]
mod comparison;
#[path = "wasm_structural/frames.rs"]
mod frames;
#[path = "wasm_structural/passes.rs"]
mod passes;
#[path = "wasm_structural/history.rs"]
mod history;
#[path = "wasm_structural/frame_reader.rs"]
mod frame_reader;
#[path = "wasm_structural/parser.rs"]
mod parser;

pub(super) fn available() -> bool {
    // Match the compiler's lookup on distributions with only lld-18.
    lake().is_some()
        && ["wasm-ld", "wasm-ld-18"].iter().any(|tool| {
            std::process::Command::new(tool)
                .arg("--version")
                .output()
                .is_ok()
        })
}

fn build(dir: &Path) {
    let (code, out, err) = run(
        &["build", "main.hl", "--target", "wasm32", "-o", "app.wasm"],
        dir,
    );
    assert_eq!(code, 0, "{out} {err}");
}

fn verify(dir: &Path) -> (i32, String, String) {
    run(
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
    )
}

// Observe the exported result itself. The usual Node launcher does
// not translate this i32 into a process exit status.
pub(super) fn execute(dir: &Path, word: i64, status: i32) {
    check_export(dir, &format!("{word}\n{status}\n"));
}

fn check_export(dir: &Path, expected: &str) {
    let js = r#"
const mod = new WebAssembly.Module(require("fs").readFileSync("app.wasm"));
const app = new WebAssembly.Instance(mod, {env: {printf(fmt, arg) {
    const memory = app.exports.memory.buffer;
    const format = Buffer.from(memory,fmt,6).toString();
    if (format === "%lld\n\0") {
        console.log(new DataView(memory).getBigInt64(arg,true).toString());
    } else {
        const bytes = Buffer.from(memory,fmt);
        console.log("diagnostic",bytes.subarray(0,bytes.indexOf(0)).toString().trim());
    }
    return 0;
}}});
console.log(app.exports.main(0,0));
"#;
    let result = std::process::Command::new("node")
        .args(["-e", js])
        .current_dir(dir)
        .output();
    if matches!(&result,Err(e) if e.kind() == std::io::ErrorKind::NotFound) {
        return;
    }
    let result = result.unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    assert_eq!(result.stdout, expected.as_bytes());
}

fn accepts(dir: &Path, word: i64) {
    build(dir);
    execute(dir, word, 0);
    let (code, out, err) = verify(dir);
    assert_eq!(code, 0, "{out} {err}");
    let m = manifest(dir);
    let a = &m["artifact"];
    let c = &a["command"];
    assert_eq!(a["profile"], "hale-command-v1");
    assert_eq!(c["theorem"], "command_checked");
    assert_eq!(c["input_frame"], "command_input");
    assert_eq!(c["prints"], "command_prints");
    assert_eq!(c["calls"], "command_calls");
    assert_eq!(c["reference_outcome"], "c_0_outcome");
    assert_eq!(c["assertions"], 1);
    assert_eq!(a["coverage"]["whole_program"], false);
    assert_eq!(a["coverage"]["model_only_ordinals"], serde_json::json!([0]));
    assert_eq!(a["bindings"], serde_json::json!([]));
    assert_eq!(a["entries"], serde_json::json!([]));

    let (code, out, err) = run(
        &[
            "ingest-lean",
            "--fold-imports",
            "--package",
            "pkg",
            "--artifact",
            "app.wasm",
            "-o",
            "graph",
        ],
        dir,
    );
    assert_eq!(code, 0, "{out} {err}");
    assert!(format!("{out}{err}").contains(" 0 flagged"), "{out} {err}");
}

fn rejects(dir: &Path) {
    let (code, out, err) = verify(dir);
    assert_ne!(code, 0, "{out} {err}");
    assert!(
        format!("{out}{err}").contains("Artifact.lean"),
        "{out} {err}"
    );
}

#[test]
fn lowered_expression_command_checks_even_the_last_invocation() {
    if !available() {
        return;
    }
    let dir = fixture("expression.hl", "wasm-pipeline");
    accepts(&dir, 17);
    // A valid package cannot be repurposed as evidence for a
    // different number of successful assertions.
    let manifest_path = dir.join("pkg/MANIFEST.json");
    let original = fs::read(&manifest_path).unwrap();
    let mut m = manifest(&dir);
    m["artifact"]["command"]["assertions"] = serde_json::json!(2);
    fs::write(&manifest_path, serde_json::to_vec(&m).unwrap()).unwrap();
    let (code, out, err) = run(
        &[
            "ingest-lean",
            "--fold-imports",
            "--package",
            "pkg",
            "--artifact",
            "app.wasm",
            "-o",
            "bad-count",
        ],
        &dir,
    );
    assert_ne!(code, 0);
    assert!(
        format!("{out}{err}").contains("could not confirm structural observations"),
        "{out} {err}"
    );
    fs::write(manifest_path, original).unwrap();

    // Redirect just the printed call to the extensionally equal
    // reference. The assertion, arithmetic and printed bytes agree.
    let path = dir.join("main.hl");
    let source = fs::read_to_string(&path).unwrap();
    let other = source.replace("println(compiled(t))", "println(interpret(t))");
    assert_ne!(source, other);
    fs::write(&path, other).unwrap();
    build(&dir);
    execute(&dir, 17, 0);
    fs::write(path, source).unwrap();
    rejects(&dir);
}

#[test]
fn structural_entry_rejects_different_data_with_the_same_print() {
    if !available() {
        return;
    }
    let dir = scratch("wasm-weights");
    let path = dir.join("main.hl");
    let source = fs::read_to_string(repo().join("tests/lean/regressions/wasm-weights.hl")).unwrap();
    fs::write(&path, &source).unwrap();
    accepts(&dir, -13);
    let file = dir.join("app.wasm");
    let original = fs::read(&file).unwrap();

    // In measure's recursive leaf, return the weight only for arena
    // address 16. Shorten the padded destroy call and keep the value
    // on the stack across it so the body and section sizes are intact.
    // The old reader mistook the root arena ID for this address.
    let mut bytes = original.clone();
    let i = bytes
        .windows(18)
        .rposition(|w| {
            w[..6] == [0x20, 1, 0x29, 0, 4, 0x21]
                && w[7] == 0x20
                && w[9] == 0x10
                && w[11..] == [0x80, 0x80, 0x80, 0, 0x20, w[6], 0x0f]
        })
        .unwrap();
    let child = bytes[i + 8];
    let destroy = bytes[i + 10] & 0x7f;
    bytes[i..i + 18].copy_from_slice(&[
        0x42, 0, 0x20, 1, 0x29, 0, 4, // zero and the leaf word
        0x20, 0, 0x41, 16, 0x47, 0x1b, // arena != 16, select
        0x20, child, 0x10, destroy, 0x0f, // destroy, return
    ]);
    fs::write(&file, bytes).unwrap();
    check_export(
        &dir,
        "diagnostic ASSERTION FAILED: %s\ndiagnostic (%lld earlier assertion(s) passed)\n1\n",
    );
    rejects(&dir);

    // The same signed word is printed. Change only main's return
    // from local.get to i32.const 1 after restoring the stack.
    let mut bytes = original.clone();
    let i = bytes
        .windows(9)
        .position(|w| w[..7] == [0x24, 0x80, 0x80, 0x80, 0x80, 0, 0x20] && w[8] == 0x0b)
        .unwrap();
    bytes[i + 6..i + 8].copy_from_slice(&[0x41, 1]);
    fs::write(&file, bytes).unwrap();
    execute(&dir, -13, 1);
    rejects(&dir);

    // Invert just the assertion branch (i64.eq to i64.ne).
    let mut bytes = original.clone();
    let i = bytes.windows(3).position(|w| w == [0x51, 0x0d, 0]).unwrap();
    bytes[i] = 0x52;
    fs::write(&file, bytes).unwrap();
    rejects(&dir);

    // An unsigned conversion is observably different on a negative word.
    let mut bytes = original;
    let i = bytes.windows(6).position(|w| w == b"%lld\n\0").unwrap();
    bytes[i + 3] = b'u';
    fs::write(&file, bytes).unwrap();
    rejects(&dir);

    // Both recursive entries still return -13. An all-input theorem
    // about either entry alone would accept this different invocation.
    let other = source
        .replace("Parcel(8)", "Parcel(9)")
        .replace("Parcel(21)", "Parcel(22)");
    assert_ne!(source, other);
    fs::write(&path, other).unwrap();
    build(&dir);
    execute(&dir, -13, 0);
    fs::write(path, source).unwrap();
    rejects(&dir);
}

#[test]
fn command_selection_preserves_search_and_independent_bindings() {
    if !available() {
        return;
    }
    let dir = scratch("wasm-structural-search");
    let packets =
        fs::read_to_string(repo().join("tests/lean/verification/packet_prefix.hl")).unwrap();
    let (claims, _) = packets.split_once("fn main()").unwrap();
    let weights = fs::read_to_string(repo().join("tests/lean/regressions/wasm-weights.hl"))
        .unwrap()
        .replace("total(l) + total(r)", "twice(total(l)) + total(r)")
        .replace("measure(l) + measure(r)", "twice(measure(l)) + measure(r)");
    // An earlier packet claim needs the search. A word function
    // reached by the recursive members has its own all-input binding.
    fs::write(
        dir.join("main.hl"),
        format!(
            "{claims}
fn twice(x: Int) -> Int {{ return x + x; }}
fn double(x: Int) -> Int {{ return x * 2; }}
group doubles = {{ twice }};
claims {{ doubled: require refines(all doubles, double); }}
{weights}"
        ),
    )
    .unwrap();
    let (code, out, err) = run(&["verify", "main.hl", "--lean", "pkg"], &dir);
    assert_ne!(code, 0, "{out} {err}");
    assert_eq!(manifest(&dir)["term_proofs"], serde_json::json!([0, 2, 3]));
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
    let (code, out, err) = verify(&dir);
    assert_eq!(code, 0, "{out} {err}");
    let m = manifest(&dir);
    assert_eq!(m["term_proofs"], serde_json::json!([0, 1, 2, 3]));
    let a = &m["artifact"];
    assert_eq!(a["bindings"].as_array().unwrap().len(), 1);
    assert_eq!(a["bindings"][0]["ordinal"], 2);
    assert_eq!(a["command"]["ordinal"], 3);
    assert_eq!(
        a["coverage"]["model_only_ordinals"],
        serde_json::json!([0, 1, 3])
    );
}

fn rejects_returned(dir: &Path) {
    let (code, out, err) = verify(dir);
    assert_ne!(code, 0, "{out} {err}");
    let report = format!("{out}{err}");
    assert!(
        report.contains("Artifact.lean")
            && report.contains("linked calls, data or printed result disagree"),
        "{report}"
    );
}

/// A checked call consumes and produces the entire image. Its scalar
/// observation may only inspect the first element.
fn returned_command(dir: &Path, answer: i64, ordinal: u32, laws: &[usize]) {
    observed_command(dir, answer, ordinal, laws, &[])
}

fn observed_command(dir: &Path, answer: i64, ordinal: u32, laws: &[usize], bindings: &[u64]) {
    let (code, out, err) = run(
        &[
            "build",
            "--lean-derive",
            "main.hl",
            "--target",
            "wasm32",
            "-o",
            "app.wasm",
        ],
        dir,
    );
    assert_eq!(code, 0, "{out} {err}");
    execute(dir, answer, 0);
    let (code, out, err) = verify(dir);
    assert_eq!(code, 0, "{out} {err}");
    let m = manifest(dir);
    let a = &m["artifact"];
    let c = &a["command"];
    assert_eq!(c["returned_values"], true);
    assert_eq!(c["ordinal"], ordinal);
    assert_eq!(c["reference_outcome"], format!("c_{ordinal}_outcome"));
    assert_eq!(a["coverage"]["whole_program"], false);
    assert_eq!(
        a["coverage"]["model_only_ordinals"],
        serde_json::json!(laws)
    );
    let linked: Vec<_> = a["bindings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|b| b["ordinal"].as_u64().unwrap())
        .collect();
    assert_eq!(linked, bindings);
    let audit = |name: &str| {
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
    };
    let (code, out, err) = audit("graph");
    assert_eq!(code, 0, "{out} {err}");
    assert!(format!("{out}{err}").contains(" 0 flagged"), "{out} {err}");
    if laws.len() == 1 {
        let mut changed = m.clone();
        changed["artifact"]["command"]
            .as_object_mut()
            .unwrap()
            .remove("returned_values");
        let path = dir.join("pkg/MANIFEST.json");
        fs::write(&path, serde_json::to_vec(&changed).unwrap()).unwrap();
        let (code, out, err) = audit("dropped");
        assert_ne!(code, 0, "{out} {err}");
        assert!(
            format!("{out}{err}").contains("returned value evidence"),
            "{out} {err}"
        );
        let mut stripped = m.clone();
        stripped["artifact"]["command"]
            .as_object_mut()
            .unwrap()
            .remove("requires");
        fs::write(&path, serde_json::to_vec(&stripped).unwrap()).unwrap();
        let (code, out, err) = audit("stripped");
        assert_ne!(code, 0, "{out} {err}");
        assert!(
            format!("{out}{err}").contains("wasm_return_evidence"),
            "{out} {err}"
        );
        fs::write(path, serde_json::to_vec(&m).unwrap()).unwrap();
    }
}

fn mutate_word(dir: &Path, bytes: &[u8], pattern: &[u8], offset: usize, value: u8) {
    let mut positions = bytes
        .windows(pattern.len())
        .enumerate()
        .filter(|(_, b)| *b == pattern);
    let (at, _) = positions.next().expect("expected instruction sequence");
    assert!(positions.next().is_none());
    let mut updated = bytes.to_vec();
    updated[at + offset] = value;
    fs::write(dir.join("app.wasm"), updated).unwrap();
}

#[test]
fn literal_run_keeps_capacity_universal() {
    if !available() {
        return;
    }
    let dir = fixture("literal_run.hl", "wasm-bounded-literals");
    build(&dir);
    check_export(&dir, "0\n");
    let (code, out, err) = verify(&dir);
    assert_eq!(code, 0, "{out} {err}");
    let m = manifest(&dir);
    let a = &m["artifact"];
    assert_eq!(a["coverage"]["model_only_ordinals"], serde_json::json!([]));
    assert_eq!(a["coverage"]["whole_program"], false);
    assert_eq!(a["bindings"].as_array().unwrap().len(), 3);
    for (ordinal, worker, arity) in [(1, "read", 3), (2, "scan", 4)] {
        let b = &a["bindings"][ordinal];
        assert_eq!(b["ordinal"], ordinal);
        assert_eq!(b["symbol"], worker);
        assert_eq!(b["prior"]["symbol"], "encode");
        let helpers = b["prior"]["helpers"]
            .as_array()
            .unwrap()
            .iter()
            .map(|h| h["symbol"].as_str().unwrap())
            .collect::<Vec<_>>();
        assert_eq!(helpers, ["seven", "eight", "nine"]);
        assert_eq!(b["initial_words"], serde_json::json!([0, 0]));
        assert_eq!(a["entries"][ordinal]["arity"], arity);
    }
    assert_eq!(a["bindings"][1]["map_size"], "c_1_map_size");
    assert_eq!(
        a["bindings"][1]["returned_bytes"],
        serde_json::json!({"word_fit":"c_1_word_fit", "tag":5, "tail":1})
    );
    assert!(a["bindings"][2].get("returned_bytes").is_none());
    assert_eq!(a["bindings"][2]["forwarded_words"], 1);
    assert_eq!(a["bindings"][2]["capacity"], "c_2_capacity");
    let b = &a["bindings"][0];
    assert_eq!(b["ordinal"], 0);
    assert_eq!(b["symbol"], "scan");
    assert_eq!(b["forwarded_words"], 1);
    assert_eq!(b["initial_words"], serde_json::json!([0, 0]));
    assert_eq!(a["entries"][0]["arity"], 4);
    assert_eq!(b["capacity"], "c_0_capacity");
    let peer = &b["reader_comparison"];
    assert_eq!(peer["symbol"], "read");
    assert_eq!(peer["initial_words"], serde_json::json!([0, 0]));
    audit_results(&dir, "app.wasm", &m, "checked", None);
    let mut altered = m.clone();
    altered["artifact"]["bindings"][0]["capacity"] = serde_json::json!("c_2_capacity");
    audit_results(
        &dir,
        "app.wasm",
        &altered,
        "another_bound",
        Some("recursive image evidence"),
    );
    let mut missing = m.clone();
    missing["artifact"]["bindings"][1]["prior"]["helpers"]
        .as_array_mut()
        .unwrap()
        .remove(1);
    audit_results(
        &dir,
        "app.wasm",
        &missing,
        "dropped_helper",
        Some("recursive image evidence"),
    );

    let mut wrong = m.clone();
    wrong["artifact"]["bindings"][2]["prior"]["helpers"][0]["symbol"] = serde_json::json!("eight");
    audit_results(
        &dir,
        "app.wasm",
        &wrong,
        "wrong_helper",
        Some("invalid writer helper"),
    );
}

#[test]
fn literal_run_checks_the_specialized_helper_bit() {
    if !available() {
        return;
    }
    let dir = fixture("literal_run.hl", "wasm-specialized-literals");
    build(&dir);
    // The ninth bit is constant only on this helper's call domain.
    let bytes = fs::read(dir.join("app.wasm")).unwrap();
    mutate_word(&dir, &bytes, &[0x42, 1, 0x37, 0, 4, 0x20, 2, 0x41, 1], 1, 0);
    let (code, out, err) = verify(&dir);
    assert_ne!(code, 0, "{out} {err}");
    assert!(
        format!("{out}{err}").contains("linked writer"),
        "{out} {err}"
    );
}

#[test]
fn linked_ramp_checks_the_peak_even_when_the_count_is_unchanged() {
    if !available() {
        return;
    }
    let dir = fixture("faders.hl", "wasm-peak-sampling");
    build(&dir);
    execute(&dir, 2, 0);
    let (code, out, err) = verify(&dir);
    assert_eq!(code, 0, "{out} {err}");
    let m = manifest(&dir);
    let b = &m["artifact"]["bindings"][0];
    assert_eq!(b["prior"]["symbol"], "animate");
    assert_eq!(b["prior"]["helpers"][0]["symbol"], "ramp");
    assert_eq!(b["symbol"], "sample");
    audit_results(&dir, "app.wasm", &m, "checked", None);

    // Change the last tick of every ramp without changing its length.
    let bytes = fs::read(dir.join("app.wasm")).unwrap();
    mutate_word(&dir, &bytes, &[0x20, 1, 0x42, 4, 0x7c, 0x37, 0, 4], 3, 5);
    execute(&dir, 2, 0);
    let (code, out, err) = verify(&dir);
    assert_ne!(code, 0, "{out} {err}");
    assert!(
        format!("{out}{err}").contains("linked writer"),
        "{out} {err}"
    );
}

#[test]
fn recursive_capacity_uses_the_forwarded_budget_after_the_bias() {
    if !available() {
        return;
    }
    let dir = fixture("shifted_readings.hl", "wasm-shifted-readings");
    build(&dir);
    check_export(&dir, "17\n19\n0\n");
    let (code, out, err) = verify(&dir);
    assert_eq!(code, 0, "{out} {err}");
    let m = manifest(&dir);
    let b = &m["artifact"]["bindings"][0];
    assert_eq!(b["forwarded_words"], 2);
    assert_eq!(b["capacity"], "c_0_capacity_arg2");
    assert_eq!(m["sequence_bounds"][0]["argument"], 2);
    assert_eq!(m["sequence_bounds"][0]["theorem"], b["capacity"]);
    audit_results(&dir, "app.wasm", &m, "checked", None);

    // Both inputs are words. Neither a moved model slot nor a relabelled
    // linked binding may turn the bias into the output bound.
    let mut moved = m.clone();
    moved["sequence_bounds"][0]["argument"] = serde_json::json!(1);
    audit_results(
        &dir,
        "app.wasm",
        &moved,
        "wrong_slot",
        Some("invalid sequence bound"),
    );
    let mut renamed = m;
    renamed["artifact"]["bindings"][0]["capacity"] = serde_json::json!("c_0_capacity");
    audit_results(
        &dir,
        "app.wasm",
        &renamed,
        "wrong_root",
        Some("recursive image evidence"),
    );
}

#[test]
fn carried_capacity_is_not_a_closed_constant() {
    if !available() {
        return;
    }
    let dir = fixture("bounded_samples.hl", "wasm-bounded-reports");
    build(&dir);
    execute(&dir, 75, 0);
    let (code, out, err) = verify(&dir);
    assert_eq!(code, 0, "{out} {err}");
    let m = manifest(&dir);
    let a = &m["artifact"];
    assert_eq!(a["coverage"]["model_only_ordinals"], serde_json::json!([]));
    assert_eq!(a["bindings"][0]["symbol"], "collect");
    audit_results(&dir, "app.wasm", &m, "checked", None);

    // Keep arity but turn a forwarded parameter into a fixed initializer.
    let mut altered = m.clone();
    let binding = &mut altered["artifact"]["bindings"][0];
    binding.as_object_mut().unwrap().remove("forwarded_words");
    binding["initial_words"] = serde_json::json!([3, 0, 0]);
    audit_results(
        &dir,
        "app.wasm",
        &altered,
        "fixed",
        Some("recursive image evidence"),
    );

    // A caller observing one complete sample won't see a missing decrement.
    let bytes = fs::read(dir.join("app.wasm")).unwrap();
    mutate_word(&dir, &bytes, &[0x42, 0x7f, 0x7c, 0x42, 0, 0x42, 0], 1, 0);
    execute(&dir, 75, 0);
    let (code, out, err) = verify(&dir);
    assert_ne!(code, 0);
    let log = format!("{out}{err}");
    assert!(
        log.contains("could not verify the linked transition"),
        "{log}"
    );
    assert!(!log.contains("recursion depth"), "{log}");
}

#[test]
fn initialized_reader_checks_control_and_carried_values() {
    if !available() {
        return;
    }
    let dir = fixture("roster.hl", "wasm-roster");
    observed_command(&dir, 1, 0, &[], &[0]);
    let m = manifest(&dir);
    let a = &m["artifact"];
    let b = &a["bindings"][0];
    assert_eq!(b["observation"], "initialized-recursive-image");
    assert_eq!(b["symbol"], "assemble");
    assert_eq!(b["initial_words"], serde_json::json!([4, 0]));
    assert_eq!(a["entries"][0]["arity"], 3);

    let mut wrong = m.clone();
    wrong["artifact"]["bindings"][0]["initial_words"][0] = serde_json::json!(8);
    audit_results(
        &dir,
        "app.wasm",
        &wrong,
        "wrong_init",
        Some("recursive image evidence"),
    );

    let mut wrong = m.clone();
    wrong["artifact"]["bindings"][0]["structural_worker"] = b["structural_reference"].clone();
    audit_results(
        &dir,
        "app.wasm",
        &wrong,
        "wrong_worker",
        Some("missing worker dependency"),
    );

    // Counting teams cannot detect a corrupted leader or a different
    // control word that happens to take the same branch on this input.
    let bytes = fs::read(dir.join("app.wasm")).unwrap();
    for (pattern, offset, new) in [
        (&[0x29, 0, 4, 0x10][..], 0, 0x31),
        (&[0x42, 12, 0x20, 3, 0x10][..], 1, 13),
    ] {
        mutate_word(&dir, &bytes, pattern, offset, new);
        execute(&dir, 1, 0);
        rejects(&dir);
    }
}

fn retained_round_trip(dir: &Path, reader: &str) {
    let m = manifest(dir);
    let group = &m["artifact"]["partial_groups"][0];
    assert_eq!(group["ordinal"], 1);
    assert_eq!(group["members"].as_array().unwrap().len(), 1);
    assert_eq!(group["unbound"].as_array().unwrap().len(), 1);
    let row = &group["members"][0];
    assert_eq!(row["symbol"], reader);
    assert_eq!(row["prior"]["symbol"], "encode");
    let report: serde_json::Value =
        serde_json::from_slice(&fs::read(dir.join("graph/coverage.json")).unwrap()).unwrap();
    assert_eq!(report["package"]["claim_rows"][1]["partial_group"], *group);
    assert_eq!(
        report["package"]["claim_rows"][1]["bindings"],
        serde_json::json!([])
    );
    assert!(report["roots"]
        .as_array()
        .unwrap()
        .contains(&row["theorem"]));
}

#[test]
fn wasm_follows_both_stored_length_readers_and_a_discarded_word() {
    if !available() {
        return;
    }
    let source =
        fs::read_to_string(repo().join("tests/lean/verification/length_stream.hl")).unwrap();
    let (definitions, _) = source.split_once("fn main()").unwrap();
    for reader in ["direct", "fast"] {
        let dir = scratch(&format!("wasm-length-{reader}"));
        let path = dir.join("main.hl");
        let src = format!(
            "{definitions}
fn main() {{
    let end = Codes {{ node: Code::End }};
    let data = Codes {{ node: Code::More(12817, Codes {{ node: Code::More(65535, end) }}) }};
    println(tag({reader}(data)));
}}
"
        );
        fs::write(&path, &src).unwrap();
        if reader == "direct" {
            returned_command(&dir, 12817, 1, &[0, 1]);
            retained_round_trip(&dir, "scalar");
        } else {
            observed_command(&dir, 12817, 1, &[1], &[0]);
            retained_round_trip(&dir, "packed");
            let m = manifest(&dir);
            let b = &m["artifact"]["bindings"][0];
            assert_eq!(b["symbol"], "packed");
            assert_eq!(b["initial_words"], serde_json::json!([0, 0, 0, 0]));
            let bound = &m["structural_projections"][0]["reader_bound"];
            assert_eq!(bound["input_per_output"], 4);
            assert_eq!(bound["theorem"], "c_0_consumption");
            assert_eq!(b["reader_bound"], bound["theorem"]);
            let mut wrong = m.clone();
            wrong["structural_projections"][0]["reader_bound"]["input_per_output"] =
                serde_json::json!(5);
            audit_results(
                &dir,
                "app.wasm",
                &wrong,
                "wrong_consumption",
                Some("could not confirm linked reference or structural observations"),
            );
            // This valid command never takes the corrupt branch. Change
            // only the worker's corrupt result to the truncated tag.
            let bytes = fs::read(dir.join("app.wasm")).unwrap();
            mutate_word(&dir, &bytes, &[0x41, 3, 0x36, 2, 0, 0x0c], 1, 2);
            execute(&dir, 12817, 0);
            rejects(&dir);
            // Only the second word changes. The command prints the first.
            fs::write(&path, src.replace("More(65535, end)", "More(65534, end)")).unwrap();
            let (code, out, err) = run(
                &[
                    "build",
                    "--lean-derive",
                    "main.hl",
                    "--target",
                    "wasm32",
                    "-o",
                    "app.wasm",
                ],
                &dir,
            );
            assert_eq!(code, 0, "{out} {err}");
            execute(&dir, 12817, 0);
            fs::write(path, src).unwrap();
            rejects_returned(&dir);
        }
    }
}

#[test]
fn wasm_preserves_truncated_and_corrupt_length_results() {
    if !available() {
        return;
    }
    let source =
        fs::read_to_string(repo().join("tests/lean/verification/length_stream.hl")).unwrap();
    let (definitions, _) = source.split_once("fn main()").unwrap();
    for (input, answer) in [("cut", -2), ("bad", -3)] {
        let dir = scratch(&format!("wasm-length-{input}"));
        let suffix = if input == "bad" {
            "    let bad = Octets { node: Octet::Next(254, Octets { node: Octet::Next(88, Octets { node: Octet::Next(1, cut) }) }) };"
        } else {
            ""
        };
        fs::write(
            dir.join("main.hl"),
            format!(
                "{definitions}
fn main() {{
    let cut = Octets {{ node: Octet::Next(17, Octets {{ node: Octet::End }}) }};
{suffix}
    println(tag(compact({input})));
}}
"
            ),
        )
        .unwrap();
        observed_command(&dir, answer, 0, &[1], &[0]);
    }
}

#[test]
fn wasm_rejects_a_wrong_returned_list_even_if_the_observer_repairs_it() {
    if !available() {
        return;
    }
    let dir = fixture("stop_sheet.hl", "wasm-returned-list");
    returned_command(&dir, 162435, 0, &[0]);

    // Keep all dependency edges, a valid printed result and a matching
    // file digest. An i32 return must still pass the outgoing heap check.
    let artifact = dir.join("pkg/Artifact.lean");
    let original = fs::read_to_string(&artifact).unwrap();
    let manifest = manifest(&dir);
    for (name, before, after) in [
        (
            "report",
            "(some fromSource)",
            "(some (fun c => c.resultType == 127 || fromSource c))",
        ),
        (
            "fromSource",
            "commandCalls.any (answers c)",
            "(c.resultType == 127 || commandCalls.any (answers c))",
        ),
    ] {
        assert_eq!(original.matches(before).count(), 1);
        let changed = original.replace(before, after);
        fs::write(&artifact, &changed).unwrap();
        let digest: String = openssl::sha::sha256(changed.as_bytes())
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        let mut m = manifest.clone();
        m["files"]["Artifact.lean"] = digest.into();
        let (code, out, err) = audit_methods(&dir, "app.wasm", &m, name);
        assert_ne!(code, 0, "{out} {err}");
        let reason = format!("Wasm returned-value inspection mismatch for WasmCommand.{name}");
        assert!(format!("{out}{err}").contains(&reason), "{out} {err}");
    }
    fs::write(artifact, original).unwrap();
    fs::write(dir.join("pkg/MANIFEST.json"), manifest.to_string()).unwrap();

    let path = dir.join("main.hl");
    let src = fs::read_to_string(&path).unwrap();
    let (functions, _) = src.split_once("group sheets").unwrap();
    let (_, main) = src.split_once("fn main()").unwrap();
    let foreign = format!("{functions}fn main(){main}")
        .replace("at + by, onePass", "at + by + 1, onePass")
        .replace("seen * 100 + at)", "seen * 100 + at - 1)");
    fs::write(&path, foreign).unwrap();
    build(&dir);
    execute(&dir, 162435, 0);
    fs::write(path, src).unwrap();
    rejects_returned(&dir);
}

// A changed observer can typecheck and preserve all field types. The
// audit must reconstruct the individual slots from the imported family.
fn reject_swapped_image(dir: &Path) {
    let m = manifest(dir);
    let f = &m["artifact"]["bindings"][0]["function"];
    let pkg = dir.join("pkg");
    let audit = fs::read_to_string(repo().join("lean/Verification/CheckMap.lean")).unwrap();
    let probe = format!(
        "import Lean
import Main
{audit}
open HaleIR.Equations0
def swapped : D2 → HaleWasm.Heap.Image
  | .c0 => .node 0 []
  | .c1 a b tail => .node 1 [.word b, .word a, .ref (swapped tail)]
run_cmd Lean.Elab.Command.liftTermElabM do
  checkImage `swapped `LinkedMap0_{f}.entry `HaleWasm.Heap.Spine.Entry.output"
    );
    fs::write(dir.join("ImageCheck.lean"), probe).unwrap();
    let result = std::process::Command::new(lake().unwrap())
        .current_dir(&pkg)
        .args(["env", "lean", "../ImageCheck.lean"])
        .output()
        .unwrap();
    let log = format!(
        "{}{}",
        String::from_utf8_lossy(&result.stdout),
        String::from_utf8_lossy(&result.stderr)
    );
    assert!(
        !result.status.success() && log.contains("incorrect recursive image"),
        "{log}"
    );
}

#[test]
fn wasm_fixed_stream_checks_symbols_and_widths_on_both_paths() {
    if !available() {
        return;
    }
    let source =
        fs::read_to_string(repo().join("tests/lean/verification/fixed_stream.hl")).unwrap();
    let (definitions, _) = source.split_once("fn main()").unwrap();
    for reader in ["roundtrip", "fast"] {
        let dir = scratch(&format!("wasm-fixed-{reader}"));
        let path = dir.join("main.hl");
        // The high bits of both octets are unrelated to the coding width.
        // The linked encoder can read only the low byte of each slot.
        let src = format!(
            "{definitions}
fn main() {{
    let high = Octets {{ node: Input::Byte(400, Octets {{ node: Input::End }}) }};
    let xs = Octets {{ node: Input::Byte(399, high) }};
    println(total({reader}(xs)));
}}
"
        );
        // The fast build retains readTotal, but not read. A substring
        // of an observer name cannot supply the missing second reader.
        let src = src.replace("total(", "readTotal(");
        fs::write(&path, &src).unwrap();
        if reader == "fast" {
            // The optimized member and its copy survive with the full
            // signature. Neither round-trip wrapper has a linked entry.
            observed_command(&dir, 24, 1, &[1], &[0]);
            retained_round_trip(&dir, "optimized");
            let mut m = manifest(&dir);
            let a = &m["artifact"];
            assert_eq!(a["bindings"][0]["map_size"], "c_0_map_size");
            let optimized = &a["partial_groups"][0]["members"][0];
            assert_eq!(optimized["map_size"], "c_1_map_size");
            let projections = &m["structural_projections"];
            assert_eq!(projections[0]["map_size"]["overhead"], 0);
            assert_eq!(projections[1]["map_size"]["overhead"], 1);
            // Dropping the final end-of-block token leaves the same
            // decoder, input, and command. Recheck the actual bound.
            m["structural_projections"][1]["map_size"]["overhead"] = serde_json::json!(0);
            audit_results(
                &dir,
                "app.wasm",
                &m,
                "dropped_marker",
                Some("could not confirm linked reference or structural observations"),
            );
            reject_swapped_image(&dir);
            let path = dir.join("app.wasm");
            let mut module = fs::read(&path).unwrap();
            // Change only the symbol for reserved prefixes. Neither
            // literal in main exercises the altered arm.
            let mut reserved = module.clone();
            let positions = reserved
                .windows(4)
                .enumerate()
                .filter_map(|(i, op)| (op == [0x42, 0x80, 4, 0x21]).then_some(i))
                .collect::<Vec<_>>();
            assert_eq!(positions.len(), 1);
            reserved[positions[0] + 1] = 0x81;
            fs::write(&path, reserved).unwrap();
            execute(&dir, 24, 0);
            let (code, out, err) = verify(&dir);
            let log = format!("{out}{err}");
            assert_ne!(code, 0, "{log}");
            assert!(log.contains("Artifact.lean"), "{log}");
            assert!(
                !log.contains("linked calls, data or printed result disagree"),
                "{log}"
            );

            // A word load has the same result type and immediate format
            // as i64.load8_u. Its high bytes change the encoded symbols.
            let loads: Vec<_> = module
                .windows(3)
                .enumerate()
                .filter_map(|(i, op)| (op == [0x31, 0, 4]).then_some(i))
                .collect();
            assert_eq!(loads.len(), 1);
            module[loads[0]] = 0x29;
            fs::write(path, module).unwrap();
            execute(&dir, 16, 0);
            rejects_returned(&dir);
        } else {
            returned_command(&dir, 24, 1, &[0, 1]);
            retained_round_trip(&dir, "read");
        }
    }
}

#[test]
fn routed_fields_keep_full_words_and_ignored_channels() {
    if !available() {
        return;
    }
    let dir = fixture("sensor_channels.hl", "wasm-sensor-channels");
    build(&dir);
    execute(&dir, 2, 0);
    let (code, out, err) = verify(&dir);
    assert_eq!(code, 0, "{out} {err}");
    let m = manifest(&dir);
    let a = &m["artifact"];
    assert_eq!(a["coverage"]["model_only_ordinals"], serde_json::json!([]));
    let [row] = a["bindings"].as_array().unwrap().as_slice() else {
        panic!("expected one binding: {a}");
    };
    assert_eq!(row["observation"], "recursive-image");
    assert_eq!(row["symbol"], "collect");
    audit_results(&dir, "app.wasm", &m, "channels", None);

    let bytes = fs::read(dir.join("app.wasm")).unwrap();
    // The observer only counts records. Replace XOR by OR in the
    // second field, then separately delete a bit of the first field.
    mutate_word(&dir, &bytes, &[0x85, 0x37, 0, 0], 0, 0x84);
    execute(&dir, 2, 0);
    rejects(&dir);
    mutate_word(&dir, &bytes, &[0x42, 0xff, 1, 0x83, 0x84, 0x37], 1, 0xfe);
    execute(&dir, 2, 0);
    rejects(&dir);
}

#[test]
fn unsigned_halfword_loads_preserve_the_exact_slot_and_width() {
    if !available() {
        return;
    }
    let dir = fixture("headers.hl", "wasm-halfword-headers");
    build(&dir);
    check_export(&dir, "0\n");
    let (code, out, err) = verify(&dir);
    assert_eq!(code, 0, "{out} {err}");
    let m = manifest(&dir);
    let a = &m["artifact"];
    assert_eq!(a["coverage"]["model_only_ordinals"], serde_json::json!([]));
    let [layout, length, accepted] = a["bindings"].as_array().unwrap().as_slice() else {
        panic!("expected three bindings: {a}");
    };
    assert_eq!(layout["observation"], "recursive-image");
    assert_eq!(layout["symbol"], "encode");
    assert_eq!(length["symbol"], "extract");
    assert_eq!(accepted["symbol"], "mismatches");
    for row in [length, accepted] {
        assert_eq!(row["observation"], "composed-recursive-image");
        assert_eq!(row["prior"]["symbol"], "encode");
    }
    assert!(length.get("returned_bytes").is_none());
    assert_eq!(accepted["returned_bytes"]["word_fit"], "c_2_word_fit");
    audit_results(&dir, "app.wasm", &m, "halfwords", None);
    let mut moved = m.clone();
    moved["artifact"]["bindings"][2]["returned_bytes"]["tail"] = serde_json::json!(0);
    audit_results(
        &dir,
        "app.wasm",
        &moved,
        "wrong_tail",
        Some("recursive image evidence"),
    );

    let bytes = fs::read(dir.join("app.wasm")).unwrap();
    // The command supplies two nonnegative, 16-bit values. Loading
    // all 64 bits agrees there but would spill bits into the complement.
    let load = [0x33, 0, 4, 0x21];
    mutate_word(&dir, &bytes, &load, 0, 0x29);
    check_export(&dir, "0\n");
    rejects(&dir);
}

#[test]
fn a_halfword_at_a_computed_address_cannot_change_inputs() {
    if !available() {
        return;
    }
    let dir = fixture("sensor_channels.hl", "wasm-halfword-inputs");
    let path = dir.join("main.hl");
    // Route the second sensor's low 16 bits to the middle channel.
    // LLVM computes its address by adding 12 before a zero-offset load.
    let src = fs::read_to_string(&path)
        .unwrap()
        .replace("b & 255", "a & 255")
        .replace("255 & b", "255 & a")
        .replace("a ^ b", "b & 65535");
    fs::write(path, src).unwrap();
    build(&dir);
    execute(&dir, 2, 0);
    let (code, out, err) = verify(&dir);
    assert_eq!(code, 0, "{out} {err}");
    let m = manifest(&dir);
    let a = &m["artifact"];
    assert_eq!(a["coverage"]["model_only_ordinals"], serde_json::json!([]));
    assert_eq!(a["bindings"][0]["symbol"], "collect");
    audit_results(&dir, "app.wasm", &m, "channels", None);

    // Only the number of readings is printed. The proofs must still
    // reject the other sensor, byte truncation and signed extension.
    let bytes = fs::read(dir.join("app.wasm")).unwrap();
    let load = [0x41, 12, 0x6a, 0x33, 0, 0];
    for (at, value) in [(1, 4), (3, 0x31), (3, 0x32)] {
        mutate_word(&dir, &bytes, &load, at, value);
        execute(&dir, 2, 0);
        rejects(&dir);
    }
}

#[test]
fn aligned_header_checks_include_arbitrary_malformed_pairs() {
    if !available() {
        return;
    }
    let dir = fixture("split_headers.hl", "wasm-split-headers");
    build(&dir);
    check_export(&dir, "0\n");
    let (code, out, err) = verify(&dir);
    assert_eq!(code, 0, "{out} {err}");
    let m = manifest(&dir);
    let a = &m["artifact"];
    assert_eq!(a["coverage"]["model_only_ordinals"], serde_json::json!([]));
    let [bad, length, accepted] = a["bindings"].as_array().unwrap().as_slice() else {
        panic!("expected three bindings: {a}");
    };
    assert_eq!(bad["observation"], "recursive-image");
    assert_eq!(bad["symbol"], "mismatches");
    assert_eq!(length["symbol"], "extract");
    assert_eq!(accepted["symbol"], "mismatches");
    for row in [length, accepted] {
        assert_eq!(row["observation"], "composed-recursive-image");
        assert_eq!(row["prior"]["symbol"], "encode");
    }
    audit_results(&dir, "app.wasm", &m, "headers", None);

    // XOR and OR agree on every complementary pair, and even on the
    // malformed example in main. Two high bytes with a shared set bit
    // distinguish them, so the arbitrary reader proof must fail.
    let bytes = fs::read(dir.join("app.wasm")).unwrap();
    mutate_word(
        &dir,
        &bytes,
        &[0x85, 0x42, 8, 0x86, 0x42, 0x80, 0xfe, 3],
        0,
        0x84,
    );
    check_export(&dir, "0\n");
    rejects(&dir);
}

#[test]
fn recursive_map_requires_every_field_even_when_main_only_counts() {
    if !available() {
        return;
    }
    let dir = fixture("score_adjustment.hl", "wasm-map");
    build(&dir);
    execute(&dir, 2, 0);
    let (code, out, err) = verify(&dir);
    assert_eq!(code, 0, "{out} {err}");
    let m = manifest(&dir);
    let a = &m["artifact"];
    assert_eq!(a["coverage"]["model_only_ordinals"], serde_json::json!([]));
    assert_eq!(a["bindings"][0]["observation"], "recursive-image");
    assert_eq!(a["bindings"][0]["symbol"], "adjust");
    assert!(a.get("command").is_none());
    audit_results(&dir, "app.wasm", &m, "accepted", None);

    for (dest, path, bad) in [
        (
            "wrong_reference",
            "/artifact/bindings/0/structural_reference",
            serde_json::json!(99),
        ),
        (
            "wrong_symbol",
            "/artifact/bindings/0/copier",
            serde_json::json!("adjust"),
        ),
        (
            "wrong_premise",
            "/artifact/entries/0/requires",
            serde_json::json!("none"),
        ),
        (
            "wrong_role",
            "/artifact/bindings/0/theorem",
            a["entries"][0]["refinement"].clone(),
        ),
    ] {
        let mut altered = m.clone();
        *altered.pointer_mut(path).unwrap() = bad;
        audit_results(
            &dir,
            "app.wasm",
            &altered,
            dest,
            Some("recursive image evidence"),
        );
    }

    // Neither a wrong adjustment nor a damaged copy changes the count.
    // In the copy turn the full-width load back into a low-byte read.
    let path = dir.join("app.wasm");
    let original = fs::read(&path).unwrap();
    for (pattern, offset, replacement) in [
        (&[0x42, 7, 0x7c, 0x37, 0, 4][..], 1, 8),
        (&[0x29, 0, 4][..], 0, 0x31),
    ] {
        let mut changed = original.clone();
        let matches = changed
            .windows(pattern.len())
            .enumerate()
            .filter_map(|(i, bytes)| (bytes == pattern).then_some(i))
            .collect::<Vec<_>>();
        assert_eq!(matches.len(), 1);
        changed[matches[0] + offset] = replacement;
        fs::write(&path, changed).unwrap();
        execute(&dir, 2, 0);
        rejects(&dir);
    }
}

#[test]
fn nested_scratch_requires_the_latest_copy_and_matching_release() {
    if !available() {
        return;
    }
    // Compare a direct constructor with the equivalent linked code
    // from factoring it into a helper. The optimizer inlines the helper
    // but retains both scratch scopes and both calls to the copier.
    let dir = fixture("score_adjustment.hl", "wasm-nested-copy");
    let path = dir.join("main.hl");
    let direct = fs::read_to_string(&path).unwrap();
    let factored = direct
        .replace(
            "fn adjust(",
            "fn push(x: Int, t: Results) -> Results {
    return Results { node: ResultRow::Rank(x, t) };
}

fn adjust(",
        )
        .replace(
            "Results { node: ResultRow::Rank((x & 255) + 7, adjust(rest)) }",
            "push((x & 255) + 7, adjust(rest))",
        );
    fs::write(&path, factored).unwrap();
    build(&dir);
    fs::write(path, direct).unwrap();
    execute(&dir, 2, 0);
    let (code, out, err) = verify(&dir);
    assert_eq!(code, 0, "{out} {err}");
    let m = manifest(&dir);
    let a = &m["artifact"];
    assert_eq!(a["bindings"][0]["symbol"], "adjust");
    assert_eq!(a["bindings"][0]["observation"], "recursive-image");
    assert!(a.get("command").is_none());
    audit_results(&dir, "app.wasm", &m, "nested", None);

    let bytes = fs::read(dir.join("app.wasm")).unwrap();
    // Both changes leave the printed count intact. Feed the original
    // wrapper to the outer copy, then separately return the inner copy.
    mutate_word(&dir, &bytes, &[0x0b, 0x20, 3, 0x20, 0, 0x10], 2, 1);
    execute(&dir, 2, 0);
    rejects(&dir);
    mutate_word(&dir, &bytes, &[0x80, 0x80, 0x80, 0, 0x20, 0, 0x0b], 5, 3);
    execute(&dir, 2, 0);
    rejects(&dir);
    // Destroy the outer handle at the inner release.
    mutate_word(&dir, &bytes, &[0x21, 3, 0x20, 6, 0x10], 3, 2);
    rejects(&dir);
}

fn window_modules(tag: &str) -> PathBuf {
    let dir = scratch(tag);
    let modules = dir.join("deflate");
    fs::create_dir(&modules).unwrap();
    for entry in fs::read_dir(repo().join("tests/lean/verification/deflate")).unwrap() {
        let file = entry.unwrap();
        fs::copy(file.path(), modules.join(file.file_name())).unwrap();
    }
    dir
}

#[test]
fn wasm_window_reads_overlapping_copies_and_a_nested_bit_tape() {
    if !available() {
        return;
    }
    let dir = window_modules("wasm-window");
    // The second copy reads the first one. The tape occurs only inside
    // a boundary, which the expander does not include in the result.
    fs::write(
        dir.join("main.hl"),
        r#"import "./deflate" as wire { Plan, Action, Tape, Bit, status, windowed, windowSpec };
group expansions = { windowed };
claims { expansion: require refines(all expansions, windowSpec); }
fn main() {
    let tape = Tape { node: Bit::Next(1, Tape { node: Bit::End }) };
    let end = Plan { node: Action::Boundary(tape) };
    let reuse = Plan { node: Action::Copy(1, Plan { node: Action::Copy(1, end) }) };
    let input = Plan { node: Action::Literal(65, reuse) };
    println(status(windowed(input, 3, 1)));
}
"#,
    )
    .unwrap();
    returned_command(&dir, 0, 0, &[0]);
    check_examples(&dir, "wasm-returned");
}
#[test]
fn wasm_checks_a_folded_error_at_its_only_observer() {
    if !available() {
        return;
    }
    let dir = window_modules("wasm-window-error");
    let src = r#"import "./deflate" as wire { Octets, Item, status, fullCopy, fusedCopy, copyOutcome };
group distances = { fullCopy, fusedCopy };
claims { distance: require refines(all distances, copyOutcome); }
fn main() {
    let history = Octets { node: Item::More(65, Octets { node: Item::End }) };
    println(status(fusedCopy(history, 2, 1, 0)));
}
"#;
    let path = dir.join("main.hl");
    fs::write(&path, src).unwrap();
    // A distance beyond the window takes precedence over zero room.
    // The optimizer can fold the whole producer into main.
    returned_command(&dir, 4, 0, &[0]);
    assert!(manifest(&dir)["artifact"]["command"]["consumer_if_inlined"].is_number());

    // Build a different error and have the observer hide the change.
    // With the original equations the incoming tag must still match.
    let shared = dir.join("deflate/shared.hl");
    let original = fs::read_to_string(&shared).unwrap();
    let changed = original.replace("ResultCode::Header -> 2,", "ResultCode::Header -> 4,");
    assert_ne!(original, changed);
    fs::write(&shared, changed).unwrap();
    fs::write(
        &path,
        r#"import "./deflate" as wire { Output, ResultCode, status };
fn main() {
    println(status(Output { node: ResultCode::Header }));
}
"#,
    )
    .unwrap();
    build(&dir);
    execute(&dir, 4, 0);
    fs::write(shared, original).unwrap();
    fs::write(path, src).unwrap();
    rejects_returned(&dir);
}

fn zlib_frame(tag: &str) -> PathBuf {
    let dir = window_modules(tag);
    let source = fs::read_to_string(repo().join("tests/lean/verification/zlib.hl")).unwrap();
    let (definitions, _) = source.split_once("fn main()").unwrap();
    let definitions = definitions.replacen("    Octets,", "    Octets,\n    Item,", 1);
    fs::write(
        dir.join("main.hl"),
        format!(
            "{definitions}
fn main() {{
    let end = Octets {{ node: Item::End }};
    println(status(inflate(put(136, end), 2)));
}}
"
        ),
    )
    .unwrap();
    dir
}

#[test]
fn wasm_frame_preserves_the_separate_window_law_and_module_limit() {
    if !available() {
        return;
    }
    let dir = zlib_frame("wasm-zlib");
    // The invalid header never reaches a copy. Expansion and the
    // window-size calculation have separate all-input bindings.
    observed_command(&dir, 2, 8, &[0, 1, 2, 3, 4, 5, 6, 8, 9, 11, 12], &[10, 7]);
    let m = manifest(&dir);
    let stream = &m["artifact"]["bindings"][1];
    assert_eq!(stream["observation"], "stateful-recursive-image");
    assert_eq!(stream["capacity"], "c_7_capacity");
    assert_eq!(stream["forwarded_words"], 2);
    assert_eq!(stream["state"]["arity"], 1);
    assert!(stream["state"].get("word").is_none());
    // The linked reader sees the parser output, even for inputs where
    // the outer delivery function selects a header error instead.
    let transfer = &m["artifact"]["byte_transfers"][0];
    assert_eq!(transfer["binding"], stream["theorem"]);
    let uses = transfer["source_calls"].as_array().unwrap();
    assert_eq!(uses.len(), 2);
    assert!(uses.iter().all(|s| s["scope"] == "source"));
    // The reader law still takes arbitrary plans. At these two uses
    // the parser itself supplies the required literal invariant.
    assert_eq!(transfer["requires"][0], "conditional_word_fit");
    for site in uses {
        assert_eq!(site["prepared"]["requires"], serde_json::json!(["address_and_room_fit"]));
        assert_eq!(site["prepared"]["producer"], uses[0]["prepared"]["producer"]);
        assert!(site["prepared"]["delivery"].is_string());
        let stage = &site["prepared"]["stage"];
        assert!(stage["symbol"].as_str().unwrap().ends_with("__inspect"));
        assert_eq!(stage["forwarded_words"], 3);
        assert!(stage["theorem"].as_str().unwrap().ends_with("_through"));
        assert_eq!(stage["requires"][0], "live_immutable_reader_result");
    }
    let outer = uses.iter().find(|s| s["path"].as_array().unwrap().len() == 2).unwrap();
    frames::checks(outer, &[8]);

    // An empty-name custom section leaves execution unchanged. Count
    // all of its bytes, even though the proof never reads its payload.
    let path = dir.join("app.wasm");
    let mut bytes = fs::read(&path).unwrap();
    check_checksum_frames(&dir.join("pkg"), &bytes, &m, stream);
    let size = 65537 - bytes.len() - 4;
    assert!((16384..65536).contains(&size));
    bytes.extend([
        0,
        128 + (size & 127) as u8,
        128 + ((size >> 7) & 127) as u8,
        (size >> 14) as u8,
    ]);
    bytes.resize(65537, 0);
    fs::write(path, bytes).unwrap();
    execute(&dir, 2, 0);
    let (code, out, err) = verify(&dir);
    assert_ne!(code, 0, "{out} {err}");
    assert!(
        format!("{out}{err}").contains("exceeds the 65536 byte profile limit"),
        "{out} {err}"
    );
}

#[test]
fn fixed_stream_links_both_round_trips_and_requires_both_members() {
    if !available() {
        return;
    }
    let dir = fixture("fixed_stream.hl", "wasm-both-readers");
    build(&dir);
    check_export(&dir, "0\n");
    let (code, out, err) = verify(&dir);
    assert_eq!(code, 0, "{out} {err}");
    let m = manifest(&dir);
    let a = &m["artifact"];
    assert_eq!(a["coverage"]["model_only_ordinals"], serde_json::json!([]));
    let paths = a["bindings"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|b| b["ordinal"] == 1)
        .map(|b| {
            assert_eq!(b["observation"], "composed-recursive-image");
            assert_eq!(b["prior"]["symbol"], "encode");
            b["symbol"].as_str().unwrap()
        })
        .collect::<std::collections::BTreeSet<_>>();
    assert_eq!(
        paths,
        std::collections::BTreeSet::from(["read", "optimized"])
    );
    audit_results(&dir, "app.wasm", &m, "both", None);

    let mut missing = m.clone();
    let rows = missing["artifact"]["bindings"].as_array_mut().unwrap();
    let last = rows.iter().rposition(|b| b["ordinal"] == 1).unwrap();
    rows.remove(last);
    audit_results(&dir, "app.wasm", &missing, "dropped", Some("linked group"));
}

#[test]
fn a_missing_first_member_does_not_hide_the_second_or_complete_the_group() {
    if !available() {
        return;
    }
    let dir = fixture("ranked_scores.hl", "wasm-one-score");
    let path = dir.join("main.hl");
    let src = fs::read_to_string(&path).unwrap().replace(
        "group submissions = { grade };",
        "fn alternate(xs: Scores) -> Results { return expected(xs); }\n\
         group submissions = { alternate, grade };",
    );
    fs::write(path, src).unwrap();
    build(&dir);
    execute(&dir, 3, 0);
    let (code, out, err) = verify(&dir);
    assert_eq!(code, 0, "{out} {err}");
    let m = manifest(&dir);
    let a = &m["artifact"];
    assert_eq!(a["bindings"], serde_json::json!([]));
    assert_eq!(a["coverage"]["model_only_ordinals"], serde_json::json!([0]));
    let g = &a["partial_groups"][0];
    assert_eq!(g["ordinal"], 0);
    let row = &g["members"][0];
    assert_eq!(row["prior"]["symbol"], "classify");
    assert_eq!(row["symbol"], "award");
    audit_results(&dir, "app.wasm", &m, "only_grade", None);

    let mut promoted = m.clone();
    promoted["artifact"]["bindings"] = g["members"].clone();
    promoted["artifact"]
        .as_object_mut()
        .unwrap()
        .remove("partial_groups");
    audit_results(
        &dir,
        "app.wasm",
        &promoted,
        "promoted",
        Some("partial group proof"),
    );

    // Keep the checked member exactly as emitted. A fabricated missing
    // identity must still fail against the actual imported ReturnsLike.
    let mut forged = m.clone();
    forged["artifact"]["partial_groups"][0]["unbound"][0]["function"] = serde_json::json!(99999);
    audit_results(
        &dir,
        "app.wasm",
        &forged,
        "forged",
        Some("incorrect function identity"),
    );

    // A different footer still prints the same number of ranks.
    let bytes = fs::read(dir.join("app.wasm")).unwrap();
    mutate_word(&dir, &bytes, &[0x42, 25, 0x37, 0, 4], 1, 26);
    execute(&dir, 3, 0);
    rejects(&dir);
}

#[test]
fn composed_maps_check_the_intermediate_and_the_entire_footer() {
    if !available() {
        return;
    }
    let dir = fixture("ranked_scores.hl", "wasm-both-maps");
    build(&dir);
    execute(&dir, 3, 0);
    let (code, out, err) = verify(&dir);
    assert_eq!(code, 0, "{out} {err}");
    let m = manifest(&dir);
    let b = &m["artifact"]["bindings"][0];
    assert_eq!(b["observation"], "composed-recursive-image");
    assert_eq!(b["prior"]["symbol"], "classify");
    assert_eq!(b["symbol"], "award");
    audit_results(&dir, "app.wasm", &m, "accepted", None);

    let mut changed = m.clone();
    changed["artifact"]["bindings"][0]["prior"]["symbol"] = b["symbol"].clone();
    audit_results(
        &dir,
        "app.wasm",
        &changed,
        "wrong_stage",
        Some("missing composed stage"),
    );

    // Report length is still three. Only the rank in the final record changes.
    let bytes = fs::read(dir.join("app.wasm")).unwrap();
    mutate_word(&dir, &bytes, &[0x42, 25, 0x37, 0, 4], 1, 26);
    execute(&dir, 3, 0);
    let (code, out, err) = verify(&dir);
    assert_ne!(code, 0, "{out} {err}");
    assert!(
        format!("{out}{err}").contains("Artifact.lean"),
        "{out} {err}"
    );
}

#[test]
fn stored_lengths_link_the_full_encoding_and_initialized_readers() {
    if !available() {
        return;
    }
    let dir = fixture("length_stream.hl", "wasm-stored-both");
    build(&dir);
    check_export(&dir, "0\n");
    let (code, out, err) = verify(&dir);
    assert_eq!(code, 0, "{out} {err}");
    let m = manifest(&dir);
    let a = &m["artifact"];
    assert_eq!(a["coverage"]["model_only_ordinals"], serde_json::json!([]));
    let paths = a["bindings"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|row| row["ordinal"] == 1)
        .map(|b| {
            assert_eq!(b["observation"], "composed-recursive-image");
            assert_eq!(b["prior"]["symbol"], "encode");
            assert_eq!(b["initial_words"], serde_json::json!([0, 0, 0, 0]));
            b["symbol"].as_str().unwrap()
        })
        .collect::<std::collections::BTreeSet<_>>();
    assert_eq!(
        paths,
        std::collections::BTreeSet::from(["scalar", "packed"])
    );
    audit_results(&dir, "app.wasm", &m, "accepted", None);

    let mut missing = m.clone();
    let row = missing["artifact"]["bindings"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|row| row["ordinal"] == 1)
        .unwrap();
    row.as_object_mut().unwrap().remove("initial_words");
    audit_results(
        &dir,
        "app.wasm",
        &missing,
        "lost_initial",
        Some("invalid prior stage"),
    );

    // The scalar check compares the low field of the complement
    // with the mask. A one-bit change must lose this path.
    let bytes = fs::read(dir.join("app.wasm")).unwrap();
    mutate_word(&dir, &bytes, &[0x42, 0xff, 1, 0x52], 1, 0xfe);
    let (code, out, err) = verify(&dir);
    assert_ne!(code, 0, "{out} {err}");
    assert!(
        format!("{out}{err}").contains("could not verify the linked transition"),
        "{out} {err}"
    );
}

#[test]
fn composed_roster_checks_even_the_unobserved_team_member() {
    if !available() {
        return;
    }
    let dir = fixture("trios.hl", "wasm-team-entries");
    build(&dir);
    execute(&dir, 2, 0);
    let (code, out, err) = verify(&dir);
    assert_eq!(code, 0, "{out} {err}");
    let m = manifest(&dir);
    let b = &m["artifact"]["bindings"][0];
    assert_eq!(b["observation"], "composed-recursive-image");
    assert_eq!(b["prior"]["symbol"], "register");
    assert_eq!(b["symbol"], "assemble");
    assert_eq!(b["initial_words"], serde_json::json!([4, 0]));
    audit_results(&dir, "app.wasm", &m, "accepted", None);

    // Every leader and the printed team count survive a wrong third
    // teammate. The intermediate sequence itself has to be correct.
    let bytes = fs::read(dir.join("app.wasm")).unwrap();
    mutate_word(&dir, &bytes, &[0x42, 2, 0x7c, 0x37, 0, 4], 1, 3);
    execute(&dir, 2, 0);
    let (code, out, err) = verify(&dir);
    assert_ne!(code, 0, "{out} {err}");
    assert!(
        format!("{out}{err}").contains("Artifact.lean"),
        "{out} {err}"
    );
}

fn build_derived(dir: &Path) {
    let (code, out, err) = run(
        &[
            "build",
            "--lean-derive",
            "main.hl",
            "--target",
            "wasm32",
            "-o",
            "app.wasm",
        ],
        dir,
    );
    assert_eq!(code, 0, "{out} {err}");
}

fn build_window(dir: &Path) -> (String, String, String) {
    build_derived(dir);
    // Use the compiler's own import identity for the private checksum
    // helper. Its three i64 words have no constructor field before them.
    let Ok((_, _, _, renames, _, _, _)) = hale_frontend::frontend::collect_checkable(
        &dir.join("main.hl"),
        &hale_frontend::source::Disk,
    ) else {
        panic!("the sliding window must load");
    };
    let symbol = |name: &str| {
        &renames
            .iter()
            .find(|(path, _)| path.join("::") == name)
            .expect("imported window symbol")
            .1
    };
    (
        symbol("wire::bStep").clone(),
        format!("__hale_deep_copy.{}.shared", symbol("wire::Octets")),
        format!("__hale_deep_copy.{}.shared", symbol("wire::Output")),
    )
}

// Exercise the scalar reader directly, independently of which laws
// the emitter can compose. Reuse the checked history package's reader
// on a second, unmodified program with two recursive registers.
fn check_scalar_query(pkg: &Path) {
    let dir = window_modules("wasm-scalar-query");
    fs::copy(
        repo().join("tests/lean/verification/sliding_window.hl"),
        dir.join("main.hl"),
    )
    .unwrap();
    let (symbol, copier, output) = build_window(&dir);
    let path = dir.join("app.wasm");
    let bytes = fs::read(&path).unwrap();
    // Change only the source of the second recursive argument, so it
    // passes the decremented distance in both word positions.
    mutate_word(
        &dir,
        &bytes,
        &[0x20, 2, 0x42, 0x7f, 0x7c, 0x20, 3, 0x42, 0x7f, 0x7c, 0x10],
        6,
        2,
    );
    fs::rename(&path, dir.join("changed.wasm")).unwrap();
    // Redirect the child pointer load to the scalar field.
    mutate_word(
        &dir,
        &bytes,
        &[
            0x20, 5, 0x41, 12, 0x6a, 0x28, 0, 0, 0x20, 2, 0x42, 0x7f, 0x7c,
        ],
        3,
        4,
    );
    fs::rename(&path, dir.join("child.wasm")).unwrap();

    let operations = [
        0x20, 3, 0x42, 0xff, 1, 0x83, 0x20, 2, 0x7c, 0x42, 0xf1, 0xff, 3, 0x81, 0x20, 1, 0x7c,
        0x42, 0xf1, 0xff, 3, 0x81,
    ];
    // Unsigned rem in the inner call. Keep the outer signed operation.
    mutate_word(&dir, &bytes, &operations, 13, 0x82);
    fs::rename(&path, dir.join("unsigned.wasm")).unwrap();
    // Store the window word instead of the incoming sample.
    mutate_word(
        &dir,
        &bytes,
        &[0x22, 2, 0x20, 1, 0x37, 0, 4, 0x20, 2, 0x41, 1, 0x36, 2, 0],
        3,
        3,
    );
    fs::rename(&path, dir.join("head.wasm")).unwrap();
    // Substitute a fresh wrapper for the actual worker result. Then
    // separately copy just the worker result, leaving the head behind.
    let tail = [
        0x20, 2, 0x41, 12, 0x6a, 0x20, 4, 0x36, 0, 0, 0x20, 6, 0x20, 0, 0x10,
    ];
    mutate_word(&dir, &bytes, &tail, 6, 6);
    fs::rename(&path, dir.join("tail.wasm")).unwrap();
    mutate_word(&dir, &bytes, &tail, 11, 4);
    fs::rename(&path, dir.join("skipped.wasm")).unwrap();

    // Only the recursive copy path changes. Pass the old history, query
    // the updated one, change the key, or change the checksum operand.
    let recurse = [
        0x20, 10, 0x20, 2, 0x42, 0x7f, 0x7c, 0x20, 9, 0x20, 4, 0x20, 5, 0x20, 13,
    ];
    let query = [0x20, 7, 0x20, 6, 0x20, 0, 0x20, 3, 0x20, 11, 0x20, 4, 0x10];
    let store = [0x20, 12, 0x37, 0, 4, 0x20, 9, 0x41, 10];
    for (file, pattern, at, value) in [
        ("stale", &recurse[..], 8, 3),
        ("newHistory", &query[..], 7, 9),
        ("key", &query[..], 9, 4),
        ("checksum", &query[..], 1, 6),
        ("emitted", &store[..], 1, 11),
    ] {
        mutate_word(&dir, &bytes, pattern, at, value);
        fs::rename(&path, dir.join(format!("{file}.wasm"))).unwrap();
    }
    fs::write(dir.join("window.wasm"), bytes).unwrap();

    // A different worker prepends one reading to the original history
    // and carries a quota and a horizon. Keep both i64 arguments live.
    let sensor = fixture("ring_telemetry.hl", "wasm-history-prepend");
    let source = fs::read_to_string(sensor.join("main.hl")).unwrap();
    let (prefix, _) = source.split_once("    let s1 = sealStep").unwrap();
    fs::write(
        sensor.join("main.hl"),
        format!(
            "{prefix}    println(traceDigest(unboundedReplay(ev0, 4, 2)));
    println(traceDigest(unboundedReplay(ev0, 2, 1)));
}}
"
        ),
    )
    .unwrap();
    build_derived(&sensor);
    check_export(&sensor, "430\n322\n0\n");
    let path = sensor.join("app.wasm");
    let original = fs::read(&path).unwrap();
    // The echo is last and its lag equals the horizon. Neither dropping
    // the new head nor using the horizon for the final lookup is visible.
    let copy = [0x41, 12, 0x6a, 0x20, 2, 0x36, 0, 0, 0x20, 4, 0x20, 0, 0x10];
    let read_key = [0x20, 0, 0x20, 0, 0x20, 3, 0x20, 8, 0x10];
    for (file, pattern, at, value) in [("old", &copy[..], 9, 2), ("horizon", &read_key[..], 7, 4)] {
        mutate_word(&sensor, &original, pattern, at, value);
        check_export(&sensor, "430\n322\n0\n");
        fs::rename(&path, sensor.join(format!("{file}.wasm"))).unwrap();
    }
    // For an inlined reading the stored row, its copier and release
    // are all visible in the caller. Keep these corrupt frames under
    // the reader only. Some contain invalid pointers at execution.
    let link = [
        0x20, 6, 0x41, 12, 0x6a, 0x20, 3, 0x36, 0, 0, 0x20, 10, 0x20, 0, 0x10,
    ];
    let resume = [0x20, 7, 0x20, 2, 0x42, 0x7f, 0x7c, 0x20, 6, 0x20, 4, 0x10];
    let release = [0x21, 6, 0x20, 9, 0x10];
    for (file, pattern, at, value) in [
        ("oldLink", &link[..], 6, 7),
        ("wrongSlot", &link[..], 3, 4),
        ("skipRow", &link[..], 11, 3),
        ("release", &release[..], 3, 5),
        ("staleHistory", &resume[..], 8, 3),
        ("badRegister", &resume[..], 10, 2),
    ] {
        mutate_word(&sensor, &original, pattern, at, value);
        fs::rename(&path, sensor.join(format!("{file}.wasm"))).unwrap();
    }
    // Both observed readings are even, hiding the lost low bit.
    let mask = [0x20, 8, 0x42, 0xff, 1, 0x83, 0x22, 8, 0x37, 0, 4];
    mutate_word(&sensor, &original, &mask, 3, 0xfe);
    check_export(&sensor, "430\n322\n0\n");
    fs::rename(&path, sensor.join("mask.wasm")).unwrap();
    fs::write(&path, original).unwrap();

    // The stream reader uses the same private frame as the accumulator.
    // Compile them in one module, without changing the checked package
    // or requiring its source to have a stream claim.
    let library =
        |file: &str| fs::read_to_string(repo().join("lean/Verification").join(file)).unwrap();
    let artifact = fs::read_to_string(pkg.join("Artifact.lean")).unwrap();
    let accumulator = library("StructuralAccumulator.lean");
    let (support, _) = artifact.split_once(&accumulator).unwrap();
    let read = library("StructuralRead.lean");
    let stream = library("StructuralStream.lean");
    let checks = r#"open HaleWasm.Heap.Spine

def readBytes (file : String) : IO HaleWasm.Bytes := do
  let b ← IO.FS.readBinFile file
  return ⟨b.size, b.data.foldr (fun x n => n * 256 + x.toNat) 1⟩

def expect (label : String) (ok : Bool) : IO Unit := do
  unless ok do throw (IO.userError label)

def main (args : List String) : IO Unit := do
  let [original, changed, badChild, unsignedRem, helper, copy, head, tail, skipped,
       output, stale, newHistory, key, checksum, emitted, sensor] := args
    | throw (IO.userError "expected twelve modules, three names and a directory")
  let b ← readBytes original
  let sym := helper.toList.map Char.toNat
  let some checksumPlan := readWords b sym 3 | throw (IO.userError "missing checksum step")
  expect "helper arity" (readWords b sym 2).isNone
  let sample : List (BitVec 64) := [-65525, -65528, 261]
  let signed := act sample checksumPlan
  expect "signed remainders" (signed == some (.stop ⟨0, [some (-6)]⟩))
  expect "ordered words" (act [-4, 65522, 257] checksumPlan == some (.stop ⟨0, [some (-2)]⟩))
  expect "swapped words" (act [65522, -4, 257] checksumPlan == some (.stop ⟨0, [some 65519]⟩))
  let some mixedPlan := readWords (← readBytes unsignedRem) sym 3
    | throw (IO.userError "missing mutated helper")
  -- The inner dividend is -65523. Its unsigned residue is
  -- (2^64 - 65523) % 65521 = 50623. The outer rem_s stays signed.
  let mixed := act sample mixedPlan
  expect "unsigned inner remainder" (mixed == some (.stop ⟨0, [some (-14902)]⟩))
  expect "mutated helper cannot supply the signed word" (mixed != signed)
  let name := "windowLoad".toList.map Char.toNat
  let layout := [[], [false, true]]
  let worker : HaleWasm.Heap.Spine.Entry := ⟨"trimStep".toList.map Char.toNat, copy.toList.map Char.toNat,
    layout, layout, 1⟩
  let update := fun data => readUpdate data ("pushBounded".toList.map Char.toNat) worker
  let some originalUpdate := update b | throw (IO.userError "missing state update")
  expect "empty result" (act [41, 0] originalUpdate == some (.stop ⟨0, []⟩))
  expect "copied result" (act [41, 9] originalUpdate ==
    some (.resume [9] (some ⟨1, [some 41, none]⟩)))
  let some different := update (← readBytes head) | throw (IO.userError "missing changed head")
  expect "changed head" (act [41, 9] different == some (.resume [9] (some ⟨1, [some 9, none]⟩)))
  for file in [tail, skipped] do
    let some invalid := update (← readBytes file) | throw (IO.userError "missing changed tail")
    expect "unaffected empty result" (act [41, 0] invalid == some (.stop ⟨0, []⟩))
    expect "tail and copy" (act [41, 9] invalid).isNone
  let some p := readScalar b name layout 2 1 | throw (IO.userError "missing scalar body")
  let some q := readScalar (← readBytes changed) name layout 2 1
    | throw (IO.userError "missing mutated body")
  let some r := readScalar (← readBytes badChild) name layout 2 1
    | throw (IO.userError "missing redirected load")
  expect "child load" (act [300, 3, 8] r).isNone
  expect "arity" (readScalar b name layout 1 1).isNone
  expect "layout" (readScalar b name [[], [false, false]] 2 1).isNone
  expect "unsigned byte" (act [300, 1, 2] p == some (.stop ⟨0, [some 44]⟩))
  expect "signed distance" (act [300, -1, 2] p == some (.stop ⟨0, [some 256]⟩))
  expect "signed remaining" (act [300, 1, -2] p == some (.stop ⟨0, [some 256]⟩))
  expect "recursive arguments" (act [300, 3, 8] p == some (.resume [2, 7] none))
  expect "mutated arguments" (act [300, 3, 8] q == some (.resume [2, 2] none))
  let input := [[],[],[],[],[],[],[true],[false,true],[false,true]]
  let result := List.replicate 10 [] ++ [[false,true]]
  let entry : HaleWasm.Heap.Spine.Entry :=
    ⟨"streamCheckedWindow".toList.map Char.toNat,output.toList.map Char.toNat,input,result,5⟩
  let s : HaleWasm.Heap.Spine.Stream :=
    ⟨entry,worker,⟨name,2⟩,"pushBounded".toList.map Char.toNat,⟨sym,3⟩⟩
  expect "helper signature" (readStream b {s with word := ⟨sym,2⟩} 8).isNone
  for tag in [0,6] do
    let terminal := streamPlan b s tag
    expect "trailer" (evalStream [0,0,7,65539,3,1,0,0] terminal == some ([],.stop ⟨0,[]⟩))
    expect "checksum" (evalStream [0,0,7,65540,3,1,0,0] terminal == some ([],.stop ⟨6,[]⟩))
  let literal := streamPlan b s 7
  expect "full" (evalStream [261,0,7,10,65520,5,0,0] literal == some ([],.stop ⟨5,[]⟩))
  expect "literal" (evalStream [261,3,7,10,65520,5,0,9] literal ==
    some ([.update [261,7],.word [5,65520,261]],.resume [2,7,10,4,9] (some ⟨10,[some 261,none]⟩)))
  let query : StreamCall (BitVec 64) := .query [2,7]
  let copyPlan := streamPlan b s 8
  for d in [0,-1,8] do
    expect "distance" (evalStream [d,3,7,10,65520,5,5,9] copyPlan == some ([],.stop ⟨4,[]⟩))
  expect "unavailable" (evalStream [2,0,7,10,65520,5,256,0] copyPlan ==
    some ([query],.stop ⟨4,[]⟩))
  expect "full after query" (evalStream [2,0,7,10,65520,5,5,0] copyPlan ==
    some ([query],.stop ⟨5,[]⟩))
  let run := evalStream [2,3,7,10,65520,5,5,9]
  let expected := fun (high value : BitVec 64) =>
    some ([query,query,query,.update [5,7],query,query,.word [high,65520,5]],
      Action.resume [2,7,10,4,9] (some ⟨10,[some value,none]⟩))
  expect "overlap" (run copyPlan == expected 5 5)
  for path in [stale,newHistory,key] do
    let changed := streamPlan (← readBytes path) s 8
    expect "wrong history or key" (run changed).isNone
    expect "unaffected branch" (evalStream [2,0,7,10,65520,5,5,0] changed ==
      some ([query],.stop ⟨5,[]⟩))
  expect "checksum operand" (run (streamPlan (← readBytes checksum) s 8) == expected 65520 5)
  expect "returned byte" (run (streamPlan (← readBytes emitted) s 8) == expected 5 2)
  let symbol := fun (s : String) => s.toList.map Char.toNat
  let shape : Layout := [[],[false,true]]
  let update := symbol "pushReading"
  let readings : HaleWasm.Heap.Spine.Entry :=
    ⟨update, symbol "__hale_deep_copy.Readings.shared", shape, shape, 0⟩
  let replay : HaleWasm.Heap.Spine.Entry :=
    ⟨symbol "streamUnbounded", symbol "__hale_deep_copy.Trace.shared",
     [[],[],[false,true],[false,true]], List.replicate 5 [] ++ [[false,true]], 2⟩
  let plain : HaleWasm.Heap.Spine.Stream :=
    ⟨replay, readings, ⟨symbol "readingAt",1⟩, update, ⟨[],0⟩⟩
  let sensorBytes := fun (name : String) => readBytes (sensor ++ "/" ++ name ++ ".wasm")
  let data ← sensorBytes "app"
  let record := fun b => evalStream [517,4,9,0,0] (streamPlan b plain 2)
  let action := fun (w h : BitVec 64) =>
    some ([StreamCall.prepend 1 w],Action.resume [3,h] (some ⟨5,[some w,none]⟩))
  expect "stored head and recursive registers" (record data == action 5 9)
  expect "empty quota"
    (evalStream [517,0,9,0,0] (streamPlan data plain 2) == some ([],.stop ⟨3,[]⟩))
  expect "changed mask" (record (← sensorBytes "mask") == action 4 9)
  expect "forwarded quota as horizon" (record (← sensorBytes "badRegister") == action 5 4)
  for file in ["oldLink","wrongSlot","skipRow","release","staleHistory"] do
    expect file (record (← sensorBytes file)).isNone
  let prepend := fun b => act [517] ((readPrepend b update readings).getD .reject)
  expect "new reading" (prepend data == some (.resume [] (some ⟨1,[some 517,none]⟩)))
  expect "copy of the previous history" (prepend (← sensorBytes "old")).isNone
  expect "absent word helper" (readStream data {plain with word := ⟨[],1⟩} 3).isNone
  let echo := fun b => evalStream [2,4,9,17,0] (streamPlan b plain 3)
  expect "ordered echo"
    (echo data == some ([.query [2],.query [2],.query [2],.update [17]],
      .resume [3,9] (some ⟨5,[some 17,none]⟩)))
  expect "inconsistent lag" (echo (← sensorBytes "horizon")).isNone
  expect "stale before full"
    (evalStream [2,0,1,17,0] (streamPlan data plain 3) == some ([],.stop ⟨2,[]⟩))
"#;
    fs::write(
        dir.join("ReadScalar.lean"),
        format!("{support}{accumulator}\n{read}\n{stream}\n{checks}"),
    )
    .unwrap();
    let result = std::process::Command::new(lake().unwrap())
        .current_dir(pkg)
        .args(["env", "lean", "--run"])
        .arg(dir.join("ReadScalar.lean"))
        .arg(dir.join("window.wasm"))
        .arg(dir.join("changed.wasm"))
        .arg(dir.join("child.wasm"))
        .arg(dir.join("unsigned.wasm"))
        .arg(symbol)
        .arg(copier)
        .arg(dir.join("head.wasm"))
        .arg(dir.join("tail.wasm"))
        .arg(dir.join("skipped.wasm"))
        .arg(output)
        .arg(dir.join("stale.wasm"))
        .arg(dir.join("newHistory.wasm"))
        .arg(dir.join("key.wasm"))
        .arg(dir.join("checksum.wasm"))
        .arg(dir.join("emitted.wasm"))
        .arg(sensor)
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}{}",
        String::from_utf8_lossy(&result.stdout),
        String::from_utf8_lossy(&result.stderr)
    );
}

#[test]
fn retained_stream_binds_the_exact_query_update_and_word_helper() {
    if !available() {
        return;
    }
    // Exercise the constructor-returning command profile on the same
    // decoder equations. The full assertion suite is a different command.
    let dir = window_modules("wasm-retained-words");
    let src = fs::read_to_string(repo().join("tests/lean/verification/sliding_window.hl")).unwrap();
    let (definitions, _) = src.split_once("fn main()").unwrap();
    fs::write(
        dir.join("main.hl"),
        format!(
            "{definitions}fn main() {{
    let end = Octets {{ node: Item::End }};
    println(status(inflateSinglePass(put(136, end), 2)));
}}
"
        ),
    )
    .unwrap();
    let (symbol, copier, _) = build_window(&dir);
    execute(&dir, 2, 0);
    // This checks the projected inventory. Only the kernel can accept
    // the actual plan and the stream induction over arbitrary inputs.
    let (code, out, err) = run(
        &[
            "verify",
            "main.hl",
            "--lean-derive",
            "--target",
            "wasm32",
            "--lean-artifact",
            "app.wasm",
            "--lean",
            "pkg",
        ],
        &dir,
    );
    assert_eq!(code, 0, "{out} {err}");
    let m = manifest(&dir);
    let a = &m["artifact"];
    let helper = a["word_helpers"]
        .as_array()
        .unwrap()
        .iter()
        .find(|h| h["ordinal"] == 14 && h["symbol"] == symbol)
        .unwrap();
    assert_eq!(helper["arity"], 3);
    let update = a["state_updates"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["ordinal"] == 14 && e["symbol"] == "pushBounded")
        .unwrap();
    assert_eq!(update["pass_symbol"], "trimStep");
    assert_eq!(update["copier"], copier);
    assert_eq!(update["structural_worker"], helper["structural_worker"]);
    let trimmed = a["bindings"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["ordinal"] == 1)
        .unwrap();
    assert_eq!(trimmed["symbol"], "trimStep");
    assert_eq!(trimmed["capacity"], "c_1_capacity");
    let stream = a["bindings"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["ordinal"] == 14)
        .unwrap();
    assert_eq!(stream["observation"], "stateful-recursive-image");
    assert_eq!(stream["symbol"], "streamCheckedWindow");
    assert_eq!(stream["capacity"], "c_14_capacity");
    assert_eq!(stream["initial_words"], serde_json::json!([1, 0]));
    assert_eq!(stream["forwarded_words"], 3);
    assert_eq!(stream["state"]["word"], helper["word_execution"]);
    assert_eq!(stream["state"]["update"], update["update_execution"]);
    assert_eq!(stream["state"]["symbol"], "windowLoad");
    assert_eq!(stream["state"]["arity"], 2);
    let open = a["coverage"]["model_only_ordinals"].as_array().unwrap();
    assert!(!open.contains(&serde_json::json!(14)));
    let transfer = a["byte_transfers"].as_array().unwrap().iter()
        .find(|t| t["ordinal"] == 14).unwrap();
    let outer = transfer["source_calls"].as_array().unwrap().iter()
        .find(|s| s["path"].as_array().unwrap().len() == 2).unwrap();
    frames::checks(outer, &[18, 19]);
    // The other owner of the same update has a different worker.
    assert!(open.contains(&serde_json::json!(9)));
}

#[test]
fn partially_inlined_updates_keep_the_copy_and_named_call_separate() {
    if !available() {
        return;
    }
    let dir = fixture("ring_telemetry.hl", "wasm-mixed-prepend");
    let src = fs::read_to_string(dir.join("main.hl")).unwrap();
    let (prefix, _) = src.split_once("    let s1 = sealStep").unwrap();
    fs::write(
        dir.join("main.hl"),
        format!(
            "{prefix}    println(traceDigest(unboundedReplay(ev0, 4, 2)) + traceDigest(unboundedReplay(ev0, 2, 1)));
}}
"
        ),
    )
    .unwrap();
    // Echo retains the update call, but Record copies a newly
    // constructed row inline. A named helper proof cannot cover both.
    // streamRingInv now covers the retained worker for any prior log.
    // Only ringBridge and quotaLaw enter it with an empty log.
    observed_command(&dir, 752, 4, &[0, 1, 2, 6, 7, 8, 9, 10], &[3, 4, 5]);
    let m = manifest(&dir);
    let report: serde_json::Value =
        serde_json::from_slice(&fs::read(dir.join("graph/coverage.json")).unwrap()).unwrap();
    for b in m["artifact"]["bindings"].as_array().unwrap() {
        if b["ordinal"] == 3 {
            assert_eq!(b["structural_member"], b["structural_worker"]);
            assert_eq!(b["state"]["argument"], 2);
            assert!(b["state"].get("empty").is_none());
            assert_eq!(b["capacity"], "c_3_capacity");
        } else {
            assert_ne!(b["structural_member"], b["structural_worker"]);
            assert_eq!(b["state"]["empty"], 0);
            assert!(b["state"].get("argument").is_none());
        }
        let update = b["state"]["update"].as_str().unwrap();
        let uses = |tag| {
            let arm = format!("LinkedMap{}_{}.branch{tag}", b["ordinal"], b["function"]);
            report["declarations"]
                .as_array()
                .unwrap()
                .iter()
                .find(|d| d["name"] == arm)
                .unwrap()["proof_uses"]
                .as_array()
                .unwrap()
        };
        let inline = uses(2);
        let named = uses(3);
        assert!(inline
            .iter()
            .any(|n| n == "HaleWasm.Heap.Spine.Calls.prepend"));
        assert!(inline.iter().any(|n| n == &format!("{update}_copy")));
        assert!(!inline.iter().any(|n| n == update));
        assert!(named
            .iter()
            .any(|n| n == "HaleWasm.Heap.Spine.Calls.update"));
        assert!(named.iter().any(|n| n == update));
    }

    // The two recorded samples have bit six clear. Dropping that bit
    // still prints the same digest, but changes the stored and emitted
    // word for other tapes.
    let bytes = fs::read(dir.join("app.wasm")).unwrap();
    mutate_word(&dir, &bytes, &[0x42, 0xff, 1, 0x83, 0x22], 1, 0xbf);
    execute(&dir, 752, 0);
    let (code, out, err) = verify(&dir);
    assert_ne!(code, 0, "{out} {err}");
    assert!(
        format!("{out}{err}").contains("Artifact.lean"),
        "{out} {err}"
    );
}

#[test]
fn a_direct_history_links_the_stored_flags_and_the_complete_tail() {
    if !available() {
        return;
    }
    let dir = fixture("archive_flags.hl", "wasm-archive-flags");
    build(&dir);
    execute(&dir, 84, 0);
    let (code, out, err) = verify(&dir);
    assert_eq!(code, 0, "{out} {err}");
    let m = manifest(&dir);
    let a = &m["artifact"];
    let stream = &a["bindings"][0];
    let update = &a["state_updates"][0];
    assert_eq!(stream["symbol"], "scan");
    assert_eq!(stream["state"]["symbol"], "sample");
    assert_eq!(stream["state"]["update"], update["update_execution"]);
    assert!(stream["state"].get("word").is_none());
    assert_eq!(update["symbol"], "save");
    assert_eq!(update["arity"], 2);
    assert!(update.get("pass").is_none());
    assert!(update.get("pass_symbol").is_none());
    assert_eq!(stream["capacity"], "c_0_capacity");
    audit_results(&dir, "app.wasm", &m, "verified", None);

    let mut forged = m.clone();
    forged["artifact"]["state_updates"][0]["pass_symbol"] = serde_json::json!("save");
    audit_results(
        &dir,
        "app.wasm",
        &forged,
        "pass",
        Some("structural state update mismatch"),
    );
    let mut foreign = m.clone();
    foreign["artifact"]["bindings"][0]["state"]["word"] = update["update_execution"].clone();
    audit_results(
        &dir,
        "app.wasm",
        &foreign,
        "word",
        Some("invalid stream helper"),
    );

    // Change the shift for channel two. The command only reads the
    // unmodified first sample. A later echo can observe the changed bit.
    let bytes = fs::read(dir.join("app.wasm")).unwrap();
    mutate_word(&dir, &bytes, &[0x42, 3, 0x88, 0x42, 2, 0x83], 1, 4);
    execute(&dir, 84, 0);
    let (code, out, err) = verify(&dir);
    assert_ne!(code, 0, "{out} {err}");
    assert!(
        format!("{out}{err}").contains("Artifact.lean"),
        "{out} {err}"
    );
}

#[test]
fn a_replayed_sample_must_use_the_same_history_in_every_read() {
    if !available() {
        return;
    }
    let dir = fixture("replay_journal.hl", "wasm-replay-journal");
    let (code, out, err) = run(
        &[
            "build",
            "--lean-derive",
            "main.hl",
            "--target",
            "wasm32",
            "-o",
            "app.wasm",
        ],
        &dir,
    );
    assert_eq!(code, 0, "{out} {err}");
    execute(&dir, 26, 0);
    let (code, out, err) = verify(&dir);
    assert_eq!(code, 0, "{out} {err}");
    let m = manifest(&dir);
    let a = &m["artifact"];
    let position = a["bindings"]
        .as_array()
        .unwrap()
        .iter()
        .position(|e| e["ordinal"] == 1)
        .unwrap();
    let stream = &a["bindings"][position];
    assert_eq!(stream["observation"], "stateful-recursive-image");
    assert_eq!(stream["symbol"], "process");
    assert_eq!(stream["capacity"], "c_1_capacity");
    assert_eq!(stream["initial_words"], serde_json::json!([6, 5]));
    assert_eq!(stream["state"]["symbol"], "recall");
    assert_eq!(stream["state"]["nested"], serde_json::json!([]));
    assert_eq!(a["coverage"]["model_only_ordinals"], serde_json::json!([]));
    audit_results(&dir, "app.wasm", &m, "verified", None);

    let mut changed = m.clone();
    changed["artifact"]["bindings"][position]["initial_words"] = serde_json::json!([5, 6]);
    audit_results(
        &dir,
        "app.wasm",
        &changed,
        "swapped",
        Some("recursive image evidence mismatch"),
    );
    let mut foreign = m.clone();
    foreign["artifact"]["bindings"][position]["state"]["update"] = stream["state"]["word"].clone();
    audit_results(
        &dir,
        "app.wasm",
        &foreign,
        "foreign",
        Some("missing stream update"),
    );

    // Change just the final recall's phase to the expected score. The
    // printed head, update, calibration entry and earlier reads all survive.
    let bytes = fs::read(dir.join("app.wasm")).unwrap();
    mutate_word(
        &dir,
        &bytes,
        &[0x20, 4, 0x10, 0x85, 0x80, 0x80, 0x80, 0, 0x7c, 0x10],
        1,
        5,
    );
    execute(&dir, 26, 0);
    let (code, out, err) = verify(&dir);
    assert_ne!(code, 0, "{out} {err}");
    assert!(
        format!("{out}{err}").contains("Artifact.lean"),
        "{out} {err}"
    );
}

#[test]
fn overlapping_copies_preserve_the_previous_history_and_capacity() {
    if !available() {
        return;
    }
    let dir = fixture("history.hl", "wasm-history");
    build(&dir);
    check_export(&dir, "0\n");
    let (code, out, err) = verify(&dir);
    assert_eq!(code, 0, "{out} {err}");
    let m = manifest(&dir);
    let a = &m["artifact"];
    assert_eq!(a["coverage"]["model_only_ordinals"], serde_json::json!([]));
    assert_eq!(a["coverage"]["whole_program"], false);
    assert_eq!(a["entries"][0]["arity"], 4);
    let b = &a["bindings"][0];
    assert_eq!(b["observation"], "accumulating-recursive-image");
    assert_eq!(b["symbol"], "copy");
    assert_eq!(b["query"]["symbol"], "at");
    check_scalar_query(&dir.join("pkg"));
    assert_eq!(b["query"]["argument"], 3);
    assert_eq!(b["forwarded_words"], 2);
    assert_eq!(b["capacity"], "c_0_capacity_arg2");
    audit_results(&dir, "app.wasm", &m, "checked", None);

    let mut lost = m.clone();
    lost["artifact"]["bindings"][0]
        .as_object_mut()
        .unwrap()
        .remove("query");
    audit_results(
        &dir,
        "app.wasm",
        &lost,
        "missing",
        Some("unexpected accumulator query"),
    );
    let mut swapped = m.clone();
    swapped["artifact"]["bindings"][0]["query"]["argument"] = serde_json::json!(2);
    audit_results(
        &dir,
        "app.wasm",
        &swapped,
        "wrong_key",
        Some("recursive image evidence"),
    );

    // Replace the zero-extending byte load with a full word. All
    // histories in main contain only bytes, but the claim is universal.
    let bytes = fs::read(dir.join("app.wasm")).unwrap();
    mutate_word(&dir, &bytes, &[0x31, 0, 4], 0, 0x29);
    check_export(&dir, "0\n");
    let (code, out, err) = verify(&dir);
    assert_ne!(code, 0, "{out} {err}");
    assert!(
        format!("{out}{err}").contains("linked query"),
        "{out} {err}"
    );
}

#[test]
fn returned_bytes_follow_the_tail_first_log_and_preserve_the_alarm() {
    if !available() {
        return;
    }
    let dir = scratch("wasm-returned-log");
    let src = r#"
type Input { node: Raw = Raw::Done; }
type Raw = enum { Done, Next(Int, Input) };
type Log { node: Event = Event::Done; }
type Event = enum { Done, Alarm(Int), Sample(Log, Int) };
fn channel(xs: Input) -> Log {
    return match xs.node {
        Raw::Done -> Log { node: Event::Alarm(5000) },
        Raw::Next(x, t) -> Log { node: Event::Sample(channel(t), x & 63) },
    };
}
fn visible(value: Int) -> Int { return value & 63; }
fn expected(xs: Input) -> Log {
    return match xs.node {
        Raw::Done -> Log { node: Event::Alarm(5000) },
        Raw::Next(x, t) -> Log { node: Event::Sample(expected(t), visible(x)) },
    };
}
fn total(xs: Log) -> Int {
    return match xs.node {
        Event::Done -> 0,
        Event::Alarm(code) -> code,
        Event::Sample(t, x) -> x + total(t),
    };
}
group filters = { channel };
claims { level: require refines(all filters, expected); }
fn main() {
    let xs = Input { node: Raw::Next(515, Input { node: Raw::Next(8, Input { }) }) };
    println(total(channel(xs)));
}
"#;
    // 515 has the same low six and low nine bits. Both commands
    // include a terminal payload far outside the byte range.
    for width in [63, 511] {
        fs::write(
            dir.join("main.hl"),
            src.replace("& 63", &format!("& {width}")),
        )
        .unwrap();
        build(&dir);
        check_export(&dir, "5011\n0\n");
        let (code, out, err) = verify(&dir);
        assert_eq!(code, 0, "{out} {err}");
        let m = manifest(&dir);
        let b = &m["artifact"]["bindings"][0];
        assert_eq!(b["map_size"], "c_0_map_size");
        if width == 63 {
            assert_eq!(
                b["returned_bytes"],
                serde_json::json!({
                    "tag":2, "tail":0, "word_fit":"c_0_word_fit"
                })
            );
        } else {
            assert!(b.get("returned_bytes").is_none());
            assert!(m["structural_projections"][0].get("word_fit").is_none());
        }
        audit_results(&dir, "app.wasm", &m, &format!("data_{width}"), None);
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn wrong_state_update_fails_even_if_only_the_first_level_is_printed() {
    if !available() {
        return;
    }
    let dir = fixture("feedback.hl", "wasm-feedback");
    build(&dir);
    execute(&dir, 8, 0);
    let (code, out, err) = verify(&dir);
    assert_eq!(code, 0, "{out} {err}");
    let m = manifest(&dir);
    let b = &m["artifact"]["bindings"][0];
    assert_eq!(b["symbol"], "adjust");
    assert_eq!(b["query"]["symbol"], "previous");
    assert_eq!(b["query"]["argument"], 2);
    assert_eq!(b["forwarded_words"], 1);
    audit_results(&dir, "app.wasm", &m, "accepted", None);

    assert_eq!(b["returned_bytes"]["word_fit"], "c_0_word_fit");
    // Nine bits would also suffice. Keep a valid proof and all its
    // dependencies, but check the specific eight-bit observation.
    let path = dir.join("pkg/Artifact.lean");
    let original = fs::read_to_string(&path).unwrap();
    let changed = original
        .replace("BitVec.ofNat 8 w.toNat", "BitVec.ofNat 9 w.toNat")
        .replace(
            "Nat.mod_eq_of_lt (headExact h)",
            "Nat.mod_eq_of_lt (Nat.lt_trans (headExact h) (by decide))",
        );
    assert_ne!(original, changed);
    let mut wide = m.clone();
    let digest: String = openssl::sha::sha256(changed.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    wide["files"]["Artifact.lean"] = digest.into();
    fs::write(&path, changed).unwrap();
    audit_results(
        &dir,
        "app.wasm",
        &wide,
        "wide",
        Some("could not confirm linked reference or structural observations"),
    );
    fs::write(path, original).unwrap();

    // The next state changes, even though the first visible level
    // is computed from the old state and remains unchanged.
    let bytes = fs::read(dir.join("app.wasm")).unwrap();
    mutate_word(&dir, &bytes, &[0x42, 3, 0x7c, 0x37, 0, 4], 1, 4);
    execute(&dir, 8, 0);
    let (code, out, err) = verify(&dir);
    assert_ne!(code, 0, "{out} {err}");
    assert!(
        format!("{out}{err}").contains("accumulator update"),
        "{out} {err}"
    );
}

const WRITER_SUMS: [u8; 17] = [
    0x42, 0xf1, 0xff, 3, 0x81, 0x22, 2, 0x20, 2, 0x20, 3, 0x7c, 0x42, 0xf1, 0xff, 3, 0x81,
];

// Check the writer separately from its composition with the reader.
// A change invisible to the command can still alter the next registers.
fn check_stored_writer(dir: &Path) {
    let path = dir.join("app.wasm");
    let original = fs::read(&path).unwrap();
    let scan = [
        0x21, 5, 0x20, 0, 0x10, 0xa7, 0x80, 0x80, 0x80, 0, 0x20, 0, 0x20, 1, 0x42, 0, 0x42, 0,
        0x42, 0, 0x42, 1, 0x42, 0, 0x10,
    ];
    let out = [
        0x21, 1, 0x20, 5, 0x10, 0x9d, 0x80, 0x80, 0x80, 0, 0x20, 1, 0x20, 0, 0x10, 0x88,
    ];
    let controls: &[(&str, &[u8], usize, u8)] = &[
        (
            "flip",
            &[
                0x20, 1, 0x42, 0xff, 1, 0x83, 0x20, 3, 0x42, 0, 0x52, 0xad, 0x85,
            ],
            10,
            0x51,
        ),
        ("modulus", &WRITER_SUMS, 1, 0xf0),
        ("unsigned", &WRITER_SUMS, 4, 0x82),
        ("swap", &WRITER_SUMS, 10, 2),
        (
            "child",
            &[
                0x20, 0, 0x20, 1, 0x41, 12, 0x6a, 0x28, 0, 0, 0x20, 1, 0x31, 0, 4, 0x22, 10,
            ],
            5,
            4,
        ),
        (
            "stale",
            &[11, 0x20, 6, 0x20, 0, 16, 0x83, 0x80, 0x80, 0x80, 0, 0x21, 0],
            2,
            7,
        ),
        (
            "seed",
            &[0x20, 0, 0x20, 1, 0x42, 1, 0x42, 0, 0x42, 0, 16],
            5,
            0,
        ),
        (
            "link",
            &[
                0x20, 3, 0x36, 0, 0, 0x20, 5, 0x20, 0, 16, 0x83, 0x80, 0x80, 0x80, 0, 0x21, 1,
                0x20, 4, 16, 0x9d, 0x80, 0x80, 0x80, 0, 0x20, 1, 0x20,
            ],
            1,
            1,
        ),
        (
            "release",
            &[
                0x20, 6, 0x20, 0, 16, 0x83, 0x80, 0x80, 0x80, 0, 0x21, 0, 0x20, 4, 16,
            ],
            13,
            7,
        ),
        (
            "suffix",
            &[
                0x20, 3, 0x42, 0, 0x52, 0xad, 0x85, 0x37, 0, 4, 0x20, 6, 0x41, 1, 0x36, 2, 0, 0x20,
                8, 0x20, 6, 0x36, 2, 0, 0x20, 6, 0x41, 12, 0x6a, 0x20, 5, 0x36,
            ],
            30,
            8,
        ),
        (
            "changedFlip",
            &[0x20, 0, 0x20, 1, 0x42, 1, 0x42, 0, 0x42, 1, 0x10],
            9,
            2,
        ),
        ("changedSum", &scan, 21, 0),
        ("oldPrefix", &scan, 13, 3),
        ("oldOutput", &out, 11, 3),
        ("wrongCopier", &out, 15, 0x83),
    ];
    for &(label, pattern, offset, byte) in controls {
        mutate_word(dir, &original, pattern, offset, byte);
        // Keep malformed pointer and scope controls under the reader only.
        if matches!(label, "modulus" | "unsigned" | "changedFlip" | "changedSum") {
            check_export(dir, "0\n");
        }
        fs::rename(&path, dir.join(format!("{label}.wasm"))).unwrap();
    }
    fs::write(&path, original).unwrap();

    let ledger = scratch("wasm-writer-ledger");
    fs::write(
        ledger.join("main.hl"),
        r#"type Items { node: Item = Item::End; }
type Item = enum { End, Next(Int, Items) };
type Ledger { node: Record = Record::Done; }
type Record = enum { Done, Line(Int, Ledger) };
fn line(n: Int, rest: Ledger) -> Ledger { return Ledger { node: Record::Line(n, rest) }; }
fn totals(amount: Int, count: Int) -> Ledger {
    return line(amount, line(count, line(amount - count, line(count + 7, Ledger { }))));
}
fn book(xs: Items, amount: Int, count: Int) -> Ledger {
    return match xs.node {
        Item::End -> line(99, totals(amount, count)),
        Item::Next(n, rest) -> line(n + 2, line(count, book(rest, amount + n, count + 1))),
    };
}
fn post(xs: Items) -> Ledger { return line(12, line(13, book(xs, 10, 7))); }
fn tally(xs: Ledger) -> Int {
    return match xs.node {
        Record::Done -> 0,
        Record::Line(x, rest) -> x + tally(rest),
    };
}
fn main() {
    let xs = Items { node: Item::Next(5, Items { }) };
    println(tally(post(xs)));
    println(tally(post(Items { })));
    println(tally(book(xs, 11, 1)));
    println(tally(totals(8, 9)));
}
"#,
    )
    .unwrap();
    build(&ledger);
    check_export(&ledger, "183\n158\n148\n32\n0\n");

    let pkg = dir.join("pkg");
    let library =
        |file: &str| fs::read_to_string(repo().join("lean/Verification").join(file)).unwrap();
    let artifact = fs::read_to_string(pkg.join("Artifact.lean")).unwrap();
    let state = library("StructuralState.lean");
    let (support, _) = artifact.split_once(&state).unwrap();
    let builder = library("StructuralBuilder.lean");
    let checks = r#"open HaleWasm.Heap.Spine
abbrev Word := BitVec 64

def readBytes (file : String) : IO HaleWasm.Bytes := do
  let b ← IO.FS.readBinFile file
  return ⟨b.size, b.data.foldr (fun x n => n * 256 + x.toNat) 1⟩

def expect (label : String) (ok : Bool) : IO Unit := do
  unless ok do throw (IO.userError label)

def pushes (words : List Word) : List (Piece Word) :=
  words.flatMap (fun w => [.push 1 [some w,none],.copy]) ++ [.copy]

def main (args : List String) : IO Unit := do
  let [dir,ledger] := args | throw (IO.userError "expected two modules")
  let load := fun (s : String) => readBytes (dir ++ "/" ++ s ++ ".wasm")
  let sym := fun (s : String) => s.toList.map Char.toNat
  let shape : Layout := [[],[false,true]]
  let e : HaleWasm.Heap.Spine.Entry :=
    ⟨sym "blocks",sym "__hale_deep_copy.Octets.shared",shape,shape,3⟩
  let t := sym "trailer"
  let b ← load "app"
  let seed := fun a f => (readSeed a e t).eval [517,258,f]
  let ends := fun low => some (WriterAction.seed 0 (pushes [low,2,2,1]))
  expect "byte order" (seed b 0 == ends 5 && seed b 1 == ends 4)
  -- The unchecked source rewrite low(a) xor flip would give 7 here.
  expect "actual nonzero test" (seed b 2 == ends 4 && seed (← load "flip") 1 == ends 5)
  expect "terminal arguments" ((readFold b e t 0).eval [0,517,258,1] ==
    some (.finish [517,258,1] (pushes [255,255,0,0,1])))
  let step := fun a => (readFold a e t 1).eval [257,-65525,-65528,1]
  let next := fun x y => some (WriterAction.recur [x,y,1] (pushes [1,255,254,0,1,0]))
  expect "ordered signed remainders" (step b == next (-3) (-10))
  expect "changed modulus" (step (← load "modulus") == next (-4) (-11))
  expect "second sum uses first twice" (step (← load "swap") == next (-3) (-6))
  let wrap := fun a => (readWrapped a e t (sym "encode")).eval []
  expect "initial state" (wrap b == some (.recur [1,0,0] (pushes [1,120])))
  expect "changed seed" (wrap (← load "seed") == some (.recur [0,0,0] (pushes [1,120])))
  for file in ["unsigned","child","stale"] do
    expect file (step (← load file)).isNone
  for file in ["suffix","release"] do
    expect file (seed (← load file) 0).isNone
  expect "wrong link" (wrap (← load "link")).isNone
  expect "reader call is not an encoder result" ((readWrapped b e t (sym "corrupt")).eval []).isNone
  expect "arity" ((readFold b {e with forwarded := 2} t 1).eval [1,2,3]).isNone
  let scanner : HaleWasm.Heap.Spine.Entry :=
    ⟨sym "scan",sym "__hale_deep_copy.Output.shared",shape,[[],[false,true]] ++ List.replicate 9 [],0⟩
  let pipe := fun a => readPiped a e t scanner 5 (sym "corrupt")
  let sent := fun f a => some ([1,0,f],[Piece.push 1 [some 1,none],.copy,.push 1 [some 120,none],.copy],
    [0,0,0,a,0],[Piece.copy,Piece.copy])
  expect "inline prefix and two output copies" (pipe b == sent 1 1)
  expect "caller changes the flag" (pipe (← load "changedFlip") == sent 2 1)
  expect "reader arguments" (pipe (← load "changedSum") == sent 1 0)
  for file in ["oldPrefix","oldOutput","wrongCopier"] do
    expect file (pipe (← load file)).isNone
  expect "missing reader register" (readPiped b e t scanner 4 (sym "corrupt")).isNone
  expect "different input layout" (readPiped b e t {scanner with input := [[]]} 5 (sym "corrupt")).isNone
  let j ← readBytes ledger
  let z := sym "totals"
  let book := {e with name := sym "book", copier := sym "__hale_deep_copy.Ledger.shared", forwarded := 2}
  expect "independent seed" ((readSeed j book z).eval [15,8] == some (.seed 0 (pushes [15,7,8,15])))
  expect "fee and amount" ((readFold j book z 1).eval [6,10,7] ==
    some (.recur [16,8] (pushes [7,8])))
  expect "closing amount" ((readFold j book z 0).eval [0,15,8] == some (.finish [15,8] (pushes [99])))
  expect "opening balance" ((readWrapped j book z (sym "post")).eval [] ==
    some (.recur [10,7] (pushes [13,12])))
"#;
    fs::write(
        dir.join("ReadWriter.lean"),
        format!("{support}{state}\n{builder}\n{checks}"),
    )
    .unwrap();
    let result = std::process::Command::new(lake().unwrap())
        .current_dir(pkg)
        .args(["env", "lean", "--run"])
        .arg(dir.join("ReadWriter.lean"))
        .arg(dir)
        .arg(ledger.join("app.wasm"))
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}{}",
        String::from_utf8_lossy(&result.stdout),
        String::from_utf8_lossy(&result.stderr)
    );
}

// Each test builds and checks its own module. Keep the successful
// replay and the forged checksum independent of test order.
fn build_stored_reader(tag: &str) -> PathBuf {
    let dir = fixture("stored.hl", tag);
    build_derived(&dir);
    check_export(&dir, "0\n");
    dir
}

// The four universal laws each carry a separate induction. Keep the
// original module and all executable declarations, and check one entire
// claim per kernel run so the tests can be scheduled independently.
fn stored_claim(name: &str, tag: &str) -> PathBuf {
    let dir = build_stored_reader(tag);
    let src = fs::read_to_string(dir.join("main.hl")).unwrap();
    let wanted = format!("{name}: require refines(");
    let single = src
        .lines()
        .filter(|l| !l.contains("require refines(") || l.trim_start().starts_with(&wanted))
        .collect::<Vec<_>>()
        .join("\n");
    assert_eq!(single.matches("require refines(").count(), 1);
    fs::write(dir.join("main.hl"), format!("{single}\n")).unwrap();
    dir
}

#[test]
fn stored_compositions_keep_all_original_laws_and_capacity_slots() {
    if !available() {
        return;
    }
    let dir = build_stored_reader("wasm-stored-inventory");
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
        ],
        &dir,
    );
    assert_eq!(code, 0, "{out} {err}");
    let m = manifest(&dir);
    let a = &m["artifact"];
    assert_eq!(a["coverage"]["model_only_ordinals"], serde_json::json!([]));
    assert_eq!(a["coverage"]["whole_program"], false);
    let rows = a["bindings"].as_array().unwrap();
    assert_eq!(rows.len(), 4);
    let transfers = a["byte_transfers"].as_array().unwrap();
    assert_eq!(transfers.len(), 2);
    for (n, (name, arity)) in [("corrupt", 1), ("scan", 6), ("stream", 7), ("stream", 7)]
        .into_iter()
        .enumerate()
    {
        assert_eq!(rows[n]["ordinal"], n);
        assert_eq!(rows[n]["symbol"], name);
        assert_eq!(a["entries"][n]["arity"], arity);
        if n < 2 {
            assert_eq!(
                rows[n]["returned_bytes"],
                serde_json::json!({"word_fit":format!("c_{n}_word_fit"), "tag":1, "tail":1})
            );
        } else {
            assert!(rows[n].get("returned_bytes").is_none());
            let t = &transfers[n - 2];
            assert_eq!(t["ordinal"], n);
            assert_eq!(t["binding"], rows[n]["theorem"]);
            assert_eq!(t["requires"], serde_json::json!(["address_and_room_fit"]));
            assert_eq!(rows[n]["capacity"], format!("c_{n}_capacity"));
            assert_eq!(rows[n]["initial_offset"], 0);
            assert_eq!(rows[n]["forwarded_words"], 1);
        }
    }
    let file = fs::read_to_string(dir.join("pkg/Artifact.lean")).unwrap();
    assert!(file.contains("from LinkedMap0_"));
    assert!(file.contains("from LinkedMap2_"));
}

fn check_stored_composition(claim: &str, tag: &str, inline: bool) {
    if !available() {
        return;
    }
    let dir = stored_claim(claim, tag);
    let (code, out, err) = verify(&dir);
    assert_eq!(code, 0, "{out} {err}");
    let m = manifest(&dir);
    let b = &m["artifact"]["bindings"][0];
    let prior = &b["prior"];
    let frame = &prior["frame"];
    assert_eq!(prior["symbol"], if inline { "corrupt" } else { "encode" });
    assert_eq!(frame["symbol"], "blocks");
    assert_eq!(frame["terminal_symbol"], "trailer");
    assert_eq!(
        frame["initial_words"],
        serde_json::json!([1, 0, u8::from(inline)])
    );
    assert_eq!(b["initial_words"], serde_json::json!([0, 0, 0, 1, 0]));
    if inline {
        assert_eq!(frame["reader_symbol"], "scan");
    } else {
        assert!(frame.get("reader_symbol").is_none());
    }
    if claim == "delivered" {
        assert_eq!(b["capacity"], "c_0_capacity");
        assert_eq!(b["initial_offset"], 0);
    }
    audit_results(&dir, "app.wasm", &m, "frame_checked", None);
    let mut wrong = m.clone();
    wrong["artifact"]["bindings"][0]["prior"]["frame"]["initial_words"][2] =
        serde_json::json!(u8::from(!inline));
    audit_results(
        &dir,
        "app.wasm",
        &wrong,
        "switched_flag",
        Some("recursive image evidence"),
    );
}
#[test]
fn a_corrupt_frame_uses_the_inline_writer_and_both_reader_copies() {
    check_stored_composition("detects", "wasm-piped-detects", true);
}
#[test]
fn a_stored_writer_replays_the_unbounded_round_trip() {
    check_stored_composition("roundtrip", "wasm-wrapped-roundtrip", false);
}
#[test]
fn a_stored_writer_replays_delivery_at_every_capacity() {
    check_stored_composition("delivered", "wasm-wrapped-delivery", false);
}
#[test]
fn a_different_nonzero_flag_still_reports_corruption_but_fails_the_caller_proof() {
    if !available() {
        return;
    }
    let dir = stored_claim("detects", "wasm-piped-flag");
    let bytes = fs::read(dir.join("app.wasm")).unwrap();
    mutate_word(
        &dir,
        &bytes,
        &[0x20, 0, 0x20, 1, 0x42, 1, 0x42, 0, 0x42, 1, 0x10],
        9,
        2,
    );
    check_export(&dir, "0\n");
    let (code, out, err) = verify(&dir);
    assert_ne!(code, 0, "{out} {err}");
    assert!(
        format!("{out}{err}").contains("Artifact.lean:"),
        "{out} {err}"
    );
    assert_eq!(
        manifest(&dir)["artifact"]["bindings"][0]["prior"]["frame"]["initial_words"],
        serde_json::json!([1, 0, 1])
    );
}
#[test]
fn journal_receipt_binds_every_field_even_when_the_printed_total_is_unchanged() {
    if !available() {
        return;
    }
    let dir = fixture("settled_journal.hl", "wasm-journal-balance");
    build_derived(&dir);
    execute(&dir, 299, 0);
    let (code, out, err) = verify(&dir);
    assert_eq!(code, 0, "{out} {err}");
    let m = manifest(&dir);
    let frame = &m["artifact"]["bindings"][0]["prior"]["frame"];
    assert_eq!(frame["symbol"], "writeLines");
    assert_eq!(frame["terminal_symbol"], "seal");
    assert_eq!(frame["initial_words"], serde_json::json!([11, 0, 7]));
    audit_results(&dir, "app.wasm", &m, "journal_checked", None);
    let mut wrong = m.clone();
    wrong["artifact"]["bindings"][0]["prior"]["frame"]["terminal_symbol"] =
        serde_json::json!("archive");
    audit_results(
        &dir,
        "app.wasm",
        &wrong,
        "journal_wrong_terminal",
        Some("invalid writer or reader symbol"),
    );
    // Exchange just the stored balance and count in the terminal helper.
    // Both are still included in the same sum printed by the command.
    let mut bytes = fs::read(dir.join("app.wasm")).unwrap();
    let site = |i: u8| {
        let pattern = [0x22, 6, 0x20, i, 0x37, 0, 4, 0x20, 6];
        let mut positions = bytes
            .windows(pattern.len())
            .enumerate()
            .filter(|(_, xs)| *xs == pattern);
        let p = positions.next().unwrap().0;
        assert!(positions.next().is_none());
        p + 3
    };
    let pair = (site(1), site(2));
    bytes.swap(pair.0, pair.1);
    fs::write(dir.join("app.wasm"), bytes).unwrap();
    execute(&dir, 299, 0);
    let (code, out, err) = verify(&dir);
    assert_ne!(code, 0, "{out} {err}");
    assert!(
        format!("{out}{err}").contains("linked framed writer"),
        "{out} {err}"
    );
}

#[test]
fn stored_reader_checks_checksum_and_trailing_capacity_for_arbitrary_streams() {
    if !available() {
        return;
    }
    let dir = stored_claim("bounded", "wasm-stored-capacity");
    let (code, out, err) = verify(&dir);
    assert_eq!(code, 0, "{out} {err}");
    let m = manifest(&dir);
    let a = &m["artifact"];
    assert_eq!(a["coverage"]["model_only_ordinals"], serde_json::json!([]));
    assert_eq!(a["coverage"]["whole_program"], false);
    assert_eq!(a["entries"][0]["arity"], 7);
    let b = &a["bindings"][0];
    assert_eq!(b["ordinal"], 0);
    assert_eq!(b["symbol"], "stream");
    assert_eq!(b["forwarded_words"], 1);
    assert_eq!(b["initial_offset"], 0);
    assert_eq!(b["initial_words"], serde_json::json!([0, 0, 0, 1, 0]));
    assert_eq!(b["capacity"], "c_0_capacity");
    let peer = &b["reader_comparison"];
    assert_eq!(peer["symbol"], "scan");
    assert_eq!(peer["initial_words"], serde_json::json!([0, 0, 0, 1, 0]));
    assert_ne!(peer["worker"], b["structural_worker"]);
    audit_results(&dir, "app.wasm", &m, "stored_checked", None);
    check_stored_writer(&dir);

    let mut moved = m.clone();
    moved["artifact"]["bindings"][0]
        .as_object_mut()
        .unwrap()
        .remove("initial_offset");
    audit_results(
        &dir,
        "app.wasm",
        &moved,
        "wrong_order",
        Some("recursive image evidence"),
    );
    moved["artifact"]["bindings"][0]["initial_offset"] = serde_json::json!(7);
    audit_results(
        &dir,
        "app.wasm",
        &moved,
        "past_end",
        Some("invalid initializer position"),
    );
}

#[test]
fn stored_reader_rejects_a_changed_checksum_modulus_despite_matching_output() {
    if !available() {
        return;
    }
    let dir = stored_claim("bounded", "wasm-stored-modulus");
    // Change the modulus for the second checksum sum. All of main's
    // payloads are too short to distinguish the two divisors.
    let bytes = fs::read(dir.join("app.wasm")).unwrap();
    mutate_word(
        &dir,
        &bytes,
        &[0x42, 0xf1, 0xff, 0x03, 0x81, 0x20, 7, 0x42, 0x7f, 0x7c],
        1,
        0xf0,
    );
    check_export(&dir, "0\n");
    let (code, out, err) = verify(&dir);
    assert_ne!(code, 0, "{out} {err}");
    assert!(
        format!("{out}{err}").contains("linked transition"),
        "{out} {err}"
    );
}

#[test]
fn signed_cycle_offsets_must_survive_a_change_of_control_state() {
    if !available() {
        return;
    }
    let dir = fixture("cycle_offsets.hl", "wasm-cycle-offsets");
    build(&dir);
    execute(&dir, 18, 0);
    let (code, out, err) = verify(&dir);
    assert_eq!(code, 0, "{out} {err}");
    let m = manifest(&dir);
    let b = &m["artifact"]["bindings"][0];
    assert_eq!(b["symbol"], "collect");
    assert_eq!(b["initial_words"], serde_json::json!([0]));
    assert_eq!(b["initial_offset"], 0);
    audit_results(&dir, "app.wasm", &m, "cycle_checked", None);
    // Replace the signed remainder after a reset with unsigned rem.
    // The printed readings do not exercise this branch.
    let bytes = fs::read(dir.join("app.wasm")).unwrap();
    mutate_word(
        &dir,
        &bytes,
        &[0x42, 5, 0x7c, 0x42, 17, 0x81, 0x37, 0, 4],
        5,
        0x82,
    );
    execute(&dir, 18, 0);
    let (code, out, err) = verify(&dir);
    assert_ne!(code, 0, "{out} {err}");
    assert!(
        format!("{out}{err}").contains("linked transition"),
        "{out} {err}"
    );
}

#[test]
fn the_second_pass_only_requires_inputs_reachable_from_the_first() {
    if !available() {
        return;
    }
    let dir = fixture("calibrated_line.hl", "wasm-calibrated-line");
    build(&dir);
    execute(&dir, 17, 0);
    let (code, out, err) = verify(&dir);
    assert_eq!(code, 0, "{out} {err}");
    let m = manifest(&dir);
    let a = &m["artifact"];
    assert_eq!(a["coverage"]["model_only_ordinals"], serde_json::json!([]));
    assert_eq!(a["coverage"]["whole_program"], false);
    let b = &a["bindings"][0];
    assert_eq!(b["observation"], "composed-recursive-image");
    assert_eq!(b["symbol"], "release");
    assert_eq!(b["prior"]["symbol"], "calibrate");
    assert_eq!(b["forwarded_words"], 1);
    assert_eq!(b["prior"]["forwarded_words"], 1);
    audit_results(&dir, "app.wasm", &m, "checked", None);

    // A first call with a different argument vector cannot discharge
    // a precondition on the actual input to the second worker.
    let mut moved = m;
    moved["artifact"]["bindings"][0]["prior"]["forwarded_words"] = serde_json::json!(2);
    audit_results(
        &dir,
        "app.wasm",
        &moved,
        "changed",
        Some("invalid shared registers"),
    );

    // Advance the first worker by two. The printed head is unchanged.
    let bytes = fs::read(dir.join("app.wasm")).unwrap();
    mutate_word(&dir, &bytes, &[0x42, 1, 0x7c, 0x10], 1, 2);
    execute(&dir, 17, 0);
    let (code, out, err) = verify(&dir);
    assert_ne!(code, 0, "{out} {err}");
    assert!(
        format!("{out}{err}").contains("could not verify the linked transition"),
        "{out} {err}"
    );
}

// Exercise the reader on a retained checksum pass independently of
// whether its caller, producer or a complete group survived linking.
fn check_checksum_frames(
    pkg: &Path,
    bytes: &[u8],
    manifest: &serde_json::Value,
    stream: &serde_json::Value,
) {
    let dir = scratch("wasm-checksum-frames");
    let name = manifest["structural_projections"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|p| p["functions"].as_array().unwrap())
        .filter_map(|f| f["name"].as_str())
        .find(|s| s.ends_with("__inspect"))
        .unwrap();
    let copier = stream["copier"].as_str().unwrap();
    // Find the start of the recursive argument list. Immediately before
    // it, a nested helper creates a subregion and closes it first.
    let args = [0x20, 0, 0x20, 7, 0x20, 2, 0x20, 8, 0x42, 0xff, 1, 0x83];
    let at = bytes.windows(args.len()).position(|w| w == args).unwrap();
    let calls = &bytes[at - 22..at + args.len()];
    // Use the worker's older handle for either the child creation or
    // the inner release. Never run a module with a damaged lifetime.
    for (pos, file) in [(0, "parent.wasm"), (14, "release.wasm")] {
        assert_eq!(&calls[pos..pos + 3], &[0x20, 1, 0x10]);
        mutate_word(&dir, bytes, calls, pos + 1, 5);
        fs::rename(dir.join("app.wasm"), dir.join(file)).unwrap();
    }

    let check = dir.join("CheckFrames.lean");
    fs::write(
        &check,
        r#"import Artifact
open HaleWasm.Heap.Spine
def main (args : List String) : IO Unit := do
  let [path, name, copier] := args | throw (IO.userError "expected module directory and symbols")
  let read := fun file => do
    let data ← IO.FS.readBinFile (path ++ "/" ++ file)
    pure (⟨data.size, data.data.foldr (fun x n => n * 256 + x.toNat) 1⟩ : HaleWasm.Bytes)
  let layout := List.replicate 10 [] ++ [[false,true]]
  let e : Entry := ⟨name.toList.map Char.toNat, copier.toList.map Char.toNat, layout, layout, 3⟩
  let b := artifactBytes
  for tag in [0:10] do
    unless advance b e ⟨tag,[]⟩ [131073,1,2] == some (.stop ⟨tag,[]⟩) do
      throw (IO.userError s!"wrong terminal {tag}")
  unless advance b e ⟨0,[]⟩ [131072,1,2] == some (.stop ⟨6,[]⟩) do
    throw (IO.userError "lost checksum mismatch")
  let step := fun m => advance m e ⟨10,[some 261,none]⟩ [19,-65529,17]
  unless step b == some (.resume [19,-3,14] (some ⟨10,[some 261,none]⟩)) do
    throw (IO.userError "wrong word, trailer or running sums")
  for file in ["parent.wasm","release.wasm"] do
    unless (step (← read file)).isNone do throw (IO.userError file)
"#,
    )
    .unwrap();
    let result = std::process::Command::new(lake().unwrap())
        .current_dir(pkg)
        .args(["env", "lean", "--run"])
        .arg(check)
        .arg(dir)
        .arg(name)
        .arg(copier)
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}{}",
        String::from_utf8_lossy(&result.stdout),
        String::from_utf8_lossy(&result.stderr)
    );
}

// The unsigned operation must be interpreted even though the original
// signed law will fail. At -10, the first remainder is -3. For the
// second operation the unsigned interpretation of -13 gives 3 mod 31.
fn check_arithmetic_steps(dir: &Path, function: u64) {
    let unsigned = fs::read(dir.join("app.wasm")).unwrap();
    let probe = scratch("wasm-unsigned-step");
    mutate_word(&probe, &unsigned, &[0x42, 31, 0x82], 1, 0);
    // Replace i64.const 31 and rem_u by local.get phase and shl. This
    // keeps the first remainder live at slot 2 and the new result at 3.
    let mut shifted = unsigned;
    let offset = shifted
        .windows(3)
        .position(|b| b == [0x42, 31, 0x82])
        .unwrap();
    shifted[offset..offset + 3].copy_from_slice(&[0x20, 2, 0x86]);
    fs::write(probe.join("shift.wasm"), shifted).unwrap();
    let check = probe.join("Step.lean");
    fs::write(
        &check,
        format!(
            r#"import Artifact
open HaleWasm.Heap.Spine
def main (args : List String) : IO Unit := do
  let [modified, zero, shift] := args | throw (IO.userError "expected three modules")
  let read := fun path => do
    let data ← IO.FS.readBinFile path
    pure (⟨data.size, data.data.foldr (fun x n => n * 256 + x.toNat) 1⟩ : HaleWasm.Bytes)
  let step := fun b phase => advance b LinkedMap0_{function}.Prior.entry ⟨1,[some (-10),none]⟩ [phase]
  unless step artifactBytes 12 == some (.resume [13] (some ⟨1,[some (-13),none]⟩)) do
    throw (IO.userError "lost signed result")
  unless step (← read modified) 12 == some (.resume [13] (some ⟨1,[some 3,none]⟩)) do
    throw (IO.userError "lost unsigned result or phase")
  let trap ← read zero
  unless (step trap 12).isNone && step trap 15 == some (.stop ⟨0,[]⟩) do
    throw (IO.userError "zero divisor must reject only the taken path")
  let shifted ← read shift
  for (n,v) in [(64,-13),(65,-26),(-1,9223372036854775808)] do
    unless step shifted n == some (.resume [n+1] (some ⟨1,[some v,none]⟩)) do
      throw (IO.userError "lost shift mask, value or recursive phase")
"#
        ),
    )
    .unwrap();
    let result = std::process::Command::new(lake().unwrap())
        .current_dir(dir.join("pkg"))
        .args(["env", "lean", "--run"])
        .arg(check)
        .arg(dir.join("app.wasm"))
        .arg(probe.join("app.wasm"))
        .arg(probe.join("shift.wasm"))
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}{}",
        String::from_utf8_lossy(&result.stdout),
        String::from_utf8_lossy(&result.stderr)
    );
}

#[test]
fn forwarded_words_remain_live_across_two_signed_remainders() {
    if !available() {
        return;
    }
    let dir = fixture("calibrated_line.hl", "wasm-forwarded-remainders");
    let path = dir.join("main.hl");
    let source = fs::read_to_string(&path)
        .unwrap()
        .replace(
            "fn item(",
            "fn bias(x: Int) -> Int { return (x + 7) % 257; }\n\
             fn adjust(x: Int) -> Int { return (x + bias(x)) % 31; }\nfn item(",
        )
        .replace("item(x + 7,", "item(adjust(x),");
    fs::write(path, source).unwrap();
    build(&dir);
    execute(&dir, 27, 0);
    let (code, out, err) = verify(&dir);
    assert_eq!(code, 0, "{out} {err}");
    let m = manifest(&dir);
    let b = &m["artifact"]["bindings"][0];
    assert_eq!(b["symbol"], "release");
    assert_eq!(b["prior"]["symbol"], "calibrate");
    assert_eq!(b["prior"]["forwarded_words"], 1);
    audit_results(&dir, "app.wasm", &m, "signed", None);

    // Both remainders see positive dividends in main. Changing the
    // second instruction to rem_u changes a negative sample's result.
    let bytes = fs::read(dir.join("app.wasm")).unwrap();
    mutate_word(&dir, &bytes, &[0x42, 31, 0x81], 2, 0x82);
    execute(&dir, 27, 0);
    check_arithmetic_steps(&dir, b["function"].as_u64().unwrap());
    let (code, out, err) = verify(&dir);
    assert_ne!(code, 0, "{out} {err}");
    assert!(
        format!("{out}{err}").contains("linked transition"),
        "{out} {err}"
    );
}

#[test]
fn scalar_query_checks_the_producers_argument_and_each_recurring_word() {
    if !available() {
        return;
    }
    let dir = fixture("window_reading.hl", "wasm-window-reading");
    build(&dir);
    execute(&dir, 5, 0);
    let (code, out, err) = verify(&dir);
    assert_eq!(code, 0, "{out} {err}");
    let m = manifest(&dir);
    let a = &m["artifact"];
    assert_eq!(a["coverage"]["model_only_ordinals"], serde_json::json!([]));
    assert_eq!(a["coverage"]["whole_program"], false);
    let b = &a["bindings"][0];
    assert_eq!(b["observation"], "recursive-scalar");
    assert_eq!(b["symbol"], "scan");
    assert_eq!(b["forwarded_words"], 2);
    assert_eq!(b["prior"]["symbol"], "front");
    assert_eq!(b["prior"]["arguments"], serde_json::json!([2]));
    audit_results(&dir, "app.wasm", &m, "checked", None);

    // Both slots have the right type. Only the second one was passed.
    let mut changed = m.clone();
    changed["artifact"]["bindings"][0]["prior"]["arguments"] = serde_json::json!([1]);
    audit_results(
        &dir,
        "app.wasm",
        &changed,
        "wrong_word",
        Some("recursive image evidence"),
    );
    let mut changed = m;
    changed["artifact"]["bindings"][0]["prior"]["arguments"] = serde_json::json!([3]);
    audit_results(
        &dir,
        "app.wasm",
        &changed,
        "missing_word",
        Some("invalid scalar producer argument"),
    );

    // Change only the remaining length passed to the child. This does
    // not change the command output or the producer's bytecode.
    let bytes = fs::read(dir.join("app.wasm")).unwrap();
    mutate_word(&dir, &bytes, &[0x20, 3, 0x42, 0x7f, 0x7c, 0x10], 3, 0);
    execute(&dir, 5, 0);
    let (code, out, err) = verify(&dir);
    assert_ne!(code, 0, "{out} {err}");
    assert!(
        format!("{out}{err}").contains("could not verify the linked query"),
        "{out} {err}"
    );
}

#[test]
fn word_helper_preserves_its_own_claim_and_leaves_the_caller_open() {
    if !available() {
        return;
    }
    let dir = fixture("paused_journal.hl", "wasm-journal-helper");
    // A second ordinary claim retains this calibration entry. Its two
    // words are independent of the record path the command exercises.
    let file = dir.join("main.hl");
    let src = fs::read_to_string(&file)
        .unwrap()
        .replace("fn record(", "fn measure(value: Int, mode: Int) -> Int { return value * 3 + mode; }\nfn record(")
        .replace("record(mode, x, old)", "record(mode, measure(x, mode), old)")
        .replace("Line::Note(x + 1, old)", "Line::Note((x * 3 + mode) + 1, old)")
        .replace("claims { readings:", "group meters = { measure };\nclaims { calibration: require ensures(all meters, result == mode + value * 3); readings:");
    fs::write(file, src).unwrap();
    build(&dir);
    execute(&dir, 40, 0);
    let (code, out, err) = verify(&dir);
    assert_eq!(code, 0, "{out} {err}");
    let m = manifest(&dir);
    let a = &m["artifact"];
    assert_eq!(a["word_helpers"].as_array().unwrap().len(), 1);
    let helper = &a["word_helpers"][0];
    assert_eq!(helper["symbol"], "measure");
    assert_eq!(helper["arity"], 2);
    assert_eq!(helper["ordinal"], 1);
    assert_eq!(a["coverage"]["model_only_ordinals"], serde_json::json!([1]));
    assert_eq!(a["entries"].as_array().unwrap().len(), 1);
    assert_eq!(a["bindings"].as_array().unwrap().len(), 1);
    assert_eq!(a["bindings"][0]["ordinal"], 0);
    audit_results(&dir, "app.wasm", &m, "checked", None);
    for (field, bad) in [
        ("arity", serde_json::json!(1)),
        ("symbol", serde_json::json!("record")),
        ("structural_worker", helper["structural_member"].clone()),
    ] {
        let mut wrong = m.clone();
        wrong["artifact"]["word_helpers"][0][field] = bad;
        audit_results(
            &dir,
            "app.wasm",
            &wrong,
            field,
            Some("structural word helper mismatch"),
        );
    }
    let mut promoted = m.clone();
    promoted["artifact"]["bindings"][0]["theorem"] = helper["word_execution"].clone();
    audit_results(&dir, "app.wasm", &promoted, "promoted", Some("word helper"));

    // Only the separate private entry changes. The inlined recorder
    // still prints 40, but the retained entry can no longer replay.
    let bytes = fs::read(dir.join("app.wasm")).unwrap();
    mutate_word(
        &dir,
        &bytes,
        &[0x20, 1, 0x42, 3, 0x7e, 0x20, 2, 0x7c, 0x0b],
        6,
        1,
    );
    execute(&dir, 40, 0);
    let (code, out, err) = verify(&dir);
    assert_ne!(code, 0, "{out} {err}");
    assert!(
        format!("{out}{err}").contains("Artifact.lean"),
        "{out} {err}"
    );
}

#[test]
fn history_update_checks_its_tail_and_cannot_bind_the_caller() {
    if !available() {
        return;
    }
    let dir = fixture("phase_journal.hl", "wasm-log-update");
    build(&dir);
    execute(&dir, 26, 0);
    let (code, out, err) = verify(&dir);
    assert_eq!(code, 0, "{out} {err}");
    let m = manifest(&dir);
    let a = &m["artifact"];
    let updates = a["state_updates"].as_array().unwrap();
    assert_eq!(updates.len(), 1);
    let u = &updates[0];
    assert_eq!(u["symbol"], "record");
    assert_eq!(u["pass_symbol"], "retain");
    assert_eq!(u["ordinal"], 0);
    assert_eq!(a["coverage"]["model_only_ordinals"], serde_json::json!([0]));
    assert_eq!(a["bindings"], serde_json::json!([]));
    audit_results(&dir, "app.wasm", &m, "checked", None);
    for (field, bad) in [
        ("pass_symbol", serde_json::json!("record")),
        ("structural_worker", u["structural_member"].clone()),
        ("copier", u["pass_symbol"].clone()),
    ] {
        let mut wrong = m.clone();
        wrong["artifact"]["state_updates"][0][field] = bad;
        audit_results(
            &dir,
            "app.wasm",
            &wrong,
            field,
            Some("structural state update mismatch"),
        );
    }
    let mut promoted = m.clone();
    promoted["artifact"]["bindings"] = serde_json::json!([{
        "theorem":u["update_execution"], "ordinal":0
    }]);
    audit_results(
        &dir,
        "app.wasm",
        &promoted,
        "promoted",
        Some("state update"),
    );

    // Give the new sample to the recursive pass instead of the phase.
    // The command reads only the head. The universal image includes the tail.
    let bytes = fs::read(dir.join("app.wasm")).unwrap();
    mutate_word(
        &dir,
        &bytes,
        &[
            0x20, 0, 0x20, 2, 0x20, 3, 0x10, 0x82, 0x80, 0x80, 0x80, 0, 0x21, 4,
        ],
        5,
        1,
    );
    execute(&dir, 26, 0);
    let (code, out, err) = verify(&dir);
    assert_ne!(code, 0, "{out} {err}");
    assert!(
        format!("{out}{err}").contains("could not verify the linked history update"),
        "{out} {err}"
    );
}
