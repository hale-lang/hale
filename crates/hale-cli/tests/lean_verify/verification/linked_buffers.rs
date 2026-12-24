//! A function that writes a caller's array, held to its ordered source
//! on the instructions the linker left. The proof has to accept what the
//! compiler emits for unrelated programs, on every placement of the
//! arrays, and refuse a file whose entry stores elsewhere.
#![cfg(any(
    all(target_os = "linux", target_arch = "x86_64"),
    all(target_os = "macos", target_arch = "aarch64")
))]
use super::*;
use serde_json::{json, Value};

/// Build the fixture and run it, then emit its package against the file.
fn linked(which: &str, tag: &str) -> PathBuf {
    let dir = fixture(which, tag);
    let mut args = vec!["build", "main.hl", "-o", "app"];
    args.extend(tuning(true));
    let (code, out, err) = run(&args, &dir);
    assert_eq!(code, 0, "{out} {err}");
    let ran = std::process::Command::new(dir.join("app"))
        .output()
        .unwrap();
    assert!(ran.status.success(), "{ran:?}");
    dir
}

fn verify(dir: &Path, app: &str, check: bool) -> (i32, String) {
    let mut args = vec![
        "verify",
        "main.hl",
        "--lean",
        "pkg",
        "--lean-derive",
        "--lean-artifact",
        app,
    ];
    if check {
        args.extend(["--check-lean", "pkg"]);
    }
    let (code, out, err) = run(&args, dir);
    (code, format!("{out} {err}"))
}

fn audit(dir: &Path, app: &str, out: &str) -> (i32, String) {
    let args = [
        "ingest-lean",
        "--fold-imports",
        "--package",
        "pkg",
        "--artifact",
        app,
        "-o",
        out,
    ];
    let (code, out, err) = run(&args, dir);
    (code, format!("{out} {err}"))
}

fn row<'a>(m: &'a Value, symbol: &str) -> &'a Value {
    m["artifact"]["buffers"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["symbol"] == symbol)
        .unwrap()
}

/// Move the store to word 5 of `posted` to word 4, in the entry's own
/// instructions and nowhere else.
fn misplaced(bytes: &mut [u8], entry: &Value) {
    let at = entry["offset"].as_u64().unwrap() as usize;
    let code = &mut bytes[at..at + entry["window"].as_u64().unwrap() as usize];
    if cfg!(target_arch = "aarch64") {
        // STR Xt,[Xn,#40], whose offset is counted in words.
        let hits: Vec<_> = (0..code.len())
            .step_by(4)
            .filter(|&i| {
                let w = u32::from_le_bytes(code[i..i + 4].try_into().unwrap());
                w >> 22 == 0xf900_0000 >> 22 && w >> 10 & 0xfff == 5
            })
            .collect();
        assert_eq!(hits.len(), 1);
        code[hits[0] + 1] ^= 0x04; // 5 to 4
    } else {
        // MOV [r64+0x28],r64.
        let hits: Vec<_> = (0..code.len() - 3)
            .filter(|&i| {
                code[i] & 0xf8 == 0x48
                    && code[i + 1] == 0x89
                    && code[i + 2] >> 6 == 1
                    && code[i + 3] == 0x28
            })
            .collect();
        assert_eq!(hits.len(), 1);
        code[hits[0] + 3] = 0x20;
    }
}

#[test]
fn a_linked_entry_carries_out_its_ordered_stores_wherever_the_arrays_lie() {
    if lake().is_none() {
        return;
    }
    let dir = linked("settlement.hl", "linked-settlement");
    let (code, text) = verify(&dir, "app", true);
    assert_eq!(code, 0, "{text}");
    let m = manifest(&dir);
    assert_eq!(m["artifact"]["profile"], "hale-buffer-v1");
    // The entry's proof is no proof of the claim about its result.
    assert_eq!(m["artifact"]["bindings"], json!([]));
    assert_eq!(m["artifact"]["coverage"]["model_only_ordinals"], json!([0]));
    let entry = row(&m, "settle").clone();
    let id = entry["function"].as_u64().unwrap();
    assert_eq!(entry["status"], "linked");
    assert_eq!(entry["theorem"], format!("carries_{id}"));
    assert_eq!(entry["registers"].as_array().unwrap().len(), 4);
    assert_eq!(
        entry["requires"],
        json!([
            "live_layout",
            "arrays_outside_entry_frame",
            "runtime_calls_return",
            "runtime_calls_preserve_declared_arrays"
        ])
    );
    let (code, text) = audit(&dir, "app", "graph");
    assert_eq!(code, 0, "{text}");
    assert!(text.contains(" 0 flagged"), "{text}");
    let summary = fs::read_to_string(dir.join("graph/coverage.json")).unwrap();
    let summary: Value = serde_json::from_str(&summary).unwrap();
    assert_eq!(
        summary["package"]["linked_buffers"],
        m["artifact"]["buffers"]
    );

    // Orders, overlaps, bounds and instruction forms on small trees.
    check_examples(&dir, "buffer_entries");

    // A report about another place, register or premise than the
    // theorem's is refused, with every file of the package untouched.
    let path = dir.join("pkg/MANIFEST.json");
    let original = fs::read_to_string(&path).unwrap();
    let mut requires = entry["requires"].clone();
    requires.as_array_mut().unwrap().pop();
    for (key, value) in [
        ("address", json!(entry["address"].as_u64().unwrap() + 4)),
        ("registers", json!([1, 2, 3])),
        ("requires", requires),
    ] {
        let mut forged = m.clone();
        forged["artifact"]["buffers"][0][key] = value;
        fs::write(&path, serde_json::to_string(&forged).unwrap()).unwrap();
        let (code, text) = audit(&dir, "app", &format!("forged-{key}"));
        assert_ne!(code, 0, "{key}: {text}");
    }
    fs::write(&path, original).unwrap();

    // One store of the linked entry goes to the neighbouring word. The
    // model and the source are what they were.
    let mut bytes = fs::read(dir.join("app")).unwrap();
    misplaced(&mut bytes, &entry);
    fs::write(dir.join("misplaced"), bytes).unwrap();
    let (code, text) = verify(&dir, "misplaced", true);
    assert_ne!(code, 0, "{text}");
    assert!(
        text.contains("artifact proof refused") && text.contains("Artifact.lean"),
        "{text}"
    );
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn copies_and_nested_calls_keep_their_linked_entries() {
    if lake().is_none() {
        return;
    }
    for (which, symbol, open) in [
        ("word_copy.hl", "measure", None),
        ("buffer_calls.hl", "combine", Some("split")),
    ] {
        let dir = linked(which, symbol);
        let (code, text) = verify(&dir, "app", true);
        assert_eq!(code, 0, "{text}");
        let m = manifest(&dir);
        assert_eq!(row(&m, symbol)["status"], "linked");
        // The word claims beside it keep their own linked proofs.
        assert_eq!(m["artifact"]["bindings"].as_array().unwrap().len(), 1);
        // A function without an ordered source has nothing to be held to.
        if let Some(open) = open {
            let rows = m["artifact"]["buffers"].as_array().unwrap();
            assert!(rows.iter().all(|r| r["symbol"] != open));
        }
        let (code, text) = audit(&dir, "app", "graph");
        assert_eq!(code, 0, "{text}");
        assert!(text.contains(" 0 flagged"), "{text}");
        fs::remove_dir_all(dir).unwrap();
    }
}

#[test]
fn an_entry_in_vector_registers_is_open_with_the_reason() {
    let dir = linked("layer.hl", "linked-layer");
    let (code, text) = verify(&dir, "app", false);
    if cfg!(target_arch = "aarch64") {
        assert_eq!(code, 0, "{text}");
        assert_eq!(row(&manifest(&dir), "layer")["status"], "linked");
    } else {
        // The claim has no linked proof either, so there is no package.
        assert_ne!(code, 0, "{text}");
        assert!(
            text.contains("`layer` has no linked proof") && text.contains("vector registers"),
            "{text}"
        );
    }
    fs::remove_dir_all(dir).unwrap();
}

/// A tuned build uses VEX instructions for the row, and the entry beside
/// it keeps its proof.
#[cfg(target_arch = "x86_64")]
#[test]
fn a_vector_entry_of_a_tuned_build_leaves_the_rest_of_the_package_proved() {
    if lake().is_none() {
        return;
    }
    let dir = fixture("panel.hl", "linked-panel");
    let build = ["build", "main.hl", "-o", "app", "--target-cpu", "x86-64-v3"];
    let (code, out, err) = run(&build, &dir);
    assert_eq!(code, 0, "{out} {err}");
    let (code, text) = verify(&dir, "app", true);
    assert_eq!(code, 0, "{text}");
    let m = manifest(&dir);
    assert_eq!(row(&m, "light")["status"], "open");
    let reason = row(&m, "light")["reason"].as_str().unwrap();
    assert!(reason.contains("vector registers"), "{reason}");
    assert_eq!(row(&m, "needle")["status"], "linked");
    fs::remove_dir_all(dir).unwrap();
}

/// The program's own command fails its assertion, so nothing can be
/// proved of it. The linked array entry beside it is the package's only
/// other evidence, and it stays.
#[test]
fn a_command_without_a_proof_leaves_the_linked_entry_in_place() {
    if lake().is_none() {
        return;
    }
    let read =
        |name: &str| fs::read_to_string(repo().join("tests/lean/verification").join(name)).unwrap();
    let settlement = read("settlement.hl");
    let (page, _) = settlement.split_once("fn main()").unwrap();
    let freight = read("freight.hl");
    assert_eq!(freight.matches("== 0 - 1200").count(), 1);
    let source = format!("{page}{}", freight.replace("== 0 - 1200", "== 1200"));
    let dir = fixture("freight.hl", "linked-open-command");
    fs::write(dir.join("main.hl"), source).unwrap();
    let mut args = vec!["build", "main.hl", "-o", "app"];
    args.extend(tuning(true));
    let (code, out, err) = run(&args, &dir);
    assert_eq!(code, 0, "{out} {err}");
    let (code, text) = verify(&dir, "app", true);
    assert_eq!(code, 0, "{text}");
    let m = manifest(&dir);
    let a = &m["artifact"];
    assert_eq!(row(&m, "settle")["status"], "linked", "{a}");
    assert_eq!(a["profile"], "hale-buffer-v1", "{a}");
    assert_eq!(a["bindings"], serde_json::json!([]), "{a}");
    assert!(a.get("command").is_none(), "{a}");
    let reason = a["coverage"]["open_command"].as_str().unwrap();
    assert!(reason.contains("a source assertion fails"), "{a}");
    let (code, text) = audit(&dir, "app", "graph");
    assert_eq!(code, 0, "{text}");
    assert!(text.contains(" 0 flagged"), "{text}");
    fs::remove_dir_all(dir).unwrap();
}

/// An array entry and a native method in one package. The theories of
/// both have a memory, a cell and a path of their own.
#[test]
fn an_array_entry_and_a_native_method_share_one_package() {
    if lake().is_none() {
        return;
    }
    let read = |name: &str| fs::read_to_string(repo().join("tests/lean").join(name)).unwrap();
    let settlement = read("verification/settlement.hl");
    // The claims of a program are those of its main locus.
    let (page, _) = settlement.split_once("claims {").unwrap();
    let dial = read("regressions/wasm-dial.hl");
    let ours = "    claims {\n        owed: require ensures(all postings, result >= 0);\n";
    assert_eq!(dial.matches("    claims {\n").count(), 1);
    let source = format!("{page}{}", dial.replace("    claims {\n", ours));
    let dir = fixture("settlement.hl", "linked-beside-method");
    fs::write(dir.join("main.hl"), source).unwrap();
    let mut args = vec!["build", "main.hl", "-o", "app"];
    args.extend(tuning(true));
    let (code, out, err) = run(&args, &dir);
    assert_eq!(code, 0, "{out} {err}");
    let (code, text) = verify(&dir, "app", true);
    assert_eq!(code, 0, "{text}");
    let m = manifest(&dir);
    let a = &m["artifact"];
    assert_eq!(row(&m, "settle")["status"], "linked", "{a}");
    let methods = a["methods"].as_array().unwrap();
    assert!(
        methods.iter().any(|r| r["status"] == "linked"),
        "{methods:?}"
    );
    assert!(!a["bindings"].as_array().unwrap().is_empty(), "{a}");
    let (code, text) = audit(&dir, "app", "graph");
    assert_eq!(code, 0, "{text}");
    assert!(text.contains(" 0 flagged"), "{text}");
    fs::remove_dir_all(dir).unwrap();
}
