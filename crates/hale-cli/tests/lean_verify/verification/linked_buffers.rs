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
    linked_for(tuning(true), which, tag)
}

fn linked_for(cpu: &[&str], which: &str, tag: &str) -> PathBuf {
    let dir = fixture(which, tag);
    build_and_run(&dir, cpu);
    dir
}

fn build_and_run(dir: &Path, cpu: &[&str]) {
    let mut args = vec!["build", "main.hl", "-o", "app"];
    args.extend(cpu);
    let (code, out, err) = run(&args, dir);
    assert_eq!(code, 0, "{out} {err}");
    let ran = std::process::Command::new(dir.join("app"))
        .output()
        .unwrap();
    assert!(ran.status.success(), "{ran:?}");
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
    for (which, symbol, split) in [
        ("word_copy.hl", "measure", None),
        ("buffer_calls.hl", "combine", Some(true)),
        ("buffer_calls.hl", "combine", Some(false)),
    ] {
        let dir = fixture(which, symbol);
        if split == Some(false) {
            // Exceed only the ordered projection budget in the sibling.
            let path = dir.join("main.hl");
            let src = fs::read_to_string(&path).unwrap();
            let prefix = (0..129)
                .map(|i| format!("let local{i} = {i}; "))
                .collect::<String>();
            let long = src.replace("let saved =", &format!("{prefix}let saved ="));
            assert_ne!(src, long);
            fs::write(path, long).unwrap();
        }
        build_and_run(&dir, tuning(true));
        let (code, text) = verify(&dir, "app", true);
        assert_eq!(code, 0, "{text}");
        let m = manifest(&dir);
        assert_eq!(row(&m, symbol)["status"], "linked");
        // The word claims beside it keep their own linked proofs.
        assert_eq!(m["artifact"]["bindings"].as_array().unwrap().len(), 1);
        if split == Some(true) {
            assert_eq!(row(&m, "split")["status"], "linked");
        } else if split == Some(false) {
            // No linked credit without the ordered source. Independent
            // arithmetic and the full write footprint still hold.
            let b = &m["buffers"][1];
            assert_eq!(b["execution"]["status"], "open");
            assert!(b["execution"]["reason"]
                .as_str()
                .unwrap()
                .contains("128-operation limit"));
            assert!(b["store"]["theorem"].is_string());
            assert_eq!(b["bounds"], "proved");
            let rows = m["artifact"]["buffers"].as_array().unwrap();
            assert!(rows.iter().all(|r| r["symbol"] != "split"));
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
    assert_eq!(code, 0, "{text}");
    let m = manifest(&dir);
    let entry = row(&m, "layer").clone();
    assert_eq!(entry["status"], "linked");
    assert_eq!(
        m["artifact"]["quantized_transfers"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    assert_eq!(
        m["artifact"]["mapped_weights"].as_array().unwrap().len(),
        1
    );

    // An unfollowed 32-bit subword lane SIMD instruction in `layer` leaves
    // the entry open with the vector-register reason; with no other linked
    // claim, no package can be certified.
    let mut bytes = fs::read(dir.join("app")).unwrap();
    let at = entry["offset"].as_u64().unwrap() as usize;
    let subword: &[u8] = if cfg!(target_arch = "aarch64") {
        // add v0.4s, v0.4s, v1.4s
        &[0x00, 0x84, 0xa1, 0x4e]
    } else {
        // pmulld xmm0, xmm1
        &[0x66, 0x0f, 0x38, 0x40, 0xc1]
    };
    bytes[at..at + subword.len()].copy_from_slice(subword);
    fs::write(dir.join("subword"), bytes).unwrap();
    fs::remove_dir_all(dir.join("pkg")).unwrap();
    let (code, text) = verify(&dir, "subword", false);
    assert_ne!(code, 0, "{text}");
    assert!(
        text.contains("`layer` has no linked proof") && text.contains("vector registers"),
        "{text}"
    );
    fs::remove_dir_all(dir).unwrap();
}

/// A build for AVX-512 uses EVEX instructions for the row, and the entry
/// beside it keeps its proof.
#[cfg(target_arch = "x86_64")]
#[test]
fn a_vector_entry_of_a_tuned_build_leaves_the_rest_of_the_package_proved() {
    if lake().is_none() {
        return;
    }
    let dir = fixture("panel.hl", "linked-panel");
    let build = ["build", "main.hl", "-o", "app", "--target-cpu", "x86-64-v4"];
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

/// Change one instruction of the entry, found by its bytes. The pattern
/// has to occur once.
fn patched(bytes: &mut [u8], entry: &Value, from: &[u8], to: &[u8]) {
    let at = entry["offset"].as_u64().unwrap() as usize;
    let code = &mut bytes[at..at + entry["window"].as_u64().unwrap() as usize];
    let hits: Vec<_> = (0..=code.len() - from.len())
        .filter(|&i| code[i..].starts_with(from))
        .collect();
    assert_eq!(hits.len(), 1, "{from:x?} in {code:x?}");
    code[hits[0]..][..to.len()].copy_from_slice(to);
}

/// Copies that overlap themselves and writes under a guard. Their
/// sources have no bounds evidence but the tests of their paths.
#[test]
fn overlapping_and_guarded_entries_keep_their_order_and_their_refusals() {
    if lake().is_none() {
        return;
    }
    let x86 = cfg!(target_arch = "x86_64");
    for (which, claim, symbols, from, to) in [
        // The literal of the guard, one lower, so that the entry refuses
        // the shortest distance: sub x8,x21,#5 and cmp rcx,-4.
        (
            "pattern_fill.hl",
            "knitted",
            &["repeat_stitches"][..],
            if x86 {
                &[0x48, 0x83, 0xf9, 0xfc][..]
            } else {
                &[0x1f, 0x11, 0x00, 0xb1]
            },
            if x86 {
                &[0x48, 0x83, 0xf9, 0xfd][..]
            } else {
                &[0x1f, 0x0d, 0x00, 0xb1]
            },
        ),
        // One higher, so that it writes one word past the array.
        (
            "berths.hl",
            "settled",
            &["enter", "trade"],
            if x86 {
                &[0x49, 0x83, 0xfe, 0x04]
            } else {
                &[0x9f, 0x12, 0x00, 0xf1]
            },
            if x86 {
                &[0x49, 0x83, 0xfe, 0x05]
            } else {
                &[0x9f, 0x16, 0x00, 0xf1]
            },
        ),
        // A length one longer than the window has room for.
        (
            "back_reference.hl",
            "expands",
            &["expand"],
            if x86 {
                &[0x48, 0x83, 0xfb, 0x04]
            } else {
                &[0x7f, 0x12, 0x00, 0xf1]
            },
            if x86 {
                &[0x48, 0x83, 0xfb, 0x05]
            } else {
                &[0x7f, 0x16, 0x00, 0xf1]
            },
        ),
    ] {
        let dir = linked(which, claim);
        let (code, text) = verify(&dir, "app", true);
        assert_eq!(code, 0, "{text}");
        let m = manifest(&dir);
        for symbol in symbols {
            let entry = row(&m, symbol);
            assert_eq!(entry["status"], "linked", "{entry}");
            let id = entry["function"].as_u64().unwrap();
            let routines = m["array_routines"].as_array().unwrap();
            let routine = routines.iter().find(|r| r["function"] == id).unwrap();
            assert_eq!(routine["status"], "proved");
            assert_eq!(routine["theorem"], format!("returns_{id}"));
        }
        let (code, text) = audit(&dir, "app", "graph");
        assert_eq!(code, 0, "{text}");
        assert!(text.contains(" 0 flagged"), "{text}");

        // A routine reported with other arrays than the theorem's.
        let path = dir.join("pkg/MANIFEST.json");
        let original = fs::read_to_string(&path).unwrap();
        let mut forged = m.clone();
        forged["array_routines"][0]["widths"][0] = json!(99);
        fs::write(&path, serde_json::to_string(&forged).unwrap()).unwrap();
        let (code, text) = audit(&dir, "app", "forged");
        assert_ne!(code, 0, "{text}");
        fs::write(&path, original).unwrap();

        let mut bytes = fs::read(dir.join("app")).unwrap();
        patched(&mut bytes, row(&m, symbols[0]), from, to);
        fs::write(dir.join("moved"), bytes).unwrap();
        let (code, text) = verify(&dir, "moved", true);
        assert_ne!(code, 0, "{text}");
        assert!(text.contains("artifact proof refused"), "{text}");
        fs::remove_dir_all(dir).unwrap();
    }
}

/// A subscript that some input takes out of its array leaves the claim
/// uncertified, with the function named.
#[test]
fn an_array_routine_with_an_access_out_of_bounds_has_no_certificate() {
    for (which, from, to, names) in [
        (
            "pattern_fill.hl",
            "back > 4 {",
            "back > 5 {",
            Some("repeat_stitches"),
        ),
        (
            "pattern_fill.hl",
            "back < 1 ||",
            "back < -3 ||",
            Some("repeat_stitches"),
        ),
        (
            "pattern_fill.hl",
            "in 4..8 {",
            "in 4..9 {",
            Some("repeat_stitches"),
        ),
        ("berths.hl", "at >= 4 {", "at > 4 {", Some("enter")),
        ("berths.hl", "at < 0 || ", "", Some("enter")),
        (
            "berths.hl",
            "berths[3] = outer",
            "berths[4] = outer",
            Some("trade"),
        ),
        (
            "back_reference.hl",
            " || length > 4 {",
            " || length > 5 {",
            Some("expand"),
        ),
        (
            "back_reference.hl",
            " || length > 4 {",
            " {",
            Some("expand"),
        ),
        (
            "back_reference.hl",
            "back > 4 {",
            "back > 5 {",
            Some("expand"),
        ),
        ("shelves.hl", "count > 6 {", "count > 7 {", Some("empty")),
        (
            "shelves.hl",
            "in 0..6 { if",
            "in 0..=6 { if",
            Some("first_free"),
        ),
        // Another refusal, and every access still in bounds.
        ("back_reference.hl", "length < 0 || ", "", None),
        ("shelves.hl", "count > 6 {", "count > 5 {", None),
        ("pattern_fill.hl", "back < 1 ||", "back < 0 ||", None),
        ("berths.hl", "at >= 4 {", "at >= 3 {", None),
    ] {
        let dir = fixture(which, "array-bounds");
        let path = dir.join("main.hl");
        let text = fs::read_to_string(&path).unwrap();
        assert_eq!(text.matches(from).count(), 1, "{from}");
        fs::write(&path, text.replace(from, to)).unwrap();
        let (code, out, err) = run(&["verify", "main.hl"], &dir);
        let said = format!("{out} {err}");
        assert_eq!(code != 0, names.is_some(), "{to}: {said}");
        if let Some(name) = names {
            let reason =
                format!("`{name}` has an array subscript that is not shown to be in bounds");
            assert!(
                said.contains("uncertified") && said.contains(&reason),
                "{said}"
            );
        }
        fs::remove_dir_all(dir).unwrap();
    }
}

/// Where the compiler certifies a routine, Lean has to accept it too. A
/// guard over a stored literal is decided, so its other arm is no path,
/// and a stored choice is read whatever its condition is made of.
#[test]
fn a_certified_array_routine_is_accepted_by_lean() {
    if lake().is_none() {
        return;
    }
    let dir = scratch("array-certified");
    let program = |slot: &str, saved: &str, mask: &str| {
        format!(
            "fn forwarded(cells: [Int; 4]) -> Int {{
    cells[0] = 4;
    let i = cells[0];
    if i == {slot} {{ return cells[i]; }}
    return 0;
}}
fn chosen(cells: [Int; 4], at: Int, x: Int) -> Int {{
    if at < 0 || at >= 4 {{ return 0; }}
    cells[at] = if x != 0 {{ x }} else {{ 1 }};
    cells[0] = if !(x > 3 && at < 2) || x == 9 {{ at }} else {{ x }};
    return cells[at];
}}
fn masked(cells: [Int; 4], x: Int) -> Int {{
    let low = x & {saved};
    return cells[x & {mask}] + low;
}}
group all_cells = {{ forwarded, chosen, masked }};
claims {{ inside: require terminates(all all_cells); }}
fn main() {{
    let mut cells = [1, 2, 3, 0];
    println(forwarded(cells) + chosen(cells, 1, 7) + masked(cells, 5));
}}
"
        )
    };
    fs::write(dir.join("main.hl"), program("1", "(1 + 2)", "3")).unwrap();
    let args = [
        "verify",
        "main.hl",
        "--lean",
        "pkg",
        "--lean-derive",
        "--check-lean",
        "pkg",
    ];
    let (code, out, err) = run(&args, &dir);
    assert_eq!(code, 0, "{out} {err}");
    let m = manifest(&dir);
    let routines = m["array_routines"].as_array().unwrap();
    assert_eq!(routines.len(), 3, "{m}");
    assert!(routines.iter().all(|r| r["status"] == "proved"));

    // The guard that the stored literal passes, and a mask that is a sum:
    // Lean reads a bound from a literal mask alone, whether or not the
    // same word was masked by a literal before.
    for (which, text) in [
        ("forwarded", program("4", "3", "3")),
        ("masked", program("1", "3", "(1 + 2)")),
        ("masked", program("1", "1", "(1 + 2)")),
    ] {
        fs::write(dir.join("main.hl"), text).unwrap();
        let (code, out, err) = run(&["verify", "main.hl"], &dir);
        assert_ne!(code, 0, "{out} {err}");
        let said = format!("{out} {err}");
        assert!(
            said.contains(&format!("`{which}` has an array subscript")),
            "{said}"
        );
    }
    fs::remove_dir_all(dir).unwrap();
}

/// A branch in a loop goes on to the next round, and not to what follows
/// the arm around the loop. Here the last rounds are out of bounds.
#[test]
fn a_branch_in_a_loop_goes_on_to_the_next_round() {
    let dir = scratch("array-loop-branch");
    let text = "fn clear(cells: [Int; 4], x: Int) -> Int {
    if x > 0 {
        for i in 0..6 { if cells[0] == x { cells[i] = 0; } }
    }
    return cells[0];
}
group clears = { clear };
claims { done: require terminates(all clears); }
fn main() {
    let mut cells = [1, 2, 3, 4];
    println(clear(cells, 9));
}
";
    fs::write(dir.join("main.hl"), text).unwrap();
    let (code, out, err) = run(&["verify", "main.hl"], &dir);
    assert_ne!(code, 0, "{out} {err}");
    assert!(
        format!("{out} {err}").contains("uncertified"),
        "{out} {err}"
    );
    fs::remove_dir_all(dir).unwrap();
}

/// Searches and edits that branch in every round, next to a loop that
/// the compiler turns into a call.
#[test]
fn a_loop_that_became_a_library_call_is_open_beside_the_followed_ones() {
    if lake().is_none() {
        return;
    }
    let dir = linked("shelves.hl", "linked-shelves");
    let (code, text) = verify(&dir, "app", true);
    assert_eq!(code, 0, "{text}");
    let m = manifest(&dir);
    for symbol in ["first_free", "lower"] {
        assert_eq!(row(&m, symbol)["status"], "linked", "{m}");
    }
    let empty = row(&m, "empty");
    assert_eq!(empty["status"], "open", "{empty}");
    assert!(empty["reason"].as_str().unwrap().contains("no role"));
    let routines = m["array_routines"].as_array().unwrap();
    assert_eq!(routines.len(), 3);
    assert!(routines.iter().all(|r| r["status"] == "proved"));
    let (code, text) = audit(&dir, "app", "graph");
    assert_eq!(code, 0, "{text}");
    assert!(text.contains(" 0 flagged"), "{text}");

    // The same call through a word in memory, as a build without a
    // procedure linkage table has it, or through a register on ARM64.
    // The entry stays open and its neighbours stay linked.
    let mut bytes = fs::read(dir.join("app")).unwrap();
    let (before, to): (&[u8], &[u8]) = if cfg!(target_arch = "x86_64") {
        // lea rdx,[8*rbx]; mov rdi,r14; xor esi,esi, then mov r14,rax
        // and the call give way to call [rip+0x2000] and a NOP.
        (
            &[
                0x48, 0x8d, 0x14, 0xdd, 0, 0, 0, 0, 0x4c, 0x89, 0xf7, 0x31, 0xf6,
            ],
            &[0xff, 0x15, 0, 0x20, 0, 0, 0x66, 0x90],
        )
    } else {
        // lsl x1,x19,#3; mov x21,x0; mov x0,x20, then blr x16.
        (
            &[
                0x61, 0xf2, 0x7d, 0xd3, 0xf5, 0x03, 0, 0xaa, 0xe0, 0x03, 0x14, 0xaa,
            ],
            &[0, 0x02, 0x3f, 0xd6],
        )
    };
    let hits: Vec<_> = (0..bytes.len() - before.len())
        .filter(|&i| bytes[i..].starts_with(before))
        .collect();
    assert_eq!(hits.len(), 1);
    bytes[hits[0] + before.len()..][..to.len()].copy_from_slice(to);
    fs::write(dir.join("indirect"), bytes).unwrap();
    fs::remove_dir_all(dir.join("pkg")).unwrap();
    let (code, text) = verify(&dir, "indirect", true);
    assert_eq!(code, 0, "{text}");
    let m = manifest(&dir);
    assert_eq!(row(&m, "empty")["status"], "open", "{m}");
    for symbol in ["first_free", "lower"] {
        assert_eq!(row(&m, symbol)["status"], "linked", "{m}");
    }
    fs::remove_dir_all(dir).unwrap();
}

/// Sixteen bytes moved at once within one array, over a place that the
/// same call reads again. The baseline x86-64 processor has SSE2 for it
/// and the portable one AVX. The last two of each row are the store of
/// the two words and the same store one place too early.
#[test]
fn moves_of_two_words_keep_the_order_of_the_words() {
    if lake().is_none() {
        return;
    }
    type Build = (&'static [&'static str], &'static [u8], &'static [u8]);
    let builds: &[Build] = if cfg!(target_arch = "x86_64") {
        &[
            (
                &["--target-cpu", "x86-64"],
                &[0xf3, 0x0f, 0x7f, 0x43, 0x10],
                &[0xf3, 0x0f, 0x7f, 0x43, 0x08],
            ),
            (
                &["--target-cpu", "portable"],
                &[0xc5, 0xfa, 0x7f, 0x43, 0x10],
                &[0xc5, 0xfa, 0x7f, 0x43, 0x08],
            ),
        ]
    } else {
        // str q0,[x19,#16] and stur q0,[x19,#8].
        &[(
            &[],
            &[0x60, 0x06, 0x80, 0x3d, 0x60],
            &[0x60, 0x82, 0x80, 0x3c, 0x60],
        )]
    };
    for (n, (cpu, from, to)) in builds.iter().enumerate() {
        let dir = linked_for(cpu, "conveyor.hl", &format!("linked-conveyor-{n}"));
        let (code, text) = verify(&dir, "app", true);
        assert_eq!(code, 0, "{text}");
        let m = manifest(&dir);
        let advance = row(&m, "advance").clone();
        assert_eq!(advance["status"], "linked", "{advance}");
        assert_eq!(row(&m, "mirror")["status"], "linked");
        if n == 0 {
            // The instruction forms on words, and what the readers refuse.
            check_examples(&dir, "vector_entries");
            check_examples(&dir, "wide_entries");
            check_examples(&dir, "choice_forms");
        }
        let (code, text) = audit(&dir, "app", "graph");
        assert_eq!(code, 0, "{text}");
        assert!(text.contains(" 0 flagged"), "{text}");

        let mut bytes = fs::read(dir.join("app")).unwrap();
        patched(&mut bytes, &advance, from, to);
        fs::write(dir.join("early"), bytes).unwrap();
        let (code, text) = verify(&dir, "early", true);
        assert_ne!(code, 0, "{text}");
        assert!(text.contains("artifact proof refused"), "{text}");
        fs::remove_dir_all(dir).unwrap();
    }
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

/// Unseen four-lane quantized SIMD pipeline, read-only mapped weights, and
/// immutable `.rodata` vector constants preserve their linked contracts and
/// refuse binary or manifest mutations (`simd_subband_gate.hl`).
#[test]
fn quantized_simd_pipeline_and_rodata_preserve_linked_contracts() {
    if lake().is_none() {
        return;
    }

    // 1. Unseen 4-lane SIMD lidar denoiser + gain gate (`simd_subband_gate.hl`).
    let dir = linked("simd_subband_gate.hl", "linked-simd-subband-gate");
    let (code, text) = verify(&dir, "app", true);
    assert_eq!(code, 0, "{text}");
    let m = manifest(&dir);
    assert_eq!(m["artifact"]["profile"], "hale-buffer-v1");
    assert_eq!(m["artifact"]["bindings"], json!([]));
    let denoise = row(&m, "denoise_echo_quad").clone();
    let gate = row(&m, "threshold_echo_quad").clone();
    assert_eq!(denoise["status"], "linked", "{denoise}");
    assert_eq!(gate["status"], "linked", "{gate}");
    assert!(!denoise["rodata"].as_array().unwrap().is_empty(), "{denoise}");
    assert_eq!(
        m["artifact"]["quantized_transfers"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    assert_eq!(
        m["artifact"]["mapped_weights"].as_array().unwrap().len(),
        2
    );
    assert_eq!(
        m["artifact"]["buffer_pipelines"].as_array().unwrap().len(),
        1
    );
    assert_eq!(
        m["artifact"]["buffer_pipelines"][0]["theorem"],
        "linked_pipeline_7"
    );

    let (code, text) = audit(&dir, "app", "graph");
    assert_eq!(code, 0, "{text}");
    assert!(text.contains(" 0 flagged"), "{text}");
    let summary: Value =
        serde_json::from_str(&fs::read_to_string(dir.join("graph/coverage.json")).unwrap())
            .unwrap();
    assert_eq!(
        summary["package"]["linked_quantized_transfers"],
        m["artifact"]["quantized_transfers"]
    );
    assert_eq!(
        summary["package"]["linked_mapped_weights"],
        m["artifact"]["mapped_weights"]
    );
    assert_eq!(
        summary["package"]["linked_buffer_pipelines"],
        m["artifact"]["buffer_pipelines"]
    );
    let (code, out, err) = run(&["verify", "graph/main.hl"], &dir);
    assert_eq!(code, 0, "{out} {err}");

    // Direct kernel checks on SIMD instruction forms, `.rodata` spans,
    // bounded helper call depth, and `storesOnly` output-port confinement.
    check_examples(&dir, "quantized_simd_entries");

    // Independent external kernel replay (`leanchecker --fresh Main`).
    let lake_bin = lake().unwrap();
    let has_checker = std::process::Command::new(&lake_bin)
        .current_dir(dir.join("pkg"))
        .args(["env", "which", "leanchecker"])
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false);
    if has_checker {
        let checked = std::process::Command::new(&lake_bin)
            .current_dir(dir.join("pkg"))
            .args(["env", "leanchecker", "--fresh", "Main"])
            .output()
            .unwrap();
        assert!(
            checked.status.success(),
            "leanchecker rejected Main: {}{}",
            String::from_utf8_lossy(&checked.stdout),
            String::from_utf8_lossy(&checked.stderr)
        );
    }

    // Forged manifest reports for linked quantized transfers, mapped weights,
    // or pipelines are refused with `.lean` files untouched.
    let manifest_path = dir.join("pkg/MANIFEST.json");
    let original_manifest = fs::read_to_string(&manifest_path).unwrap();
    for (label, forge) in [
        (
            "transfer-thm",
            Box::new(|f: &mut Value| {
                f["artifact"]["quantized_transfers"][0]["theorem"] = json!("carries_1");
            }) as Box<dyn Fn(&mut Value)>,
        ),
        (
            "mapped-port",
            Box::new(|f: &mut Value| {
                f["artifact"]["mapped_weights"][0]["output_port"] = json!(0);
            }),
        ),
        (
            "pipeline-thm",
            Box::new(|f: &mut Value| {
                f["artifact"]["buffer_pipelines"][0]["theorem"] = json!("pipeline_7");
            }),
        ),
    ] {
        let mut forged = m.clone();
        forge(&mut forged);
        fs::write(&manifest_path, serde_json::to_string(&forged).unwrap()).unwrap();
        let (code, text) = audit(&dir, "app", &format!("forged-{label}"));
        assert_ne!(code, 0, "{label}: {text}");
    }

    // Matching file digest (`app` untouched), mismatched address/offset pairs:
    // even when another offset in `app` holds the exact same 8-byte constant as
    // `rodata[0]` (e.g. the adjacent lane of a splatted SIMD vector constant),
    // `ingest-lean --artifact` resolves `rodata[0].address` and entry windows
    // through the image's segments and rejects the mismatched file offset.
    let app_bytes = fs::read(dir.join("app")).unwrap();
    let denoise_idx = m["artifact"]["buffers"]
        .as_array()
        .unwrap()
        .iter()
        .position(|r| r["symbol"] == "denoise_echo_quad")
        .unwrap();
    let (ro_idx, dup_ro_off) = denoise["rodata"]
        .as_array()
        .unwrap()
        .iter()
        .enumerate()
        .find_map(|(idx, item)| {
            let off = item["offset"].as_u64().unwrap() as usize;
            let word = &app_bytes[off..off + 8];
            (0..=app_bytes.len() - 8)
                .find(|&cand| cand != off && &app_bytes[cand..cand + 8] == word)
                .map(|dup| (idx, dup))
        })
        .expect("at least one SIMD rodata constant has a second identical 8-byte copy in app");
    let entry_off = denoise["offset"].as_u64().unwrap();
    for (label, expected_err, forge_map) in [
        (
            "rodata-dup-offset",
            "rodata mapping does not match manifest",
            Box::new(move |f: &mut Value| {
                f["artifact"]["buffers"][denoise_idx]["rodata"][ro_idx]["offset"] =
                    json!(dup_ro_off);
            }) as Box<dyn Fn(&mut Value)>,
        ),
        (
            "entry-offset-mismatch",
            "entry mapping does not match manifest",
            Box::new(move |f: &mut Value| {
                f["artifact"]["buffers"][denoise_idx]["offset"] = json!(entry_off + 4);
            }),
        ),
    ] {
        let mut forged = m.clone();
        forge_map(&mut forged);
        fs::write(&manifest_path, serde_json::to_string(&forged).unwrap()).unwrap();
        let (code, text) = audit(&dir, "app", &format!("forged-{label}"));
        assert_ne!(code, 0, "{label}: {text}");
        assert!(text.contains(expected_err), "{label}: {text}");
    }
    fs::write(&manifest_path, original_manifest).unwrap();

    // Mutating a `.rodata` constant loaded by `denoise_echo_quad` is refused
    // by `ingest-lean --artifact` against the clean package.
    let mut ro_bytes = fs::read(dir.join("app")).unwrap();
    let ro_off = denoise["rodata"][0]["offset"].as_u64().unwrap() as usize;
    ro_bytes[ro_off] ^= 1;
    fs::write(dir.join("bad-rodata"), ro_bytes).unwrap();
    let (code, text) = audit(&dir, "bad-rodata", "bad-rodata-graph");
    assert_ne!(code, 0, "{text}");
    fs::remove_dir_all(dir).unwrap();
}

/// A rehashed package that strengthens `LinkedRun.Ready` (`e.reg 0 = 0`) or
/// alters `LinkedRun.Exec` still builds `Main` in Lean (`carries_F` and the
/// generic transfer types still hold), and is refused by `ingest-lean`
/// component checking on definitional equality of `Ready` and `Exec`.
#[test]
fn rehashed_linked_run_with_altered_ready_or_exec_fails_component_check() {
    if lake().is_none() {
        return;
    }
    let dir = linked("layer.hl", "linked-rehashed-run");
    let (code, text) = verify(&dir, "app", true);
    assert_eq!(code, 0, "{text}");
    let m = manifest(&dir);
    let manifest_path = dir.join("pkg/MANIFEST.json");
    let artifact_path = dir.join("pkg/Artifact.lean");
    let orig_artifact = fs::read_to_string(&artifact_path).unwrap();

    let stronger_ready = orig_artifact
        .replace(
            "  Ready e v := Placed regs v e.reg",
            "  Ready e v := Placed regs v e.reg ∧ e.reg 0 = 0",
        )
        .replace(
            "obtain ⟨y, after, hrun, hmeets⟩ := hcarries e v m placed",
            "obtain ⟨y, after, hrun, hmeets⟩ := hcarries e v m placed.1",
        )
        .replace(
            "have hrw := storesOnly_meetsRW honly sp e v m placed",
            "have hrw := storesOnly_meetsRW honly sp e v m placed.1",
        );
    assert_ne!(orig_artifact, stronger_ready);

    let altered_exec = orig_artifact
        .replace(
            "  Exec e R Wset m post := MeetsRW R Wset quiet sp post t e 0 (fun _ => 8) m",
            "  Exec e R Wset m post := True → MeetsRW R Wset quiet sp post t e 0 (fun _ => 8) m",
        )
        .replace("  mono h got := got.mono h", "  mono h got _ := (got trivial).mono h")
        .replace(
            "  frame hsub got := got.frame hsub",
            "  frame hsub got _ := (got trivial).frame hsub",
        )
        .replace(
            "  congr same got := got.congr same",
            "  congr same got _ := (got trivial).congr same",
        )
        .replace(
            "      (meets_and_meetsRW hmeets hrw).mono (fun _ _ h => h.1)⟩",
            "      fun _ => (meets_and_meetsRW hmeets hrw).mono (fun _ _ h => h.1)⟩",
        );
    assert_ne!(orig_artifact, altered_exec);

    for (label, field_projection, altered) in [
        ("stronger-ready", ".Ready", stronger_ready),
        ("altered-exec", ".Exec", altered_exec),
    ] {
        fs::write(&artifact_path, &altered).unwrap();
        let digest: String = openssl::sha::sha256(altered.as_bytes())
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        let mut rehashed = m.clone();
        rehashed["files"]["Artifact.lean"] = json!(digest);
        fs::write(&manifest_path, serde_json::to_string(&rehashed).unwrap()).unwrap();
        let (code, text) = audit(&dir, "app", label);
        assert_ne!(code, 0, "{label}: {text}");
        assert!(
            text.contains("Build completed successfully")
                && text.contains(field_projection)
                && text.contains("could not confirm component coverage against the imported transfer"),
            "{label}: {text}"
        );
    }
    fs::remove_dir_all(dir).unwrap();
}

/// Mutating either a SIMD right-shift immediate (`>> 4` -> `>> 3`) or a
/// vector `.rodata` constant in `simd_subband_gate.hl` is refused by Lean
/// during fresh `--check-lean` proof replay.
#[test]
fn mutated_simd_instructions_and_rodata_are_refused_by_lean() {
    if lake().is_none() {
        return;
    }
    let dir = linked("simd_subband_gate.hl", "linked-simd-mutations");
    let (code, text) = verify(&dir, "app", false);
    assert_eq!(code, 0, "{text}");
    let denoise = row(&manifest(&dir), "denoise_echo_quad").clone();

    let mut shift_bytes = fs::read(dir.join("app")).unwrap();
    let (shift_from, shift_to): (&[u8], &[u8]) = if cfg!(target_arch = "aarch64") {
        // ushr v0.2d, v0.2d, #4 -> ushr v0.2d, v0.2d, #3
        (&[0x00, 0x04, 0x7c, 0x6f], &[0x00, 0x04, 0x7d, 0x6f])
    } else {
        // vpsrlq $4, %ymm0, %ymm0 -> vpsrlq $3, %ymm0, %ymm0
        (&[0xc5, 0xfd, 0x73, 0xd0, 0x04], &[0xc5, 0xfd, 0x73, 0xd0, 0x03])
    };
    patched(&mut shift_bytes, &denoise, shift_from, shift_to);
    fs::write(dir.join("bad-shift"), shift_bytes).unwrap();
    let (code, text) = verify(&dir, "bad-shift", true);
    assert_ne!(code, 0, "{text}");
    assert!(text.contains("artifact proof refused"), "{text}");

    let mut ro_bytes = fs::read(dir.join("app")).unwrap();
    let ro_off = denoise["rodata"][0]["offset"].as_u64().unwrap() as usize;
    ro_bytes[ro_off] ^= 1;
    fs::write(dir.join("bad-rodata"), ro_bytes).unwrap();
    let (code, text) = verify(&dir, "bad-rodata", true);
    assert_ne!(code, 0, "{text}");
    assert!(text.contains("artifact proof refused"), "{text}");
    fs::remove_dir_all(dir).unwrap();
}

/// Two-stage accelerated quantized pipeline and mapped dispatch preserve
/// their linked contracts across fallback and untrusted Stage-1 device
/// execution (`accelerated_classifier.hl`).
#[test]
fn accelerated_quantized_pipeline_and_mapped_dispatch_preserve_linked_contracts() {
    if lake().is_none() {
        return;
    }
    let dir = linked("accelerated_classifier.hl", "linked-accel-classifier");
    let (code, text) = verify(&dir, "app", true);
    assert_eq!(code, 0, "{text}");
    let m = manifest(&dir);
    assert_eq!(row(&m, "stage1_embed_fallback")["status"], "linked");
    assert_eq!(row(&m, "stage2_head")["status"], "linked");
    assert_eq!(
        m["artifact"]["mapped_weights"][0]["dispatches"][0]["theorem"],
        "linked_mapped_dispatch_17_9_18"
    );
    assert_eq!(
        m["artifact"]["buffer_pipelines"][0]["accelerated_stage1"]["theorem"],
        "linked_pipeline_accel_1"
    );
    let (code, text) = audit(&dir, "app", "graph");
    assert_eq!(code, 0, "{text}");
    assert!(text.contains(" 0 flagged"), "{text}");
    fs::remove_dir_all(dir).unwrap();
}

/// Bounded intra-image private helper calls (`rounded_layer.hl`: `apply` ->
/// `approximate`) preserve linked quantized contracts and refuse helper-window
/// byte tampering.
#[test]
fn intra_image_helper_calls_preserve_linked_quantized_contracts() {
    if lake().is_none() {
        return;
    }
    let dir = linked("rounded_layer.hl", "linked-rounded-layer");
    let (code, text) = verify(&dir, "app", true);
    assert_eq!(code, 0, "{text}");
    let m = manifest(&dir);
    let apply = row(&m, "apply").clone();
    assert_eq!(apply["status"], "linked");
    let helpers = apply["helpers"].as_array().unwrap();
    assert_eq!(helpers.len(), 1, "{apply}");
    assert_eq!(helpers[0]["symbol"], "approximate");
    let (code, text) = audit(&dir, "app", "graph");
    assert_eq!(code, 0, "{text}");
    assert!(text.contains(" 0 flagged"), "{text}");

    // Matching file digest (`app` untouched), mismatched helper `(address, offset)`
    // pair is refused by segment/symbol window resolution during ingestion.
    let manifest_path = dir.join("pkg/MANIFEST.json");
    let original_manifest = fs::read_to_string(&manifest_path).unwrap();
    let apply_idx = m["artifact"]["buffers"]
        .as_array()
        .unwrap()
        .iter()
        .position(|r| r["symbol"] == "apply")
        .unwrap();
    let hoff = helpers[0]["offset"].as_u64().unwrap() as usize;
    let mut forged_helper = m.clone();
    forged_helper["artifact"]["buffers"][apply_idx]["helpers"][0]["offset"] = json!(hoff + 4);
    fs::write(
        &manifest_path,
        serde_json::to_string(&forged_helper).unwrap(),
    )
    .unwrap();
    let (code, text) = audit(&dir, "app", "forged-helper-offset");
    assert_ne!(code, 0, "{text}");
    assert!(
        text.contains("helper mapping does not match manifest"),
        "{text}"
    );
    fs::write(&manifest_path, original_manifest).unwrap();

    let mut helper_bytes = fs::read(dir.join("app")).unwrap();
    helper_bytes[hoff] ^= 1;
    fs::write(dir.join("bad-helper"), helper_bytes).unwrap();
    let (code, text) = audit(&dir, "bad-helper", "bad-helper-graph");
    assert_ne!(code, 0, "{text}");
    fs::remove_dir_all(dir).unwrap();
}
