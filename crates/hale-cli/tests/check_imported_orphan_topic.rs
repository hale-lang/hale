//! GH #2207 (part 1): rule 9's "published but has no subscriber" is the
//! same in `hale check`, `hale verify` and `hale build` when the topic is
//! declared and published in an imported seed.
//!
//! `check` and `verify` drop the advisories located in a seed the target
//! does not own (library internals it cannot edit from here); `build`
//! reports them. Rule 9 judges the whole program's wiring, so a topic an
//! imported seed publishes and nothing in the program subscribes to is the
//! program's to answer, and all three report it. The library checked on
//! its own is still a library: no entry, no closed world, no warning.

use std::path::{Path, PathBuf};
use std::process::Command;

const LIB: &str = r#"type Note { n: Int = 0; }

topic Optional {
    payload: Note;
    subject: "lib.optional";
}

locus Source {
    params { on: Bool = false; }
    bus { publish Optional; }
    fn poke() { if self.on { Optional <- Note { n: 1 }; } }
}
"#;

const APP: &str = r#"import "../lib" as lib;

main locus App {
    params { s: lib::Source = lib::Source { }; }
    run() { self.s.poke(); }
}

fn main() { App { }; }
"#;

/// The control: the program subscribes to the library's topic.
const APP_SUBSCRIBES: &str = r#"import "../lib" as lib;

main locus App {
    params { s: lib::Source = lib::Source { }; }
    bus { subscribe lib::Optional as on_note; }
    fn on_note(n: lib::Note) { println(n.n); }
    run() { self.s.poke(); }
}

fn main() { App { }; }
"#;

const WARNING: &str = "warning: bus topic `lib::Optional` is published but has no subscriber";

fn seed(tag: &str, app: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("hale_orphan_import_{}_{}", std::process::id(), tag));
    let _ = std::fs::remove_dir_all(&d);
    for (rel, src) in [("lib/lib.hl", LIB), ("app/main.hl", app)] {
        let f = d.join(rel);
        std::fs::create_dir_all(f.parent().unwrap()).unwrap();
        std::fs::write(f, src).unwrap();
    }
    d
}

/// `hale <verb> <target>`: (succeeded, stdout + stderr).
fn hale(args: &[&str], target: &Path) -> (bool, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_hale")).args(args).arg(target).output().expect("hale");
    (out.status.success(), format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr)))
}

#[test]
fn check_verify_and_build_agree_on_an_imported_seeds_orphan_topic() {
    let d = seed("orphan", APP);
    let app = d.join("app");
    let bin = d.join("app.bin");
    let (ok, check) = hale(&["check"], &app);
    assert!(ok && check.contains(WARNING), "check reports it, and a warning fails nothing:\n{check}");
    let (ok, verify) = hale(&["verify"], &app);
    assert!(!ok && verify.contains(WARNING), "verify reports it, and gates on it:\n{verify}");
    let (ok, build) = hale(&["build", "-o", &bin.to_string_lossy()], &app);
    assert!(ok && build.contains(WARNING), "build reports it:\n{build}");
    // one finding, at the same place in all three
    let at = |out: &str| out.lines().find(|l| l.contains(WARNING)).map(|l| l.split(": warning").next().unwrap_or("").to_string());
    assert_eq!(at(&check), at(&build));
    assert_eq!(at(&verify), at(&build));
    assert!(at(&build).is_some_and(|l| l.ends_with("lib/lib.hl:10:11")), "at the library's publish: {:?}", at(&build));
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn a_program_that_subscribes_hears_nothing() {
    let d = seed("subscribed", APP_SUBSCRIBES);
    let app = d.join("app");
    for verb in ["check", "verify"] {
        let (ok, out) = hale(&[verb], &app);
        assert!(ok && !out.contains("is published but has no subscriber"), "{verb}:\n{out}");
    }
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn the_library_checked_alone_is_a_library() {
    let d = seed("alone", APP);
    let (ok, out) = hale(&["verify"], &d.join("lib"));
    assert!(ok && !out.contains("has no subscriber"), "no entry, no closed world:\n{out}");
    let _ = std::fs::remove_dir_all(&d);
}
