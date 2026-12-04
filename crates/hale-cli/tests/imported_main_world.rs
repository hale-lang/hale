//! GH #2255: an imported main's law dispatches over its own world.
//!
//! #2217 judges an imported main's law in its own world: `program` is its
//! seed's declarations. An interface call reached from there still
//! dispatched over the importer's whole world, so a test running two
//! programs side by side, sharing an interface, failed the first
//! program's law on the second program's handler (`a::main ->
//! i::Runner::go -(dispatches i::H.handle)-> b::BH::handle ->
//! x::touch`), though each program checked clean alone.
//!
//! The dispatch now takes only the implementations the main's own seed
//! and the seeds it imports declare. A program that breaks its law,
//! through its own handler or one a library it imports declares, is
//! still caught through the import, and an importer's own law still
//! dispatches over every implementation.

use std::path::PathBuf;
use std::process::Command;

fn check(target: &str) -> (bool, String) {
    let fixture = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/imported-main-world")
        .join(target);
    let out = Command::new(env!("CARGO_BIN_EXE_hale"))
        .arg("check")
        .arg(&fixture)
        .output()
        .expect("run hale check");
    (
        out.status.success(),
        format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        ),
    )
}

/// The controls: each program checks clean on its own.
#[test]
fn each_program_holds_alone() {
    for target in ["a", "b"] {
        let (ok, out) = check(target);
        assert!(ok, "{target}:\n{out}");
    }
}

/// The issue's repro: a test running `b` beside `a` holds `a`'s law, its
/// `forbid reaches` and its `bound`. Both used to be violated through
/// `b::BH::handle`.
#[test]
fn a_peer_s_handler_is_outside_the_imported_main_s_world() {
    let (ok, out) = check("a/tests/both_test.hl");
    assert!(ok, "{out}");
    assert!(!out.contains("b::BH"), "{out}");
}

/// A program whose own handler breaks its law is still caught through the
/// import.
#[test]
fn the_main_s_own_handler_still_breaks_its_law() {
    let (ok, out) = check("abad/tests/both_test.hl");
    assert!(!ok, "{out}");
    let witness = "claim `a::a_never_touches` violated: `a::program` reaches `law::touchy` — witness: \
                   `a::AH::handle` -> `x::touch`";
    assert!(out.contains(witness), "missing `{witness}`:\n{out}");
}

/// A handler a library the main imports declares is inside its world.
#[test]
fn an_imported_library_s_handler_is_inside_the_world() {
    let (ok, out) = check("awith/tests/both_test.hl");
    assert!(!ok, "{out}");
    let witness = "claim `a::a_never_touches` violated: `a::program` reaches `law::touchy` — witness: \
                   `a::main` -> `i::Runner::go` -(dispatches i::H.handle)-> `himpl::LH::handle` -> `x::touch`";
    assert!(out.contains(witness), "missing `{witness}`:\n{out}");
}

/// The importer's own law is the closing world's: it dispatches over
/// every implementation, `b`'s included.
#[test]
fn an_importer_s_own_law_dispatches_over_everything() {
    let (ok, out) = check("own");
    assert!(!ok, "{out}");
    assert!(out.contains("-(dispatches i::H.handle)-> `b::BH::handle` -> `x::touch`"), "{out}");
}

/// A parameter's interface call fans out to every implementation the
/// world declares, built or not: a test importing the application alone
/// is refused as the application is.
#[test]
fn a_parameter_s_dispatch_keeps_every_implementation_of_the_world() {
    let (ok, out) = check("aparam");
    assert!(!ok, "{out}");
    let (ok, out) = check("aparam/tests/solo_test.hl");
    assert!(!ok, "{out}");
    assert!(out.contains("-(dispatches i::H.handle)-> `himpl::LH::handle` -> `x::touch`"), "{out}");
}

/// The dispatch inside a stdlib body is narrowed too: `std::http::Router`
/// dispatching a route to the peer's handler (`-(dispatches
/// std::http::RouteHandler.handle)-> b::Hello::handle`) is no
/// alternative for the first program's law, and a program whose own
/// handler breaks the law is still refused through the import.
#[test]
fn a_stdlib_body_s_dispatch_is_judged_in_the_main_s_world() {
    for target in ["hweb", "hpeer"] {
        let (ok, out) = check(target);
        assert!(ok, "{target}:\n{out}");
    }
    let (ok, out) = check("hweb/tests/both_test.hl");
    assert!(ok, "{out}");
    let (ok, out) = check("hwebbad/tests/both_test.hl");
    assert!(!ok, "{out}");
    assert!(
        out.contains("claim `a::a_never_touches` violated: `a::program` reaches `law::touchy` — witness: `a::Hello::handle` -> `x::touch`"),
        "{out}"
    );
}

/// A handler built only inside a `bindings { }` adapter's inits is built
/// in the world: a test importing the application alone is refused as the
/// application is.
#[test]
fn a_handler_an_adapter_binding_builds_is_inside_the_world() {
    let (ok, out) = check("aadapter");
    assert!(!ok, "{out}");
    let (ok, out) = check("aadapter/tests/solo_test.hl");
    assert!(!ok, "{out}");
    assert!(out.contains("-(dispatches i::H.handle)-> `himpl::LH::handle` -> `x::touch`"), "{out}");
}

/// A build's step to an owner's `accept` is judged in the main's world
/// too: a peer whose `accept` admits the library locus the first program
/// builds is no owner there, and a program whose own `accept` breaks its
/// law is still refused through the import, `bound` included.
#[test]
fn a_peer_s_accept_is_outside_and_the_main_s_own_is_inside() {
    let (ok, out) = check("bacc");
    assert!(ok, "{out}");
    let (ok, out) = check("a/tests/accept_test.hl");
    assert!(ok, "{out}");
    let (ok, out) = check("aacc/tests/solo_test.hl");
    assert!(!ok, "{out}");
    assert!(out.contains("claim `a::a_never_touches` violated"), "{out}");
    assert!(out.contains("`a::A::accept` -> `x::touch`"), "{out}");
    assert!(out.contains("claim `a::a_touches_nothing` violated"), "{out}");
}

/// `bound` is narrowed only where the main's own world would not count:
/// a program whose own handler, a library's handler it builds, or a
/// parameter's fan-out carries the class is refused through the import.
#[test]
fn a_bound_still_counts_what_the_main_s_world_carries() {
    for target in ["abad/tests/both_test.hl", "awith/tests/both_test.hl", "aparam/tests/solo_test.hl"] {
        let (ok, out) = check(target);
        assert!(!ok, "{target}:\n{out}");
        assert!(out.contains("claim `a::a_touches_nothing` violated"), "{target}:\n{out}");
    }
}
