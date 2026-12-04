//! `hale check --adopt <constitution>`: a constitution adopted into the
//! entry's `main locus` for one check, from outside its source, as an
//! environment's `constitution = …` is (spec/verification.md § Adopting
//! from outside the source). `std::law::Standard` is the stdlib's: its
//! one clause, `logs_structured`, says a program reaches no write to
//! standard output or standard error except through `std::log`.

use std::path::{Path, PathBuf};
use std::process::Command;

/// A served program whose handler writes a bare line.
const BARE: &str = "\
api Desk {
    rpc Counter::bump;
}

locus Counter {
    params { log: std::log::Logger = std::log::Logger { name: \"counter\" }; }
    fn bump(n: Int) -> Int {
        println(\"bumped \", n);
        return n + 1;
    }
}

main locus App {
    params {
        counter: Counter = Counter { };
        f: std::api::test::Rpc = std::api::test::Rpc { };
        h: api::Exposure = api::serve(Desk, self.f, as: \"desk\", receivers: { Counter: self.counter }, bound: 8, on_full: refuse);
    }
}

fn main() { App { }; }
";

const VIOLATED: &str = "claim `logs_structured` violated: `program` reaches `effects(stdio)` — witness: `Counter::bump`";

/// The same program logging through its logger.
fn logged() -> String {
    BARE.replace("println(\"bumped \", n);", "self.log.info(\"bumped\");")
}

fn scratch(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("hale_check_adopt_{}_{}", std::process::id(), tag));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn seed(tag: &str, text: &str, manifest: Option<&str>) -> PathBuf {
    let d = scratch(tag);
    std::fs::write(d.join("main.hl"), text).unwrap();
    if let Some(m) = manifest {
        std::fs::write(d.join("hale.toml"), m).unwrap();
    }
    d
}

fn check(seed: &Path, args: &[&str]) -> (bool, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_hale"))
        .arg("check")
        .arg(seed)
        .args(args)
        .current_dir(Path::new("/"))
        .output()
        .expect("hale");
    (out.status.success(), format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr)))
}

#[test]
fn the_standard_law_refuses_a_served_program_writing_a_bare_line() {
    let d = seed("bare", BARE, None);
    let (ok, out) = check(&d, &["--adopt", "std::law::Standard"]);
    assert!(!ok, "{out}");
    assert_eq!(out.matches(VIOLATED).count(), 1, "{out}");
    assert!(out.contains("the forbidden destination `Counter` is declared here"), "{out}");
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn a_program_logging_through_its_logger_holds_the_standard_law() {
    // the stdlib's own lines (a listener that cannot bind, a ready
    // signal) are written through `std::log`, so a served program
    // reaches no bare write through them
    let d = seed("logged", &logged(), None);
    let (ok, out) = check(&d, &["--adopt", "std::law::Standard"]);
    assert!(ok, "{out}");
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn a_program_that_adopts_nothing_is_unaffected() {
    let d = seed("none", BARE, None);
    let (ok, out) = check(&d, &[]);
    assert!(ok, "{out}");
    assert!(!out.contains("logs_structured"), "{out}");
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn an_unknown_stdlib_constitution_is_refused_by_name() {
    let d = seed("unknown", BARE, None);
    let (ok, out) = check(&d, &["--adopt", "std::law::Lenient"]);
    assert!(!ok, "{out}");
    assert!(out.contains("no stdlib constitution `std::law::Lenient`: the stdlib declares std::law::Standard"), "{out}");
    let (ok, out) = check(&d, &["--adopt", "Lenient"]);
    assert!(!ok, "{out}");
    assert!(out.contains("unknown constitution `Lenient`"), "{out}");
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn the_same_constitution_from_the_flag_and_the_manifest_is_one_adoption() {
    let manifest = "[claims]\nno_base = true\n\n[environments.prod]\nconstitution = \"std::law::Standard\"\nentrypoints = [\".\"]\n";
    let d = seed("twice", BARE, Some(manifest));
    let (ok, out) = check(&d, &["--env", "prod", "--adopt", "std::law::Standard", "--adopt", "std::law::Standard"]);
    assert!(!ok, "{out}");
    assert_eq!(out.matches(VIOLATED).count(), 1, "{out}");
    assert!(!out.contains("declared by two"), "{out}");
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn the_flag_adopts_a_constitution_the_source_adopts_once() {
    let src = format!(
        "constitution Quiet {{\n    quiet: forbid reaches(program, effects(stdio));\n}}\n\n{}",
        BARE.replace("main locus App {\n", "main locus App {\n    claims { adopt Quiet; }\n")
    );
    let d = seed("source", &src, None);
    let (ok, out) = check(&d, &["--adopt", "Quiet"]);
    assert!(!ok, "{out}");
    assert_eq!(out.matches("claim `quiet` violated").count(), 1, "{out}");
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn adopting_into_a_program_with_no_main_locus_is_refused() {
    // `adopt` is legal only in a main locus's `claims { }`, so a seed
    // that closes no world has nowhere for the flag to land: refused,
    // never passed with the law unapplied
    let d = seed("no_main", "fn main() {\n    println(\"bare\");\n}\n", None);
    let (ok, out) = check(&d, &["--adopt", "std::law::Standard"]);
    assert!(!ok, "{out}");
    assert!(out.contains("`--adopt` needs a main locus; this program has none"), "{out}");
    let (ok, out) = check(&d, &[]);
    assert!(ok, "{out}");
    let _ = std::fs::remove_dir_all(&d);
}

/// GH #2229: the source names the stdlib's constitution by its path, as
/// the flag and an environment do: `adopt std::law::Standard;` in a
/// main's `claims`, and `extends std::law::Standard` in a constitution
/// the main adopts. Both were parse errors.
#[test]
fn the_source_adopts_and_extends_the_standard_law_by_its_path() {
    let adopting = |text: &str, line: &str| text.replace("main locus App {\n", &format!("main locus App {{\n    claims {{ {line} }}\n"));
    let d = seed("src_adopt", &adopting(BARE, "adopt std::law::Standard;"), None);
    let (ok, out) = check(&d, &[]);
    assert!(!ok && out.matches(VIOLATED).count() == 1, "{out}");
    // with the flag as well, one adoption
    let (ok, out) = check(&d, &["--adopt", "std::law::Standard"]);
    assert!(!ok && out.matches(VIOLATED).count() == 1 && !out.contains("declared by two"), "{out}");
    let _ = std::fs::remove_dir_all(&d);

    let extending = format!("constitution Mine extends std::law::Standard {{ }}\n\n{}", adopting(BARE, "adopt Mine;"));
    let d = seed("src_extends", &extending, None);
    let (ok, out) = check(&d, &[]);
    assert!(!ok && out.matches(VIOLATED).count() == 1, "the base's clause is the derived one's: {out}");
    let _ = std::fs::remove_dir_all(&d);

    let d = seed("src_logged", &adopting(&logged(), "adopt std::law::Standard;"), None);
    let (ok, out) = check(&d, &[]);
    assert!(ok, "{out}");
    let _ = std::fs::remove_dir_all(&d);

    // a name the stdlib does not declare is the check's, at the name
    let d = seed("src_unknown", &adopting(BARE, "adopt std::law::Lenient;"), None);
    let (ok, out) = check(&d, &[]);
    assert!(!ok && out.contains("main.hl:14:20:") && out.contains("unknown constitution `std::law::Lenient`") && out.contains("Did you mean `std::law::Standard`?"), "{out}");
    let _ = std::fs::remove_dir_all(&d);
}

/// Another seed's constitution is named bare across the import, so a path
/// that is not the stdlib's is refused at the parse; and the parse resumes
/// at `main locus`, not at `locus`, so a main's `claims` block is not then
/// reported as one in a locus that is not `main`.
#[test]
fn a_path_that_is_not_the_stdlibs_is_refused_with_no_cascade() {
    let src = format!(
        "constitution Mine extends pol::Base {{ }}\n\n{}",
        BARE.replace("main locus App {\n", "main locus App {\n    claims { adopt Mine; }\n")
    );
    let d = seed("pol_path", &src, None);
    let (ok, out) = check(&d, &[]);
    let _ = std::fs::remove_dir_all(&d);
    assert!(!ok && out.contains("`pol::Base`: a constitution another seed declares is named bare across the import (`Base`)"), "{out}");
    assert!(!out.contains("is only valid inside `main locus`"), "no recovery cascade: {out}");
    assert_eq!(out.matches("parse error").count(), 1, "{out}");
}
