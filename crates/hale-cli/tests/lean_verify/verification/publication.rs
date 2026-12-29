//! Publication exercises the build gate end to end, including the two
//! independent checkers. The ordinary package tests also keep testing
//! the individual root sets and the unchanged model-only accounting.
use super::*;
use std::process::Command;

fn publish(dir: &Path, wasm: bool, result: i64) {
    let app = if wasm { "app.wasm" } else { "app" };
    let mut args = vec!["build", "--verified-command", "0", "main.hl", "-o", app];
    if wasm {
        args.extend(["--target", "wasm32"]);
    } else {
        args.extend(tuning(true));
    }
    let (code, out, err) = run(&args, dir);
    assert_eq!(code, 0, "{out} {err}");
    let record: serde_json::Value =
        serde_json::from_slice(&fs::read(dir.join(format!("{app}.build.json"))).unwrap()).unwrap();
    let digest = openssl::sha::sha256(&fs::read(dir.join(app)).unwrap())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<String>();
    assert_eq!(record["sha256"], digest);
    assert!(
        err.contains("verified command 0:")
            && err.contains(&digest)
            && err.contains("command_prints")
            && err.contains("leanchecker + lean4lean"),
        "{err}"
    );
    if wasm {
        wasm_structural::execute(dir, result, 0);
    } else {
        assert_eq!(
            programs::execute(dir, app),
            (Some(0), format!("{result}\n"))
        );
    }
}

#[test]
fn native_expression() {
    if lake().is_some() {
        publish(&fixture("expression.hl", "publish-expression"), false, 17);
    }
}

#[test]
fn wasm_expression() {
    if wasm_structural::available() {
        publish(
            &fixture("expression.hl", "publish-expression-wasm"),
            true,
            17,
        );
    }
}

#[test]
fn negative_freight_invoice() {
    if lake().is_some() {
        publish(&fixture("freight.hl", "publish-freight"), false, -464);
    }
}

#[test]
fn negative_wasm_weight() {
    if wasm_structural::available() {
        let dir = scratch("publish-weights");
        fs::copy(
            repo().join("tests/lean/regressions/wasm-weights.hl"),
            dir.join("main.hl"),
        )
        .unwrap();
        publish(&dir, true, -13);
    }
}

fn previous(dir: &Path) {
    assert_eq!(fs::read(dir.join("app")).unwrap(), b"previous");
    assert_eq!(
        fs::read(dir.join("app.build.json")).unwrap(),
        b"original record"
    );
    assert!(!fs::read_dir(dir)
        .unwrap()
        .flatten()
        .any(|d| d.file_name().to_string_lossy().starts_with(".hale-build-")));
}

#[test]
fn absent_or_unrelated_commands_preserve_the_previous_output() {
    let dir = fixture("expression.hl", "publish-refused");
    let path = dir.join("main.hl");
    let source = fs::read_to_string(&path).unwrap();
    fs::write(dir.join("app"), b"previous").unwrap();
    fs::write(dir.join("app.build.json"), b"original record").unwrap();
    let prefix = source.split_once("    std::test::assert").unwrap().0;
    for (n, program) in [
        ("1", source.clone()),
        // A print without the member, so only sourcePrinted is available.
        ("0", format!("{prefix}    println(interpret(t));\n}}\n")),
        // Even when the assertion mentions the member and the answer is
        // identical, a reference call / constant is not a member print.
        (
            "0",
            programs::edit(
                &source,
                &[("println(compiled(t))", "println(interpret(t))")],
            ),
        ),
        (
            "0",
            programs::edit(&source, &[("println(compiled(t))", "println(17)")]),
        ),
        ("0", source.replace("    println(compiled(t));\n", "")),
    ] {
        fs::write(&path, program).unwrap();
        let (code, out, err) = run(
            &[
                &["build", "main.hl", "--verified-command", n, "-o", "app"][..],
                tuning(true),
            ]
            .concat(),
            &dir,
        );
        assert_ne!(code, 0, "{out} {err}");
        assert!(err.contains("--verified-command refused"), "{out} {err}");
        previous(&dir);
    }
    // The same source without a print remains a legal ordinary build.
    let (code, out, err) = run(&["build", "main.hl", "-o", "ordinary"], &dir);
    assert_eq!(code, 0, "{out} {err}");
    assert!(dir.join("ordinary").is_file());
    assert!(!dir.join("ordinary.build.json").exists());
}

// Use real proofs and replayers. Simulate a replacement after the last
// checker completes, when even a previously audited digest would be stale.
#[cfg(unix)]
#[test]
fn swapped_file_after_replay_cannot_be_published() {
    use std::os::unix::fs::PermissionsExt;
    let Some(real) = lake() else { return };
    let dir = fixture("expression.hl", "publish-swapped");
    fs::write(dir.join("app"), b"previous").unwrap();
    fs::write(dir.join("app.build.json"), b"original record").unwrap();
    // A second live binary, printing exactly the same line from different inputs.
    let source = fs::read_to_string(dir.join("main.hl")).unwrap();
    let other = programs::edit(&source, &[("Num(6)", "Num(7)"), ("Num(4)", "Num(3)")]);
    fs::write(dir.join("other.hl"), other).unwrap();
    let (code, out, err) = run(
        &[&["build", "other.hl", "-o", "other"][..], tuning(true)].concat(),
        &dir,
    );
    assert_eq!(code, 0, "{out} {err}");
    assert_eq!(programs::execute(&dir, "other"), (Some(0), "17\n".into()));
    let shim = dir.join("lake");
    fs::write(
        &shim,
        r#"#!/bin/sh
set -eu
"$REAL_LAKE" "$@"
if [ "$1" = env ] && [ "$2" = lean4lean ]; then
  cp "$OTHER_ARTIFACT" ../../app
fi
"#,
    )
    .unwrap();
    fs::set_permissions(&shim, fs::Permissions::from_mode(0o755)).unwrap();
    let path = std::env::var_os("PATH").unwrap();
    let path =
        std::env::join_paths(std::iter::once(dir.clone()).chain(std::env::split_paths(&path)))
            .unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_hale"))
        .args(["build", "main.hl", "-o", "app", "--verified-command", "0"])
        .args(tuning(true))
        .current_dir(&dir)
        .env("REAL_LAKE", real)
        .env("OTHER_ARTIFACT", dir.join("other"))
        .env("PATH", path)
        .output()
        .unwrap();
    assert!(!output.status.success());
    let err = String::from_utf8_lossy(&output.stderr);
    assert!(err.contains("verified command artifact changed"), "{err}");
    previous(&dir);
}

#[test]
fn exactly_one_ordinal_and_only_for_build() {
    let dir = fixture("expression.hl", "publish-flags");
    for args in [
        &["build", "main.hl", "--verified-command"][..],
        &["build", "main.hl", "--verified-command", "-1"],
        &[
            "build",
            "--verified-command",
            "0",
            "main.hl",
            "--verified-command",
            "0",
        ],
        &["run", "--verified-command", "0", "main.hl"],
    ] {
        let (code, out, err) = run(args, &dir);
        assert_eq!(code, 2, "{out} {err}");
        assert!(err.contains("--verified-command"), "{out} {err}");
    }
}
