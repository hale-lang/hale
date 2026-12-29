//! Straight-line native callers of recursive claims, on Linux x86-64 and
//! macOS ARM64. Each linked member that opens a subregion, calls source
//! functions, builds constructors and copies its result is read from its
//! window in the linked file and evaluated into a source term, for every
//! value of its arguments, and the term is held to the member's body in
//! the claim's equations. A changed constant or argument in the caller's
//! code, a changed row and a package whose code is not the file's are
//! refused. The callees stay open: the rows reduce a member to them.
#![cfg(any(
    all(target_os = "linux", target_arch = "x86_64"),
    all(target_os = "macos", target_arch = "aarch64")
))]
use super::*;
use std::process::Command;

const ARM: bool = cfg!(target_arch = "aarch64");

fn verify_with(dir: &Path, app: &str, pkg: &str) -> (i32, String, String) {
    run(
        &[
            "verify",
            "main.hl",
            "--lean-derive",
            "--lean",
            pkg,
            "--lean-artifact",
            app,
            "--check-lean",
            pkg,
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

/// Build and verify the fixture, hold its caller rows to `expected`
/// (member, callees left open), and audit it with and without the file.
fn linked(source: &str, tag: &str, expected: &[(&str, &[&str])]) -> PathBuf {
    let dir = fixture(source, tag);
    let mut build = vec!["build", "main.hl", "--lean-derive", "-o", "app"];
    build.extend(tuning(true));
    let (code, out, err) = run(&build, &dir);
    assert_eq!(code, 0, "{out} {err}");
    let (code, out, err) = verify_with(&dir, "app", "pkg");
    assert_eq!(code, 0, "{out} {err}");
    let m = manifest(&dir);
    let rows = m["artifact"]["callers"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    let found: Vec<(String, Vec<String>)> = rows
        .iter()
        .map(|r| {
            (
                r["name"].as_str().unwrap().to_owned(),
                r["open"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|x| x.as_str().unwrap().to_owned())
                    .collect(),
            )
        })
        .collect();
    let want: Vec<(String, Vec<String>)> = expected
        .iter()
        .map(|(n, o)| ((*n).to_owned(), o.iter().map(|x| (*x).to_owned()).collect()))
        .collect();
    assert_eq!(found, want, "{rows:?}");
    for r in &rows {
        assert_eq!(r["status"], "reduced", "{r}");
        assert_eq!(r["evidence"], "instruction-semantics", "{r}");
    }
    for (name, with_file) in [("graph", true), ("unbound", false)] {
        let (code, out, err) = audit(&dir, name, with_file);
        let text = format!("{out}{err}");
        assert_eq!(code, 0, "{text}");
        assert!(text.contains(" 0 flagged"), "{text}");
        // A caller reduces its member; it links no claim by itself. Only
        // the worker bindings (`artifact.bindings`) link claims.
        let bound: std::collections::BTreeSet<_> = m["artifact"]["bindings"]
            .as_array()
            .unwrap()
            .iter()
            .map(|b| b["ordinal"].as_u64().unwrap())
            .collect();
        assert!(
            text.contains(&format!(" {} linked claims", bound.len())),
            "{text}"
        );
    }
    replay(&dir);
    dir
}

/// The caller theorems among the audit's roots, exported and checked
/// again by `leanchecker` and `lean4lean`, each where it is installed.
fn replay(dir: &Path) {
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
        .filter(|r| r.starts_with("frame_"))
        .collect();
    assert!(!roots.is_empty(), "{report}");
    let exported = Command::new(lake().unwrap())
        .current_dir(&pkg)
        .args(["env", "leanexport", "Main", "--"])
        .args(&roots)
        .output()
        .unwrap();
    assert!(
        exported.status.success(),
        "{}",
        String::from_utf8_lossy(&exported.stderr)
    );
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
/// of the caller `name`: exactly one of `patterns` occurs there exactly
/// once, and is replaced by its counterpart.
fn mutated(dir: &Path, caller: &str, patterns: &[(&[u8], &[u8])], name: &str) -> String {
    let m = manifest(dir);
    let row = m["artifact"]["callers"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["name"] == caller)
        .unwrap()
        .clone();
    let w = &row["routine"];
    let (start, len) = (
        w["offset"].as_u64().unwrap() as usize,
        w["size"].as_u64().unwrap() as usize,
    );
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
    assert_eq!(found.len(), 1, "{caller}: {found:?}");
    let (at, to) = found[0];
    bytes[start + at..start + at + to.len()].copy_from_slice(to);
    fs::write(dir.join(name), bytes).unwrap();
    if ARM {
        // A changed Mach-O file has to be signed again to run; the
        // verifier only reads it, but sign it so it stays a valid file.
        let _ = Command::new("codesign")
            .args(["-f", "-s", "-"])
            .arg(dir.join(name))
            .output();
    }
    name.to_owned()
}

/// The verifier refuses a linked file whose caller computes something
/// other than its source body, naming the caller.
fn refused(dir: &Path, app: &str, caller: &str) {
    let pkg = format!("pkg_{app}");
    let (code, out, err) = verify_with(dir, app, &pkg);
    let text = format!("{out}{err}");
    assert_ne!(code, 0, "{app}: {text}");
    assert!(
        text.contains(&format!(
            "the linked `{caller}` does not compute its source body over its callees"
        )),
        "{app}: {text}"
    );
}

/// Rows the audit holds to the package and, with the file, to the file.
fn tampered(dir: &Path) {
    let path = dir.join("pkg/MANIFEST.json");
    let original = fs::read(&path).unwrap();
    let m: serde_json::Value = serde_json::from_slice(&original).unwrap();
    let first = &m["artifact"]["callers"][0];
    let moved = first["linked"]["routines"][0]["address"].as_u64().unwrap() + 4;
    let routine = &m["artifact"]["callers"][2]["linked"]["routines"][0];
    let short_inputs: Vec<serde_json::Value> = {
        let mut v = routine["inputs"].as_array().unwrap().clone();
        v.pop();
        v
    };
    let short_arity = routine["arity"].as_u64().unwrap() - 1;
    let wrong_arity = routine["arity"].as_u64().unwrap() + 1;
    let taken = first["linked"]["routines"][0]["address"].clone();
    let cases: [(&str, &str, serde_json::Value, bool, &str); 12] = [
        // The member's body with one word changed: the same callees, so
        // only Lean's unreduced body/statement comparison can tell.
        (
            "wrong_body",
            "/artifact/callers/0/body/app/1/0/app/1/0/word",
            serde_json::json!(121),
            false,
            "exact definition mismatch for frame_0_body_5 (native caller body)",
        ),
        // Outstanding callees erased, or exchanged for another function.
        (
            "emptied_open",
            "/artifact/callers/0/open",
            serde_json::json!([]),
            false,
            "native caller open callees mismatch",
        ),
        (
            "substituted_open",
            "/artifact/callers/2/open",
            serde_json::json!(["scan"]),
            false,
            "native caller open callees mismatch",
        ),
        // The row named for another function of the claim.
        (
            "wrong_caller",
            "/artifact/callers/2/name",
            serde_json::json!("read"),
            false,
            "native caller identity mismatch",
        ),
        // A linked callee under another function's name.
        (
            "relabeled_routine",
            "/artifact/callers/0/linked/routines/0/symbol",
            serde_json::json!("stream"),
            false,
            "native caller routine name mismatch",
        ),
        // A parameter type the equations do not give it.
        (
            "wrong_type",
            "/artifact/callers/0/inputs/0",
            serde_json::json!("BitVec 64"),
            false,
            "could not confirm linked reference or structural observations",
        ),
        (
            "wrong_status",
            "/artifact/callers/0/status",
            serde_json::json!("linked"),
            false,
            "native caller evidence mismatch",
        ),
        // A member's parameters cut short: the source function is then
        // applied to fewer than it takes.
        (
            "truncated_inputs",
            "/artifact/callers/2/inputs",
            serde_json::json!(["D0"]),
            false,
            "could not confirm linked reference or structural observations",
        ),
        // A routine said to take one word more than its row's types.
        (
            "wrong_arity",
            "/artifact/callers/2/linked/routines/0/arity",
            serde_json::json!(wrong_arity),
            false,
            "native caller routine arity mismatch",
        ),
        // A copier at a routine's address.
        (
            "colliding_address",
            "/artifact/callers/0/linked/copies/0/address",
            taken,
            false,
            "native caller linked addresses collide",
        ),
        // A row for a function of the claim that is no member of its group.
        (
            "not_a_member",
            "/artifact/callers/2/function",
            serde_json::json!(23),
            false,
            "is not a member of claim 2's group",
        ),
        // A callee that is not at its address in the file.
        (
            "wrong_address",
            "/artifact/callers/0/linked/routines/0/address",
            serde_json::json!(moved),
            true,
            "is not at the caller row's address",
        ),
    ];
    for (name, pointer, value, with_file, refusal) in cases {
        let mut bad = m.clone();
        *bad.pointer_mut(pointer).unwrap() = value.clone();
        // Where `corrupt` reads what it builds over `blocks`, its composed
        // term holds the same header word: change it there too, so that
        // only Lean can tell.
        let term = "/artifact/callers/0/worker/term/app/1/0/ctor/2/0/word";
        if name == "wrong_body" {
            if let Some(word) = bad.pointer_mut(term) {
                assert_eq!(*word, serde_json::json!(120));
                *word = value;
            }
        }
        fs::write(&path, serde_json::to_vec(&bad).unwrap()).unwrap();
        let (code, out, err) = audit(dir, name, with_file);
        let text = format!("{out}{err}");
        assert_ne!(code, 0, "{name}: {text}");
        assert!(!text.contains("not a refusal"), "{name}: {text}");
        assert!(text.contains(refusal), "{name}: {text}");
    }
    // A routine's types and arity cut together, consistently: only the
    // claim's equations can tell that its function takes one word more.
    let mut bad = m.clone();
    for row in bad["artifact"]["callers"].as_array_mut().unwrap() {
        if row["ordinal"] == 2 {
            let r = &mut row["linked"]["routines"][0];
            r["inputs"] = serde_json::json!(short_inputs);
            r["arity"] = serde_json::json!(short_arity);
        }
    }
    fs::write(&path, serde_json::to_vec(&bad).unwrap()).unwrap();
    let (code, out, err) = audit(dir, "short_routine", false);
    let text = format!("{out}{err}");
    assert_ne!(code, 0, "short_routine: {text}");
    assert!(!text.contains("not a refusal"), "short_routine: {text}");
    assert!(
        text.contains("could not confirm linked reference or structural observations"),
        "short_routine: {text}"
    );
    fs::write(&path, original).unwrap();
}

#[test]
fn a_linked_framing_caller_is_its_source_body_on_every_input() {
    if lake().is_none() {
        return;
    }
    let dir = linked(
        "stored.hl",
        "native-frame-stored",
        &[
            ("corrupt", &["blocks", "scan"]),
            ("direct", &["blocks", "scan"]),
            ("streaming", &["stream"]),
        ],
    );
    // `streaming` passes the Adler sum's first value, 1, to `stream`; as 2.
    let sum: &[(&[u8], &[u8])] = if ARM {
        // MOV W5,#1 as #2.
        &[(&[0x25, 0x00, 0x80, 0x52], &[0x45, 0x00, 0x80, 0x52])]
    } else {
        // MOV R9D,1 as 2.
        &[(
            &[0x41, 0xb9, 0x01, 0x00, 0x00, 0x00],
            &[0x41, 0xb9, 0x02, 0x00, 0x00, 0x00],
        )]
    };
    refused(
        &dir,
        &mutated(&dir, "streaming", sum, "app_sum"),
        "streaming",
    );
    tampered(&dir);
    enters(&dir, "streaming", "stream");
    // `corrupt` reads what it builds over one call of `blocks`. `direct`
    // reads `encode`'s result, and its linked code calls `encode` out of
    // line on both targets: no theorem reads that code, so its claim stays
    // model-only.
    pipes(&dir, "corrupt", 1);
    out_of_line(&dir, "direct");
    fs::remove_dir_all(dir).unwrap();
}

/// `caller` enters `scan` on what it builds over one call of `blocks`,
/// both bound by a `composed-recursive-image` binding of its claim, with
/// `blocks` passed `[1, 0, flip]` and `scan` `[0, 0, 0, 1, 0]`. Both
/// addresses and both word lists are held: a row naming another entry,
/// another frame entry or another frame worker is refused, and so is a
/// body that differs only in the flip, wherever its definitions put it.
fn pipes(dir: &Path, caller: &str, flip: u64) {
    let m = manifest(dir);
    let callers = m["artifact"]["callers"].as_array().unwrap();
    let k = callers.iter().position(|r| r["name"] == caller).unwrap();
    let row = &callers[k];
    let w = &row["worker"];
    assert!(w.is_object(), "{caller}'s row has no worker: {row}");
    assert_eq!(
        w["theorem"],
        format!("frame_{}_{}_worker", row["ordinal"], row["function"]),
        "{row}"
    );
    let binding = m["artifact"]["bindings"]
        .as_array()
        .unwrap()
        .iter()
        .find(|b| {
            b["observation"] == "composed-recursive-image"
                && b["ordinal"] == row["ordinal"]
                && b["structural_member"] == row["function"]
        })
        .unwrap_or_else(|| panic!("no composed binding for {caller}'s claim: {m}"));
    let frame = &binding["prior"]["frame"];
    assert_eq!(binding["initial_words"], serde_json::json!([0, 0, 0, 1, 0]));
    assert_eq!(frame["initial_words"], serde_json::json!([1, 0, flip]));
    assert_eq!(frame["symbol"], "blocks", "{binding}");
    assert_eq!(w["frame"]["entry"], frame["entry"], "{row}");
    let symbol = |f: &serde_json::Value| {
        row["linked"]["routines"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["function"] == *f)
            .map(|r| r["symbol"].clone())
    };
    assert_eq!(
        symbol(&w["function"]),
        Some(serde_json::json!("scan")),
        "{row}"
    );
    assert_eq!(
        symbol(&w["frame"]["function"]),
        Some(serde_json::json!("blocks")),
        "{row}"
    );
    // The composed term: `scan` with its words, over the `blocks` call.
    let term = &w["term"]["app"];
    assert_eq!(term[0], w["function"], "{row}");
    let words: Vec<_> = [0, 0, 0, 1, 0]
        .iter()
        .map(|x| serde_json::json!({"word": x}))
        .collect();
    assert_eq!(term[1].as_array().unwrap()[1..], words[..], "{row}");
    let call = serde_json::json!({"app": [w["frame"]["function"], [
        {"param": 0}, {"word": 1}, {"word": 0}, {"word": flip}]]});
    assert!(
        serde_json::to_string(&term[1][0])
            .unwrap()
            .contains(&serde_json::to_string(&call).unwrap()),
        "{row}"
    );
    let path = dir.join("pkg/MANIFEST.json");
    let original = fs::read(&path).unwrap();
    let mismatch = "native caller worker mismatch";
    // The same row with a reader word changed, and with the one flip
    // changed: in the body for `corrupt`, in a definition for `direct`.
    let mut term = w["term"].clone();
    term["app"][1][5] = serde_json::json!({"word": 7});
    let mut flipped = row.clone();
    let blocks = w["frame"]["function"].clone();
    // Every copy changes, so the row stays consistent; a member that is
    // one term is among its own definitions, a copy its term never reaches.
    // Exactly one reached copy holds the flip.
    let mut hits = reflip(&mut flipped["body"], &blocks, flip);
    for d in flipped["defs"].as_array_mut().unwrap() {
        let own = d["function"] == row["function"];
        let found = reflip(&mut d["body"], &blocks, flip);
        if !own {
            hits += found;
        }
    }
    assert_eq!(hits, 1, "{row}");
    let cases: [(&str, &[&str], serde_json::Value, &str); 6] = [
        (
            "other_entry",
            &["worker", "entry"],
            serde_json::json!("NativeMap9_9.entry"),
            mismatch,
        ),
        (
            "other_map",
            &["worker", "map"],
            serde_json::json!("NativeMap9_9.c_9_f9_map"),
            mismatch,
        ),
        (
            "frame_at_reader",
            &["worker", "frame", "entry"],
            w["entry"].clone(),
            mismatch,
        ),
        ("other_term", &["worker", "term"], term, mismatch),
        (
            "other_frame",
            &["worker", "frame", "function"],
            w["function"].clone(),
            "enters no bound worker",
        ),
        ("other_flip", &[], flipped, mismatch),
    ];
    for (name, key, value, expected) in cases {
        let mut bad = m.clone();
        let mut at = &mut bad["artifact"]["callers"][k];
        for part in key {
            at = &mut at[*part];
        }
        *at = value;
        fs::write(&path, serde_json::to_vec(&bad).unwrap()).unwrap();
        let (code, out, err) = audit(dir, &format!("{caller}_{name}"), false);
        let text = format!("{out}{err}");
        assert_ne!(code, 0, "{caller} {name}: {text}");
        assert!(text.contains(expected), "{caller} {name}: {text}");
    }
    // The binding links its claim only through this row's composed worker
    // theorem: without the row, or with the row but no worker, the package
    // is refused, not a linked claim.
    let refusal = format!(
        "native composed binding for claim {} has no caller worker",
        row["ordinal"]
    );
    let mut dropped = m.clone();
    dropped["artifact"]["callers"]
        .as_array_mut()
        .unwrap()
        .remove(k);
    let mut unworked = m.clone();
    unworked["artifact"]["callers"][k]["worker"] = serde_json::Value::Null;
    for (name, bad) in [("no_caller", dropped), ("no_worker", unworked)] {
        fs::write(&path, serde_json::to_vec(&bad).unwrap()).unwrap();
        let (code, out, err) = audit(dir, &format!("{caller}_{name}"), false);
        let text = format!("{out}{err}");
        assert_ne!(code, 0, "{caller} {name}: {text}");
        assert!(text.contains(&refusal), "{caller} {name}: {text}");
    }
    fs::write(&path, original).unwrap();
}

/// `corrupt`'s own code is what tells its claim from `direct`'s: the
/// header it builds and the flip it passes `blocks`. A linked `corrupt`
/// with either instruction changed is refused, though both workers and
/// their windows are the same.
#[test]
fn a_composed_caller_with_a_changed_header_or_writer_word_is_refused() {
    if lake().is_none() {
        return;
    }
    let dir = fixture("stored.hl", "native-frame-composed-mutations");
    let mut build = vec!["build", "main.hl", "--lean-derive", "-o", "app"];
    build.extend(tuning(true));
    let (code, out, err) = run(&build, &dir);
    assert_eq!(code, 0, "{out} {err}");
    // The package's rows, without checking it: where `corrupt` is.
    let (code, out, err) = run(
        &[
            "verify",
            "main.hl",
            "--lean-derive",
            "--lean",
            "pkg",
            "--lean-artifact",
            "app",
        ],
        &dir,
    );
    assert_eq!(code, 0, "{out} {err}");
    let changes: [(&str, &[(&[u8], &[u8])]); 2] = if ARM {
        [
            // MOV W8,#120 as #121: the zlib header's first byte.
            (
                "app_header",
                &[(&[0x08, 0x0f, 0x80, 0x52], &[0x28, 0x0f, 0x80, 0x52])],
            ),
            // MOV W4,#1 as #0: the flip `corrupt` passes `blocks`.
            (
                "app_writer_word",
                &[(&[0x24, 0x00, 0x80, 0x52], &[0x04, 0x00, 0x80, 0x52])],
            ),
        ]
    } else {
        [
            // MOV QWORD PTR [RAX+4],0x78 as 0x79: the zlib header's first byte.
            (
                "app_header",
                &[(
                    &[0x48, 0xc7, 0x40, 0x04, 0x78, 0x00, 0x00, 0x00],
                    &[0x48, 0xc7, 0x40, 0x04, 0x79, 0x00, 0x00, 0x00],
                )],
            ),
            // MOV R8D,1 as 0: the flip `corrupt` passes `blocks`.
            (
                "app_writer_word",
                &[(
                    &[0x41, 0xb8, 0x01, 0x00, 0x00, 0x00],
                    &[0x41, 0xb8, 0x00, 0x00, 0x00, 0x00],
                )],
            ),
        ]
    };
    for (name, change) in changes {
        refused(&dir, &mutated(&dir, "corrupt", change, name), "corrupt");
    }
    // A package whose `corrupt` theorem unfolds the definitions on the
    // linked side too: still true of `corrupt`, but no longer that its
    // own code builds the header. Ingestion restates the exact form, and
    // refuses the package.
    let path = dir.join("pkg/Artifact.lean");
    let text = fs::read_to_string(&path).unwrap();
    let theorem = text.find("theorem frame_0_5_worker :").unwrap();
    let exact = "(HaleNative.Frame.evaluate frame_0_linked";
    let at = theorem + text[theorem..].find(exact).unwrap();
    let close = at + text[at..].find("\n        == some").unwrap();
    let mut weak = text[..at].to_owned();
    weak.push('(');
    weak.push_str(&text[at..close]);
    weak.push_str(").map\n        (HaleNative.Frame.Val.unfold frame_0_defs 64)");
    weak.push_str(&text[close..]);
    fs::write(&path, &weak).unwrap();
    // The manifest names the edited file by its new digest, so ingestion
    // builds the package and reaches its restatement.
    let digest: String = openssl::sha::sha256(weak.as_bytes())
        .iter()
        .map(|x| format!("{x:02x}"))
        .collect();
    let mut m = manifest(&dir);
    m["files"]["Artifact.lean"] = digest.into();
    fs::write(
        dir.join("pkg/MANIFEST.json"),
        serde_json::to_vec(&m).unwrap(),
    )
    .unwrap();
    let (code, out, err) = audit(&dir, "unfolded_worker", false);
    let text = format!("{out}{err}");
    assert_ne!(code, 0, "{text}");
    assert!(!text.contains("not a refusal"), "{text}");
    assert!(
        text.contains("exact statement mismatch for frame_0_5_worker (native caller worker)"),
        "{text}"
    );
    fs::remove_dir_all(dir).unwrap();
}

/// A member whose header the caller reading cannot follow leaves its
/// claim model-only: `corrupt` with its first header byte written as
/// `low(376)`, which the compiler folds to the same 120. Its claim has
/// no binding; `direct` calls `encode` out of line, and `streaming`'s
/// binding is not composed: neither changes.
#[test]
fn a_composed_member_without_a_caller_worker_stays_model_only() {
    if lake().is_none() {
        return;
    }
    let dir = fixture("stored.hl", "native-frame-composed-unread");
    let path = dir.join("main.hl");
    let original = fs::read_to_string(&path).unwrap();
    let header = "return read(put(120, put(1, blocks(xs, 1, 0, 1))));";
    assert_eq!(original.matches(header).count(), 1);
    fs::write(
        &path,
        original.replace(
            header,
            "return read(put(low(376), put(1, blocks(xs, 1, 0, 1))));",
        ),
    )
    .unwrap();
    let mut build = vec!["build", "main.hl", "--lean-derive", "-o", "app"];
    build.extend(tuning(true));
    let (code, out, err) = run(&build, &dir);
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
        ],
        &dir,
    );
    assert_eq!(code, 0, "{out} {err}");
    let m = manifest(&dir);
    let a = &m["artifact"];
    let bound = |n: u64| {
        a["bindings"]
            .as_array()
            .unwrap()
            .iter()
            .find(|b| b["ordinal"] == n)
            .cloned()
    };
    assert!(bound(0).is_none(), "{m}");
    assert!(
        a["coverage"]["model_only_ordinals"]
            .as_array()
            .unwrap()
            .contains(&serde_json::json!(0)),
        "{m}"
    );
    let callers = a["callers"].as_array().unwrap();
    assert!(callers.iter().all(|r| r["name"] != "corrupt"), "{m}");
    // `direct` calls `encode` out of line, and `streaming`'s binding
    // is not composed: neither changes, on either target.
    out_of_line(&dir, "direct");
    let streaming = bound(2).unwrap_or_else(|| panic!("{m}"));
    assert_eq!(streaming["observation"], "initialized-recursive-image");
    fs::remove_dir_all(dir).unwrap();
}

/// `caller` calls a one-term definition's routine out of line, so its own
/// code does not build what its reader reads: its row has no worker, its
/// claim no binding, and the claim is model-only.
fn out_of_line(dir: &Path, caller: &str) {
    let m = manifest(dir);
    let a = &m["artifact"];
    let row = a["callers"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["name"] == caller)
        .unwrap_or_else(|| panic!("no row for {caller}: {m}"));
    assert!(row["worker"].is_null(), "{row}");
    let n = &row["ordinal"];
    assert!(
        a["bindings"]
            .as_array()
            .unwrap()
            .iter()
            .all(|b| b["ordinal"] != *n),
        "{m}"
    );
    assert!(
        a["coverage"]["model_only_ordinals"]
            .as_array()
            .unwrap()
            .contains(n),
        "{m}"
    );
}

/// Change the last word of every call of `blocks` with four arguments
/// from `flip` to the other value; the number of calls changed.
fn reflip(v: &mut serde_json::Value, blocks: &serde_json::Value, flip: u64) -> usize {
    let mut hits = 0;
    if let Some(app) = v.get_mut("app").and_then(|a| a.as_array_mut()) {
        if app[0] == *blocks && app[1].as_array().is_some_and(|xs| xs.len() == 4) {
            if app[1][3] == serde_json::json!({"word": flip}) {
                app[1][3] = serde_json::json!({"word": 1 - flip});
                hits += 1;
            }
        }
        for x in app[1].as_array_mut().unwrap() {
            hits += reflip(x, blocks, flip);
        }
    } else if let Some(ctor) = v.get_mut("ctor").and_then(|a| a.as_array_mut()) {
        for x in ctor[2].as_array_mut().unwrap() {
            hits += reflip(x, blocks, flip);
        }
    }
    hits
}

/// On both supported targets `worker` is a bound worker: an
/// `initialized-recursive-image` binding of `caller`'s claim. Both the
/// binding and `caller`'s decided call must be there, so a run with
/// neither cannot pass or skip the controls below: the linked `caller`
/// enters the binding's worker address with exactly its words, and a row
/// naming another binding namespace or theorem is refused.
fn enters(dir: &Path, caller: &str, worker_symbol: &str) {
    let m = manifest(dir);
    let callers = m["artifact"]["callers"].as_array().unwrap();
    let (k, row) = callers
        .iter()
        .enumerate()
        .find(|(_, r)| r["name"] == caller)
        .unwrap();
    let w = &row["worker"];
    let binding = m["artifact"]["bindings"]
        .as_array()
        .unwrap()
        .iter()
        .find(|b| {
            b["observation"] == "initialized-recursive-image"
                && b["ordinal"] == row["ordinal"]
                && b["structural_member"] == row["function"]
        })
        .unwrap_or_else(|| panic!("no worker binding for {caller}'s claim: {m}"));
    assert_eq!(binding["symbol"], worker_symbol, "{binding}");
    assert!(w.is_object(), "streaming's row has no worker: {row}");
    assert_eq!(
        w["theorem"],
        format!("frame_{}_{}_worker", row["ordinal"], row["function"]),
        "{row}"
    );
    let worker = row["linked"]["routines"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["function"] == w["function"])
        .unwrap();
    assert_eq!(worker["symbol"], worker_symbol, "{row}");
    let path = dir.join("pkg/MANIFEST.json");
    let original = fs::read(&path).unwrap();
    for (name, key, value) in [
        ("other_entry", "entry", "NativeMap9_9.entry"),
        ("other_map", "map", "NativeMap9_9.c_9_f9_map"),
    ] {
        let mut bad = m.clone();
        bad["artifact"]["callers"][k]["worker"][key] = serde_json::json!(value);
        fs::write(&path, serde_json::to_vec(&bad).unwrap()).unwrap();
        let (code, out, err) = audit(dir, name, false);
        let text = format!("{out}{err}");
        assert_ne!(code, 0, "{name}: {text}");
        assert!(
            text.contains("native caller worker mismatch"),
            "{name}: {text}"
        );
    }
    fs::write(&path, original).unwrap();
}

#[test]
fn an_unrelated_linked_caller_is_its_source_body_on_every_input() {
    if lake().is_none() {
        return;
    }
    let dir = linked(
        "literal_run.hl",
        "native-frame-literal",
        &[("run", &["scan"])],
    );
    // `run` passes its count to `scan`; passing its input there instead.
    let count: &[(&[u8], &[u8])] = if ARM {
        // MOV X2,X19 as MOV X2,X20.
        &[(&[0xe2, 0x03, 0x13, 0xaa], &[0xe2, 0x03, 0x14, 0xaa])]
    } else {
        // MOV RDX,RBX as MOV RDX,R14.
        &[(&[0x48, 0x89, 0xda], &[0x4c, 0x89, 0xf2])]
    };
    refused(&dir, &mutated(&dir, "run", count, "app_count"), "run");
    // `scan` is a bound worker on both supported targets, and `run`
    // enters it with its words.
    enters(&dir, "run", "scan");
    fs::remove_dir_all(dir).unwrap();
}
