//! The two binaries as a person and CI run them: `hale-release-sign`
//! makes a throwaway key and signs, `hale-verify` answers with its exit
//! codes. Needs the signer, so it runs under `--features sign`:
//!
//! ```text
//! cargo test --release -p hale-verify --features sign
//! ```
#![cfg(feature = "sign")]

use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicUsize, Ordering};

fn scratch(name: &str) -> PathBuf {
    static N: AtomicUsize = AtomicUsize::new(0);
    let d = std::env::temp_dir().join(format!(
        "hale-verify-{name}-{}-{}",
        std::process::id(),
        N.fetch_add(1, Ordering::SeqCst)
    ));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn verify(args: &[&Path]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_hale-verify"))
        .args(args)
        .output()
        .unwrap()
}

fn signer(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_hale-release-sign"))
        .args(args)
        .output()
        .unwrap()
}

fn text(b: &[u8]) -> String {
    String::from_utf8_lossy(b).to_string()
}

#[test]
fn verify_answers_with_its_exit_codes() {
    let d = scratch("exit");
    let prefix = d.join("release");
    let made = signer(&["keygen", prefix.to_str().unwrap()]);
    assert!(made.status.success(), "{}", text(&made.stderr));
    let (key, public) = (d.join("release.pem"), d.join("release.pub.pem"));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            std::fs::metadata(&key).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }
    // keygen never overwrites a key
    assert!(!signer(&["keygen", prefix.to_str().unwrap()])
        .status
        .success());

    let artifact = d.join("hale-v9.9.9-x86_64-unknown-linux-gnu.tar.gz");
    std::fs::write(&artifact, b"not really a tarball").unwrap();
    let signed = signer(&["sign", key.to_str().unwrap(), artifact.to_str().unwrap()]);
    assert!(signed.status.success(), "{}", text(&signed.stderr));
    let sig = d.join("hale-v9.9.9-x86_64-unknown-linux-gnu.tar.gz.sig");

    let ok = verify(&[&public, &artifact, &sig]);
    assert_eq!(ok.status.code(), Some(0), "{}", text(&ok.stderr));
    let line = text(&ok.stdout);
    assert_eq!(line.lines().count(), 1, "{line}");
    assert!(
        line.starts_with("verified ") && line.contains("signed by the release key "),
        "{line}"
    );

    // the key on stdin, as CI hands it the secret
    let mut child = Command::new(env!("CARGO_BIN_EXE_hale-release-sign"))
        .args(["pubkey", "-"])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    use std::io::Write;
    child
        .stdin
        .take()
        .unwrap()
        .write_all(&std::fs::read(&key).unwrap())
        .unwrap();
    let out = child.wait_with_output().unwrap();
    assert_eq!(text(&out.stdout), std::fs::read_to_string(&public).unwrap());

    // 1: other bytes, another key
    let tampered = d.join("tampered");
    let mut b = std::fs::read(&artifact).unwrap();
    b[0] ^= 1;
    std::fs::write(&tampered, b).unwrap();
    let bad = verify(&[&public, &tampered, &sig]);
    assert_eq!(bad.status.code(), Some(1));
    assert!(
        text(&bad.stderr).contains("does not verify"),
        "{}",
        text(&bad.stderr)
    );
    assert!(signer(&["keygen", d.join("other").to_str().unwrap()])
        .status
        .success());
    assert_eq!(
        verify(&[&d.join("other.pub.pem"), &artifact, &sig])
            .status
            .code(),
        Some(1)
    );

    // 2: usage
    assert_eq!(verify(&[&public, &artifact]).status.code(), Some(2));
    // 3: a missing file (a missing signature reads as one)
    let missing = verify(&[&public, &artifact, &d.join("absent.sig")]);
    assert_eq!(missing.status.code(), Some(3));
    assert!(text(&missing.stderr).contains("absent.sig"));
    // 4: a malformed signature, a key that is not the format's
    let malformed = d.join("malformed.sig");
    std::fs::write(&malformed, "mldsa65:00ff\n").unwrap();
    assert_eq!(
        verify(&[&public, &artifact, &malformed]).status.code(),
        Some(4)
    );
    std::fs::write(&malformed, "es256:00ff\n").unwrap();
    assert_eq!(
        verify(&[&public, &artifact, &malformed]).status.code(),
        Some(4)
    );
    assert_eq!(verify(&[&key, &artifact, &sig]).status.code(), Some(4));

    let _ = std::fs::remove_dir_all(&d);
}
