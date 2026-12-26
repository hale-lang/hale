//! Structural induction, including an accumulator unrelated to code generation.
#[path = "structural/modular.rs"]
mod modular;
#[path = "structural/choice.rs"]
mod choice;
#[path = "structural/composed.rs"]
mod composed;
#[path = "structural/dynamic.rs"]
mod dynamic;
#[path = "structural/measure.rs"]
mod measure;
#[path = "structural/scalar.rs"]
mod scalar;
#[path = "structural/range.rs"]
mod range;
#[path = "structural/indexed.rs"]
mod indexed;
#[path = "structural/phase.rs"]
mod phase;
#[path = "structural/transport.rs"]
mod transport;
#[path = "structural/saturation.rs"]
mod saturation;
#[path = "structural/synthesis.rs"]
mod synthesis;
#[path = "structural/fold.rs"]
mod fold;
#[path = "structural/scan.rs"]
mod scan;
#[path = "structural/staged.rs"]
mod staged;
#[path = "structural/compression_m3.rs"]
mod compression_m3;
use super::{lake, repo, run, scratch};
use std::{fs, path::Path, process::Command};

#[path = "structural/command.rs"]
mod command;

// Each recursive source function also has an execution induction.
// Check the generalizations on the comparison lemmas specifically.
fn comparisons_generalizing(proof: &str, variables: &str) -> usize {
    let prefix = format!("  induction x0 generalizing {variables} ");
    proof
        .split("\ntheorem induction_")
        .skip(1)
        .filter(|lemma| {
            lemma
                .lines()
                .nth(1)
                .is_some_and(|line| line.starts_with(&prefix))
        })
        .count()
}

fn check(dir: &Path, source: &str) -> String {
    fs::write(dir.join("main.hl"), source).unwrap();
    let (code, out, err) = run(
        &["verify", "main.hl", "--lean", "pkg", "--lean-derive"],
        dir,
    );
    assert_eq!(code, 0, "{out} {err}");
    if lake().is_some() {
        let (code, out, err) = run(
            &["verify", "main.hl", "--lean-derive", "--check-lean", "pkg"],
            dir,
        );
        assert_eq!(code, 0, "{out} {err}");
    }
    fs::read_to_string(dir.join("pkg/Proofs.lean")).unwrap()
}

fn refuse(dir: &Path, source: &str, verdict: &str, remaining: &[u32]) -> String {
    fs::write(dir.join("main.hl"), source).unwrap();
    let (code, out, err) = run(&["verify", "main.hl", "--lean", "pkg"], dir);
    assert_ne!(code, 0, "{out} {err}");
    let manifest: serde_json::Value =
        serde_json::from_slice(&fs::read(dir.join("pkg/MANIFEST.json")).unwrap()).unwrap();
    assert_eq!(manifest["not_emitted"][0]["verdict"], verdict, "{manifest}");
    if remaining.is_empty() {
        assert!(manifest.get("term_proofs").is_none(), "{manifest}");
    } else {
        assert_eq!(
            manifest["term_proofs"],
            serde_json::json!(remaining),
            "{manifest}"
        );
    }
    format!("{out} {err}")
}

#[test]
fn continuation_and_stack_are_generalized_over_all_constructors() {
    let source = fs::read_to_string(repo().join("tests/lean/verification/expression.hl")).unwrap();
    let dir = scratch("structural-context");
    let proof = check(&dir, &source);
    assert_eq!(comparisons_generalizing(&proof, "x1 x2"), 1);
    assert!(proof.contains("@HaleIR.ReturnsLike"));
    assert!(proof.contains("theorem c_0_projection"));
    assert!(proof.contains("Projects.substitute"));
    assert!(proof.contains("↔ Runs source"));
    let manifest: serde_json::Value =
        serde_json::from_slice(&fs::read(dir.join("pkg/MANIFEST.json")).unwrap()).unwrap();
    let row = &manifest["structural_projections"][0];
    assert_eq!(row["theorem"], "c_0_projection");
    let functions = row["functions"].as_array().unwrap();
    assert_eq!(functions.len(), 6);
    let transfers = row["word_transfers"].as_array().unwrap();
    assert_eq!(transfers.len(), 1);
    let t = &transfers[0];
    for (key, name) in [("request", "compiled"), ("reference", "interpret")] {
        let function = functions.iter().find(|f| f["index"] == t[key]).unwrap();
        assert_eq!(function["name"], name);
    }
    assert_eq!(t["conditional"], true);
    assert_eq!(
        t["requires"],
        serde_json::json!(["member_execution", "prints_word"])
    );
    let theorem = t["theorem"].as_str().unwrap();
    assert!(proof.contains(&format!("theorem {theorem} ")));
    assert!(proof.contains("member.transfer"));
    if let Some(lake) = lake() {
        // Keep the source execution and return equality. Transporting
        // the command to a different observation must fail independently.
        let goal = format!(
            "HaleIR.PrintsWord stdout status pre run (fun h => f{} ",
            t["reference"]
        );
        for bad in [
            proof.replace(&goal, &goal.replace("stdout", "(fun _ => \"\")")),
            proof.replace(&goal, &goal.replace("status", "(fun _ => none)")),
            proof.replace(&goal, &goal.replace("status", "(fun _ => some 1)")),
            proof.replace("(word h))\n    (printed", "(word h + 1))\n    (printed"),
        ] {
            assert_ne!(bad, proof);
            fs::write(dir.join("Changed.lean"), bad).unwrap();
            let done = Command::new(&lake)
                .args(["env", "lean", "../Changed.lean"])
                .current_dir(dir.join("pkg"))
                .output()
                .unwrap();
            let log = String::from_utf8_lossy(&done.stdout);
            assert!(
                !done.status.success() && log.contains("error: Type mismatch"),
                "{log}"
            );
        }
        // Change only the ordered program. Equality of the unchanged
        // equations still holds, but the projection must now fail.
        let bad = proof.replacen(
            "(.sub (.lit v0) (.lit v1))",
            "(.add (.lit v0) (.lit v1))",
            1,
        );
        assert_ne!(bad, proof);
        fs::write(dir.join("Changed.lean"), bad).unwrap();
        let check = Command::new(&lake)
            .args(["env", "lean", "../Changed.lean"])
            .current_dir(dir.join("pkg"))
            .output()
            .unwrap();
        let log = String::from_utf8_lossy(&check.stdout);
        assert!(
            !check.status.success() && log.contains("Runs source"),
            "{log}"
        );
        // Alter only the machine's subtraction in the emitted equations.
        // Direct rechecking must fail even without the package digest.
        let (prefix, rest) = proof.rsplit_once(" - ").unwrap();
        fs::write(dir.join("Changed.lean"), format!("{prefix} + {rest}")).unwrap();
        let done = Command::new(lake)
            .args(["env", "lean", "../Changed.lean"])
            .current_dir(dir.join("pkg"))
            .output()
            .unwrap();
        let log = String::from_utf8_lossy(&done.stdout);
        assert!(
            !done.status.success() && log.contains("unsolved goals"),
            "{log}"
        );
    }
    for (a, b) in [
        ("peek(pop(s)) - peek(s)", "peek(s) - peek(pop(s))"),
        ("CodeNode::Sub(k) })),", "CodeNode::Add(k) })),"),
        ("CodeNode::Push(n, k) }", "CodeNode::Push(n + 1, k) }"),
    ] {
        let bad = source.replace(a, b);
        assert_ne!(bad, source);
        let log = refuse(&dir, &bad, "violated", &[]);
        assert!(log.contains("Num(") && log.contains("returns"), "{log}");
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn ordinary_tree_folds_share_a_reference_but_need_individual_proofs() {
    let dir = scratch("structural-folds");
    let source = include_str!("../fixtures/folds/main.hl");
    let proof = check(&dir, source);
    assert_eq!(proof.matches("theorem induction_").count(), 3);
    assert!(proof.contains("theorem c_0_projection"));
    assert!(proof.contains("theorem c_1_projection"));
    assert_eq!(proof.matches("Projects.substitute (run_").count(), 3);
    assert_eq!(proof.matches("theorem c_0_print_").count(), 2);
    assert_eq!(proof.matches("theorem c_1_print_").count(), 1);
    assert!(proof.contains("BitVec.add_assoc"));
    for (old, new, verdict) in [
        ("n + carry", "n - carry", "violated"),
        ("accumulate(t, 0)", "accumulate(t, 1)", "violated"),
        (
            "return accumulate(t, 0);",
            "println(0); return accumulate(t, 0);",
            "uncertified",
        ),
        (
            "return accumulate(t, 0);",
            "return collected(t);",
            "uncertified",
        ),
    ] {
        let changed = source.replace(old, new);
        assert_ne!(changed, source);
        refuse(&dir, &changed, verdict, &[1]);
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn whole_sequences_preserve_every_payload_and_tail() {
    let source = fs::read_to_string(repo().join("tests/lean/verification/headers.hl")).unwrap();
    let dir = scratch("sequence-results");
    let proof = check(&dir, &source);
    let manifest: serde_json::Value =
        serde_json::from_slice(&fs::read(dir.join("pkg/MANIFEST.json")).unwrap()).unwrap();
    assert!(manifest["structural_projections"]
        .as_array()
        .unwrap()
        .iter()
        .all(|row| row.get("word_transfers").is_none()));
    assert_eq!(proof.matches(": HaleIR.SameResult ").count(), 3);
    assert!(proof.contains("HaleIR.Bits.checked"));
    if let Some(lake) = lake() {
        // Keep all route certificates, change just the writer's last byte.
        let bad = proof.replacen(">>> (24 : Nat)", ">>> (23 : Nat)", 1);
        assert_ne!(bad, proof);
        fs::write(dir.join("Changed.lean"), bad).unwrap();
        let done = Command::new(lake)
            .args(["env", "lean", "../Changed.lean"])
            .current_dir(dir.join("pkg"))
            .output()
            .unwrap();
        let log = String::from_utf8_lossy(&done.stdout);
        assert!(
            !done.status.success() && log.contains("unsolved goals"),
            "{log}"
        );
    }
    for (from, to, verdict, kept) in [
        ("packed(x) >> 24", "packed(x) >> 25", "violated", vec![1]),
        (
            "x & 65535, lengths(rest)",
            "x & 65534, lengths(rest)",
            "violated",
            vec![0, 2],
        ),
        (
            "extract(rest)",
            "Lengths { list: LengthList::End }",
            "violated",
            vec![0, 2],
        ),
        ("~b", "~a", "violated", vec![0, 1]),
        (
            "(b & 255) << 8",
            "(b & 255) << a",
            "uncertified",
            vec![0, 2],
        ),
    ] {
        let changed = source.replace(from, to);
        assert_ne!(changed, source);
        refuse(&dir, &changed, verdict, &kept);
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn unrelated_tagged_streams_preserve_the_error_and_distinct_payloads() {
    let dir = scratch("tagged-streams");
    let source = fs::read_to_string(repo().join("tests/lean/verification/events.hl")).unwrap();
    let source = source.as_str();
    let proof = check(&dir, source);
    assert!(proof.contains("HaleIR.SameResult"));
    assert!(proof.contains("(x0 x1 : BitVec 64)"));
    for (from, to) in [
        ("joined(a, b) & 7", "joined(a, a) & 7"),
        ("mapped(rest)", "Events { node: Event::Done }"),
        (
            "Event::Interrupted(code) },\n        Event::Done",
            "Event::Done },\n        Event::Done",
        ),
    ] {
        let changed = source.replace(from, to);
        assert_ne!(changed, source);
        refuse(&dir, &changed, "violated", &[]);
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn finite_word_laws_rewrite_whole_recursive_payloads() {
    let dir = scratch("fixed-prefixes");
    let src = fs::read_to_string(repo().join("tests/lean/verification/fixed_stream.hl")).unwrap();
    let proof = check(&dir, &src);
    assert_eq!(proof.matches("theorem induction_").count(), 3);
    assert!(proof.contains("@HaleIR.Bits.masked"));
    assert!(proof.contains("theorem c_1_projection"));
    for (from, to, verdict) in [
        ("b + 256", "b + 257", "violated"),
        ("b < 144", "b <= 144", "uncertified"),
        ("(256, 7,", "(256, 8,", "violated"),
    ] {
        let bad = src.replace(from, to);
        assert_ne!(src, bad);
        refuse(&dir, &bad, verdict, &[0]);
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn grouped_induction_covers_all_early_endings_and_the_remaining_input() {
    let dir = scratch("triples");
    let src = fs::read_to_string(repo().join("tests/lean/verification/triples.hl")).unwrap();
    let proof = check(&dir, &src);
    assert_eq!(proof.matches("theorem prefix_").count(), 8);
    assert!(proof.contains("namespace Cut_"));
    assert!(proof.contains("theorem c_1_projection"));
    assert!(proof.contains("termination_by structural x0"));
    if let Some(lake) = lake() {
        // Retain the individual prefix lemmas but forget the two-item
        // ending. The kernel must not accept a partial case split.
        let arm = proof
            .lines()
            .filter(|l| l.contains("=> exact prefix_"))
            .nth(2)
            .unwrap();
        fs::write(dir.join("Partial.lean"), proof.replacen(arm, "", 1)).unwrap();
        let out = Command::new(&lake)
            .args(["env", "lean", "../Partial.lean"])
            .current_dir(dir.join("pkg"))
            .output()
            .unwrap();
        let log = String::from_utf8_lossy(&out.stdout);
        assert!(
            !out.status.success() && log.to_lowercase().contains("missing cases"),
            "{log}"
        );
        // Keep the packet proof, substitute the *new* readings in
        // place of the earlier log. This has exactly the right type.
        let site = proof
            .lines()
            .find(|l| l.contains("exact (congrArg (fun x2"))
            .unwrap();
        let wrong = site.replace(" x1 x2)", " x0 x2)");
        assert_ne!(site, wrong);
        fs::write(dir.join("Wrong.lean"), proof.replace(site, &wrong)).unwrap();
        let out = Command::new(lake)
            .args(["env", "lean", "../Wrong.lean"])
            .current_dir(dir.join("pkg"))
            .output()
            .unwrap();
        let log = String::from_utf8_lossy(&out.stdout);
        assert!(
            !out.status.success() && log.to_lowercase().contains("mismatch"),
            "{log}"
        );
    }
    for (old, new, status) in [
        ("push(x >> 10", "push(x >> 9", "violated"),
        ("p | 31744", "p | 30720", "violated"),
        ("p | 32736", "p | 31744", "violated"),
        ("send(rest, 0, 0)", "send(rest, 1, 0)", "uncertified"),
        ("% 3", "% 2", "violated"),
    ] {
        let bad = src.replace(old, new);
        assert_ne!(src, bad);
        refuse(&dir, &bad, status, &[]);
    }
    let swapped = src.replace("append(earlier, replay(xs))", "append(xs, replay(earlier))");
    refuse(&dir, &swapped, "violated", &[0]);
    // A later declaration can suggest a cut too. No theorem name
    // from another namespace is in scope at the point of use.
    let start = src.find("group logs =").unwrap();
    let end = src.find("// A second logger").unwrap();
    let claim = &src[start..end];
    let reordered = src
        .replace(claim, "")
        .replace("fn number(", &format!("{claim}fn number("));
    let forward = check(&dir, &reordered);
    assert!(forward.contains("namespace Cut_"));
    fs::remove_dir_all(dir).unwrap();
}

// Mutation tests must alter the actual imported definition. Assemble
// the five library files and the chosen entry's declarations in a
// single seed so each change is local to that test's scratch directory.
fn deflate_library() -> String {
    let dir = repo().join("tests/lean/verification/deflate");
    ["shared", "fixed", "envelope", "dynamic", "streams"]
        .map(|part| fs::read_to_string(dir.join(format!("{part}.hl"))).unwrap())
        .join("\n")
}

fn deflate_entry(name: &str) -> String {
    let raw =
        fs::read_to_string(repo().join(format!("tests/lean/verification/{name}.hl"))).unwrap();
    let (import, tail) = raw.split_once("};").unwrap();
    assert!(import.starts_with("import \"./deflate\""));
    tail.to_owned()
}

fn loses_comparison(dir: &Path, source: &str, rest: &[u32]) {
    missing_comparisons(dir, source, &[0], rest);
}

fn missing_comparisons(dir: &Path, source: &str, lost: &[u32], rest: &[u32]) {
    fs::write(dir.join("main.hl"), source).unwrap();
    let (code, out, err) = run(&["verify", "main.hl", "--lean", "pkg", "--lean-derive"], dir);
    assert_eq!(code, 1, "{out} {err}");
    let manifest: serde_json::Value =
        serde_json::from_slice(&fs::read(dir.join("pkg/MANIFEST.json")).unwrap()).unwrap();
    let missing = manifest["not_emitted"].as_array().unwrap();
    assert_eq!(missing.len(), lost.len(), "{manifest}");
    for (row, ordinal) in missing.iter().zip(lost) {
        assert_eq!(row["ordinal"], *ordinal);
        assert!(
            matches!(row["verdict"].as_str(), Some("violated" | "uncertified")),
            "{row}"
        );
    }
    if rest.is_empty() {
        assert!(manifest.get("term_proofs").is_none(), "{manifest}");
    } else {
        assert_eq!(manifest["term_proofs"], serde_json::json!(rest));
    }
}

#[test]
fn common_tests_keep_both_field_decisions_and_the_actual_remainder() {
    let dir = scratch("shared-header");
    let source = format!("{}\n{}", deflate_library(), deflate_entry("header"));
    // The extra modular comparison is a worklist retry. Plain
    // verification still sees the two original independent laws.
    fs::write(dir.join("main.hl"), &source).unwrap();
    let (status, out, err) = run(&["verify", "main.hl", "--lean", "plain"], &dir);
    assert_eq!(status, 1, "{out} {err}");
    let ordinary: serde_json::Value =
        serde_json::from_slice(&fs::read(dir.join("plain/MANIFEST.json")).unwrap()).unwrap();
    assert_eq!(ordinary["term_proofs"], serde_json::json!([0, 1]));
    assert_eq!(ordinary["not_emitted"][0]["ordinal"], 2);
    let proof = check(&dir, &source);
    assert!(proof.contains("(.shared "));
    assert!(proof.contains("route_guarded_"));
    assert!(proof.contains("(.aligned "));
    assert!(proof.contains("Residue.coefficient 31 256 8 "));
    assert!(proof.contains("theorem c_2_projection"));
    if let Some(lake) = lake() {
        let changed = proof.replacen(
            "Residue.coefficient 31 256 8 ",
            "Residue.coefficient 31 256 9 ",
            1,
        );
        let pkg = dir.join("pkg");
        fs::write(dir.join("Altered.lean"), changed).unwrap();
        let output = Command::new(lake)
            .args(["env", "lean", "../Altered.lean"])
            .current_dir(&pkg)
            .output()
            .unwrap();
        assert!(!output.status.success(), "a false residue replayed");
        assert!(String::from_utf8_lossy(&output.stdout).contains("256 % 31 = 9"));
    }
    // An identical change in both readers evades the original
    // comparison. The independent flag calculation must reject it.
    let corrupted = source.replacen("% 31 == 0", "% 29 == 0", 2);
    missing_comparisons(&dir, &corrupted, &[2], &[0, 1]);
    let wrong = source.replace("(cmf & 255) * 8 +", "(cmf & 255) * 9 +");
    missing_comparisons(&dir, &wrong, &[2], &[0, 1]);
    // A valid method nibble is eight. Dropping its low bit preserves
    // the header, while losing bit four changes some valid windows.
    let equivalent = source.replace("fields(t, 1, x & 255)", "fields(t, 1, x & 254)");
    assert_ne!(source, equivalent);
    check(&dir, &equivalent);
    assert!(proof.contains("theorem c_0_projection"));
    for (from, to) in [
        ("& 143) == 8", "& 127) == 8"),
        ("& 15) != 8", "& 15) != 9"),
        (">> 4) > 7", ">> 4) > 8"),
        ("% 31 == 0", "% 29 == 0"),
        (">> 5) & 1) == 1", ">> 6) & 1) == 1"),
        ("fields(t, 1, x & 255)", "fields(t, 1, x & 239)"),
    ] {
        let (start, end) = source.split_once("fn prefix(xs: Octets").unwrap();
        let changed = format!("{start}fn prefix(xs: Octets{}", end.replacen(from, to, 1));
        assert_ne!(changed, source);
        if from.starts_with('%') {
            missing_comparisons(&dir, &changed, &[0, 2], &[1]);
        } else {
            loses_comparison(&dir, &changed, &[1, 2]);
        }
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn common_tests_do_not_hide_a_different_tail_or_calendar_rule() {
    let dir = scratch("shared-tickets");
    let source = fs::read_to_string(repo().join("tests/lean/verification/tickets.hl")).unwrap();
    let proof = check(&dir, &source);
    assert!(proof.contains("(.shared "));
    for (from, to) in [
        ("day % 7", "day % 5"),
        ("id & 4", "id & 8"),
        ("Line::Next(id, selected(", "Line::Next(id + 1, selected("),
        ("id & 15) < 8", "id & 15) < 7"),
        ("eligible(xs, day + 1)", "eligible(xs, day + 2)"),
    ] {
        let changed = source.replacen(from, to, 1);
        assert_ne!(changed, source);
        loses_comparison(&dir, &changed, &[]);
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn modular_guards_require_bounded_machine_operands() {
    let dir = scratch("bounded-calendar");
    let source = fs::read_to_string(repo().join("tests/lean/verification/tickets.hl")).unwrap();
    let scaled = source
        .replace("head(selected(items, 7))", "head(selected(items, 3))")
        .replacen("day % 7", "((day & 127) * 15 + (id & 31)) % 7", 1)
        .replace("day % 7", "((day & 127) + (id & 31)) % 7");
    let proof = check(&dir, &scaled);
    assert!(proof.contains("Residue.coefficient 7 15 1 "));
    // 7e18+1 has the very same residue as 15 but day 3 and
    // ticket 4 wrap the multiplication and change the chosen arm.
    for bad in [
        scaled.replace("* 15 +", "* 7000000000000000001 +"),
        scaled.replace("(day & 127)", "day"),
        scaled.replace("* 15 +", "* 16 +"),
        scaled.replacen("id & 31", "id & 15", 1),
        scaled.replacen("== 0", "!= 0", 1),
    ] {
        assert_ne!(bad, scaled);
        loses_comparison(&dir, &bad, &[]);
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn distribute_conditional_results_before_unfolding_lookups() {
    let dir = scratch("structural-catalog");
    let source = fs::read_to_string(repo().join("tests/lean/verification/catalog_lookup.hl")).unwrap();
    let proof = check(&dir, &source);
    assert!(proof.contains("theorem c_0_projection"));
    let changed = source.replacen("authorized == 0", "authorized == 1", 1);
    assert_ne!(changed, source);
    refuse(&dir, &changed, "violated", &[]);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn declared_window_and_first_copy_have_independent_specifications() {
    let dir = scratch("structural-window");
    let framed = deflate_entry("zlib");
    let laws = framed.split_once("group correctWidth").unwrap().1;
    let source = format!("{}\ngroup correctWidth{laws}", deflate_library());
    let proof = check(&dir, &source);
    assert!(proof.contains("theorem c_0 "));
    assert!(proof.contains("theorem c_1_projection"));
    assert!(proof.contains("theorem c_2_projection"));
    let cases: &[(&str, &str, usize, &str, &[u32])] = &[
        (
            "((cmf >> 4) & 7)",
            "((cmf >> 4) & 6)",
            1,
            "violated",
            &[1, 2],
        ),
        (
            "split(t, window)",
            "split(t, 32768)",
            1,
            "violated",
            &[0, 2],
        ),
        // The two readers can make the *same* mistake. Compare each
        // with the independent one-step observation, unchanged below.
        ("if d > window", "if d >= window", 2, "violated", &[0, 1]),
        ("if d > window", "if d > 32768", 2, "uncertified", &[0, 1]),
        (
            "stream(oneCopy(d), n, h, window)",
            "stream(oneCopy(d), n, h, 32768)",
            1,
            "uncertified",
            &[0, 1],
        ),
    ];
    for &(from, to, count, verdict, remaining) in cases {
        let changed = source.replacen(from, to, count);
        assert_eq!(
            source.matches(from).count() - changed.matches(from).count(),
            count
        );
        refuse(&dir, &changed, verdict, remaining);
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn packed_blocks_check_expansion_on_every_plan_before_specializing() {
    let dir = scratch("fixed-block");
    // Keep a single set of common claims and the original 13 ordinals.
    let fixed = deflate_entry("fixed_block");
    let framed = deflate_entry("zlib");
    let (raw, main) = fixed.split_once("fn main()").unwrap();
    let old = framed.split_once("group correctWidth").unwrap().0;
    let wrapper = old.split_once("group frameReaders").unwrap().1;
    let source = format!(
        "{}\n{raw}\ngroup frameReaders{wrapper}\nfn main(){main}",
        deflate_library()
    );
    let proof = check(&dir, &source);
    assert!(proof.contains("theorem induction_input_"));
    assert!(proof.contains("theorem c_0_projection"));
    assert!(proof.contains("theorem c_0_capacity"));
    assert!(proof.contains("theorem c_1_projection"));
    assert!(proof.contains("theorem c_2_projection"));
    // Each of the three packet proofs needs every length from zero
    // through eight. The separate prefix bound has no case suffix.
    let mut lengths = Vec::new();
    let mut bounds = 0;
    for line in proof.lines().filter_map(|s| s.strip_prefix("theorem prefix_")) {
        let name = line.split_whitespace().next().unwrap();
        if let Some((_, k)) = name.split_once('_') {
            lengths.push(k.parse::<usize>().unwrap());
        } else {
            assert!(line.contains(" (xs : ") && line.contains(" (n : BitVec 64)"));
            bounds += 1;
        }
    }
    assert_eq!(lengths, (0..=8).cycle().take(27).collect::<Vec<_>>());
    assert_eq!(bounds, 1);
    assert_eq!(proof.matches("namespace Cut_").count(), 14);
    for i in 3..=12 {
        assert!(proof.contains(&format!("theorem c_{i}_projection")));
    }
    for i in [5, 8, 9, 10, 11, 12] {
        assert!(proof.contains(&format!("theorem c_{i}_capacity")));
    }
    assert!(proof.contains("theorem c_0_capacity_buffer :"));
    assert_eq!(proof.matches("abbrev Bytes := Nat → BitVec 8").count(), 1);
    let inventory = || -> serde_json::Value {
        serde_json::from_slice(&fs::read(dir.join("pkg/MANIFEST.json")).unwrap()).unwrap()
    };
    let rows = inventory();
    // Repacking an octet needs one output cell. Unpacking a tape
    // rounds its length up only if the final octet is incomplete.
    let sizes = &rows["structural_projections"];
    assert_eq!(sizes[1]["map_size"]["per_element"], 1);
    assert_eq!(sizes[1]["map_size"]["overhead"], 0);
    assert_eq!(sizes[2]["map_size"]["round_to"], 8);
    assert!(proof.contains("theorem c_2_map_size"));
    let envelope = rows["theorems"].as_array().unwrap().iter()
        .find(|claim| claim["name"] == "envelope").unwrap();
    let ordinal = envelope["ordinal"].as_u64().unwrap();
    let frame = sizes.as_array().unwrap().iter()
        .find(|row| row["ordinal"] == ordinal).unwrap();
    assert_eq!(frame["payload_size"]["preserves_input"], true);
    assert!(proof.contains(&format!("theorem c_{ordinal}_payload_size")));
    let functions = rows["structural_projections"][0]["functions"]
        .as_array()
        .unwrap();
    for name in ["parse", "bits", "copies", "load", "expand", "stream"] {
        assert!(functions.iter().any(|f| f["name"] == name), "{name}");
    }
    let framed = rows["structural_projections"][11]["functions"]
        .as_array()
        .unwrap();
    for name in [
        "framedBlock",
        "blocks",
        "joinBlocks",
        "storedBlock",
        "parse",
        "header",
        "body",
        "lengths",
        "allowance",
        "power",
        "windowed",
    ] {
        assert!(framed.iter().any(|f| f["name"] == name), "{name}");
    }
    // Record the affected ordinals. Preserve every other result,
    // including independent capacity and malformed-input guarantees.
    let bounded = [0, 5, 8, 9, 10, 11, 12];
    let cases: &[(&str, &str, &str, &[u32])] = &[
        (
            "stream(t, room - 1, put(load(h, d), h), window)",
            "stream(t, room - 1, h, window)",
            "uncertified",
            &[0, 5, 10, 11, 12],
        ),
        (
            "stream(t, room - 1, put(x, h), window)",
            "stream(t, room, put(x, h), window)",
            "uncertified",
            &[0, 5, 10, 11, 12],
        ),
        (
            "fused(block(xs), n)",
            "fused(block(put(0, xs)), n)",
            "violated",
            &[0, 5],
        ),
        (
            "expected(block(xs), n)",
            "expected(block(xs), n + 1)",
            "uncertified",
            &[0],
        ),
        (
            "Action::Short -> Output { node: ResultCode::Short }",
            "Action::Short -> Output { node: ResultCode::End }",
            "violated",
            &[0, 5, 10, 11, 12],
        ),
        (
            "p | ((x & 1) << 7)",
            "p | ((x & 1) << 6)",
            "violated",
            &[1, 2, 5, 12],
        ),
        (
            "else { put(p, Octets { node: Item::End }) }",
            "else { Octets { node: Item::End } }",
            "violated",
            &[2, 5, 12],
        ),
        ("(n + 1) & 7", "(n + 1) & 3", "uncertified", &[2, 5, 12]),
        (
            "(b & 255) + 256",
            "(b & 255) + 257",
            "violated",
            &[3, 5, 12],
        ),
        (
            "bit(1, bit(1, bit(0, literals(xs))))",
            "bit(1, bit(0, bit(0, literals(xs))))",
            "violated",
            &[5, 12],
        ),
        (
            "decode(encode(xs), n)",
            "decode(encode(xs), n + 1)",
            "violated",
            &[5],
        ),
        (
            "Action::Literal(b & 255, commands(t))",
            "Action::Literal(b & 254, commands(t))",
            "violated",
            &[3, 4, 5, 12],
        ),
        (
            "(p * 2 + x) < 192",
            "(p * 2 + x) < 191",
            "uncertified",
            &[3, 5, 12],
        ),
        (
            "(p * 2 + x) - 48",
            "(p * 2 + x) - 49",
            "violated",
            &[3, 5, 12],
        ),
        (
            "seven(0, Tape { node: Bit::End })",
            "seven(1, Tape { node: Bit::End })",
            "violated",
            &[3, 5, 12],
        ),
        (
            "return expand(commands(xs), h, 32768)",
            "return expand(commands(h), xs, 32768)",
            "violated",
            &[4, 5, 12],
        ),
        (
            "padding: require refines(all octetReaders, padded);",
            "padding: require refines(all octetReaders, unpacked);",
            "uncertified",
            &[5, 12],
        ),
        (
            "w | ((x & 255) << 16)",
            "w | ((x & 255) << 15)",
            "violated",
            &[6, 12],
        ),
        (
            "put(120, put(1, annex(xs, w)))",
            "put(120, put(2, annex(xs, w)))",
            "violated",
            &[6, 12],
        ),
        (
            "return wrap(encode(xs), adler(xs, 1, 0));",
            "return wrap(encode(xs), adler(xs, 1, 0) ^ 1);",
            "violated",
            &[12],
        ),
        (
            "inspect(t, w, aStep(a, x), bStep(b, a, x))",
            "inspect(t, w, aStep(a, x), b)",
            "violated",
            &[7, 12],
        ),
        (
            "paddingEnd(t, 7)",
            "paddingEnd(t, 6)",
            "violated",
            &[3, 5, 12],
        ),
        (
            "trailer(p), 1, 0),\n    );\n}\nfn baseline",
            "trailer(p), 0, 0),\n    );\n}\nfn baseline",
            "uncertified",
            &[11, 12],
        ),
        (
            "windowed(framedBlock(compressed(p)), n, allowance(p))",
            "windowed(framedBlock(compressed(p)), n + 1, allowance(p))",
            "uncertified",
            &[11, 12],
        ),
        // Incorrectly turn a stored length error or a successful block
        // boundary into truncation. The plan-level law has a counterexample.
        (
            "Action::Length -> Output { node: ResultCode::Length }",
            "Action::Length -> Output { node: ResultCode::Short }",
            "uncertified",
            &[0, 5, 10, 11, 12],
        ),
        (
            "Action::Boundary(t) -> Output { node: ResultCode::End }",
            "Action::Boundary(t) -> Output { node: ResultCode::Short }",
            "uncertified",
            &[0, 5, 10, 11, 12],
        ),
        // Widening one reader to the raw maximum preserves round trips
        // through the 32 KiB writer but breaks agreement on other frames.
        (
            "windowed(framedBlock(compressed(p)), n, allowance(p))",
            "windowed(framedBlock(compressed(p)), n, 32768)",
            "uncertified",
            &[11],
        ),
        (
            "if d > window",
            "if d >= window",
            "uncertified",
            &[0, 5, 10, 11, 12],
        ),
        (
            "if d > window",
            "if d > 32768",
            "uncertified",
            &[0, 5, 10, 11, 12],
        ),
        // A fixed-only reader can round trip the writer and still fail
        // to refine the general decoder on a mixed stream.
        (
            "windowed(framedBlock(compressed(p)), n, allowance(p))",
            "windowed(block(compressed(p)), n, allowance(p))",
            "uncertified",
            &[11],
        ),
        (
            "Item::More(x, t) -> pushBack(split(t, window), x, window)",
            "Item::More(x, t) -> pushBack(split(t, window), 0, window)",
            "violated",
            &[6, 12],
        ),
    ];
    for &(from, to, verdict, missing) in cases {
        let bad = source.replacen(from, to, 1);
        assert_ne!(source, bad);
        let kept: Vec<_> = (0..13).filter(|n| !missing.contains(n)).collect();
        refuse(&dir, &bad, verdict, &kept);
        let expected: Vec<_> = bounded.into_iter().filter(|n| kept.contains(n)).collect();
        let rows = inventory();
        if from.starts_with("Action::Length")
            || from.starts_with("Action::Boundary")
            || from == "if d > window"
        {
            assert!(
                rows["not_emitted"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|r| r["ordinal"] == 10 && r["verdict"] == "violated"),
                "{from}"
            );
        }
        let actual: Vec<_> = rows["sequence_bounds"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|r| r["ordinal"].as_u64().unwrap() as u32)
            .collect();
        assert_eq!(actual, expected, "{from}");
    }
    // Equal readers with a shared missing decrement have no bound.
    let bad = source.replace("room - 1", "room");
    let agree = check(&dir, &bad);
    assert!(agree.contains("theorem c_0_projection"));
    assert!(!agree.contains("theorem c_0_capacity"));
    assert!(inventory().get("sequence_bounds").is_none());
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn embedded_families_preserve_calibration_and_both_payloads() {
    let dir = scratch("nested");
    let source = fs::read_to_string(repo().join("tests/lean/verification/parcel.hl")).unwrap();
    let proof = check(&dir, &source);
    assert!(proof.contains("theorem c_0_projection"));
    // Stamp is reachable only through a constructor field.
    assert_eq!(proof.matches("inductive D").count(), 3);
    for (from, to) in [
        (
            "cons(x, raw), cons(x * scale, scaled)",
            "cons(x * scale, scaled), cons(x, raw)",
        ),
        (" * 5),", " * 6),"),
        ("Label::Calibrated(k)", "Label::Calibrated(k + 1)"),
    ] {
        let bad = source.replacen(from, to, 1);
        assert_ne!(source, bad);
        refuse(&dir, &bad, "violated", &[]);
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn branch_certificates_preserve_the_decoded_payload_and_the_rest() {
    let dir = scratch("packet-discovery");
    let source = fs::read_to_string(repo().join("tests/lean/verification/telemetry.hl")).unwrap();
    let proof = check(&dir, &source);
    assert!(proof.contains("theorem c_0_projection"));
    assert!(proof.contains("theorem guarded_"));
    assert!(proof.contains("@HaleIR.Bits.masked"));
    assert!(proof.contains("theorem induction_outer_"));
    assert!(proof.contains("theorem induction_inner_"));
    assert!(proof.contains("theorem c_1_projection"));
    assert!(proof.contains("theorem induction_input_"));
    assert!(proof.contains("theorem c_2_projection"));
    if let Some(lake) = lake() {
        // A zero indicator suffices only on an unreachable branch.
        // Try suppressing an equality check on a reachable payload.
        let bad = proof.replacen("(.words _ _)", "(.skip _ _)", 1);
        assert_ne!(proof, bad);
        fs::write(dir.join("Tamper.lean"), bad).unwrap();
        let out = Command::new(&lake)
            .args(["env", "lean", "../Tamper.lean"])
            .current_dir(dir.join("pkg"))
            .output()
            .unwrap();
        let log = String::from_utf8_lossy(&out.stdout);
        assert!(!out.status.success() && log.contains("Certified"), "{log}");
        // The outer and inner proofs still check separately. Changing
        // which observation is transported must break their composition.
        let bad = proof.replacen(" z x1) second", " z (x1 + 1)) second", 1);
        assert_ne!(proof, bad);
        fs::write(dir.join("Tamper.lean"), bad).unwrap();
        let out = Command::new(&lake)
            .args(["env", "lean", "../Tamper.lean"])
            .current_dir(dir.join("pkg"))
            .output()
            .unwrap();
        let log = String::from_utf8_lossy(&out.stdout);
        assert!(!out.status.success() && log.contains("mismatch"), "{log}");
    }
    let drift = source.replace("monitor(tail, n - 1)", "monitor(tail, n)");
    refuse(&dir, &drift, "violated", &[0]);
    let different = source.replace("recorded(pack(xs), n)", "recorded(pack(xs), 0)");
    refuse(&dir, &different, "violated", &[0, 1]);
    // Changing the rule on both paths breaks the recovery law but
    // preserves agreement on the packets as recorded.
    for (from, to, verdict) in [
        ("x > 30", "x >= 30", "uncertified"),
        ("x >= 16", "x >= 15", "violated"),
        ("x + 16", "x + 17", "violated"),
        ("x > 30", "x != 30", "violated"),
    ] {
        let bad = source.replace(from, to);
        assert_ne!(bad, source);
        refuse(&dir, &bad, verdict, &[2]);
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn literal_runs_preserve_boundaries_and_error_precedence() {
    let dir = scratch("literal-run");
    let src = fs::read_to_string(repo().join("tests/lean/verification/literal_run.hl")).unwrap();
    let proof = check(&dir, &src);
    // The decoder generalizes room, bit count and prefix. Bounded
    // recovery now inducts directly on the encoded input with room free.
    // Check the two obligations in their respective claim namespaces.
    let (decoder, recovery) = proof.split_once("namespace HaleIR.Equations2\n").unwrap();
    assert_eq!(comparisons_generalizing(decoder, "x1 x2 x3"), 1);
    assert_eq!(comparisons_generalizing(recovery, "x1"), 1);
    assert!(recovery.contains("theorem guarded_"));
    assert!(recovery.contains("@HaleIR.Bits.masked"));
    assert!(recovery.contains("theorem c_2_projection"));
    assert!(recovery.contains("theorem c_2_capacity :"));
    assert!(recovery.contains("theorem c_2_capacity_bytes :"));
    let changed = src.replace("run(encode(xs), n)", "run(encode(xs), 0)");
    refuse(&dir, &changed, "violated", &[0, 1]);
    assert!(proof.contains("theorem c_0_projection"));
    assert!(proof.contains("theorem c_0_capacity"));
    assert!(proof.contains("@HaleIR.Bits.checked"));
    assert!(proof.contains("theorem c_1_projection"));
    assert!(proof.contains("theorem guarded_"));
    assert!(proof.contains("@HaleIR.Bits.masked"));
    for (from, to) in [
        ("(x & 1) ^ (p << 1)", "(x & 1) ^ (p << 2)"),
        (
            "scan(rest, n, 8, insert(p, x))",
            "scan(rest, n, 7, insert(p, x))",
        ),
        ("scan(rest, n - 1, 0, 0)", "scan(rest, n, 0, 0)"),
    ] {
        let bad = src.replace(from, to);
        assert_ne!(src, bad);
        refuse(&dir, &bad, "uncertified", &[1]);
    }
    for (from, to, verdict) in [
        ("(b & 255) < 144", "(b & 255) < 145", "uncertified"),
        ("seven(0, Tape", "seven(1, Tape", "violated"),
        ("+ 256, encode(rest)", "+ 255, encode(rest)", "violated"),
        (
            "+ 48, encode(rest)",
            "+ 48, seven(0, Tape { })",
            "uncertified",
        ),
    ] {
        let bad = src.replace(from, to);
        assert_ne!(src, bad);
        refuse(&dir, &bad, verdict, &[0]);
    }
    // The encoder never emits a reserved symbol or ends before
    // the end marker. Those reader changes break decoder agreement
    // on arbitrary input but keep both round trips independently.
    let reserved = src.replace("insert(p, x) < 198", "insert(p, x) < 199");
    assert_ne!(src, reserved);
    refuse(&dir, &reserved, "uncertified", &[1, 2]);
    let bad = src.replacen(
        "Bit::End -> Output { node: Status::Truncated }",
        "Bit::End -> Output { node: Status::EndBlock }",
        1,
    );
    let report = refuse(&dir, &bad, "violated", &[1, 2]);
    assert!(report.contains("Truncated") && report.contains("EndBlock"));
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn signed_guards_and_tails_must_both_be_preserved() {
    let dir = scratch("sign-interleaving");
    let src = fs::read_to_string(repo().join("tests/lean/verification/signed_samples.hl")).unwrap();
    let proof = check(&dir, &src);
    assert!(proof.contains("@HaleIR.Bits.masked"));
    assert!(proof.contains("theorem c_0_projection"));
    for (from, to) in [
        ("x < 0", "x > 0"),
        ("receive(rest)", "Readings { node: Sample::End }"),
    ] {
        let bad = src.replace(from, to);
        assert_ne!(src, bad);
        refuse(&dir, &bad, "violated", &[]);
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn guarded_streams_compare_all_errors_and_the_whole_prefix() {
    let source =
        fs::read_to_string(repo().join("tests/lean/verification/length_stream.hl")).unwrap();
    let dir = scratch("guarded-stream");
    let proof = check(&dir, &source);
    assert!(proof.contains("generalizing x1 x2 x3 x4"));
    assert!(proof.contains("HaleIR.Bits.checked"));
    assert_eq!(proof.matches(": HaleIR.SameResult ").count(), 3);
    if let Some(lake) = lake() {
        // Change one phase test while leaving every bit certificate intact.
        let bad = proof.replacen(" = (2#64)) then", " = (3#64)) then", 1);
        assert_ne!(bad, proof);
        fs::write(dir.join("Changed.lean"), bad).unwrap();
        let check = Command::new(lake)
            .args(["env", "lean", "../Changed.lean"])
            .current_dir(dir.join("pkg"))
            .output()
            .unwrap();
        let log = String::from_utf8_lossy(&check.stdout);
        assert!(
            !check.status.success() && log.contains("unsolved goals"),
            "{log}"
        );
    }
    for (from, to, verdict, remaining) in [
        ("if phase != 0", "if phase == 0", "violated", vec![]),
        ("((~x) >> 8)", "(x >> 8)", "violated", vec![0]),
        (
            "if phase != 0",
            "if phase != 0 && phase != 1",
            "uncertified",
            vec![],
        ),
    ] {
        let bad = source.replace(from, to);
        assert_ne!(bad, source);
        refuse(&dir, &bad, verdict, &remaining);
    }
    // A signed comparison is executable. It rejects only the
    // arbitrary-input refinement, preserving the well-formed round trip.
    let changed = source.replace("if phase != 0", "if phase < 0");
    let why = refuse(&dir, &changed, "violated", &[1]);
    assert!(
        why.contains("Next(0, End())") && why.contains("Truncated"),
        "{why}"
    );
    // Bad routing can leave agreement open on short inputs. Even then
    // the producer-consumer law has its own concrete counterexample.
    let bad = source.replace("pair(c, d)) != 0", "pair(c, c)) != 0");
    assert_ne!(bad, source);
    refuse(&dir, &bad, "uncertified", &[]);
    let m: serde_json::Value =
        serde_json::from_slice(&fs::read(dir.join("pkg/MANIFEST.json")).unwrap()).unwrap();
    assert_eq!(m["not_emitted"][1]["verdict"], "violated");
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn shared_initial_values_do_not_identify_distinct_accumulators() {
    let dir = scratch("shared-state");
    let source = fs::read_to_string(repo().join("tests/lean/verification/samples.hl")).unwrap();
    let source = source.as_str();
    let proof = check(&dir, source);
    assert!(proof.contains("generalizing x1 x2"));
    // Expose two word arguments alongside the recursive input. The
    // adapter must decode all three from the very same host state.
    let general = source
        .replace("{ second }", "{ changes }")
        .replace("scans, first", "scans, runs");
    let general_proof = check(&dir, &general);
    assert!(general_proof.contains("theorem c_0_print_"));
    assert!(general_proof.contains("(x1 : H → BitVec 64) (x2 : H → BitVec 64)"));
    for (from, to) in [
        ("changes(rest, n + 1, v)", "changes(rest, n + 1, old)"),
        ("if v != old", "if v == old"),
        ("changes(xs, 0, 0)", "changes(xs, 0, 1)"),
    ] {
        let bad = source.replace(from, to);
        assert_ne!(bad, source);
        refuse(&dir, &bad, "violated", &[]);
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn nested_streams_preserve_accumulators_and_detect_an_inverted_bit() {
    let dir = scratch("stored-stream");
    let source = fs::read_to_string(repo().join("tests/lean/verification/stored.hl")).unwrap();
    let proof = check(&dir, &source);
    assert_eq!(proof.matches(": HaleIR.SameResult ").count(), 4);
    assert_eq!(comparisons_generalizing(&proof, "x1 x2"), 4);
    assert!(proof.contains("theorem c_2_capacity"));
    assert!(proof.contains("theorem c_3_capacity"));
    assert!(proof.contains("theorem c_2_capacity_bytes :"));
    assert!(proof.contains("theorem c_3_capacity_bytes :"));
    assert!(proof.contains("theorem c_3_projection"));
    assert!(proof.contains("HaleIR.Bits.different 0"));
    assert!(proof.contains("BitVec.srem"));
    if let Some(lake) = lake() {
        // The higher bits agree. The checker must inspect the actual
        // witness before it can select the failure arm.
        let bad = proof.replace("HaleIR.Bits.different 0", "HaleIR.Bits.different 1");
        fs::write(dir.join("Changed.lean"), bad).unwrap();
        let check = Command::new(lake)
            .args(["env", "lean", "../Changed.lean"])
            .current_dir(dir.join("pkg"))
            .output()
            .unwrap();
        let log = String::from_utf8_lossy(&check.stdout);
        assert!(!check.status.success() && log.contains("decide"), "{log}");
    }
    for (from, to, verdict, remaining) in [
        (
            "blocks(xs, 1, 0, 1)",
            "blocks(xs, 1, 0, 0)",
            "violated",
            vec![1, 2, 3],
        ),
        (
            "blocks(xs, 1, 0, 0)",
            "blocks(xs, 1, 1, 0)",
            "violated",
            vec![0, 2],
        ),
        (
            "put(254, put(255,",
            "put(253, put(255,",
            "violated",
            vec![2],
        ),
        (
            "high(count) ^ 255",
            "high(count) ^ 254",
            "uncertified",
            vec![0, 1],
        ),
        (
            "nextB(b, a, x), room - 1",
            "nextB(b, a, x), room",
            "uncertified",
            vec![0, 1],
        ),
        (
            "(a + low(x)) % 65521",
            "(a + low(x)) % x",
            "uncertified",
            vec![],
        ),
    ] {
        let bad = source.replace(from, to);
        assert_ne!(bad, source, "{from}");
        refuse(&dir, &bad, verdict, &remaining);
    }
    let drift = source.replace("count - 1, nextA(a, x)", "count - 1, a");
    refuse(&dir, &drift, "uncertified", &[2]);
    let m: serde_json::Value =
        serde_json::from_slice(&fs::read(dir.join("pkg/MANIFEST.json")).unwrap()).unwrap();
    assert_eq!(m["not_emitted"][1]["verdict"], "violated");
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn word_fit_is_optional_and_checks_the_reference_before_the_byte_view() {
    let dir = scratch("byte-fit");
    let src = fs::read_to_string(repo().join("tests/lean/verification/ledger_bytes.hl")).unwrap();
    let manifest = || -> serde_json::Value {
        serde_json::from_slice(&fs::read(dir.join("pkg/MANIFEST.json")).unwrap()).unwrap()
    };
    let execute = || {
        let (code, out, err) = run(&["run", "main.hl"], &dir);
        assert_eq!(code, 0, "{out} {err}");
    };
    fs::write(dir.join("main.hl"), &src).unwrap();
    let (code, out, err) = run(&["verify", "main.hl", "--lean", "pkg"], &dir);
    assert_eq!(code, 0, "{out} {err}");
    let m = manifest();
    let bound = &m["sequence_bounds"][0];
    assert_eq!(bound["theorem"], "c_0_capacity_arg2");
    assert_eq!(bound["byte_output"]["conditional"], true);
    assert!(bound.get("word_fit").is_none());
    assert!(!fs::read_to_string(dir.join("pkg/Proofs.lean"))
        .unwrap()
        .contains("theorem c_0_capacity_arg2_bytes :"));

    let mask = "(x ^ key) & 255";
    assert_eq!(src.matches(mask).count(), 3);
    let proof = check(&dir, &src);
    execute();
    assert!(proof.contains("(rightExact (by decide +kernel))"));
    assert!(proof.contains("(headExact hx)") && proof.contains("(tailExact hx)"));
    let ready = proof
        .split_once("theorem c_0_capacity_arg2_bytes :")
        .unwrap()
        .1;
    // Include both implementations and the reference itself.
    assert_eq!(
        ready
            .matches("HaleIR.Structural.Output.Ready source")
            .count(),
        3
    );
    let m = manifest();
    assert_eq!(m["term_proofs"], serde_json::json!([0]));
    assert_eq!(
        m["sequence_bounds"][0]["word_fit"],
        serde_json::json!({
            "adapter":"c_0_capacity_arg2_buffer", "theorem":"c_0_capacity_arg2_bytes",
            "proves":"each_word_fits_one_byte", "scope":"model"
        })
    );

    let left = src
        .replace(mask, "127 & (x ^ key)")
        .replace("== 250,", "== 122,");
    let proof = check(&dir, &left);
    execute();
    assert!(proof.contains("(leftExact (by decide +kernel))"));
    assert!(proof.contains("theorem c_0_capacity_arg2_bytes :"));

    // A common wide mask preserves refinement and the capacity theorem.
    // The observed 506 and 260 need more than one byte each.
    let wide = src
        .replace(mask, "(x ^ key) & 511")
        .replace("== 250,", "== 506,")
        .replace("== 4,", "== 260,");
    let proof = check(&dir, &wide);
    execute();
    let m = manifest();
    assert_eq!(m["term_proofs"], serde_json::json!([0]));
    assert_eq!(m["sequence_bounds"][0]["byte_output"]["conditional"], true);
    assert!(m["sequence_bounds"][0].get("word_fit").is_none());
    assert!(proof.contains("theorem c_0_capacity_arg2_buffer :"));
    assert!(!proof.contains("theorem c_0_capacity_arg2_bytes :"));

    // The literal rule has an inclusive upper endpoint. An out-of-range
    // value can still be carried unchanged in a terminal.
    for (literal, fits) in [("255", true), ("256", false)] {
        let plain = src
            .replace(mask, literal)
            .replace("== 250,", &format!("== {literal},"))
            .replace("== 4,", &format!("== {literal},"));
        let proof = check(&dir, &plain);
        execute();
        assert_eq!(proof.contains("theorem c_0_capacity_arg2_bytes :"), fits);
        assert!(proof.contains("theorem c_0_capacity_arg2_buffer :"));
    }

    // A wrong terminal in the reference invalidates the refinement.
    // Even its full-width metadata is an observation.
    let wrong = src.replacen("Code::Closed(c) }", "Code::Closed(c + 1) }", 1);
    assert_ne!(wrong, src);
    refuse(&dir, &wrong, "violated", &[]);
    assert!(manifest().get("sequence_bounds").is_none());
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn word_fit_ingestion_rejects_a_different_range_proof_for_just_one_entry() {
    if lake().is_none() {
        return;
    }
    let dir = scratch("byte-fit-audit");
    let src = fs::read_to_string(repo().join("tests/lean/verification/ledger_bytes.hl")).unwrap();
    let proof = check(&dir, &src);
    let ingest = |out| {
        run(
            &[
                "ingest-lean",
                "--fold-imports",
                "--package",
                "pkg",
                "-o",
                out,
            ],
            &dir,
        )
    };
    let (code, out, err) = ingest("graph");
    assert_eq!(code, 0, "{out} {err}");
    let read =
        |f| serde_json::from_slice::<serde_json::Value>(&fs::read(dir.join(f)).unwrap()).unwrap();
    let m = read("graph/coverage.json");
    let row = &m["package"]["claim_rows"][0]["sequence_bound"];
    assert_eq!(m["package"]["linked_claims"], 0);
    assert_eq!(row["byte_output"]["conditional"], true);
    assert_eq!(row["word_fit"]["theorem"], "c_0_capacity_arg2_bytes");
    for key in ["byte_output", "word_fit"] {
        assert!(m["roots"]
            .as_array()
            .unwrap()
            .contains(&row[key]["theorem"]));
    }

    // Copy the generated lemma under a distinct name and use it for one
    // conjunct. The remaining two still mention the expected producer.
    let header = "theorem c_0_capacity_arg2_bytes :";
    let (before, after) = proof.split_once(header).unwrap();
    let name = after
        .split_whitespace()
        .find(|s| s.starts_with("octets_"))
        .unwrap();
    let index = before.find(&format!("theorem {name} ")).unwrap();
    let (lemma, _) = before[index..]
        .split_once("\nend HaleIR.Equations0")
        .unwrap();
    let alias = lemma.replacen(name, "other_fit", 1);
    let changed = before.replace(lemma, &format!("{lemma}\n{alias}"))
        + header
        + &after.replacen(name, "other_fit", 1);
    let mut package = read("pkg/MANIFEST.json");
    let digest: String = openssl::sha::sha256(changed.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    package["files"]["Proofs.lean"] = serde_json::json!(digest);
    fs::write(dir.join("pkg/Proofs.lean"), changed).unwrap();
    fs::write(dir.join("pkg/MANIFEST.json"), package.to_string()).unwrap();
    let (code, out, err) = ingest("mixed");
    assert_ne!(code, 0);
    assert!(
        err.contains("byte range dependency mismatch"),
        "{out} {err}"
    );
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn caller_buffer_retains_every_word_and_terminal_or_refuses_the_request() {
    let dir = scratch("caller-buffer");
    let src = fs::read_to_string(repo().join("tests/lean/verification/measurements.hl")).unwrap();
    let proof = check(&dir, &src);
    assert!(proof.contains("theorem c_0_capacity_buffer :"));
    if let Some(lake) = lake() {
        let controls = repo().join("tests/lean/verification/caller_buffer.lean");
        let done = Command::new(&lake)
            .args(["env", "lean", "-M1400"])
            .arg(controls)
            .current_dir(dir.join("pkg"))
            .output()
            .unwrap();
        assert!(done.status.success(), "{done:?}");

        // A late error cannot be mapped to success, even when both
        // terminals have zero length and every emitted byte agrees.
        let changed = proof.replace("  | x => x\ndef stream :", "  | _ => .c0\ndef stream :");
        assert_ne!(changed, proof);
        fs::write(dir.join("Changed.lean"), changed).unwrap();
        let done = Command::new(&lake)
            .args(["env", "lean", "../Changed.lean"])
            .current_dir(dir.join("pkg"))
            .output()
            .unwrap();
        let log = String::from_utf8_lossy(&done.stdout);
        assert!(
            !done.status.success() && log.contains("unsolved goals"),
            "{log}"
        );
    }

    // Neither the position of the tail nor a payload on the terminal
    // is fixed. Retain the latter without counting it as an output byte.
    let reversed = src
        .replace(
            "More(Int, Report), Incomplete",
            "More(Report, Int), Incomplete(Int)",
        )
        .replace("Row::Incomplete", "Row::Incomplete(8)")
        .replace("Row::Incomplete(8) ->", "Row::Incomplete(e) ->")
        .replace(
            "Row::More(x + 2, readings(rest))",
            "Row::More(readings(rest), x + 2)",
        )
        .replace("Row::More(x, rest)", "Row::More(rest, x)")
        .replace(
            "Row::More(x, take(rest, n - 1))",
            "Row::More(take(rest, n - 1), x)",
        )
        .replace(
            "Row::More(v + 2, project(rest, n - 1))",
            "Row::More(project(rest, n - 1), v + 2)",
        )
        .replace("Row::More(v, rest)", "Row::More(rest, v)");
    let swapped = check(&dir, &reversed);
    assert!(swapped.contains("theorem c_0_capacity_buffer :"));

    // An extra field would be lost by a one-byte view. Preserve the
    // structural equality and capacity evidence on this richer family.
    let tagged = src
        .replace("More(Int, Report)", "More(Int, Int, Report)")
        .replace("Row::More(x + 2,", "Row::More(x + 2, 42,")
        .replace("Row::More(x, rest)", "Row::More(x, tag, rest)")
        .replace("Row::More(x, take(", "Row::More(x, tag, take(")
        .replace("Row::More(v + 2,", "Row::More(v + 2, 42,")
        .replace("Row::More(v, rest)", "Row::More(v, tag, rest)");
    let wide = check(&dir, &tagged);
    assert!(wide.contains("theorem c_0_capacity :"));
    assert!(!wide.contains("theorem c_0_capacity_buffer"));
    let manifest: serde_json::Value =
        serde_json::from_slice(&fs::read(dir.join("pkg/MANIFEST.json")).unwrap()).unwrap();
    assert!(manifest["sequence_bounds"][0].get("byte_output").is_none());
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn caller_buffer_ingestion_checks_the_compiled_parent_and_conditional_credit() {
    if lake().is_none() {
        return;
    }
    let dir = scratch("caller-output-ingest");
    let src = fs::read_to_string(repo().join("tests/lean/verification/measurements.hl")).unwrap();
    let proof = check(&dir, &src);
    let ingest = |out| {
        run(
            &[
                "ingest-lean",
                "--fold-imports",
                "--package",
                "pkg",
                "-o",
                out,
            ],
            &dir,
        )
    };
    let (code, out, err) = ingest("graph");
    assert_eq!(code, 0, "{out} {err}");
    let read =
        |f| serde_json::from_slice::<serde_json::Value>(&fs::read(dir.join(f)).unwrap()).unwrap();
    let coverage = read("graph/coverage.json");
    assert_eq!(coverage["flagged"], serde_json::json!([]));
    assert_eq!(coverage["holes"], serde_json::json!([]));
    let report = &coverage["package"];
    assert_eq!(report["linked_claims"], 0);
    assert_eq!(report["model_only_ordinals"], serde_json::json!([0]));
    let output = &report["claim_rows"][0]["sequence_bound"]["byte_output"];
    assert_eq!(output["capacity"], "c_0_capacity");
    assert_eq!(output["theorem"], "c_0_capacity_buffer");
    assert_eq!(output["conditional"], true);
    assert!(coverage["roots"]
        .as_array()
        .unwrap()
        .contains(&output["theorem"]));

    // Both bounds prove the same proposition. A rebuilt package only
    // gets credit for the theorem that actually supplied the bound.
    let parent = proof
        .lines()
        .find(|s| s.starts_with("theorem c_0_capacity :"))
        .unwrap();
    let copy = parent.replace("c_0_capacity", "other_capacity");
    let changed = proof
        .replace(parent, &format!("{parent}\n{copy}"))
        .replace("c_0_capacity.1", "other_capacity.1")
        .replace("c_0_capacity.2", "other_capacity.2");
    let mut manifest = read("pkg/MANIFEST.json");
    let digest: String = openssl::sha::sha256(changed.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    manifest["files"]["Proofs.lean"] = serde_json::json!(digest);
    fs::write(dir.join("pkg/Proofs.lean"), changed).unwrap();
    fs::write(dir.join("pkg/MANIFEST.json"), manifest.to_string()).unwrap();
    let (code, out, err) = ingest("bad");
    assert_ne!(code, 0);
    assert!(
        err.contains("byte output dependency mismatch"),
        "{out} {err}"
    );
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn linked_scalar_and_bounded_sequence_share_one_heap() {
    let dir = scratch("shared-byte-memory");
    let path = repo().join("tests/lean/verification");
    let measurements = fs::read_to_string(path.join("measurements.hl")).unwrap();
    let ordinary = fs::read_to_string(path.join("ordinary.hl")).unwrap();
    let (decls, bounds) = measurements.split_once("claims {").unwrap();
    let law = bounds.split_once('}').unwrap().0;
    let entry = ordinary.replace("claims {", &format!("claims {{ {law}"));
    fs::write(dir.join("main.hl"), format!("{decls}\n{entry}")).unwrap();
    let (code, out, err) = run(
        &["build", "main.hl", "--target", "wasm32", "-o", "app.wasm"],
        &dir,
    );
    assert_eq!(code, 0, "{out} {err}");
    let mut flags = vec![
        "verify",
        "main.hl",
        "--target",
        "wasm32",
        "--lean",
        "pkg",
        "--lean-artifact",
        "app.wasm",
        "--lean-derive",
    ];
    if lake().is_some() {
        flags.extend(["--check-lean", "pkg"]);
    }
    let (code, out, err) = run(&flags, &dir);
    assert_eq!(code, 0, "{out} {err}");
    let proofs = fs::read_to_string(dir.join("pkg/Proofs.lean")).unwrap();
    let artifact = fs::read_to_string(dir.join("pkg/Artifact.lean")).unwrap();
    assert!(proofs.contains("theorem c_0_capacity_buffer :"));
    assert_eq!(proofs.matches("abbrev Bytes := Nat → BitVec 8").count(), 1);
    assert!(!artifact.contains("abbrev Bytes := Nat → BitVec 8"));
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn capacity_follows_the_tail_through_a_permuted_constructor() {
    let dir = scratch("constructor-capacity");
    let source = fs::read_to_string(repo().join("tests/lean/verification/measurements.hl"))
        .unwrap()
        .replace(
            "fn take(xs:",
            "fn emit(tail: Report, value: Int) -> Report { return Report { node: Row::More(value, tail) }; }\nfn take(xs:",
        )
        .replace(
            "Report { node: Row::More(x, take(rest, n - 1)) }",
            "emit(take(rest, n - 1), x)",
        )
        .replace(
            "Report { node: Row::More(v + 2, project(rest, n - 1)) }",
            "emit(project(rest, n - 1), v + 2)",
        );
    let manifest = |name: &str| -> serde_json::Value {
        serde_json::from_slice(&fs::read(dir.join(name).join("MANIFEST.json")).unwrap()).unwrap()
    };
    let proof = check(&dir, &source);
    assert!(proof.contains("theorem c_0_capacity :"));
    assert_eq!(manifest("pkg")["sequence_bounds"][0]["argument"], 1);
    let (code, out, err) = run(&["verify", "main.hl", "--lean", "plain"], &dir);
    assert_eq!(code, 0, "{out} {err}");
    assert!(manifest("plain").get("sequence_bounds").is_none());

    // Equality survives all three changes. A non-decreasing counter,
    // underflow at zero or two writes per step invalidate the bound.
    for changed in [
        source.replace("n - 1", "n"),
        source
            .replace("if n == 0", "if n < 0")
            .replace("if n != 0", "if n >= 0"),
        source.replace(
            "Row::More(value, tail)",
            "Row::More(value, Report { node: Row::More(value, tail) })",
        ),
    ] {
        let proof = check(&dir, &changed);
        assert!(proof.contains("theorem c_0 :"));
        assert!(!proof.contains("theorem c_0_capacity"));
        assert!(manifest("pkg").get("sequence_bounds").is_none());
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn equal_but_unbounded_projections_do_not_establish_capacity() {
    let dir = scratch("output-capacity");
    let source =
        fs::read_to_string(repo().join("tests/lean/verification/measurements.hl")).unwrap();
    let source = source.as_str();
    let proof = check(&dir, source);
    assert!(proof.contains("theorem c_0_capacity"));
    let manifest = || -> serde_json::Value {
        serde_json::from_slice(&fs::read(dir.join("pkg/MANIFEST.json")).unwrap()).unwrap()
    };
    assert_eq!(manifest()["sequence_bounds"][0]["argument"], 1);
    for (from, to) in [
        ("project(rest, n - 1)", "project(rest, n)"),
        ("project(rest, n),", "project(rest, n - 1),"),
        ("if n != 0", "if n == 0"),
    ] {
        let bad = source.replace(from, to);
        assert_ne!(source, bad);
        refuse(&dir, &bad, "violated", &[]);
        assert!(manifest().get("sequence_bounds").is_none());
    }
    // Removing both decrements preserves equality. The reference now
    // emits arbitrarily many values even when the capacity is one.
    let equal = check(&dir, &source.replace("n - 1", "n"));
    assert!(equal.contains("theorem c_0 :"));
    assert!(!equal.contains("theorem c_0_capacity"));
    assert!(manifest().get("sequence_bounds").is_none());
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn overlapping_copies_update_the_history_and_bound_the_emitted_prefix() {
    let dir = scratch("sequence-history");
    let src = fs::read_to_string(repo().join("tests/lean/verification/history.hl")).unwrap();
    let proof = check(&dir, &src);
    assert_eq!(comparisons_generalizing(&proof, "x1 x2 x3"), 1);
    assert!(proof.contains("theorem c_0_projection"));
    let bound = proof
        .lines()
        .find(|s| s.starts_with("theorem c_0_capacity_arg2 :"))
        .unwrap();
    assert_eq!(bound.matches("≤ x2.toNat").count(), 2);
    assert!(proof.contains("theorem c_0_capacity_arg2_buffer :"));
    let manifest = || -> serde_json::Value {
        serde_json::from_slice(&fs::read(dir.join("pkg/MANIFEST.json")).unwrap()).unwrap()
    };
    let m = manifest();
    assert_eq!(m["sequence_bounds"][0]["argument"], 2);
    assert_eq!(m["sequence_bounds"][0]["theorem"], "c_0_capacity_arg2");
    assert_eq!(
        m["sequence_bounds"][0]["word_fit"]["theorem"],
        "c_0_capacity_arg2_bytes"
    );
    assert!(proof.contains("theorem c_0_capacity_arg2_bytes :"));
    for (from, to) in [
        ("room - 1, d", "room, d"),
        ("room - 1, d", "room - 1, d + 1"),
        (
            "History { node: ByteList::Push(load(h, d), h) }, room - 1, d",
            "h, room - 1, d",
        ),
    ] {
        let bad = src.replace(from, to);
        assert_ne!(bad, src);
        let report = refuse(&dir, &bad, "violated", &[]);
        assert!(report.contains("Push("), "{report}");
        assert!(manifest().get("sequence_bounds").is_none());
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn separate_playlists_and_requests_preserve_pauses_and_consumption() {
    let dir = scratch("playlist");
    let src = fs::read_to_string(repo().join("tests/lean/verification/playlist.hl")).unwrap();
    let proof = check(&dir, &src);
    assert_eq!(comparisons_generalizing(&proof, "x1 x2"), 1);
    let bound = proof
        .lines()
        .find(|s| s.starts_with("theorem c_0_capacity :"))
        .unwrap();
    assert_eq!(bound.matches("≤ x1.toNat").count(), 2);
    for (from, to) in [
        ("play(rest, n - 1, advance(a))", "play(rest, n - 1, a)"),
        ("play(rest, n, a)", "play(rest, n, advance(a))"),
    ] {
        let bad = src.replace(from, to);
        assert_ne!(bad, src);
        let report = refuse(&dir, &bad, "violated", &[]);
        assert!(report.contains("Track("), "{report}");
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn tape_stamps_generalize_separate_counts_and_sums() {
    let dir = scratch("stamped-tape");
    let source = fs::read_to_string(repo().join("tests/lean/verification/readouts.hl")).unwrap();
    let source = source.as_str();
    let proof = check(&dir, source);
    assert_eq!(comparisons_generalizing(&proof, "x1 x2 x3"), 2);
    assert!(proof.contains("HaleIR.Bits.different 10"));
    for (from, to, result, remaining) in [
        ("1024", "0", "violated", vec![0]),
        ("n + 1, v)", "n, v)", "violated", vec![]),
        ("n + 1, v)", "n + 1, n)", "violated", vec![]),
        ("(b + v) % 37", "(b + v) % b", "uncertified", vec![]),
    ] {
        let bad = source.replace(from, to);
        assert_ne!(bad, source);
        refuse(&dir, &bad, result, &remaining);
    }
    fs::remove_dir_all(dir).unwrap();
}
