//! GH #2259 — a locus built inside another one's literal is the holder's,
//! across an import as in one file.
//!
//! `make` returns an `Outer` holding an `Inner`. Handed by name (`let i =
//! lib::Inner { … }; lib::Outer { inner: i }`), the `Inner` is `make`'s,
//! reclaimed when it returns, and the check refuses it, an imported
//! `Outer` included (`check_borrow_lifetime.rs`). Built in the literal,
//! it is `Outer`'s: these run that shape under AddressSanitizer, from an
//! imported seed and, as the control, from one file, with the frame's
//! arena churned between the return and the read.

use std::process::Command;

#[path = "support/harness.rs"]
mod harness;
#[path = "support/build.rs"]
mod build_opts;

const LIB: &str = r#"locus Inner {
    params { name: String = ""; }
    fn say() -> String { return "inner " + self.name; }
}
locus Outer {
    params { inner: Inner; tag: String = ""; }
    fn show() -> String { return self.tag + ": " + self.inner.say(); }
}
"#;

const CHURN_AND_READ: &str = r#"fn main() {
    let o = make("a");
    let mut k = 0;
    while k < 1000 { let junk = "x" + to_string(k); k = k + 1; }
    println(o.show());
}
"#;

/// Build the seed at `entry` under ASan, run it, and hand back its stdout
/// after checking the sanitizer reported nothing.
fn run_asan(entry: &std::path::Path, name: &str) -> String {
    let bin = harness::unique_bin(name);
    let options = hale_codegen::BuildOptions { asan: true, ..build_opts::options() };
    build_opts::build_seed_dir(entry, &bin, &options).expect("asan build");
    let image = std::fs::read(&bin).expect("read the built binary");
    assert!(image.windows(11).any(|w| w == b"__asan_init"), "the build carries no ASan runtime");
    let out = Command::new(&bin).env("ASAN_OPTIONS", harness::ASAN_LEAKS).output().expect("run");
    let _ = std::fs::remove_file(&bin);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success() && !stderr.contains("AddressSanitizer"), "{stderr}");
    String::from_utf8_lossy(&out.stdout).to_string()
}

#[test]
fn an_imported_holder_owns_the_locus_built_in_its_literal() {
    let dir = harness::unique_dir("borrow_xseed");
    std::fs::create_dir_all(dir.join("lib")).unwrap();
    std::fs::write(dir.join("lib/lib.hl"), LIB).unwrap();
    let main = format!(
        "import \"lib\" as lib;\nfn make(tag: String) -> lib::Outer {{\n    return lib::Outer {{ inner: lib::Inner {{ name: \"built in make \" + tag }}, tag: tag }};\n}}\n{CHURN_AND_READ}"
    );
    std::fs::write(dir.join("main.hl"), main).unwrap();
    let out = run_asan(&dir.join("main.hl"), "borrow_xseed_bin");
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(out.trim(), "a: inner built in make a");
}

#[test]
fn a_holder_in_one_file_owns_the_locus_built_in_its_literal() {
    let dir = harness::unique_dir("borrow_same_file");
    let main = format!(
        "{LIB}fn make(tag: String) -> Outer {{\n    return Outer {{ inner: Inner {{ name: \"built in make \" + tag }}, tag: tag }};\n}}\n{CHURN_AND_READ}"
    );
    std::fs::write(dir.join("main.hl"), main).unwrap();
    let out = run_asan(&dir.join("main.hl"), "borrow_same_file_bin");
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(out.trim(), "a: inner built in make a");
}
