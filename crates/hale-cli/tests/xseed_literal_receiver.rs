//! GH #2216: a method call on a struct literal of an imported seed's
//! locus (`let c = dep::Conn { }; c.query(1)`, typed or not, inline
//! `dep::Conn { }.query(1)`, or an element of an array annotated
//! `[dep::Conn; 2]`) is a call edge into that locus, as the
//! same call on a parameter of its type is. The walk typed the literal
//! by its last segment (`Conn`), a name nothing in the bundle carries
//! (the declaration is merged under its mangled name), so the call
//! resolved nowhere and recorded no unknown: `forbid reaches` held
//! while the forbidden call ran.

use std::path::PathBuf;
use std::process::Command;

fn check() -> String {
    let fixture = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/xseed-literal-receiver/app");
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

/// Every shape reaches `dep::Conn::query`, with the call as the witness.
#[test]
fn a_call_on_an_imported_locus_literal_is_an_edge() {
    let out = check();
    for (claim, group, root) in [
        ("let_never_queries", "by_let", "by_let_fn"),
        ("typed_let_never_queries", "by_typed_let", "by_typed_let_fn"),
        ("inline_never_queries", "by_inline", "by_inline_fn"),
        ("param_never_queries", "by_param", "by_param_fn"),
        ("array_never_queries", "by_array", "by_array_fn"),
    ] {
        let witness = format!(
            "claim `{claim}` violated: `{group}` reaches `store` — witness: `{root}` -> `dep::Conn::query`"
        );
        assert!(out.contains(&witness), "missing `{witness}`:\n{out}");
    }
}

/// Effect classes see through the same edge: the method prints.
#[test]
fn an_effect_class_is_reached_through_the_literal() {
    let out = check();
    assert!(
        out.contains("claim `let_never_prints` violated")
            && out.contains("`by_let_print_fn` -> `dep::Conn::shout`"),
        "{out}"
    );
}

/// The control: a fn that builds the locus and calls none of its
/// methods still holds.
#[test]
fn building_without_calling_holds() {
    let out = check();
    assert!(!out.contains("reader_never_queries"), "{out}");
}
