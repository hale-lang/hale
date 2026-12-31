//! Recursive constructor maps in a linked native file, on Linux x86-64
//! and macOS ARM64. The worker and its deep copier are read from their
//! windows in the linked file and held, for every input, to the reference
//! the claim names. Changed code in either window, changed rows and a
//! package whose windows are not the file's are refused.
#![cfg(any(
    all(target_os = "linux", target_arch = "x86_64"),
    all(target_os = "macos", target_arch = "aarch64")
))]
use super::*;
use std::process::Command;

const REQUIRES: &str = "linked native file, faithful private symbols, live parent arena, well-formed immutable constructor input, sufficient stack, successful fresh aligned disjoint allocations and noninterfering arena operations";
const ARM: bool = cfg!(target_arch = "aarch64");

fn verify_with(dir: &Path, app: &str, pkg: &str) -> (i32, String, String) {
    run(
        &[
            "verify", "main.hl", "--lean-derive", "--lean", pkg, "--lean-artifact", app,
            "--check-lean", pkg,
        ],
        dir,
    )
}

fn audit(dir: &Path, name: &str, with_file: bool) -> (i32, String, String) {
    let mut args = vec!["ingest-lean", "--fold-imports", "--package", "pkg"];
    if with_file {
        args.extend(["--artifact", "app"]);
    }
    args.extend(["-o", name]);
    run(&args, dir)
}

/// Build and verify the fixture, check its rows, audit it with and
/// without the linked file, and replay its roots with an independent
/// checker where one is installed.
fn linked(source: &str, tag: &str) -> PathBuf {
    linked_as(source, tag, "recursive-image")
}

fn linked_as(source: &str, tag: &str, observation: &str) -> PathBuf {
    linked_claim(source, tag, observation, 0, &[])
}

/// As `linked_as`, for the claim `ordinal`, with the claims `model_only`
/// left to the model.
fn linked_claim(source: &str, tag: &str, observation: &str, ordinal: u64, model_only: &[u64]) -> PathBuf {
    let dir = fixture(source, tag);
    let mut build = vec!["build", "main.hl", "--lean-derive", "-o", "app"];
    build.extend(tuning(true));
    let (code, out, err) = run(&build, &dir);
    assert_eq!(code, 0, "{out} {err}");
    let (code, out, err) = verify_with(&dir, "app", "pkg");
    assert_eq!(code, 0, "{out} {err}");
    let m = manifest(&dir);
    let a = &m["artifact"];
    assert_eq!(a["coverage"]["model_only_ordinals"], serde_json::json!(model_only));
    let (b, e) = (&a["bindings"][bound(&m, ordinal)], &a["entries"][entry(&m, ordinal)]);
    assert_eq!(b["observation"], observation);
    let root = b["theorem"].as_str().unwrap().to_owned();
    assert!(root.starts_with(&format!("c_{ordinal}_f")) && root.ends_with("_bytes"), "{root}");
    assert_eq!(e["requires"], REQUIRES);
    assert_eq!(e["evidence"], "instruction-semantics");
    assert_eq!(e["worker"]["symbol"], b["symbol"]);
    assert_eq!(e["copier"]["symbol"], b["copier"]);
    for role in ["create", "set", "release"] {
        assert!(e["runtime"][role]["address"].is_u64(), "{e}");
    }
    for (name, with_file) in [("graph", true), ("unbound", false)] {
        let (code, out, err) = audit(&dir, name, with_file);
        assert_eq!(code, 0, "{out} {err}");
        let claims = format!("{} linked claims", a["bindings"].as_array().unwrap().len());
        assert!(format!("{out}{err}").contains(&claims), "{out} {err}");
        assert!(format!("{out}{err}").contains(" 0 flagged"), "{out} {err}");
    }
    replay(&dir, &root);
    dir
}

/// Where claim `ordinal`'s binding sits among the rows: a file can bind
/// more than one claim, as stored.hl does on ARM64.
fn bound(m: &serde_json::Value, ordinal: u64) -> usize {
    m["artifact"]["bindings"].as_array().unwrap().iter().position(|b| b["ordinal"] == ordinal).unwrap()
}

/// Where claim `ordinal`'s entry sits among the rows.
fn entry(m: &serde_json::Value, ordinal: u64) -> usize {
    let a = &m["artifact"];
    let invocation = format!("c_{ordinal}_f{}_map", a["bindings"][bound(m, ordinal)]["function"]);
    a["entries"].as_array().unwrap().iter().position(|e| e["invocation"] == invocation.as_str()).unwrap()
}

/// The audit's roots, exported and checked again by `leanchecker` and
/// `lean4lean`, each where it is installed.
fn replay(dir: &Path, root: &str) {
    let pkg = dir.join("pkg");
    let available = |tool: &str| {
        Command::new(lake().unwrap())
            .current_dir(&pkg)
            .args(["env", "which", tool])
            .output()
            .is_ok_and(|o| o.status.success())
    };
    if !available("leanexport") {
        return;
    }
    let report: serde_json::Value =
        serde_json::from_slice(&fs::read(dir.join("graph/coverage.json")).unwrap()).unwrap();
    let roots: Vec<String> = report["roots"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r.as_str().unwrap().to_owned())
        .collect();
    assert!(roots.iter().any(|r| r == root), "{roots:?}");
    let exported = Command::new(lake().unwrap())
        .current_dir(&pkg)
        .args(["env", "leanexport", "Main", "--"])
        .args(&roots)
        .output()
        .unwrap();
    assert!(exported.status.success(), "{}", String::from_utf8_lossy(&exported.stderr));
    let path = dir.join("roots.jsonl");
    fs::write(&path, &exported.stdout).unwrap();
    for (tool, flag) in [("leanchecker", "--from-export"), ("lean4lean", "--import")] {
        if !available(tool) {
            continue;
        }
        let checked = Command::new(lake().unwrap())
            .current_dir(&pkg)
            .args(["env", tool, flag])
            .arg(&path)
            .output()
            .unwrap();
        assert!(
            checked.status.success(),
            "{tool}: {}{}",
            String::from_utf8_lossy(&checked.stdout),
            String::from_utf8_lossy(&checked.stderr)
        );
    }
}

/// A copy of the linked file with one pattern changed inside the window
/// of `key` (the worker or the copier): exactly one of `patterns` occurs
/// there exactly once, and is replaced by its counterpart.
fn mutated(dir: &Path, key: &str, patterns: &[(&[u8], &[u8])], name: &str) -> String {
    mutated_at(dir, 0, key, patterns, name)
}

/// As `mutated`, in the entry at `at`.
fn mutated_at(dir: &Path, at: usize, key: &str, patterns: &[(&[u8], &[u8])], name: &str) -> String {
    let m = manifest(dir);
    let w = &m["artifact"]["entries"][at][key];
    let (start, len) = (w["offset"].as_u64().unwrap() as usize, w["window"].as_u64().unwrap() as usize);
    let mut bytes = fs::read(dir.join("app")).unwrap();
    let window = &bytes[start..start + len];
    let found: Vec<(usize, &[u8])> = patterns
        .iter()
        .flat_map(|(from, to)| {
            window
                .windows(from.len())
                .enumerate()
                .filter(move |(_, s)| s == from)
                .map(move |(i, _)| (i, *to))
        })
        .collect();
    assert_eq!(found.len(), 1, "{key}: {found:?}");
    let (at, to) = found[0];
    bytes[start + at..start + at + to.len()].copy_from_slice(to);
    fs::write(dir.join(name), bytes).unwrap();
    name.to_owned()
}

/// The verifier refuses a linked file whose code differs from the source.
fn refused(dir: &Path, app: &str) {
    let pkg = format!("pkg_{app}");
    let (code, out, err) = verify_with(dir, app, &pkg);
    assert_ne!(code, 0, "{app}: {out} {err}");
}

/// The tag the worker writes for a constructor with a child, 1, as 2.
const WORKER_TAG: &[(&[u8], &[u8])] = if ARM {
    // MOV W9,#1 before the tag store, as MOV W9,#2.
    &[(&[0x29, 0x00, 0x80, 0x52], &[0x49, 0x00, 0x80, 0x52])]
} else {
    // MOV DWORD PTR [RAX],1 or [RCX],1, with 2.
    &[
        (&[0xc7, 0x00, 0x01, 0x00, 0x00, 0x00], &[0xc7, 0x00, 0x02, 0x00, 0x00, 0x00]),
        (&[0xc7, 0x01, 0x01, 0x00, 0x00, 0x00], &[0xc7, 0x01, 0x02, 0x00, 0x00, 0x00]),
    ]
};

/// The tag a copier writes for a constructor with a child, 1, as 2.
const COPIER_TAG: &[(&[u8], &[u8])] = if ARM {
    // MOV W9,#1 or MOV W8,#1 before the tag store, as #2.
    &[
        (&[0x29, 0x00, 0x80, 0x52], &[0x49, 0x00, 0x80, 0x52]),
        (&[0x28, 0x00, 0x80, 0x52], &[0x48, 0x00, 0x80, 0x52]),
    ]
} else {
    WORKER_TAG
};

#[test]
fn a_linked_native_map_is_held_to_its_reference_on_every_input() {
    if lake().is_none() {
        return;
    }
    let dir = linked("score_adjustment.hl", "native-spine-scores");
    // The worker's added constant, 7, as 8; and the tag of either copy.
    let plus: &[(&[u8], &[u8])] = if ARM {
        // ADD X23,X23,#7 as #8.
        &[(&[0xf7, 0x1e, 0x00, 0x91], &[0xf7, 0x22, 0x00, 0x91])]
    } else {
        // ADD R13,7 as 8.
        &[(&[0x49, 0x83, 0xc5, 0x07], &[0x49, 0x83, 0xc5, 0x08])]
    };
    for (key, patterns, name) in [
        ("worker", plus, "app_plus"),
        ("worker", WORKER_TAG, "app_tag"),
        ("copier", COPIER_TAG, "app_copy"),
    ] {
        refused(&dir, &mutated(&dir, key, patterns, name));
    }

    // Rows the audit holds to the package and to the file.
    let m = manifest(&dir);
    for (dest, path, bad, refusal) in [
        ("wrong_premise", "/artifact/entries/0/requires", serde_json::json!("none"),
            "native recursive image evidence mismatch"),
        ("wrong_role", "/artifact/bindings/0/theorem", serde_json::json!("c_0_f0_map"),
            "native recursive image evidence mismatch"),
        ("wrong_window", "/artifact/entries/0/worker/address",
            serde_json::json!(m["artifact"]["entries"][0]["worker"]["address"].as_u64().unwrap() + 4),
            "linked recursive window does not match the manifest"),
        ("wrong_runtime", "/artifact/entries/0/runtime/create/address",
            serde_json::json!(m["artifact"]["entries"][0]["runtime"]["release"]["address"].clone()),
            "linked file runtime routines do not match"),
    ] {
        let mut altered = m.clone();
        *altered.pointer_mut(path).unwrap() = bad;
        audit_results(&dir, "app", &altered, dest, Some(refusal));
    }

    // A package whose worker window differs from the file's on a path the
    // reader never takes, a tag that is neither 0 nor 1: every theorem
    // still holds of the package's window, and the audit finds the file's
    // window is another.
    let artifact = dir.join("pkg/Artifact.lean");
    let text = fs::read_to_string(&artifact).unwrap();
    let (head, rest) = text.split_once("def workerCode : List Nat := [").unwrap();
    let (code, tail) = rest.split_once(']').unwrap();
    let mut bytes: Vec<u8> = code.split(',').map(|b| b.trim().parse().unwrap()).collect();
    // MOV X0,#0 as MOV X0,#1; XOR EDI,EDI as XOR ESI,ESI.
    let (from, to): (&[u8], &[u8]) = if ARM {
        (&[0x00, 0x00, 0x80, 0xd2], &[0x20, 0x00, 0x80, 0xd2])
    } else {
        (&[0x31, 0xff], &[0x31, 0xf6])
    };
    let at: Vec<usize> = bytes
        .windows(from.len())
        .enumerate()
        .filter(|(_, s)| *s == from)
        .map(|(i, _)| i)
        .collect();
    assert_eq!(at.len(), 1, "{at:?}");
    bytes[at[0]..at[0] + to.len()].copy_from_slice(to);
    let edited = format!(
        "{head}def workerCode : List Nat := [{}]{tail}",
        bytes.iter().map(u8::to_string).collect::<Vec<_>>().join(", ")
    );
    fs::write(&artifact, &edited).unwrap();
    let digest: String = openssl::sha::sha256(edited.as_bytes())
        .iter()
        .map(|x| format!("{x:02x}"))
        .collect();
    let mut m = manifest(&dir);
    m["files"]["Artifact.lean"] = digest.into();
    fs::write(dir.join("pkg/MANIFEST.json"), serde_json::to_vec(&m).unwrap()).unwrap();
    let (code, out, err) = audit(&dir, "other_window", true);
    assert_ne!(code, 0, "{out} {err}");
    assert!(
        format!("{out}{err}").contains("could not match the supplied native file to imported recursive windows"),
        "{out} {err}"
    );
}

#[test]
fn an_unrelated_native_map_with_its_child_first_is_held_to_its_reference() {
    if lake().is_none() {
        return;
    }
    let dir = linked("tap_gains.hl", "native-spine-gains");
    for (key, patterns, name) in [("worker", WORKER_TAG, "app_tag"), ("copier", COPIER_TAG, "app_copy")] {
        refused(&dir, &mutated(&dir, key, patterns, name));
    }
}

/// A group of two maps whose second member `main` never calls: the
/// linker leaves it out, and the claim stays model-only even though the
/// first member's window is there. With both members called, both bind.
#[test]
fn a_group_with_a_member_missing_from_the_file_stays_model_only() {
    if lake().is_none() {
        return;
    }
    let source = fs::read_to_string(repo().join("tests/lean/verification/score_adjustment.hl")).unwrap();
    let again = "
fn adjustAgain(xs: Scores) -> Results {
    return match xs.node {
        Score::End -> Results { node: ResultRow::End },
        Score::Mark(x, rest) -> Results { node: ResultRow::Rank((x & 255) + 7, adjustAgain(rest)) },
    };
}
";
    let grouped = source.replace(
        "group scoreReaders = { adjust };",
        &format!("{again}\ngroup scoreReaders = {{ adjust, adjustAgain }};"),
    );
    assert_ne!(grouped, source);
    let both = grouped.replace(
        "println(count(adjust(xs)));",
        "println(count(adjust(xs)) + count(adjustAgain(xs)));",
    );
    assert_ne!(both, grouped);
    for (tag, text, linked) in [("native-spine-missing", &grouped, false), ("native-spine-both", &both, true)] {
        let dir = scratch(tag);
        fs::write(dir.join("main.hl"), text).unwrap();
        let mut build = vec!["build", "main.hl", "--lean-derive", "-o", "app"];
        build.extend(tuning(true));
        let (code, out, err) = run(&build, &dir);
        assert_eq!(code, 0, "{out} {err}");
        let (code, out, err) = verify_with(&dir, "app", "pkg");
        if linked {
            assert_eq!(code, 0, "{out} {err}");
            let m = manifest(&dir);
            assert_eq!(m["artifact"]["coverage"]["model_only_ordinals"], serde_json::json!([]));
            assert_eq!(m["artifact"]["bindings"].as_array().unwrap().len(), 2);
        } else {
            assert_ne!(code, 0, "{out} {err}");
            assert!(
                format!("{out}{err}").contains("no artifact proof profile for the selected native claims"),
                "{out} {err}"
            );
        }
    }
}

/// A worker that carries a control word and a forwarded word, entered by
/// the member with its initial words: each phase of the linked worker is
/// held to the source's step, and the member to the reference.
#[test]
fn a_linked_native_worker_with_words_is_held_to_its_reference_on_every_input() {
    if lake().is_none() {
        return;
    }
    let dir = linked_as("roster.hl", "native-spine-roster", "initialized-recursive-image");
    let m = manifest(&dir);
    assert_eq!(m["artifact"]["bindings"][0]["initial_words"], serde_json::json!([4, 0]));
    // The next seat the worker passes, 8, as 9; and the copier's tag.
    let seat: &[(&[u8], &[u8])] = if ARM {
        // MOV W2,#8 as #9.
        &[(&[0x02, 0x01, 0x80, 0x52], &[0x22, 0x01, 0x80, 0x52])]
    } else {
        // MOV EDX,8 as 9.
        &[(&[0xba, 0x08, 0x00, 0x00, 0x00], &[0xba, 0x09, 0x00, 0x00, 0x00])]
    };
    for (key, patterns, name) in [("worker", seat, "app_seat"), ("copier", COPIER_TAG, "app_copy")] {
        refused(&dir, &mutated(&dir, key, patterns, name));
    }
    // Initial words the member does not pass.
    let mut altered = m.clone();
    altered["artifact"]["bindings"][0]["initial_words"] = serde_json::json!([8, 0]);
    audit_results(&dir, "app", &altered, "wrong_initial", Some("native recursive image evidence mismatch"));
}

/// An unrelated worker with words: two phases, and a word written from a
/// carried register and the input's word.
#[test]
fn an_unrelated_native_worker_with_words_is_held_to_its_reference() {
    if lake().is_none() {
        return;
    }
    let dir = linked_as("pair_sums.hl", "native-spine-pairs", "initialized-recursive-image");
    assert_eq!(manifest(&dir)["artifact"]["bindings"][0]["initial_words"], serde_json::json!([1, 0]));
    // The phase the worker passes after the first of a pair, 2, as 3.
    let phase: &[(&[u8], &[u8])] = if ARM {
        // MOV W2,#2 as #3.
        &[(&[0x42, 0x00, 0x80, 0x52], &[0x62, 0x00, 0x80, 0x52])]
    } else {
        // MOV EDX,2 as 3.
        &[(&[0xba, 0x02, 0x00, 0x00, 0x00], &[0xba, 0x03, 0x00, 0x00, 0x00])]
    };
    refused(&dir, &mutated(&dir, "worker", phase, "app_phase"));
}

/// roster.hl with its worker and its reference each carrying `extra` more
/// words, each one larger in every recursive call and added to each leader
/// written. A word passed on unchanged would be a constant the compiler
/// propagates into the worker, which then takes fewer words than the source.
fn roster_with(extra: usize) -> String {
    roster_words(extra, true)
}

/// As `roster_with`, with each word passed on unchanged (`grow` false): a
/// constant the member enters, which the compiler folds into the worker.
fn roster_words(extra: usize, grow: bool) -> String {
    let source = fs::read_to_string(repo().join("tests/lean/verification/roster.hl")).unwrap();
    let params: String = (0..extra).map(|j| format!(", w{j}: Int")).collect();
    let pass: String = (0..extra)
        .map(|j| if grow { format!(", w{j} + 1") } else { format!(", w{j}") })
        .collect();
    let sum: String = (0..extra).map(|j| format!(" + w{j}")).collect();
    let initial: String = (0..extra).map(|j| format!(", {}", j + 1)).collect();
    let mut edited = source.clone();
    for (from, to) in [
        ("fn assemble(xs: People, seat: Int, leader: Int)".to_owned(), format!("fn assemble(xs: People, seat: Int, leader: Int{params})")),
        ("Team::Leader(leader, assemble(tail, 4, 0))".to_owned(), format!("Team::Leader(leader{sum}, assemble(tail, 4, 0{pass}))")),
        ("assemble(tail, 8, id)".to_owned(), format!("assemble(tail, 8, id{pass})")),
        ("assemble(tail, 12, leader)".to_owned(), format!("assemble(tail, 12, leader{pass})")),
        ("fn select(xs: People, seat: Int, first: Int)".to_owned(), format!("fn select(xs: People, seat: Int, first: Int{params})")),
        ("Team::Leader(first, select(tail, 4, 0))".to_owned(), format!("Team::Leader(first{sum}, select(tail, 4, 0{pass}))")),
        ("select(tail, 12, first)".to_owned(), format!("select(tail, 12, first{pass})")),
        ("select(tail, 8, id)".to_owned(), format!("select(tail, 8, id{pass})")),
        ("return assemble(xs, 4, 0);".to_owned(), format!("return assemble(xs, 4, 0{initial});")),
        ("return select(xs, 4, 0);".to_owned(), format!("return select(xs, 4, 0{initial});")),
    ] {
        assert_eq!(edited.matches(&from).count(), 1, "{from}");
        edited = edited.replace(&from, &to);
    }
    edited
}

/// The reader reads six words after the input: X2 to X7 on ARM64, and
/// RDX, RCX, R8, R9 plus two caller stack words (`[RSP+8]`, `[RSP+16]`)
/// on System V x86-64. A worker with six words links; with one more, the
/// claim stays model-only, and no proof of the worker is written.
#[test]
fn a_native_worker_links_with_its_register_words_and_stays_model_only_with_one_more() {
    if lake().is_none() {
        return;
    }
    let words = 6;
    for (extra, linked) in [(words - 2, true), (words - 1, false)] {
        let dir = scratch(&format!("native-spine-words-{}", 2 + extra));
        fs::write(dir.join("main.hl"), roster_with(extra)).unwrap();
        let mut build = vec!["build", "main.hl", "--lean-derive", "-o", "app"];
        build.extend(tuning(true));
        let (code, out, err) = run(&build, &dir);
        assert_eq!(code, 0, "{out} {err}");
        let (code, out, err) = verify_with(&dir, "app", "pkg");
        if linked {
            assert_eq!(code, 0, "{out} {err}");
            let m = manifest(&dir);
            assert_eq!(m["artifact"]["coverage"]["model_only_ordinals"], serde_json::json!([]));
            assert_eq!(m["artifact"]["bindings"][0]["observation"], "initialized-recursive-image");
            assert_eq!(m["artifact"]["entries"][0]["arity"], words + 1);
        } else {
            // The closed command in `main` may still link; the claim does not.
            assert_eq!(code, 0, "{out} {err}");
            let m = manifest(&dir);
            assert_eq!(m["artifact"]["coverage"]["model_only_ordinals"], serde_json::json!([0]));
            assert!(m["artifact"]["bindings"].as_array().unwrap().iter().all(|b| b["ordinal"] != 0), "{m}");
        }
    }
}

/// No worker of the program gets a recursive binding. Whether the verify
/// succeeds depends on what else in the program links, so it is not what
/// is held here: with nothing else, it ends with no artifact proof
/// profile. Every claim is then bound otherwise or model-only.
fn unbound(dir: &Path, code: i32, out: &str, err: &str) {
    if code != 0 {
        assert!(
            format!("{out}{err}").contains("no artifact proof profile for the selected native claims"),
            "{out} {err}"
        );
        return;
    }
    let m = manifest(dir);
    assert!(
        m["artifact"]["bindings"].as_array().unwrap().iter().all(|b| {
            b["observation"] != "recursive-image" && b["observation"] != "initialized-recursive-image"
        }),
        "{m}"
    );
    let unlinked = m["artifact"]["coverage"]["model_only_ordinals"].as_array().unwrap().clone();
    for t in m["theorems"].as_array().unwrap() {
        let claimed = m["artifact"]["bindings"].as_array().unwrap().iter().any(|b| b["ordinal"] == t["ordinal"]);
        assert!(claimed || unlinked.contains(&t["ordinal"]), "{m}");
    }
}

/// Workers the native reading does not cover keep their claims model-only,
/// as on main, with no proof of the worker written: one whose added words
/// every call passes on unchanged (the compiler folds them into the
/// worker), pair_bits.hl with its accumulator masked before the shift, a
/// shifted mask, framed_sums.hl with its sums taken modulo 65519, a
/// modulus no checked fact covers, and score_adjustment.hl's map taking
/// a remainder by 7, which no map plan names.
#[test]
fn native_workers_the_reading_does_not_cover_stay_model_only() {
    if lake().is_none() {
        return;
    }
    let dir = scratch("native-spine-folded");
    fs::write(dir.join("main.hl"), roster_words(2, false)).unwrap();
    let mut build = vec!["build", "main.hl", "--lean-derive", "-o", "app"];
    build.extend(tuning(true));
    let (code, out, err) = run(&build, &dir);
    assert_eq!(code, 0, "{out} {err}");
    let (code, out, err) = verify_with(&dir, "app", "pkg");
    // The closed command in `main` still links; the claim does not.
    assert_eq!(code, 0, "{out} {err}");
    let m = manifest(&dir);
    assert_eq!(m["artifact"]["coverage"]["model_only_ordinals"], serde_json::json!([0]));
    assert!(m["artifact"]["bindings"].as_array().unwrap().iter().all(|b| b["ordinal"] != 0), "{m}");

    let dir = scratch("native-spine-shifted-mask");
    let source = fs::read_to_string(repo().join("tests/lean/verification/pair_bits.hl")).unwrap();
    let edited = source.replace("(x & 3) ^ (acc << 2)", "(x & 3) ^ ((acc & 255) << 2)");
    assert_ne!(edited, source);
    fs::write(dir.join("main.hl"), edited).unwrap();
    let (code, out, err) = run(&build, &dir);
    assert_eq!(code, 0, "{out} {err}");
    let (code, out, err) = verify_with(&dir, "app", "pkg");
    unbound(&dir, code, &out, &err);

    let dir = scratch("native-spine-other-modulus");
    let source = fs::read_to_string(repo().join("tests/lean/verification/framed_sums.hl")).unwrap();
    assert_eq!(source.matches("% 65521").count(), 2);
    fs::write(dir.join("main.hl"), source.replace("% 65521", "% 65519")).unwrap();
    let (code, out, err) = run(&build, &dir);
    assert_eq!(code, 0, "{out} {err}");
    let (code, out, err) = verify_with(&dir, "app", "pkg");
    unbound(&dir, code, &out, &err);

    let dir = scratch("native-spine-map-remainder");
    let source = fs::read_to_string(repo().join("tests/lean/verification/score_adjustment.hl")).unwrap();
    let edited = source
        .replace("(x & 255) + 7", "(x & 255) % 7")
        .replace("7 + (x & 255)", "(x & 255) % 7");
    assert_eq!(edited.matches("% 7").count(), 2);
    fs::write(dir.join("main.hl"), edited).unwrap();
    let (code, out, err) = run(&build, &dir);
    assert_eq!(code, 0, "{out} {err}");
    let (code, out, err) = verify_with(&dir, "app", "pkg");
    unbound(&dir, code, &out, &err);
}

/// literal_run.hl's `scan`: each step inserts the input's low bit below
/// the shifted code, `(x & 1) ^ (p << 1)`, which ARM64 writes as a
/// bit-field insert and x86-64 writes as a 32-bit `andl` and `leaq`
/// doubling sum. It carries the count, the bit count (its control word)
/// and the code, and links on both targets.
#[test]
fn a_native_worker_that_inserts_a_bit_links_on_arm64() {
    if lake().is_none() {
        return;
    }
    let dir = linked_claim("literal_run.hl", "native-spine-literal-run", "initialized-recursive-image", 0, &[1, 2]);
    let b = &manifest(&dir)["artifact"]["bindings"][0];
    assert_eq!(b["symbol"], "scan");
    assert_eq!(b["capacity"], "c_0_capacity");
    assert_eq!(b["initial_words"], serde_json::json!([0, 0]));
    assert_eq!(b["forwarded_words"], 1);
    let (six, seven): (&[(&[u8], &[u8])], &[(&[u8], &[u8])]) = if ARM {
        // CMP X21,#23, the end of the six-bit codes, as #24; CMP X21,#191,
        // the end of the literal codes, as #192.
        (
            &[(&[0xbf, 0x5e, 0x00, 0xf1], &[0xbf, 0x62, 0x00, 0xf1])],
            &[(&[0xbf, 0xfe, 0x02, 0xf1], &[0xbf, 0x02, 0x03, 0xf1])],
        )
    } else {
        // CMP R13,23 as 24; CMP R13,191 as 192.
        (
            &[(&[0x49, 0x83, 0xfd, 0x17], &[0x49, 0x83, 0xfd, 0x18])],
            &[(
                &[0x49, 0x81, 0xfd, 0xbf, 0x00, 0x00, 0x00],
                &[0x49, 0x81, 0xfd, 0xc0, 0x00, 0x00, 0x00],
            )],
        )
    };
    for (key, patterns, name) in [
        ("worker", six, "app_six"),
        ("worker", seven, "app_seven"),
        ("copier", COPIER_TAG, "app_copy"),
    ] {
        refused(&dir, &mutated(&dir, key, patterns, name));
    }
}

/// An unrelated worker that inserts bits: pair_bits.hl packs two bits a
/// step, `(x & 3) ^ (acc << 2)`, under a phase that counts four. ARM64
/// writes the insertion as a bit-field insert of 62 bits at bit 2; x86-64
/// writes it as `andl $3, %eax` and `leaq (%rax,%r15,4), %r13`. Perturbing
/// the shift width/scale, widening the low mask so it overlaps the shifted
/// accumulator, changing the last phase, or changing the copier's tag is
/// refused.
#[test]
fn an_unrelated_native_worker_that_inserts_bits_links_on_arm64() {
    if lake().is_none() {
        return;
    }
    let dir = linked_claim("pair_bits.hl", "native-spine-pair-bits", "initialized-recursive-image", 0, &[]);
    check_examples(&dir, "native-spine-x86");
    let b = &manifest(&dir)["artifact"]["bindings"][0];
    assert_eq!(b["symbol"], "pack");
    // Its claim bounds nothing, so the binding carries no bound, and a row
    // given one is refused.
    assert!(b.get("capacity").is_none(), "{b}");
    let mut altered = manifest(&dir);
    altered["artifact"]["bindings"][0]["capacity"] = serde_json::json!("c_0_capacity");
    audit_results(&dir, "app", &altered, "added_bound", Some("native recursive image evidence mismatch"));
    assert_eq!(b["initial_words"], serde_json::json!([0, 0]));
    let (width, phase): (&[(&[u8], &[u8])], &[(&[u8], &[u8])]) = if ARM {
        // BFI X22,X24,#2,#62 as #61; CMP X21,#3, the last phase, as #2.
        (
            &[(&[0x16, 0xf7, 0x7e, 0xb3], &[0x16, 0xf3, 0x7e, 0xb3])],
            &[(&[0xbf, 0x0e, 0x00, 0xf1], &[0xbf, 0x0a, 0x00, 0xf1])],
        )
    } else {
        // LEA R13,[RAX+R15*4] as [RAX+R15*2]; CMP R12,3 as 2.
        (
            &[(&[0x4e, 0x8d, 0x2c, 0xb8], &[0x4e, 0x8d, 0x2c, 0x78])],
            &[(&[0x49, 0x83, 0xfc, 0x03], &[0x49, 0x83, 0xfc, 0x02])],
        )
    };
    for (key, patterns, name) in [
        ("worker", width, "app_width"),
        ("worker", phase, "app_phase"),
        ("copier", COPIER_TAG, "app_copy"),
    ] {
        refused(&dir, &mutated(&dir, key, patterns, name));
    }
    if !ARM {
        // AND EAX,3 as AND EAX,7: bit 2 overlaps `acc * 4` in `LEA`, so
        // the sum can carry into the shifted accumulator and is refused.
        let overlap: &[(&[u8], &[u8])] = &[(&[0x83, 0xe0, 0x03], &[0x83, 0xe0, 0x07])];
        refused(&dir, &mutated(&dir, "worker", overlap, "app_overlap"));
    }
}

/// The bounded reader of stored.hl: six words, two signed remainders by a
/// constant (each a high multiply, shifts and a multiply back), byte
/// compares after a 32-bit exclusive or, the header's remainder tested
/// through a multiply by the inverse, and a bit test. ARM64 passes the six
/// words in X2 to X7; System V x86-64 passes four in RDX, RCX, R8, R9 and
/// two (`b`, `room`) on the stack, dispatching phases through a relative
/// jump table in `.rodata`. The claim links on both targets; its other
/// claims stay with the model.
#[test]
fn a_native_stream_with_six_words_links_on_arm64() {
    if lake().is_none() {
        return;
    }
    // On ARM64 the corrupting round trip binds as well, as a composition
    // (native_prior.rs); the direct one calls `encode` out of line and stays
    // with the model.
    let model_only: &[u64] = if ARM { &[1, 3] } else { &[0, 1, 3] };
    let dir = linked_claim("stored.hl", "native-spine-stored", "initialized-recursive-image", 2, model_only);
    check_examples(&dir, "native-spine-x86");
    let m = manifest(&dir);
    let b = &m["artifact"]["bindings"][bound(&m, 2)];
    assert_eq!(b["symbol"], "stream");
    assert_eq!(b["initial_words"], serde_json::json!([0, 0, 0, 1, 0]));
    assert_eq!(b["forwarded_words"], 1);
    assert_eq!(b["capacity"], "c_2_capacity");
    if !ARM {
        // Tampering with the manifest's jump-table address is refused by
        // the audit.
        let at = entry(&m, 2);
        let t0 = &m["artifact"]["entries"][at]["tables"][0];
        let mut altered = m.clone();
        altered["artifact"]["entries"][at]["tables"][0]["address"] =
            serde_json::json!(t0["address"].as_u64().unwrap() + 4);
        audit_results(
            &dir,
            "app",
            &altered,
            "wrong_table",
            Some("linked recursive table does not match the manifest"),
        );
    }
}

/// stored.hl built and verified for its changed-code controls: each
/// mutation is a whole verification that has to fail, so the controls are
/// split across tests by what they change, each with its own build.
fn stored_stream(tag: &str) -> PathBuf {
    let dir = fixture("stored.hl", tag);
    let mut build = vec!["build", "main.hl", "--lean-derive", "-o", "app"];
    build.extend(tuning(true));
    let (code, out, err) = run(&build, &dir);
    assert_eq!(code, 0, "{out} {err}");
    let (code, out, err) = verify_with(&dir, "app", "pkg");
    assert_eq!(code, 0, "{out} {err}");
    dir
}

/// stored.hl's bounded reader carries its claim's sequence bound onto the
/// linked image, as on Wasm32: the root states that the output's
/// nonterminal count is at most `room`, from the claim's own `c_2_capacity`.
/// The audit refuses a row naming another claim's bound or none, which the
/// entry's evidence digest covers, and a package whose root drops the
/// bound while the row names it: its proof no longer uses the bound.
#[test]
fn a_native_stream_carries_its_capacity_bound() {
    if lake().is_none() {
        return;
    }
    let dir = stored_stream("native-spine-stored-capacity");
    let m = manifest(&dir);
    let at = bound(&m, 2);
    assert_eq!(m["artifact"]["bindings"][at]["capacity"], "c_2_capacity");
    let lean = fs::read_to_string(dir.join("pkg/Artifact.lean")).unwrap();
    assert!(lean.contains("span (f19 x x1) ≤ x1.toNat := by\n  refine ⟨?_, c_2_capacity.2 x x1⟩"), "missing bound");
    let mut other = m.clone();
    other["artifact"]["bindings"][at]["capacity"] = serde_json::json!("c_3_capacity");
    audit_results(&dir, "app", &other, "other_bound", Some("native recursive image evidence mismatch"));
    let mut none = m.clone();
    none["artifact"]["bindings"][at].as_object_mut().unwrap().remove("capacity");
    audit_results(&dir, "app", &none, "no_bound", Some("native recursive image evidence mismatch"));
    // A package whose root drops the bound, with the row still naming it:
    // the audit restates the root with the bound and refuses.
    let artifact = dir.join("pkg/Artifact.lean");
    let weaker = lean.replace(
        " ∧\n    span (f19 x x1) ≤ x1.toNat := by\n  refine ⟨?_, c_2_capacity.2 x x1⟩\n",
        " := by\n",
    );
    assert_ne!(weaker, lean);
    fs::write(&artifact, &weaker).unwrap();
    let digest: String = openssl::sha::sha256(weaker.as_bytes()).iter().map(|x| format!("{x:02x}")).collect();
    let mut m = manifest(&dir);
    m["files"]["Artifact.lean"] = digest.into();
    fs::write(dir.join("pkg/MANIFEST.json"), serde_json::to_vec(&m).unwrap()).unwrap();
    let (code, out, err) = audit(&dir, "weaker_root", true);
    assert_ne!(code, 0, "{out} {err}");
    assert!(format!("{out}{err}").contains("missing native recursive capacity"), "{out} {err}");
}

/// stored.hl's worker with its remainder changed: the reciprocal of the
/// Adler remainder and the modulus multiplied back.
#[test]
fn a_native_stream_with_six_words_refuses_changed_arithmetic() {
    if lake().is_none() {
        return;
    }
    let dir = stored_stream("native-spine-stored-arithmetic");
    let patterns: [(&[(&[u8], &[u8])], &str); 2] = if ARM {
        // MOV X8,#0xe2e7, the low half of the reciprocal, as #0xe2e8; MOV
        // W11,#65521, the modulus multiplied back, as #65520.
        [
            (&[(&[0xe8, 0x5c, 0x9c, 0xd2], &[0x08, 0x5d, 0x9c, 0xd2])], "app_reciprocal"),
            (&[(&[0x2b, 0xfe, 0x9f, 0x52], &[0x0b, 0xfe, 0x9f, 0x52])], "app_modulus"),
        ]
    } else {
        // MOVABS RSI,0x800780708697e2e7 as 0x800780708697e2e8; IMUL RAX,RDX,65521
        // before SUB R12,RAX as 65520.
        [
            (
                &[(
                    &[0x48, 0xbe, 0xe7, 0xe2, 0x97, 0x86, 0x70, 0x80, 0x07, 0x80],
                    &[0x48, 0xbe, 0xe8, 0xe2, 0x97, 0x86, 0x70, 0x80, 0x07, 0x80],
                )],
                "app_reciprocal",
            ),
            (
                &[(
                    &[0x48, 0x69, 0xc2, 0xf1, 0xff, 0x00, 0x00, 0x49, 0x29, 0xc4],
                    &[0x48, 0x69, 0xc2, 0xf0, 0xff, 0x00, 0x00, 0x49, 0x29, 0xc4],
                )],
                "app_modulus",
            ),
        ]
    };
    let at = entry(&manifest(&dir), 2);
    for (patterns, name) in patterns {
        refused(&dir, &mutated_at(&dir, at, "worker", patterns, name));
    }
}

/// stored.hl's worker with the header's dictionary bit tested at another
/// bit, in its own build so that no test carries three refusals.
#[test]
fn a_native_stream_with_six_words_refuses_a_changed_bit_test() {
    if lake().is_none() {
        return;
    }
    let dir = stored_stream("native-spine-stored-bit");
    let bit: &[(&[u8], &[u8])] = if ARM {
        // TBNZ W28,#5 as #4.
        &[(&[0xdc, 0x06, 0x28, 0x37], &[0xdc, 0x06, 0x20, 0x37])]
    } else {
        // TEST R15B,0x20 as 0x10.
        &[(&[0x41, 0xf6, 0xc7, 0x20], &[0x41, 0xf6, 0xc7, 0x10])]
    };
    refused(&dir, &mutated_at(&dir, entry(&manifest(&dir), 2), "worker", bit, "app_bit"));
}

/// stored.hl with its frame, copier or dispatch changed: on x86-64 the
/// stack slot `room` is read from, and the first two phase offsets in the
/// `.rodata` jump table swapped; on both targets the copier's tag.
#[test]
fn a_native_stream_with_six_words_refuses_a_changed_frame_copier_or_table() {
    if lake().is_none() {
        return;
    }
    let dir = stored_stream("native-spine-stored-frame");
    let at = entry(&manifest(&dir), 2);
    refused(&dir, &mutated_at(&dir, at, "copier", COPIER_TAG, "app_copy"));
    if !ARM {
        // MOV R11,[RSP+0x58] (`room`) as [RSP+0x50] (`b`).
        let stack_room: &[(&[u8], &[u8])] =
            &[(&[0x4c, 0x8b, 0x5c, 0x24, 0x58], &[0x4c, 0x8b, 0x5c, 0x24, 0x50])];
        refused(&dir, &mutated_at(&dir, at, "worker", stack_room, "app_stack_room"));
        let m = manifest(&dir);
        let t0 = &m["artifact"]["entries"][at]["tables"][0];
        let off = t0["offset"].as_u64().unwrap() as usize;
        let mut bytes = fs::read(dir.join("app")).unwrap();
        let (first, second) = (bytes[off..off + 4].to_vec(), bytes[off + 4..off + 8].to_vec());
        assert_ne!(first, second);
        bytes[off..off + 4].copy_from_slice(&second);
        bytes[off + 4..off + 8].copy_from_slice(&first);
        fs::write(dir.join("app_table"), bytes).unwrap();
        refused(&dir, "app_table");
    }
}

/// An unrelated reader with six words: frames, each a flags byte, a
/// length and a payload under two running sums, then the sums' low bytes,
/// bounded by `room`. The sums are remainders by 65521, the flags' bit 4 a
/// bit test, and `room` arrives in X7 on ARM64 and at `[RSP+16]` on
/// System V x86-64.
#[test]
fn an_unrelated_native_stream_with_six_words_links_on_arm64() {
    if lake().is_none() {
        return;
    }
    let dir = linked_claim("framed_sums.hl", "native-spine-frames", "initialized-recursive-image", 0, &[]);
    let b = &manifest(&dir)["artifact"]["bindings"][0];
    assert_eq!(b["symbol"], "frames");
    assert_eq!(b["capacity"], "c_0_capacity");
    assert_eq!(b["initial_words"], serde_json::json!([0, 0, 0, 1, 0]));
    if ARM {
        // MOV X8,#0xe2e7, the low half of the reciprocal, as #0xe2e8; TBNZ
        // W28,#4, the flags' test, as #3; SUB X7,X21,#1, the room passed on,
        // as #2; and the copier's tag.
        let reciprocal: &[(&[u8], &[u8])] = &[(&[0xe8, 0x5c, 0x9c, 0xd2], &[0x08, 0x5d, 0x9c, 0xd2])];
        let bit: &[(&[u8], &[u8])] = &[(&[0x5c, 0x02, 0x20, 0x37], &[0x5c, 0x02, 0x18, 0x37])];
        let room: &[(&[u8], &[u8])] = &[(&[0xa7, 0x06, 0x00, 0xd1], &[0xa7, 0x0a, 0x00, 0xd1])];
        for (key, patterns, name) in [
            ("worker", reciprocal, "app_reciprocal"),
            ("worker", bit, "app_bit"),
            ("worker", room, "app_room"),
            ("copier", COPIER_TAG, "app_copy"),
        ] {
            refused(&dir, &mutated(&dir, key, patterns, name));
        }
    } else {
        // MOVABS RSI,0x800780708697e2e7 as 0x800780708697e2e8; TEST BL,0x10
        // as 0x08; DEC R11 (`room - 1`) as INC R11 (`room + 1`); and the
        // copier's tag.
        let reciprocal: &[(&[u8], &[u8])] = &[(
            &[0x48, 0xbe, 0xe7, 0xe2, 0x97, 0x86, 0x70, 0x80, 0x07, 0x80],
            &[0x48, 0xbe, 0xe8, 0xe2, 0x97, 0x86, 0x70, 0x80, 0x07, 0x80],
        )];
        let bit: &[(&[u8], &[u8])] = &[(&[0xf6, 0xc3, 0x10], &[0xf6, 0xc3, 0x08])];
        let room: &[(&[u8], &[u8])] = &[(&[0x49, 0xff, 0xcb], &[0x49, 0xff, 0xc3])];
        for (key, patterns, name) in [
            ("worker", reciprocal, "app_reciprocal"),
            ("worker", bit, "app_bit"),
            ("worker", room, "app_room"),
            ("copier", COPIER_TAG, "app_copy"),
        ] {
            refused(&dir, &mutated(&dir, key, patterns, name));
        }
    }
}

/// Checks of the shared native readers on single instructions, run after
/// `Events.lean` and `NativeEvents.lean`.
const ORDER_CHECKS: &str = r#"
namespace OrderChecks
open HaleTrace

def stuckAt : Tree → Option Nat
  | .step _ r => stuckAt r
  | .stuck pc => some pc
  | _ => none

def forks : Tree → Bool
  | .step _ r => forks r
  | .branch .. => true
  | _ => false

-- x86-64, a compare of one byte then JL (rel8 and rel32): the sign of
-- that compare is bit 7, and the jump is not read.
#guard stuckAt (readSysV 0 [] [0x80, 0x3f, 0x80, 0x7c, 0x01, 0xc3, 0xc3]) == some 3
#guard stuckAt (readSysV 0 [] [0x80, 0x3f, 0x80, 0x0f, 0x8c, 0x01, 0, 0, 0, 0xc3, 0xc3]) == some 3
#guard stuckAt (readSysV 0 [] [0x24, 0x80, 0x7c, 0x01, 0xc3, 0xc3]) == some 2
#guard stuckAt (readSysV 0 [] [0x40, 0x80, 0xe7, 0x80, 0x7c, 0x01, 0xc3, 0xc3]) == some 4
-- x86-64, a compare of four bytes then JL: read.
#guard forks (readSysV 0 [] [0x3d, 0, 0, 0, 0x80, 0x7c, 0x01, 0xc3, 0xc3])
#guard forks (readSysV 0 [] [0x85, 0xc0, 0x7c, 0x01, 0xc3, 0xc3])
-- ARM64, LDRB W8,[X0]; CMP W8,#16; B.LT: a 32-bit compare of a byte
-- loaded zero-extended is read.
#guard forks (readARM 0 [] [0x08, 0x00, 0x40, 0x39, 0x1f, 0x41, 0x00, 0x71,
  0x4b, 0x00, 0x00, 0x54, 0xc0, 0x03, 0x5f, 0xd6, 0xc0, 0x03, 0x5f, 0xd6])
end OrderChecks
"#;

/// A signed branch is read at the width of the compare before it. On
/// x86-64 a compare of one byte takes its sign from bit 7, which the
/// reader's signed order (sign extension from bit 31) does not read, so
/// the branch is not read; after a compare of four bytes it is. On ARM64
/// a compare of a byte loaded zero-extended is a 32-bit compare, and the
/// branch is read.
#[test]
fn a_signed_branch_is_read_at_the_width_of_its_compare() {
    let Some(lake) = lake() else {
        return;
    };
    let dir = scratch("native-reader-orders");
    fs::copy(repo().join("lean/HaleCore/lean-toolchain"), dir.join("lean-toolchain")).unwrap();
    let mut text = String::from("import Lean\n");
    for file in ["Events.lean", "NativeEvents.lean"] {
        text.push_str(&fs::read_to_string(repo().join("lean/Verification").join(file)).unwrap());
    }
    text.push_str(ORDER_CHECKS);
    fs::write(dir.join("Orders.lean"), text).unwrap();
    let out = Command::new(lake.with_file_name("lean"))
        .current_dir(&dir)
        .args(["-M", "4000", "Orders.lean"])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
}
