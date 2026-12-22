//! The system linker leaves `main` reading thread-local runtime state
//! through the GOT, where LLD writes a fixed offset. A Lean job without
//! `ld.lld` built this way, and the native command proofs were refused.
use super::*;

#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
#[test]
fn a_system_linker_build_checks_its_command_proof() {
    if lake().is_none() {
        return;
    }
    let dir = fixture("recurrence.hl", "system-linker");
    let build = super::super::hale()
        .args(["build", "main.hl", "--target-cpu", "portable", "-o", "app"])
        .env("HALE_NO_LLD", "1")
        .current_dir(&dir)
        .output()
        .unwrap();
    assert!(
        build.status.success(),
        "{}",
        String::from_utf8_lossy(&build.stderr)
    );
    // LLD names itself in `.comment`. The system linker does not.
    let bytes = fs::read(dir.join("app")).unwrap();
    assert!(!bytes.windows(8).any(|w| w == b"Linker: "));
    let (code, out, err) = run(
        &[
            "verify",
            "main.hl",
            "--lean",
            "pkg",
            "--lean-derive",
            "--lean-artifact",
            "app",
            "--check-lean",
            "pkg",
        ],
        &dir,
    );
    assert_eq!(code, 0, "{out} {err}");
    assert_eq!(
        manifest(&dir)["artifact"]["command"]["theorem"],
        "command_checked"
    );
}
