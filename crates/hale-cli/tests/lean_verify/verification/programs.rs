//! A closed command over constructor values, followed through linked
//! `main` and every function it calls. The proof has to accept what the
//! compiler emits for unrelated programs and refuse a file that prints
//! the same line for another reason.
#![cfg(any(
    all(target_os = "linux", target_arch = "x86_64"),
    all(target_os = "macos", target_arch = "aarch64")
))]
use super::*;

fn build(dir: &Path, source: &str, app: &str) {
    let mut args = vec!["build", source, "-o", app];
    args.extend(tuning(true));
    let (code, out, err) = run(&args, dir);
    assert_eq!(code, 0, "{out} {err}");
}

/// Emit the package for `main.hl` against a linked file. `check` also
/// has Lean check it.
pub(super) fn verify(dir: &Path, app: &str, check: bool) -> (i32, String) {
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

pub(super) fn execute(dir: &Path, app: &str) -> (Option<i32>, String) {
    let out = std::process::Command::new(dir.join(app)).output().unwrap();
    (
        out.status.code(),
        String::from_utf8_lossy(&out.stdout).into_owned(),
    )
}

#[test]
fn a_linked_expression_compiler_prints_the_interpreters_word() {
    if lake().is_none() {
        return;
    }
    let dir = fixture("expression.hl", "program-expression");
    build(&dir, "main.hl", "app");
    assert_eq!(execute(&dir, "app"), (Some(0), "17\n".into()));
    let (code, text) = verify(&dir, "app", true);
    assert_eq!(code, 0, "{text}");

    let m = manifest(&dir);
    let a = &m["artifact"];
    assert_eq!(a["profile"], "hale-command-v1");
    let c = &a["command"];
    assert_eq!(c["theorem"], "command_checked");
    assert_eq!(c["prints"], "command_prints");
    assert_eq!(c["calls"], "command_calls");
    assert_eq!(c["reference_outcome"], "c_0_outcome");
    assert_eq!(c["assertions"], 1);
    // The claim is over every tree. One command is not a proof of it at
    // the linked entry, so it stays with its model theorem.
    assert_eq!(a["coverage"]["model_only_ordinals"], serde_json::json!([0]));
    assert_eq!(a["bindings"], serde_json::json!([]));
    let linked = c["routines"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|r| r["function"].as_str())
        .collect::<std::collections::BTreeSet<_>>();
    assert_eq!(linked, ["execute", "interpret", "lower"].into());

    let (code, out, err) = run(
        &[
            "ingest-lean",
            "--fold-imports",
            "--package",
            "pkg",
            "--artifact",
            "app",
            "-o",
            "graph",
        ],
        &dir,
    );
    assert_eq!(code, 0, "{out} {err}");
    assert!(format!("{out}{err}").contains(" 0 flagged"), "{out} {err}");

    // Flags and vector lanes on instruction sequences of both targets.
    check_examples(&dir, "routines");

    // Another conversion in the format, in every copy of the literal.
    let mut bytes = fs::read(dir.join("app")).unwrap();
    let at = (0..bytes.len() - 6)
        .filter(|i| &bytes[*i..*i + 6] == b"%lld\n\0")
        .collect::<Vec<_>>();
    assert!(!at.is_empty());
    for i in at {
        bytes[i + 3] = b'u';
    }
    fs::write(dir.join("format"), bytes).unwrap();
    let (code, text) = verify(&dir, "format", true);
    assert_ne!(code, 0, "{text}");
    assert!(text.contains("Artifact.lean"), "{text}");

    // A file with nothing to read is an error, never an empty success.
    fs::write(dir.join("empty"), b"").unwrap();
    let (code, text) = verify(&dir, "empty", false);
    assert_ne!(code, 0, "{text}");
    let other = if cfg!(target_os = "linux") {
        "aarch64-apple-darwin"
    } else {
        "x86_64-unknown-linux-gnu"
    };
    let (code, out, err) = run(
        &[
            "verify",
            "main.hl",
            "--target",
            other,
            "--lean",
            "pkg",
            "--lean-derive",
            "--lean-artifact",
            "app",
        ],
        &dir,
    );
    assert_ne!(code, 0, "{out} {err}");
    assert!(
        format!("{out}{err}").contains("does not match the effective target"),
        "{out} {err}"
    );
}

/// Link `source` without its claims, so an edit that breaks one still
/// builds, and hold the result to the unedited program in `main.hl`.
pub(super) fn foreign(dir: &Path, name: &str, source: &str) -> (i32, String) {
    let start = source.find("\ngroup ").unwrap();
    let end = source.find("fn main()").unwrap();
    let file = format!("{name}.hl");
    fs::write(
        dir.join(&file),
        format!("{}{}", &source[..start], &source[end..]),
    )
    .unwrap();
    build(dir, &file, name);
    verify(dir, name, true)
}

pub(super) fn edit(source: &str, pairs: &[(&str, &str)]) -> String {
    pairs.iter().fold(source.to_owned(), |s, (from, to)| {
        assert_eq!(s.matches(from).count(), 1, "{from}");
        s.replace(from, to)
    })
}

#[test]
fn a_linked_program_is_held_to_the_calls_and_data_of_its_source() {
    if lake().is_none() {
        return;
    }
    let dir = fixture("freight.hl", "program-calls");
    let source = fs::read_to_string(dir.join("main.hl")).unwrap();
    let (code, text) = foreign(&dir, "same", &source);
    assert_eq!(code, 0, "{text}");
    assert_eq!(manifest(&dir)["artifact"]["command"]["assertions"], 2);
    assert_eq!(execute(&dir, "same"), (Some(0), "-464\n".into()));

    // Each of these prints the right line and exits with success.
    let wrong_passes = edit(
        &source,
        &[
            (
                "Leg::Refund(n, rest) -> Route { leg: Leg::Refund(n, priced(rest)) }",
                "Leg::Refund(n, rest) -> Route { leg: Leg::Refund(n + 1, priced(rest)) }",
            ),
            (
                "Leg::Refund(n, rest) -> total(rest) - n,",
                "Leg::Refund(n, rest) -> total(rest) - n + 1,",
            ),
        ],
    );
    let other_data = edit(
        &source,
        &[(
            "Route { leg: Leg::Note(Route { leg: Leg::Haul(3, 12, short) }) }",
            "Route { leg: Leg::Haul(3, 12, short) }",
        )],
    );
    let skipped = edit(
        &source,
        &[(
            "    std::test::assert(invoice(route) == quoted(route), \"the route\");\n",
            "",
        )],
    );
    for (name, source) in [
        ("passes", wrong_passes),
        ("data", other_data),
        ("skipped", skipped),
    ] {
        let (code, text) = foreign(&dir, name, &source);
        assert_eq!(execute(&dir, name), (Some(0), "-464\n".into()), "{name}");
        assert_ne!(code, 0, "{name}: {text}");
        assert!(text.contains("Artifact.lean"), "{name}: {text}");
    }
}

#[test]
fn a_linked_program_is_held_to_one_line_and_a_successful_exit() {
    if lake().is_none() {
        return;
    }
    let dir = fixture("freight.hl", "program-output");
    let source = fs::read_to_string(dir.join("main.hl")).unwrap();
    let print = "    println(invoice(route));\n";
    let extra = format!("{print}    println(0);\n");
    let fails = format!("{print}    std::test::assert(invoice(route) == 0, \"late\");\n");
    for (name, to, status, output) in [
        ("operand", "    println(invoice(short));\n", 0, "-1200\n"),
        ("extra", extra.as_str(), 0, "-464\n0\n"),
        ("status", fails.as_str(), 1, "-464\n"),
    ] {
        let (code, text) = foreign(&dir, name, &edit(&source, &[(print, to)]));
        let (exit, out) = execute(&dir, name);
        assert_eq!(exit, Some(status), "{name}");
        assert!(out.starts_with(output), "{name}: {out}");
        assert_ne!(code, 0, "{name}: {text}");
        assert!(text.contains("Artifact.lean"), "{name}: {text}");
    }
}

/// A routine that takes a remainder by a constant. On ARM64 LLVM writes
/// it with SMULH, which the command's interpreter executes as its own
/// high product; on x86-64 with a one-operand IMUL. freight.hl with each
/// sum taken modulo 65521, and a first haul long enough that the
/// remainder is not the sum, prints 53610 and is held to it. With the
/// modulus multiplied back changed in `total`, the file is refused.
#[test]
fn a_routine_that_takes_a_remainder_is_held_to_its_line() {
    if lake().is_none() {
        return;
    }
    let dir = fixture("freight.hl", "program-remainder");
    let source = edit(
        &fs::read_to_string(dir.join("main.hl")).unwrap(),
        &[
            (
                "Leg::Haul(km, load, rest) -> km * load + total(rest),",
                "Leg::Haul(km, load, rest) -> (km * load + total(rest)) % 65521,",
            ),
            (
                "Leg::Haul(km, load, rest) -> km * surcharge(load) + quoted(rest),",
                "Leg::Haul(km, load, rest) -> (km * surcharge(load) + quoted(rest)) % 65521,",
            ),
            ("leg: Leg::Haul(\n            7,", "leg: Leg::Haul(\n            70000,"),
        ],
    );
    fs::write(dir.join("main.hl"), &source).unwrap();
    build(&dir, "main.hl", "app");
    assert_eq!(execute(&dir, "app"), (Some(0), "53610\n".into()));
    let (code, text) = verify(&dir, "app", true);
    assert_eq!(code, 0, "{text}");
    let m = manifest(&dir);
    let c = &m["artifact"]["command"];
    assert_eq!(c["theorem"], "command_checked");
    if !cfg!(target_arch = "aarch64") {
        return;
    }
    // SMULH is in `total`, and MOV W10,#65521 there becomes #65520.
    let total = c["routines"].as_array().unwrap().iter().find(|r| r["symbol"] == "total").unwrap();
    let (start, size) = (total["offset"].as_u64().unwrap() as usize, total["size"].as_u64().unwrap() as usize);
    let mut bytes = fs::read(dir.join("app")).unwrap();
    let window = &bytes[start..start + size];
    assert!(
        window.chunks(4).any(|w| u32::from_le_bytes(w.try_into().unwrap()) & 0xffe0fc00 == 0x9b407c00),
        "no SMULH in total"
    );
    let from = [0x2a, 0xfe, 0x9f, 0x52];
    let at: Vec<usize> = window.windows(4).enumerate().filter(|(_, w)| *w == from).map(|(i, _)| i).collect();
    assert_eq!(at.len(), 1, "{at:?}");
    bytes[start + at[0]] = 0x0a;
    fs::write(dir.join("app_modulus"), bytes).unwrap();
    let mut args = vec!["verify", "main.hl", "--lean", "pkg_m", "--lean-derive", "--lean-artifact"];
    args.extend(["app_modulus", "--check-lean", "pkg_m"]);
    let (code, out, err) = run(&args, &dir);
    assert_ne!(code, 0, "{out} {err}");
}

/// A command whose own assertion fails prints nothing, so there is no
/// line to certify. Alone that is an error. Beside a claim the linked
/// file does bind, the binding stays and the command is listed open.
#[test]
fn a_command_that_fails_its_assertion_is_not_certified() {
    let dir = fixture("freight.hl", "program-open");
    let path = dir.join("main.hl");
    let source = edit(
        &fs::read_to_string(&path).unwrap(),
        &[("== 0 - 1200", "== 1200")],
    );
    fs::write(&path, &source).unwrap();
    build(&dir, "main.hl", "app");
    let (code, text) = verify(&dir, "app", false);
    assert_ne!(code, 0, "{text}");
    assert!(text.contains("a source assertion fails"), "{text}");

    let both = edit(
        &source,
        &[
            (
                "fn surcharge(load: Int) -> Int {",
                "fn twice(x: Int) -> Int { return x + x; }
fn double(x: Int) -> Int { return x * 2; }
fn surcharge(load: Int) -> Int {",
            ),
            ("{ load * 2 }", "{ twice(load) }"),
            (
                "group invoices = { invoice };",
                "group doubles = { twice };\ngroup invoices = { invoice };",
            ),
            (
                "    as_quoted:",
                "    doubled: require refines(all doubles, double);\n    as_quoted:",
            ),
        ],
    );
    fs::write(&path, both).unwrap();
    build(&dir, "main.hl", "both");
    let (code, text) = verify(&dir, "both", false);
    assert_eq!(code, 0, "{text}");
    let a = manifest(&dir)["artifact"].clone();
    assert_eq!(a["bindings"].as_array().unwrap().len(), 1, "{a}");
    assert!(a.get("command").is_none(), "{a}");
    assert!(
        a["coverage"]["open_command"]
            .as_str()
            .unwrap()
            .contains("a source assertion fails"),
        "{a}"
    );
}

/// A source claim can need the structural search that `--lean-derive`
/// turns on. Selecting a command replays claims under the same setting,
/// and one that has no command leaves the others as they were.
#[test]
fn a_claim_that_needs_the_search_leaves_the_other_evidence_in_place() {
    if lake().is_none() {
        return;
    }
    let dir = fixture("freight.hl", "program-search");
    let path = dir.join("main.hl");
    let packets =
        fs::read_to_string(repo().join("tests/lean/verification/packet_prefix.hl")).unwrap();
    let group = packets.find("group copies").unwrap();
    let main = packets.find("fn main()").unwrap();
    let definitions = &packets[..group];
    let claims = &packets[group..main];
    let source = edit(
        &fs::read_to_string(&path).unwrap(),
        &[
            (
                "fn surcharge(load: Int) -> Int {",
                "fn twice(x: Int) -> Int { return x + x; }
fn double(x: Int) -> Int { return x * 2; }
fn surcharge(load: Int) -> Int {",
            ),
            ("{ load * 2 }", "{ twice(load) }"),
            (
                "group invoices = { invoice };",
                &format!(
                    "{definitions}{claims}group doubles = {{ twice }};\ngroup invoices = {{ invoice }};"
                ),
            ),
            (
                "    as_quoted:",
                "    doubled: require refines(all doubles, double);\n    as_quoted:",
            ),
        ],
    );
    fs::write(&path, source).unwrap();
    // Without the search, the second packet claim has no proof.
    let (code, out, err) = run(&["verify", "main.hl", "--lean", "pkg"], &dir);
    assert_ne!(code, 0, "{out} {err}");
    assert_eq!(manifest(&dir)["term_proofs"], serde_json::json!([0, 2, 3]));

    let mut args = vec!["build", "main.hl", "--lean-derive", "-o", "app"];
    args.extend(tuning(true));
    let (code, out, err) = run(&args, &dir);
    assert_eq!(code, 0, "{out} {err}");
    let (code, text) = verify(&dir, "app", true);
    assert_eq!(code, 0, "{text}");
    let m = manifest(&dir);
    assert_eq!(m["term_proofs"], serde_json::json!([0, 1, 2, 3]));
    let a = &m["artifact"];
    let bound = a["bindings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|b| b["ordinal"].as_u64().unwrap())
        .collect::<Vec<_>>();
    assert_eq!(bound, [2], "{a}");
    assert_eq!(a["command"]["ordinal"], 3, "{a}");
    assert_eq!(
        a["coverage"]["model_only_ordinals"],
        serde_json::json!([0, 1, 3])
    );
}

/// The claim is about lists and the command prints a word, so `main`
/// calls a digest that no claim names. Its linked code is followed and
/// held to the source like the rest.
#[test]
fn a_command_may_observe_a_list_with_a_function_no_claim_names() {
    if lake().is_none() {
        return;
    }
    let dir = fixture("stop_sheet.hl", "program-observer");
    let source = fs::read_to_string(dir.join("main.hl")).unwrap();
    build(&dir, "main.hl", "app");
    assert_eq!(execute(&dir, "app"), (Some(0), "162435\n".into()));
    let (code, text) = verify(&dir, "app", true);
    assert_eq!(code, 0, "{text}");
    let m = manifest(&dir);
    let c = &m["artifact"]["command"];
    assert_eq!(c["reference_outcome"], "c_0_outcome", "{c}");
    let linked = c["routines"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|r| r["function"].as_str())
        .collect::<std::collections::BTreeSet<_>>();
    assert_eq!(linked, ["onePass", "summary"].into(), "{c}");
    let (code, out, err) = run(
        &[
            "ingest-lean",
            "--fold-imports",
            "--package",
            "pkg",
            "--artifact",
            "app",
            "-o",
            "graph",
        ],
        &dir,
    );
    assert_eq!(code, 0, "{out} {err}");
    assert!(format!("{out}{err}").contains(" 0 flagged"), "{out} {err}");

    // Each of these prints the right line and exits with success. In
    // the first the list is wrong and the digest puts it right. In the
    // second the digest is another function that agrees on the result.
    let corrected = edit(
        &source,
        &[
            (
                "Stop::Halt(at + by, onePass(rest, by))",
                "Stop::Halt(at + by + 1, onePass(rest, by))",
            ),
            ("seen * 100 + at)", "seen * 100 + at - 1)"),
        ],
    );
    let other_steps = edit(
        &source,
        &[
            ("Stop::End -> seen,", "Stop::End -> seen - 1000000,"),
            ("summary(onePass(day, 4), 0)", "summary(onePass(day, 4), 1)"),
        ],
    );
    for (name, source) in [("corrected", corrected), ("steps", other_steps)] {
        let (code, text) = foreign(&dir, name, &source);
        assert_eq!(execute(&dir, name), (Some(0), "162435\n".into()), "{name}");
        assert_ne!(code, 0, "{name}: {text}");
        assert!(text.contains("Artifact.lean"), "{name}: {text}");
    }
}
