//! Keep the closed command and the all-input member separate. The
//! whole printed word can be right even when a decoded input is wrong.
use super::*;

fn available() -> bool {
    lake().is_some()
        && std::process::Command::new("wasm-ld")
            .arg("--version")
            .output()
            .is_ok()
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

fn accepts(dir: &Path, member: bool) {
    build(dir);
    let (code, out, err) = verify(dir);
    assert_eq!(code, 0, "{out} {err}");
    let m = manifest(dir);
    let a = &m["artifact"];
    assert_eq!(a["command"]["theorem"], "command_checked");
    assert_eq!(a["command"]["input_frame"], "command_input");
    assert_eq!(a["command"]["prints"], "command_prints");
    assert_eq!(a["command"]["assertions"], 1);
    assert_eq!(a["coverage"]["whole_program"], false);
    let missing = a["coverage"]["model_only_ordinals"].as_array().unwrap();
    assert_eq!(missing.is_empty(), member);
    let entries = a["entries"].as_array().unwrap();
    assert_eq!(entries.len(), if member { 2 } else { 1 });
    assert!(entries.iter().all(|e| e["abi"] == "wasm-structural-word"
        && e["execution"].is_string()
        && e["runtime"]["theorem"].is_string()));
    let proof = fs::read_to_string(dir.join("pkg/Artifact.lean")).unwrap();
    assert!(proof.contains("theorem command_frame"));
    assert!(proof.contains("Mark.call c ∈ callsOf r"));
    assert!(proof.contains("c.before.next ≤ 2^32"));
    assert!(proof.contains("HaleIR.Structural.Command.Executes"));
    assert!(proof.contains("c_0_command"));
    assert_eq!(a["command"]["reference_outcome"], "c_0_outcome");
    assert!(proof.contains("c_0_outcome"));
    assert!(proof.contains("specifiedResult"));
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
    accepts(&dir, false);
    // Redirect just the printed call to the extensionally equal
    // reference. The assertion, arithmetic and printed bytes agree.
    let path = dir.join("main.hl");
    let source = fs::read_to_string(&path).unwrap();
    let other = source.replace("println(compiled(t))", "println(interpret(t))");
    assert_ne!(source, other);
    fs::write(&path, other).unwrap();
    build(&dir);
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
    accepts(&dir, true);
    check_examples(&dir, "wasm-image");
    // Both recursive entries still return -13. An all-input theorem
    // about either entry alone would accept this different invocation.
    let other = source
        .replace("Parcel(8)", "Parcel(9)")
        .replace("Parcel(21)", "Parcel(22)");
    assert_ne!(source, other);
    fs::write(&path, other).unwrap();
    build(&dir);
    fs::write(path, source).unwrap();
    rejects(&dir);
}

fn checked_outcome(dir: &Path, checks: usize) {
    build(dir);
    let (code, out, err) = verify(dir);
    assert_eq!(code, 0, "{out} {err}");
    let pkg = manifest(dir);
    let a = &pkg["artifact"];
    assert_eq!(a["command"]["assertions"], checks);
    assert_eq!(a["command"]["theorem"], "command_checked");
    assert_eq!(a["command"]["input_frame"], "command_input");
    assert!(a["command"].get("prints").is_none());
    let proof = fs::read_to_string(dir.join("pkg/Artifact.lean")).unwrap();
    assert!(proof.contains("theorem command_frame"));
    assert!(proof.contains("Mark.call c ∈ callsOf r"));
    assert!(proof.contains("c.before.next ≤ 2^32"));
    assert!(proof.contains("Accounts artifactBytes checks (decode 64)"));
    assert!(proof.contains("c_0_command"));
    assert_eq!(a["command"]["reference_outcome"], "c_0_outcome");
    assert!(proof.contains("c_0_outcome"));
    assert!(proof.contains("specifiedResult"));
    assert!(proof.contains("r.status = 1"));
    assert!(proof.contains(".signed v.toNat,[],0,0"));
}

#[test]
fn first_failed_equality_cannot_be_replaced_by_a_print() {
    if !available() {
        return;
    }
    let dir = fixture("expression.hl", "wasm-first-stop");
    let path = dir.join("main.hl");
    let source = fs::read_to_string(&path).unwrap();
    let failed = source.replace("== interpret(t)", "== interpret(t) + 1");
    assert_ne!(failed, source);
    fs::write(&path, &failed).unwrap();
    checked_outcome(&dir, 1);
    fs::write(&path, source).unwrap();
    build(&dir);
    fs::write(path, failed).unwrap();
    rejects(&dir);
}

#[test]
fn checked_integer_failure_keeps_the_actual_operand_and_pass_count() {
    if !available() {
        return;
    }
    let dir = fixture("expression.hl", "wasm-later-stop");
    let path = dir.join("main.hl");
    let source = fs::read_to_string(&path).unwrap();
    let failed = source.replace(
        "println(compiled(t));",
        r#"let answer = compiled(t);
    std::test::assert_eq_int(answer, 18, "changed");
    println(-answer);"#,
    );
    fs::write(&path, &failed).unwrap();
    checked_outcome(&dir, 2);
    // Both modules fail the second assertion. Only the diagnostic
    // and the operand of the failed check differ.
    fs::write(&path, failed.replace("answer, 18", "answer, 19")).unwrap();
    build(&dir);
    fs::write(&path, &failed).unwrap();
    rejects(&dir);
    fs::write(&path, failed.replace("answer, 18", "answer, 17")).unwrap();
    checked_outcome(&dir, 2);
}

#[test]
fn final_signed_argument_cannot_read_a_runtime_counter_as_zero() {
    if !available() {
        return;
    }
    let dir = fixture("expression.hl", "wasm-pass-counter");
    let path = dir.join("main.hl");
    let source = fs::read_to_string(&path).unwrap();
    let zero = source
        .replace("Num(9)", "Num(5)")
        .replace("Num(3)", "Num(2)");
    fs::write(&path, zero).unwrap();
    accepts(&dir, false);
    let path = dir.join("app.wasm");
    let mut bytes = fs::read(&path).unwrap();

    // Find the pass counter increment followed by its getter. Both
    // access the same aligned runtime slot via a relocated offset.
    let counter = bytes
        .windows(34)
        .find(|w| {
            w[..6] == [65, 0, 65, 0, 41, 3]
                && w[11..16] == [66, 1, 124, 55, 3]
                && w[6..11] == w[16..21]
                && w[21..28] == [11, 11, 0, 65, 0, 41, 3]
                && w[28..33] == w[6..11]
                && w[33] == 11
        })
        .unwrap()[6..11]
        .to_vec();
    // Preserve the format address (memory base zero) and replace
    // local.get of the argument pointer with i32.const of the counter.
    // A fresh module now prints the one passed assertion instead of 0.
    let i = bytes
        .windows(17)
        .position(|w| {
            w[0] == 32
                && w[2] == 65
                && w[6..10] == [128, 0, 106, 32]
                && w[11..] == [16, 128, 128, 128, 128, 0]
        })
        .unwrap();
    let fmt = bytes[i + 3..i + 6].to_vec();
    bytes[i..i + 11].copy_from_slice(&[&[65][..], &fmt, &[0, 65], &counter].concat());
    fs::write(path, bytes).unwrap();
    rejects(&dir);
}
