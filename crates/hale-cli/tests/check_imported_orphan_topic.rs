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

// ---- GH #2207 part 2: a count claim answers rule 9 ------------------------

/// The app's main with `claim` in its `claims { }` block, and the issue's
/// program otherwise (`extra` added to the locus).
fn app_claiming(claim: &str, extra: &str) -> String {
    APP.replace("main locus App {\n", &format!("main locus App {{\n    claims {{ {claim} }}\n{extra}"))
}

fn seed_with(tag: &str, lib: &str, apps: &[(&str, &str)]) -> PathBuf {
    let d = std::env::temp_dir().join(format!("hale_orphan_import_{}_{}", std::process::id(), tag));
    let _ = std::fs::remove_dir_all(&d);
    let mut files: Vec<(String, String)> = vec![("lib/lib.hl".to_string(), lib.to_string())];
    files.extend(apps.iter().map(|(dir, src)| (format!("{dir}/main.hl"), src.to_string())));
    for (rel, src) in files {
        let f = d.join(rel);
        std::fs::create_dir_all(f.parent().unwrap()).unwrap();
        std::fs::write(f, src).unwrap();
    }
    d
}

/// A `count subscribers(topic T) == 0` in force says T goes unsubscribed:
/// rule 9 does not warn for it, in any of the three commands.
#[test]
fn a_count_claim_admitting_no_subscriber_answers_the_warning() {
    let d = seed_with("eq0", LIB, &[("app", &app_claiming("quiet: count subscribers(topic lib::Optional) == 0;", ""))]);
    let app = d.join("app");
    let bin = d.join("app.bin");
    for args in [vec!["check"], vec!["verify"], vec!["build", "-o", bin.to_str().unwrap()]] {
        let (ok, out) = hale(&args, &app);
        assert!(ok && !out.contains("has no subscriber") && !out.contains("violated"), "{args:?}:\n{out}");
    }
    let _ = std::fs::remove_dir_all(&d);
}

/// The claim is judged as a claim: a subscriber to a topic claimed `== 0`
/// violates it.
#[test]
fn a_subscriber_to_a_topic_claimed_unsubscribed_violates_the_claim() {
    let src = app_claiming(
        "quiet: count subscribers(topic lib::Optional) == 0;",
        "    bus { subscribe lib::Optional as on_note; }\n    fn on_note(n: lib::Note) { println(n.n); }\n",
    );
    let d = seed_with("eq0_sub", LIB, &[("app", &src)]);
    let (ok, out) = hale(&["check"], &d.join("app"));
    let _ = std::fs::remove_dir_all(&d);
    assert!(!ok && out.contains("claim `quiet` violated") && out.contains("claim requires == 0"), "{out}");
}

/// A range that excludes zero answers nothing: rule 9 warns, and the claim
/// is judged as usual (here nothing subscribes, so it is violated too).
#[test]
fn a_count_claim_requiring_a_subscriber_still_warns() {
    let d = seed_with("ge1", LIB, &[("app", &app_claiming("wanted: count subscribers(topic lib::Optional) >= 1;", ""))]);
    let (ok, out) = hale(&["check"], &d.join("app"));
    let _ = std::fs::remove_dir_all(&d);
    assert!(!ok && out.contains(WARNING) && out.contains("claim `wanted` violated"), "{out}");
}

/// A library states it once, in its own top-level claims, which travel with
/// its import: every program importing it is quiet, and the library
/// verified on its own still holds the claim.
#[test]
fn a_librarys_own_claim_quiets_every_importer() {
    let lib = format!("{LIB}\nclaims {{\n    optional_topic: count subscribers(topic Optional) >= 0;\n}}\n");
    let other = APP.replace("main locus App", "main locus Other").replace("App { }", "Other { }");
    let d = seed_with("lib_ge0", &lib, &[("app", APP), ("other", &other)]);
    for dir in ["app", "other"] {
        for verb in ["check", "verify"] {
            let (ok, out) = hale(&[verb], &d.join(dir));
            assert!(ok && !out.contains("has no subscriber"), "{dir} {verb}:\n{out}");
        }
    }
    let (ok, out) = hale(&["verify"], &d.join("lib"));
    let _ = std::fs::remove_dir_all(&d);
    assert!(ok, "the library alone:\n{out}");
}

/// An imported application's main is judged in its own world: a peer's
/// `count subscribers(topic lib::Optional) >= 0` is the peer's law, not
/// this program's, so this program's warning stands (review of #2262).
#[test]
fn an_imported_applications_claim_answers_nothing_here() {
    let peer = "import \"../lib\" as lib;\n\nmain locus Peer {\n    claims { peer_optional: count subscribers(topic lib::Optional) >= 0; }\n    params { n: Int = 0; }\n}\n\nfn main() { Peer { }; }\n";
    let app = APP.replace("import \"../lib\" as lib;\n", "import \"../lib\" as lib;\nimport \"../peer\" as peer;\n");
    let d = seed_with("peer_claim", LIB, &[("peer", peer), ("app", &app)]);
    let (ok, out) = hale(&["verify"], &d.join("app"));
    let _ = std::fs::remove_dir_all(&d);
    assert!(!ok && out.contains(WARNING), "the app's own orphan, warned however a peer claims it:\n{out}");
}

/// A library's `>= 0` over a topic nothing declares is still refused, at
/// the claim: a claim that can only hold asks the check for no model, and
/// one naming no topic is not one of those.
#[test]
fn a_librarys_claim_over_an_undeclared_topic_is_refused() {
    let lib = format!("{LIB}\nclaims {{\n    optional_topic: count subscribers(topic Nope) >= 0;\n}}\n");
    let d = seed_with("lib_unknown", &lib, &[("app", APP)]);
    let (ok, out) = hale(&["check"], &d.join("app"));
    let _ = std::fs::remove_dir_all(&d);
    assert!(!ok && out.contains("claim `optional_topic` names topic `Nope`, which is never declared"), "{out}");
}
