//! GH #2217: an imported application's law is judged in its own world.
//!
//! A test (or any seed) importing a program whose `main locus` adopts a
//! constitution, or states a claim inline, re-evaluates that law in the
//! closing world (GH #733). It used to be judged as if the importer had
//! adopted it: the built-in `program` read the importer's own
//! declarations, and a group the constitution leaves open (a policy
//! seed's vocabulary, the adopter's to answer) was looked up in the
//! importer's seed. So a test playing the program's peers broke the
//! program's law, a test of a program declaring the open group could not
//! find it, and, the other way, a test of a program that breaks its own
//! law passed, and a test declaring the open group answered it for the
//! program.
//!
//! The law is now the main's: `program` is the declarations of the seed
//! the main was imported from, an open name is looked up there, and the
//! clause reports as `alias::claim`.

use std::path::PathBuf;
use std::process::Command;

fn check(target: &str) -> String {
    let fixture = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/imported-main-adoption")
        .join(target);
    let out = Command::new(env!("CARGO_BIN_EXE_hale"))
        .arg("check")
        .arg(&fixture)
        .output()
        .expect("run hale check");
    format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    )
}

/// The control: the program checks clean on its own.
#[test]
fn the_program_holds_its_own_law() {
    for seed in ["prog", "proginline"] {
        let out = check(seed);
        assert!(out.contains("ok:") && !out.contains("error"), "`{seed}`:\n{out}");
    }
}

/// The issue's shape: a test that plays the program's peer touches the
/// store, and the program never does. The adopted law and the inline
/// one both hold.
#[test]
fn a_peer_test_is_not_held_to_the_program_s_law() {
    for test in ["peer/peer_test.hl", "peer-inline/peer_test.hl"] {
        let out = check(test);
        assert!(out.contains("ok:") && !out.contains("error"), "`{test}`:\n{out}");
    }
}

/// The law still binds the program through the import: a test of a
/// program that touches the store reports the program's own call.
#[test]
fn a_program_breaking_its_law_is_still_caught_through_the_import() {
    let out = check("peer-bad/peer_test.hl");
    assert!(
        out.contains("claim `prog::never_touches_store` violated: `prog::program` reaches `law::store` — witness: `prog::compute` -> `dep::touch`"),
        "{out}"
    );
}

/// An open group the program leaves undeclared stays undeclared, though
/// the importer declares one of that name.
#[test]
fn the_importer_does_not_answer_the_program_s_open_group() {
    let out = check("peer-missing/peer_test.hl");
    assert!(
        out.contains("claim `prog::quiet_part_never_prints` names group `quiet_part`, which is never declared"),
        "{out}"
    );
}

/// Two imported applications that each state a law of one name are two
/// laws, each judged in its own world and reported under its alias
/// (`prog::never_touches_store`, `other::never_touches_store`), not one
/// name declared twice.
#[test]
fn two_imported_applications_keep_a_law_of_one_name_each() {
    let out = check("peer-two/peer_test.hl");
    assert!(out.contains("ok:") && !out.contains("error"), "{out}");
}
