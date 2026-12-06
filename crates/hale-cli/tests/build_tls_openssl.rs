//! `hale build` of a program that uses `std::io::tls`, against the OpenSSL
//! it links (spec/stdlib.md § std::io::tls): before 3.5, which has no
//! ML-KEM, one warning naming the version and saying the hybrid key
//! exchange is unavailable; a refusal, at the literal, when the program's
//! `std::io::tls::Options` requires an ML-KEM group by name. A program
//! that names no `std::io::tls` hears nothing, and from 3.5 on neither
//! does one that does.

use std::path::{Path, PathBuf};
use std::process::Command;

/// A per-test scratch directory, removed on drop.
struct Scratch(PathBuf);

impl Scratch {
    fn new(tag: &str) -> Scratch {
        let dir = std::env::temp_dir().join(format!("hale_build_tls_{}_{}", std::process::id(), tag));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("scratch dir");
        Scratch(dir)
    }

    fn file(&self, name: &str, text: &str) -> PathBuf {
        let p = self.0.join(name);
        std::fs::write(&p, text).expect("write the program");
        p
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// `hale build <src> -o <out>`: its exit code and stderr.
fn build(src: &Path, out: &Path) -> (i32, String) {
    let o = Command::new(env!("CARGO_BIN_EXE_hale"))
        .arg("build")
        .arg(src)
        .arg("-o")
        .arg(out)
        .output()
        .expect("run hale");
    (o.status.code().unwrap_or(-1), String::from_utf8_lossy(&o.stderr).into_owned())
}

/// The OpenSSL a native build links, as the build asks it.
fn linked(cache: &Path) -> hale_codegen::openssl_probe::LinkedOpenSsl {
    hale_codegen::openssl_probe::linked_openssl(&hale_codegen::BuildOptions::new(cache.to_path_buf()))
        .expect("the linked OpenSSL answers the probe")
}

const WARNING: &str = "warning: this program uses std::io::tls and links ";

#[test]
fn a_tls_program_is_warned_once_before_openssl_3_5_and_others_are_not() {
    let s = Scratch::new("warn");
    let linked = linked(&s.0.join("cache"));
    let tls = s.file(
        "tls.hl",
        "fn main() {\n    let h = std::io::tls::connect(\"localhost\", 1) or -1;\n    println(f\"{h}\");\n}\n",
    );
    let (code, err) = build(&tls, &s.0.join("tls"));
    assert_eq!(code, 0, "{err}");
    if linked.has_mlkem() {
        assert!(!err.contains(WARNING), "{} has ML-KEM: {err}", linked.text);
    } else {
        assert_eq!(err.matches(WARNING).count(), 1, "one warning: {err}");
        assert!(err.contains(&linked.text), "names the version ({}): {err}", linked.text);
        assert!(err.contains("X25519MLKEM768) is unavailable"), "{err}");
        assert!(err.contains("fall back to X25519 and P-256"), "{err}");
    }
    // an optional ML-KEM group is no refusal
    let optional = s.file(
        "optional.hl",
        "fn main() {\n    let o = std::io::tls::Options { groups: \"?X25519MLKEM768:X25519\" };\n    \
         let h = std::io::tls::connect_with(\"localhost\", 1, o) or -1;\n    println(f\"{h}\");\n}\n",
    );
    let (code, err) = build(&optional, &s.0.join("optional"));
    assert_eq!(code, 0, "{err}");
    assert_eq!(err.matches(WARNING).count(), usize::from(!linked.has_mlkem()), "{err}");
    // no TLS, no word of it
    let plain = s.file("plain.hl", "fn main() {\n    println(\"x\");\n}\n");
    let (code, err) = build(&plain, &s.0.join("plain"));
    assert_eq!(code, 0, "{err}");
    assert!(!err.contains("std::io::tls"), "{err}");
}

#[test]
fn an_options_literal_that_requires_ml_kem_is_refused_before_openssl_3_5() {
    let s = Scratch::new("refuse");
    let linked = linked(&s.0.join("cache"));
    let src = s.file(
        "pq.hl",
        "fn main() {\n    let o = std::io::tls::Options { groups: \"X25519MLKEM768:X25519\" };\n    \
         let h = std::io::tls::connect_with(\"localhost\", 1, o) or -1;\n    println(f\"{h}\");\n}\n",
    );
    let out = s.0.join("pq");
    let (code, err) = build(&src, &out);
    if linked.has_mlkem() {
        assert_eq!(code, 0, "{} has ML-KEM: {err}", linked.text);
        return;
    }
    assert_eq!(code, 1, "{err}");
    assert!(err.contains("pq.hl:2:"), "at the literal: {err}");
    assert!(err.contains("the TLS group `X25519MLKEM768` is not available in the linked"), "{err}");
    assert!(err.contains(&linked.text), "{err}");
    assert!(err.contains("`?X25519MLKEM768`"), "names the way out: {err}");
    assert!(!out.exists(), "nothing was built");
}
