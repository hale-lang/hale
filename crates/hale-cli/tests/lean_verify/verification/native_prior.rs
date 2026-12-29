//! A framed writer whose result a worker with words reads, in a linked
//! native file, on Linux x86-64 and macOS ARM64. The writer, its terminal
//! and its copier are read from their windows and held, from the writer's
//! initial words, to the writer's source; the reader from its own, over
//! the source header put on that result. Changed code in any of the
//! windows, changed rows and a member the file does not have are refused
//! or stay model-only.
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

/// Build the fixture in `dir` and verify it.
fn built(dir: &Path) {
    let mut build = vec!["build", "main.hl", "--lean-derive", "-o", "app"];
    build.extend(tuning(true));
    let (code, out, err) = run(&build, dir);
    assert_eq!(code, 0, "{out} {err}");
    let (code, out, err) = verify_with(dir, "app", "pkg");
    assert_eq!(code, 0, "{out} {err}");
}

/// The binding and entry of claim `ordinal`.
fn claim(m: &serde_json::Value, ordinal: u64) -> (serde_json::Value, serde_json::Value) {
    let a = &m["artifact"];
    let b = a["bindings"].as_array().unwrap().iter().find(|b| b["ordinal"] == ordinal).unwrap().clone();
    let invocation = format!("c_{ordinal}_f{}_map", b["function"]);
    let e = a["entries"].as_array().unwrap().iter().find(|e| e["invocation"] == invocation.as_str()).unwrap().clone();
    (b, e)
}

/// The audit's roots, exported and checked again by `leanchecker` and
/// `lean4lean`, each where it is installed.
fn replay(dir: &Path, wanted: &[&str]) {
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
    for root in wanted {
        assert!(roots.iter().any(|r| r == root), "{root}: {roots:?}");
    }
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

/// A copy of the linked file with `from` replaced by `to` inside the
/// window `w`, where it occurs exactly once.
fn mutated(dir: &Path, w: &serde_json::Value, from: &[u8], to: &[u8], name: &str) -> String {
    let (start, len) = (w["offset"].as_u64().unwrap() as usize, w["window"].as_u64().unwrap() as usize);
    let mut bytes = fs::read(dir.join("app")).unwrap();
    let found: Vec<usize> = bytes[start..start + len]
        .windows(from.len())
        .enumerate()
        .filter(|(_, s)| *s == from)
        .map(|(i, _)| i)
        .collect();
    assert_eq!(found.len(), 1, "{}: {found:?}", w["symbol"]);
    bytes[start + found[0]..start + found[0] + to.len()].copy_from_slice(to);
    fs::write(dir.join(name), bytes).unwrap();
    name.to_owned()
}

/// The verifier refuses a linked file whose code differs from the source.
fn refused(dir: &Path, app: &str) {
    let pkg = format!("pkg_{app}");
    let (code, out, err) = verify_with(dir, app, &pkg);
    assert_ne!(code, 0, "{app}: {out} {err}");
    assert!(format!("{out}{err}").contains("Artifact.lean:"), "{app}: {out} {err}");
}

/// stored.hl's corrupting round trip: `corrupt` puts the zlib header on
/// `blocks(xs, 1, 0, 1)` itself and reads it with `scan` from
/// `[0, 0, 0, 1, 0]`. It binds as a composition beside the bounded stream
/// on Linux x86-64 and macOS ARM64. `direct` does the same through
/// `encode`, which the linked `direct` calls out of line: no theorem
/// reads `encode`'s own code, so its claim stays model-only, as does
/// `transcode`'s, which the file does not have.
#[test]
fn a_framed_writer_and_its_reader_link_on_arm64() {
    if lake().is_none() {
        return;
    }
    let dir = fixture("stored.hl", "native-prior-stored");
    built(&dir);
    let m = manifest(&dir);
    let a = &m["artifact"];
    let bound: Vec<_> = a["bindings"].as_array().unwrap().iter().map(|b| (b["ordinal"].clone(), b["observation"].clone())).collect();
    assert_eq!(a["coverage"]["model_only_ordinals"], serde_json::json!([1, 3]));
    assert_eq!(
        bound,
        vec![
            (0.into(), "composed-recursive-image".into()),
            (2.into(), "initialized-recursive-image".into()),
        ]
    );
    let mut roots = Vec::new();
    for (ordinal, member, flag, caller) in [(0, 5, 1, "corrupt")] {
        let (b, e) = claim(&m, ordinal);
        assert_eq!(b["structural_member"], member);
        assert_eq!(b["symbol"], "scan");
        assert_eq!(b["initial_words"], serde_json::json!([0, 0, 0, 1, 0]));
        assert!(b.get("forwarded_words").is_none() && b.get("capacity").is_none(), "{b}");
        let prior = &b["prior"];
        assert_eq!(prior["symbol"], caller);
        assert_eq!(prior["copier"], "__hale_deep_copy.Octets.shared");
        let frame = &prior["frame"];
        assert_eq!(frame["symbol"], "blocks");
        assert_eq!(frame["terminal_symbol"], "trailer");
        assert_eq!(frame["reader_symbol"], "scan");
        assert_eq!(frame["initial_words"], serde_json::json!([1, 0, flag]));
        assert_eq!(frame["entry"], format!("NativeMap{ordinal}_{member}.frame"));
        assert_eq!(e["prior"]["worker"]["symbol"], "blocks");
        assert_eq!(e["prior"]["terminal"]["symbol"], "trailer");
        assert_eq!(e["prior"]["copier"]["symbol"], "__hale_deep_copy.Octets.shared");
        assert_eq!(e["prior"]["forwarded"], 3);
        roots.push(b["theorem"].as_str().unwrap().to_owned());
    }
    let lean = fs::read_to_string(dir.join("pkg/Artifact.lean")).unwrap();
    assert!(
        lean.contains("HaleNative.Spine.Folds NativeMap0_5.Prior.entry NativeMap0_5.Prior.terminal [(1#64), (0#64), (1#64)]"),
        "missing writer conjunct"
    );
    for (name, with_file) in [("graph", true), ("unbound", false)] {
        let (code, out, err) = audit(&dir, name, with_file);
        assert_eq!(code, 0, "{out} {err}");
        assert!(format!("{out}{err}").contains("2 linked claims"), "{out} {err}");
        assert!(format!("{out}{err}").contains(" 0 flagged"), "{out} {err}");
    }
    replay(&dir, &roots.iter().map(String::as_str).collect::<Vec<_>>());
    // Rows the audit holds the package to.
    let at = |m: &serde_json::Value| {
        m["artifact"]["bindings"].as_array().unwrap().iter().position(|b| b["ordinal"] == 0).unwrap()
    };
    let (i, j) = (at(&m), {
        let (_, e) = claim(&m, 0);
        m["artifact"]["entries"].as_array().unwrap().iter().position(|x| *x == e).unwrap()
    });
    let mut flag = m.clone();
    flag["artifact"]["bindings"][i]["prior"]["frame"]["initial_words"][2] = 0.into();
    audit_results(&dir, "app", &flag, "prior_flag", Some("native recursive image evidence mismatch"));
    let mut other = m.clone();
    other["artifact"]["bindings"][i]["prior"]["frame"]["terminal_symbol"] = "blocks".into();
    audit_results(&dir, "app", &other, "prior_terminal", Some("native recursive image evidence mismatch"));
    let mut moved = m.clone();
    let address = moved["artifact"]["entries"][j]["prior"]["worker"]["address"].as_u64().unwrap();
    moved["artifact"]["entries"][j]["prior"]["worker"]["address"] = (address + 4).into();
    // With the file, the window is not where the row says; without it,
    // the row no longer matches the evidence the package was built from.
    audit_results(&dir, "app", &moved, "prior_window", Some("linked recursive window does not match the manifest"));
    let path = dir.join("pkg/MANIFEST.json");
    let original = fs::read(&path).unwrap();
    fs::write(&path, moved.to_string()).unwrap();
    let (code, out, err) = audit(&dir, "prior_window_unbound", false);
    fs::write(&path, original).unwrap();
    assert_ne!(code, 0, "{out} {err}");
    assert!(format!("{out}{err}").contains("native recursive image evidence mismatch"), "{out} {err}");
    let mut bare = m.clone();
    bare["artifact"]["entries"][j].as_object_mut().unwrap().remove("prior");
    audit_results(&dir, "app", &bare, "prior_missing", Some("native recursive image evidence mismatch"));
    if !ARM {
        let t0 = m["artifact"]["entries"][j]["tables"][0].clone();
        let bad_addr = t0["address"].as_u64().unwrap() + 4;
        let mut reader_table = m.clone();
        reader_table["artifact"]["entries"][j]["tables"][0]["address"] = bad_addr.into();
        audit_results(&dir, "app", &reader_table, "reader_table", Some("linked recursive table does not match the manifest"));
        let mut prior_table = m.clone();
        prior_table["artifact"]["entries"][j]["prior"]["tables"] = serde_json::json!([{
            "address": bad_addr,
            "offset": t0["offset"],
            "window": t0["window"],
        }]);
        audit_results(&dir, "app", &prior_table, "prior_table", Some("linked recursive table does not match the manifest"));
    }
}

/// stored.hl with the writer's or its terminal's code changed: the
/// one-byte block's NLEN low byte written as 253, and the trailer's
/// corruption flag decided by its opposite.
#[test]
fn a_framed_writer_refuses_a_changed_block_or_trailer() {
    if lake().is_none() {
        return;
    }
    let dir = fixture("stored.hl", "native-prior-writer");
    built(&dir);
    let (_, e) = claim(&manifest(&dir), 0);
    if ARM {
        // MOV W8,#0xfe as #0xfd; CSET W8,NE as CSET W8,EQ.
        refused(&dir, &mutated(&dir, &e["prior"]["worker"], &[0xc8, 0x1f, 0x80, 0x52], &[0xa8, 0x1f, 0x80, 0x52], "app_nlen"));
        refused(&dir, &mutated(&dir, &e["prior"]["terminal"], &[0xe8, 0x07, 0x9f, 0x1a], &[0xe8, 0x17, 0x9f, 0x1a], "app_flag"));
    } else {
        // MOV QWORD PTR [RAX+4],0xfe as 0xfd; SETNE R14B as SETE R14B.
        refused(
            &dir,
            &mutated(
                &dir,
                &e["prior"]["worker"],
                &[0x48, 0xc7, 0x40, 0x04, 0xfe, 0x00, 0x00, 0x00],
                &[0x48, 0xc7, 0x40, 0x04, 0xfd, 0x00, 0x00, 0x00],
                "app_nlen",
            ),
        );
        refused(
            &dir,
            &mutated(
                &dir,
                &e["prior"]["terminal"],
                &[0x41, 0x0f, 0x95, 0xc6],
                &[0x41, 0x0f, 0x94, 0xc6],
                "app_flag",
            ),
        );
    }
}

/// stored.hl with the reader or the writer's copier changed: the header's
/// method mask as 0x8e, and the copier's tag for a node with a child.
#[test]
fn a_framed_reader_refuses_a_changed_mask_or_copier() {
    if lake().is_none() {
        return;
    }
    let dir = fixture("stored.hl", "native-prior-reader");
    built(&dir);
    let (_, e) = claim(&manifest(&dir), 0);
    if ARM {
        // MOV W8,#0x8f as #0x8e.
        refused(&dir, &mutated(&dir, &e["worker"], &[0xe8, 0x11, 0x80, 0x52], &[0xc8, 0x11, 0x80, 0x52], "app_mask"));
        // MOV W9,#1 or MOV W8,#1 before the tag store, as #2.
        let copier = &e["prior"]["copier"];
        let bytes = fs::read(dir.join("app")).unwrap();
        let (start, len) = (copier["offset"].as_u64().unwrap() as usize, copier["window"].as_u64().unwrap() as usize);
        let tag: &[u8] = if bytes[start..start + len].windows(4).any(|s| s == [0x29, 0x00, 0x80, 0x52]) {
            &[0x29, 0x00, 0x80, 0x52]
        } else {
            &[0x28, 0x00, 0x80, 0x52]
        };
        let mut to = tag.to_vec();
        to[0] += 0x20;
        refused(&dir, &mutated(&dir, copier, tag, &to, "app_copy"));
    } else {
        // AND EAX,0x8f as 0x8e; MOV DWORD PTR [RCX],1 as 2.
        refused(
            &dir,
            &mutated(&dir, &e["worker"], &[0x25, 0x8f, 0x00, 0x00, 0x00], &[0x25, 0x8e, 0x00, 0x00, 0x00], "app_mask"),
        );
        refused(
            &dir,
            &mutated(&dir, &e["prior"]["copier"], &[0xc7, 0x01, 0x01, 0x00, 0x00, 0x00], &[0xc7, 0x01, 0x02, 0x00, 0x00, 0x00], "app_copy"),
        );
    }
}

/// The journal of `settled_journal.hl` with its receipt read back by a
/// member that puts the version, agency and currency itself: one family
/// for input, intermediate and output, a writer with three words, and a
/// reader with one. Its `main` only asserts: a printing `main` adds a
/// command reading beside the caller rows, which on x86-64 repeats a
/// library's declarations in the package, with or without this binding.
fn journal(member: &str) -> String {
    let source = fs::read_to_string(repo().join("tests/lean/verification/settled_journal.hl")).unwrap();
    let head = &source[..source.find("fn main() {").unwrap()];
    let original = "fn posted(xs: Journal) -> Journal { return unseal(archive(xs)); }";
    assert!(head.contains(original));
    format!(
        "{}fn main() {{
    let end = Journal {{ node: Line::End }};
    let sample = push(17, push(6, end));
    std::test::assert(total(posted(end)) == total(reference(end)), \"empty\");
    std::test::assert(total(posted(sample)) == total(reference(sample)), \"two lines\");
    std::test::assert(total(posted(push(3, sample))) == total(reference(push(3, sample))), \"three lines\");
    std::test::assert(total(archive(end)) + total(writeLines(sample, 13, 2, 5)) + total(seal(9, 4, 3)) == 192, \"receipts\");
}}
",
        head.replace(original, member)
    )
}

/// A journal writer with `n` words, read back past a three-line header
/// by a reader with one word, the member putting the header on itself.
/// Every word changes on every line, unless `fixed` passes the third on as
/// it is, as a fee would be.
fn writer(n: usize, fixed: bool) -> String {
    let words = ["b", "c", "f", "s", "t", "u", "v"];
    let steps = ["b + x", "c + 1", if fixed { "f" } else { "f + 3" }, "s ^ x", "t + 2", "u + 5", "v + 7"];
    let (words, steps) = (&words[..n], &steps[..n]);
    let seal = words
        .iter()
        .rev()
        .fold("Journal { node: Line::End }".to_owned(), |rest, w| format!("push({w}, {rest})"));
    let initial = (0..n).map(|i| (i + 3).to_string()).collect::<Vec<_>>().join(", ");
    r#"type Journal { node: Line = Line::End; }
type Line = enum { End, Delta(Int, Journal) };

fn push(x: Int, xs: Journal) -> Journal { return Journal { node: Line::Delta(x, xs) }; }
fn seal(SIG) -> Journal { return SEAL; }
fn writeLines(xs: Journal, SIG) -> Journal {
    return match xs.node {
        Line::End -> seal(NAMES),
        Line::Delta(x, rest) -> push(x, writeLines(rest, STEPS)),
    };
}
fn readLines(xs: Journal, phase: Int) -> Journal {
    return match xs.node {
        Line::End -> Journal { node: Line::End },
        Line::Delta(x, rest) -> if phase == 0 { readLines(rest, 1) } else {
            if phase == 1 { readLines(rest, 2) } else {
                if phase == 2 { readLines(rest, 3) } else {
                    Journal { node: Line::Delta(x, readLines(rest, 3)) }
                }
            }
        },
    };
}
fn unseal(xs: Journal) -> Journal { return readLines(xs, 0); }
fn posted(xs: Journal) -> Journal { return unseal(push(9, push(6, push(4, writeLines(xs, INITIAL))))); }
fn ledger(xs: Journal, SIG) -> Journal {
    return match xs.node {
        Line::End -> seal(NAMES),
        Line::Delta(x, rest) -> push(x, ledger(rest, STEPS)),
    };
}
fn reference(xs: Journal) -> Journal { return ledger(xs, INITIAL); }
group entries = { posted };
claims {
    receipt: require refines(all entries, reference);
}
fn total(xs: Journal) -> Int {
    return match xs.node {
        Line::End -> 0,
        Line::Delta(x, rest) -> x + total(rest),
    };
}
fn main() {
    let end = Journal { node: Line::End };
    let sample = push(17, push(6, end));
    std::test::assert(total(posted(end)) == total(reference(end)), "empty");
    std::test::assert(total(posted(sample)) == total(reference(sample)), "two lines");
    std::test::assert(total(posted(push(3, sample))) == total(reference(push(3, sample))), "three lines");
}
"#
    .replace("SIG", &words.iter().map(|w| format!("{w}: Int")).collect::<Vec<_>>().join(", "))
    .replace("SEAL", &seal)
    .replace("NAMES", &words.join(", "))
    .replace("STEPS", &steps.join(", "))
    .replace("INITIAL", &initial)
}

/// `writer(n, fixed)` built and verified in its own scratch directory.
fn written(tag: &str, n: usize, fixed: bool) -> PathBuf {
    let dir = scratch(tag);
    fs::write(dir.join("main.hl"), writer(n, fixed)).unwrap();
    built(&dir);
    dir
}

/// The composed binding of a `writer(n, false)` and its rows, audited with
/// and without the file and replayed.
fn writer_links(dir: &Path, n: usize) {
    let m = manifest(dir);
    assert_eq!(m["artifact"]["coverage"]["model_only_ordinals"], serde_json::json!([]));
    let (b, e) = claim(&m, 0);
    assert_eq!(b["observation"], "composed-recursive-image");
    assert_eq!(b["symbol"], "readLines");
    assert_eq!(b["initial_words"], serde_json::json!([0]));
    assert_eq!(b["prior"]["symbol"], "posted");
    assert_eq!(b["prior"]["frame"]["symbol"], "writeLines");
    assert_eq!(b["prior"]["frame"]["terminal_symbol"], "seal");
    let initial: Vec<u64> = (0..n as u64).map(|i| i + 3).collect();
    assert_eq!(b["prior"]["frame"]["initial_words"], serde_json::json!(initial));
    assert_eq!(e["prior"]["forwarded"], n);
    for (name, with_file) in [("graph", true), ("unbound", false)] {
        let (code, out, err) = audit(dir, name, with_file);
        assert_eq!(code, 0, "{out} {err}");
        assert!(format!("{out}{err}").contains("1 linked claims"), "{out} {err}");
        assert!(format!("{out}{err}").contains(" 0 flagged"), "{out} {err}");
    }
    replay(dir, &[b["theorem"].as_str().unwrap()]);
}

/// A copy of the linked file with the one instruction of the window `w`
/// that `matches` selects replaced by `change` of it.
fn mutated_instruction(
    dir: &Path,
    w: &serde_json::Value,
    matches: impl Fn(u32) -> bool,
    change: impl Fn(u32) -> u32,
    name: &str,
) -> String {
    let (start, len) = (w["offset"].as_u64().unwrap() as usize, w["window"].as_u64().unwrap() as usize);
    let mut bytes = fs::read(dir.join("app")).unwrap();
    let word = |b: &[u8], i: usize| u32::from_le_bytes([b[i], b[i + 1], b[i + 2], b[i + 3]]);
    let found: Vec<usize> = (0..len / 4).map(|k| start + 4 * k).filter(|&i| matches(word(&bytes, i))).collect();
    assert_eq!(found.len(), 1, "{}: {found:?}", w["symbol"]);
    let changed = change(word(&bytes, found[0]));
    bytes[found[0]..found[0] + 4].copy_from_slice(&changed.to_le_bytes());
    fs::write(dir.join(name), bytes).unwrap();
    name.to_owned()
}

/// An unrelated composition: a journal of one family throughout, a writer
/// with three words and a reader with one.
#[test]
fn an_unrelated_framed_writer_and_reader_link_on_arm64() {
    if lake().is_none() {
        return;
    }
    let dir = written("native-prior-journal", 3, false);
    writer_links(&dir, 3);
}

/// The most words a writer takes on ARM64 and System V x86-64: six, the
/// sixth in X7 on ARM64 and on the stack (`[RSP+16]` on entry, `[RSP+8]`
/// at its call of itself) on x86-64. Its plan names exactly the words the
/// call passes. The instruction that computes the sixth word changed is
/// refused.
#[test]
fn a_writer_with_six_words_links_on_arm64_with_its_sixth_in_x7() {
    if lake().is_none() {
        return;
    }
    let dir = written("native-prior-six", 6, false);
    writer_links(&dir, 6);
    let (_, e) = claim(&manifest(&dir), 0);
    if ARM {
        // ADD X7,Xn,#5 (`u + 5`, the sixth word) as #6.
        let add7 = |x: u32| x & 0xffff_fc1f == 0x9100_1407;
        refused(&dir, &mutated_instruction(&dir, &e["prior"]["worker"], add7, |x| x + (1 << 10), "app_sixth"));
    } else {
        // ADD RAX,5 (`u + 5`, pushed as the eighth argument) as 6.
        refused(
            &dir,
            &mutated(&dir, &e["prior"]["worker"], &[0x48, 0x83, 0xc0, 0x05], &[0x48, 0x83, 0xc0, 0x06], "app_sixth"),
        );
    }
}

/// One word more than the registers: the claim stays model-only, on both
/// targets, rather than failing its proof.
#[test]
fn writers_past_the_registers_or_with_a_foldable_word_stay_model_only() {
    if lake().is_none() {
        return;
    }
    let dir = written("native-prior-seven", 7, false);
    let m = manifest(&dir);
    assert_eq!(m["artifact"]["coverage"]["model_only_ordinals"], serde_json::json!([0]));
    assert!(m["artifact"]["bindings"].as_array().unwrap().is_empty());
    // A word every recursive call passes on unchanged and every call seen
    // passes the same literal, which the compiler may fold away: neither
    // the composition nor the member's caller row is written, so nothing
    // of the claim is held to the file, and the verifier says so rather
    // than failing a proof.
    let dir = scratch("native-prior-fixed");
    fs::write(dir.join("main.hl"), writer(6, true)).unwrap();
    let mut build = vec!["build", "main.hl", "--lean-derive", "-o", "app"];
    build.extend(tuning(true));
    let (code, out, err) = run(&build, &dir);
    assert_eq!(code, 0, "{out} {err}");
    let (code, out, err) = verify_with(&dir, "app", "pkg");
    assert_ne!(code, 0, "{out} {err}");
    assert!(format!("{out}{err}").contains("no artifact proof profile for the selected native claims"), "{out} {err}");
}

/// The original journal's member reads `archive`'s result through
/// `unseal`; both are inlined into `main`, so the file has no member to
/// read. No claim the file can be held to remains, and the verifier
/// refuses to write a linked package at all, on both targets.
#[test]
fn a_composition_whose_member_the_file_lacks_gets_no_linked_proof() {
    if lake().is_none() {
        return;
    }
    let dir = scratch("native-prior-inlined");
    fs::write(dir.join("main.hl"), journal("fn posted(xs: Journal) -> Journal { return unseal(archive(xs)); }")).unwrap();
    let mut build = vec!["build", "main.hl", "--lean-derive", "-o", "app"];
    build.extend(tuning(true));
    let (code, out, err) = run(&build, &dir);
    assert_eq!(code, 0, "{out} {err}");
    let (code, out, err) = verify_with(&dir, "app", "pkg");
    assert_ne!(code, 0, "{out} {err}");
    assert!(format!("{out}{err}").contains("no artifact proof profile for the selected native claims"), "{out} {err}");
    assert!(!dir.join("pkg/MANIFEST.json").exists());
}
