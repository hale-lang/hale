use super::*;
use serde_json::Value;

fn native_metadata(dir: &Path) -> Value {
    assert!(!dir.join("app.build.json").exists());
    let (code, out, err) = run(
        &[
            "verify",
            "main.hl",
            "--lean",
            "pkg",
            "--lean-derive",
            "--lean-artifact",
            "app",
        ],
        dir,
    );
    assert_eq!(code, 0, "{out} {err}");
    let m = manifest(dir);
    let b = &m["build"];
    assert_eq!(b["source"], "artifact");
    assert_eq!(b["sha256"], m["artifact"]["sha256"]);
    for key in ["cpu", "lto", "target", "compiler_version", "llvm_version"] {
        assert_eq!(b.get(key), Some(&Value::Null));
    }
    b.clone()
}

#[test]
fn default_build_uses_only_the_artifacts_tool_metadata() {
    let dir = fixture("recurrence.hl", "build-default");
    let (code, out, err) = run(
        &[&["build", "main.hl", "-o", "app"][..], tuning(true)].concat(),
        &dir,
    );
    assert_eq!(code, 0, "{out} {err}");
    let b = native_metadata(&dir);
    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    {
        // The default follows the host. Compare with the actual ELF,
        // including a missing linker line when GNU ld linked the file.
        use object::{Object, ObjectSection};
        let bytes = fs::read(dir.join("app")).unwrap();
        let file = object::File::parse(bytes.as_slice()).unwrap();
        let comments = file
            .section_by_name(".comment")
            .map(|s| s.data().unwrap())
            .unwrap_or_default();
        let (linkers, compilers): (Vec<_>, Vec<_>) = std::str::from_utf8(comments)
            .unwrap()
            .split(['\0', '\n'])
            .filter(|s| !s.is_empty())
            .partition(|s| s.starts_with("Linker: "));
        let lines: Vec<_> = linkers
            .iter()
            .map(|s| s.trim_start_matches("Linker: "))
            .collect();
        assert_eq!(b["compilers"], serde_json::json!(compilers));
        assert_eq!(b["linker_lines"], serde_json::json!(lines));
        if lines.is_empty() {
            assert!(b["linker"].is_null(), "{b}");
        }
    }
    #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
    {
        assert_eq!(b["linker"]["name"], "ld");
        assert!(b["linker"]["version"].is_string());
    }
    fs::remove_dir_all(dir).unwrap();
}

#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
#[test]
fn lld_build_reports_the_embedded_linker_version() {
    if !std::process::Command::new("ld.lld")
        .arg("--version")
        .output()
        .is_ok_and(|o| o.status.success())
    {
        eprintln!("SKIP: ld.lld unavailable");
        return;
    }
    let dir = fixture("recurrence.hl", "build-lld");
    assert!(crate::hale()
        .current_dir(&dir)
        .env("HALE_NO_LLD", "0")
        .args(["build", "main.hl", "-o", "app"])
        .args(tuning(true))
        .status()
        .unwrap()
        .success());
    let b = native_metadata(&dir);
    assert_eq!(b["linker"]["name"], "ld.lld");
    let version = b["linker"]["version"].as_str().unwrap();
    assert!(
        version.contains("LLD") && version.chars().any(|c| c.is_ascii_digit()),
        "{b}"
    );
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn wasm_fallback_preserves_the_producers_section() {
    // As the other Wasm cases: skip where the Wasm linker is not installed.
    if std::process::Command::new("wasm-ld")
        .arg("--version")
        .output()
        .is_err()
    {
        eprintln!("SKIP: wasm-ld unavailable");
        return;
    }
    let dir = fixture("recurrence.hl", "build-producers");
    let (code, out, err) = run(
        &["build", "main.hl", "--target", "wasm32", "-o", "app.wasm"],
        &dir,
    );
    assert_eq!(code, 0, "{out} {err}");
    assert!(!dir.join("app.wasm.build.json").exists());
    let (code, out, err) = run(
        &[
            "verify",
            "main.hl",
            "--target",
            "wasm32",
            "--lean",
            "pkg",
            "--lean-derive",
            "--lean-artifact",
            "app.wasm",
        ],
        &dir,
    );
    assert_eq!(code, 0, "{out} {err}");
    let m = manifest(&dir);
    let b = &m["build"];
    assert_eq!(b["source"], "artifact");
    assert!(
        b["producers"].as_array().unwrap().iter().any(|item| {
            item["field"] == "processed-by"
                && item["name"].as_str().unwrap().contains("clang")
                && item["version"].is_string()
        }),
        "{b}"
    );
    assert!(b["cpu"].is_null() && b["lto"].is_null());
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn artifact_build_follows_the_digest_without_changing_the_proof() {
    let dir = fixture("recurrence.hl", "build-record");
    let (code, out, err) = run(
        &[
            &["build", "main.hl", "--build-record", "-o", "app.bin"][..],
            tuning(true),
        ]
        .concat(),
        &dir,
    );
    assert_eq!(code, 0, "{out} {err}");
    let path = dir.join("app.bin.build.json");
    let record: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    let digest: String = openssl::sha::sha256(&fs::read(dir.join("app.bin")).unwrap())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    assert_eq!(record["sha256"], digest);
    assert_eq!(record["source"], "sidecar");
    assert_eq!(record["compiler_version"], env!("CARGO_PKG_VERSION"));
    assert!(record["llvm_version"].as_str().unwrap().starts_with("18."));
    assert_eq!(record["lto"], "off");
    assert_eq!(record["c_compiler"]["name"], "clang");
    for tool in ["c_compiler", "linker"] {
        assert!(!record[tool]["name"].as_str().unwrap().is_empty());
        assert!(!record[tool]["version"].as_str().unwrap().is_empty());
    }
    if cfg!(all(target_os = "linux", target_arch = "x86_64")) {
        assert_eq!(record["cpu"], "x86-64-v3");
        assert!(record["target"].as_str().unwrap().starts_with("x86_64-"));
    }

    let verify = |mode: &str| {
        let (code, out, err) = run(
            &[
                "verify",
                "main.hl",
                mode,
                "pkg",
                "--lean-derive",
                "--lean-artifact",
                "app.bin",
            ],
            &dir,
        );
        assert_eq!(code, 0, "{out} {err}");
        manifest(&dir)
    };
    let mut expected = verify("--lean");
    assert_eq!(expected["build"], record);
    assert_eq!(expected["artifact"]["sha256"], digest);
    // An existing package stays fresh when only provenance disappears.
    fs::remove_file(&path).unwrap();
    assert_eq!(verify("--lean-check"), expected);
    let fallback = verify("--lean");
    assert_eq!(fallback["build"]["source"], "artifact");
    assert_eq!(fallback["build"]["sha256"], digest);
    assert!(fallback["build"]["cpu"].is_null() && fallback["build"]["lto"].is_null());
    expected["build"] = fallback["build"].clone();
    assert_eq!(fallback, expected);
    let mut stale = record;
    stale["sha256"] = Value::String("0".repeat(64));
    fs::write(&path, stale.to_string()).unwrap();
    assert_eq!(verify("--lean"), expected);
    fs::write(&path, "{").unwrap();
    assert_eq!(verify("--lean"), expected);
    fs::remove_dir_all(dir).unwrap();
}

#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
#[test]
fn refused_artifact_names_the_build_linker() {
    if lake().is_none() {
        eprintln!("SKIP: lake unavailable");
        return;
    }
    let dir = fixture("recurrence.hl", "build-refusal");
    for name in ["plain", "recorded"] {
        let mut cmd = crate::hale();
        cmd.current_dir(&dir)
            .env("HALE_NO_LLD", "1")
            .args(["build", "main.hl", "-o", name])
            .args(tuning(true));
        if name == "recorded" {
            cmd.arg("--build-record");
        }
        assert!(cmd.status().unwrap().success());
    }
    // A different expected result keeps this a refusal even when the
    // command decoder learns the system linker's TLS sequence.
    let source = dir.join("main.hl");
    let src = fs::read_to_string(&source)
        .unwrap()
        .replace("units(5, 3, 2)", "units(5, 3, 3)");
    fs::write(source, src).unwrap();
    for name in ["plain", "recorded"] {
        let (code, out, err) = run(
            &[
                "verify",
                "main.hl",
                "--lean",
                "pkg",
                "--lean-derive",
                "--lean-artifact",
                name,
                "--check-lean",
                "pkg",
            ],
            &dir,
        );
        assert_ne!(code, 0, "{out} {err}");
        let m = manifest(&dir);
        let ld = &m["build"]["linker"];
        assert!(err.contains("artifact proof refused"), "{err}");
        if name == "recorded" {
            assert_eq!(m["build"]["source"], "sidecar");
            assert_eq!(ld["name"], "ld");
            assert!(err.contains(ld["version"].as_str().unwrap()), "{err}");
        } else {
            assert_eq!(m["build"]["source"], "artifact");
            assert!(ld.is_null());
            assert!(err.contains("No linker line in ELF .comment"), "{err}");
        }
        // The report states what was observed. It recommends no linker:
        // the binary computes 17 and the source now expects 18 under any link.
        assert!(!err.contains("checked only for"), "{err}");
    }
    fs::remove_dir_all(dir).unwrap();
}

#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
mod native {
    use super::*;
    use std::os::unix::fs::PermissionsExt;
    use std::process::Command;
    use std::time::{Duration, Instant};

    // A child-only compiler shim distinguishes two releases and gives
    // the concurrency test a barrier during the linker version probe.
    fn build(dir: &Path, version: &str, cpu: &str) -> Command {
        let clang = dir.join("clang");
        if !clang.exists() {
            fs::write(
                &clang,
                r#"#!/bin/sh
case "$1" in
  --version) echo "clang $RELEASE"; exit 0 ;;
  -c) touch "compiled-$RELEASE" ;;
  -Wl,--version)
    if test "$PAUSE" = yes; then
      touch waiting
      for i in $(seq 1 600); do
        test -f resume && break
        sleep 0.1
      done
    fi ;;
esac
PATH=${PATH#*:} exec clang "$@"
"#,
            )
            .unwrap();
            fs::set_permissions(clang, fs::Permissions::from_mode(0o755)).unwrap();
        }
        let mut cmd = crate::hale();
        let path = std::env::var_os("PATH").unwrap();
        let paths = std::iter::once(dir.to_owned()).chain(std::env::split_paths(&path));
        cmd.current_dir(dir)
            .env("PATH", std::env::join_paths(paths).unwrap())
            .env("RELEASE", version)
            .env("PAUSE", "no")
            .env("HALE_NO_LLD", "1")
            .env("XDG_CACHE_HOME", dir.join("cache"))
            .args([
                "build",
                "main.hl",
                "--build-record",
                "-o",
                "app",
                "--target-cpu",
                cpu,
            ]);
        cmd
    }

    #[test]
    fn runtime_cache_follows_the_recorded_compiler() {
        let dir = fixture("recurrence.hl", "build-compiler");
        for release in ["one", "two"] {
            assert!(build(&dir, release, "portable").status().unwrap().success());
            let record: Value =
                serde_json::from_slice(&fs::read(dir.join("app.build.json")).unwrap()).unwrap();
            assert_eq!(record["c_compiler"]["version"], format!("clang {release}"));
            assert!(dir.join(format!("compiled-{release}")).exists());
        }
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn competing_builds_publish_the_winning_artifacts_own_record() {
        let dir = fixture("recurrence.hl", "build-race");
        let mut first = build(&dir, "one", "portable")
            .env("PAUSE", "yes")
            .spawn()
            .unwrap();
        let start = Instant::now();
        while !dir.join("waiting").exists() {
            assert!(
                first.try_wait().unwrap().is_none() && start.elapsed() < Duration::from_secs(60)
            );
            std::thread::sleep(Duration::from_millis(20));
        }
        let second = build(&dir, "one", "x86-64").status().unwrap();
        let output = dir.join("app");
        let second_bytes = fs::read(&output).unwrap();
        fs::write(dir.join("resume"), "").unwrap();
        assert!(second.success() && first.wait().unwrap().success());
        let bytes = fs::read(output).unwrap();
        let record: Value =
            serde_json::from_slice(&fs::read(dir.join("app.build.json")).unwrap()).unwrap();
        let sha: String = openssl::sha::sha256(&bytes)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        assert_eq!(record["sha256"], sha);
        assert_eq!(
            record["cpu"],
            if bytes == second_bytes {
                "x86-64"
            } else {
                "x86-64-v3"
            }
        );
        fs::remove_dir_all(dir).unwrap();
    }
}
