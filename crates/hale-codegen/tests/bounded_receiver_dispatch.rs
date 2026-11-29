//! GH #892, F.66 — a free `fn` named after a `bounded[T; N]` operation
//! is the program's own fn, and the operation is the list's method.
//!
//! `count` / `clear` / `truncate` / `push` / `at` / `set` are a
//! `bounded` list's operations, called on the list (`xs.count()`,
//! decisions F.66). Until F.66 they were free intrinsics dispatched on
//! the first argument's type, and a program's own `fn count(xs:
//! bounded[Int; 8])` had to SHADOW the intrinsic on that receiver type
//! (GH #892) or the program's body was never run:
//!
//! ```text
//! type Window { id: String; samples: bounded[Int; 8]; }
//! fn count(xs: bounded[Int; 8]) -> Int { return 8801; }
//! fn main() {
//!     let mut w = Window { id: "w1" };
//!     push(w.samples, 1) or { };
//!     println("v=", count(w.samples));   // printed v=1 before GH #892
//! }
//! ```
//!
//! Now the two are told apart by how they are called: a free call is
//! always a fn of the program's (or refused, naming the method), a
//! method call on a list is always the operation. No rule about which
//! declaration answers is left, and the Hale-source standard library's
//! own `xs.count()` calls cannot be captured by a user's `fn count`.
//! Each test holds `hale check` and `hale build` to the same answer.

#[path = "../../hale-types/tests/support/entries.rs"]
mod entries;
use std::process::Command;

use hale_syntax::parse_source;

#[path = "support/harness.rs"]
mod harness;
#[path = "support/build.rs"]
mod build_opts;

/// Typecheck, build and run `src`; return its stdout.
///
/// The check is part of the assertion, not a convenience: the whole
/// point of the rule is that `hale check` and `hale build` resolve
/// the call to the SAME fn, and `build_executable` does not run the
/// checker.
fn check_build_run(name: &str, src: &str) -> String {
    let program = parse_source(src).expect("parse");
    let errs: Vec<String> = entries::check_program(&program)
        .iter()
        .filter(|d| d.is_error())
        .map(|d| d.message.clone())
        .collect();
    assert!(errs.is_empty(), "`hale check` refuses it: {:?}", errs);
    let bin = harness::unique_bin(name);
    build_opts::build_source(src, &bin, &build_opts::options()).expect("build");
    let out = Command::new(&bin).output().expect("run");
    let _ = std::fs::remove_file(&bin);
    assert!(out.status.success(), "non-zero: {:?}", out.status);
    String::from_utf8_lossy(&out.stdout).into_owned()
}

/// The issue's program: the declaration answers its free call, the
/// list's own `count()` the method.
#[test]
fn the_issues_reproducer_runs_its_own_count() {
    let out = check_build_run(
        "bounded_shadow_issue",
        r#"
        type Window { id: String; samples: bounded[Int; 8]; }
        fn count(xs: bounded[Int; 8]) -> Int { return 8801; }
        fn main() {
            let mut w = Window { id: "w1" };
            w.samples.push(1) or raise;
            println("v=", count(w.samples), " live=", w.samples.count());
        }
    "#,
    );
    assert!(out.contains("v=8801 live=1"), "{:?}", out);
}

/// All six names, each declared at the arity the operation takes, each
/// called free on a list and as the list's method, in one program: the
/// statement position, the expression position and the `or` (fallible)
/// path each tell the two apart.
#[test]
fn each_of_the_six_names_runs_its_own_body() {
    let out = check_build_run(
        "bounded_shadow_six",
        r#"
        type W { id: String; s: bounded[Int; 8]; }

        fn count(xs: bounded[Int; 8]) -> Int { return 8801; }
        fn clear(xs: bounded[Int; 8]) -> Int { return 8802; }
        fn truncate(xs: bounded[Int; 8], n: Int) -> Int { return 8803; }
        fn push(xs: bounded[Int; 8], x: Int) -> Int { return 8804; }
        fn at(xs: bounded[Int; 8], i: Int) -> Int { return 8805; }
        fn set(xs: bounded[Int; 8], i: Int, x: Int) -> Int { return 8806; }

        fn main() {
            let mut w = W { id: "w1" };
            println("count=", count(w.s));
            println("clear=", clear(w.s));
            println("truncate=", truncate(w.s, 1));
            println("push=", push(w.s, 1));
            println("at=", at(w.s, 0));
            println("set=", set(w.s, 0, 9));
            clear(w.s);
            truncate(w.s, 2);
            println("still=", w.s.count());
            w.s.push(5) or raise;
            w.s.push(6) or raise;
            w.s.push(7) or raise;
            w.s.set(0, 9) or raise;
            println("m_at=", w.s.at(0) or 0, " m_trunc=", w.s.truncate(2), " m_count=", w.s.count());
            w.s.clear();
            println("m_cleared=", w.s.count());
        }
    "#,
    );
    for want in [
        "count=8801",
        "clear=8802",
        "truncate=8803",
        "push=8804",
        "at=8805",
        "set=8806",
        // The two statement-position free calls ran the bodies, so
        // nothing mutated the list.
        "still=0",
        "m_at=9 m_trunc=2 m_count=2",
        "m_cleared=0",
    ] {
        assert!(out.contains(want), "missing {:?} in {:?}", want, out);
    }
}

/// A locus `params` field reached through `self`, inside a method: the
/// free call is the declaration's, the method the list's.
#[test]
fn a_self_params_receiver_reaches_the_declaration_too() {
    let out = check_build_run(
        "bounded_shadow_self",
        r#"
        fn count(xs: bounded[Float; 4]) -> Int { return 8801; }

        locus Tracker {
            params { name: String = "t"; recent: bounded[Float; 4]; }
            fn note(v: Float) -> Int {
                self.recent.push(v) or raise;
                return count(self.recent) + self.recent.count();
            }
        }

        fn main() {
            let t = Tracker { };
            println("n=", t.note(1.0));
        }
    "#,
    );
    assert!(out.contains("n=8802"), "{:?}", out);
}

/// The control: with nothing declared, the operations answer with their
/// real semantics.
#[test]
fn the_intrinsics_answer_when_nothing_declares_the_name() {
    let out = check_build_run(
        "bounded_shadow_control",
        r#"
        type W { id: String; s: bounded[Int; 8]; }
        fn main() {
            let mut w = W { id: "w1" };
            w.s.push(5) or raise;
            w.s.push(6) or raise;
            println("count=", w.s.count());
            println("at1=", w.s.at(1) or 0);
            w.s.set(0, 9) or raise;
            println("at0=", w.s.at(0) or 0);
            println("trunc=", w.s.truncate(1));
            w.s.clear();
            println("cleared=", w.s.count());
        }
    "#,
    );
    for want in
        ["count=2", "at1=6", "at0=9", "trunc=1", "cleared=0"]
    {
        assert!(out.contains(want), "missing {:?} in {:?}", want, out);
    }
}

/// A declaration over one list type is called free on that type, and
/// every list's method is the operation whatever the program declares.
///
/// This is what keeps the standard library's own operations out of a
/// user declaration's reach: `http.hl` pushes onto `bounded[String;
/// 8]`, `metrics.hl` onto `bounded[Float; 32]` and `bounded[Int; 33]`,
/// all as methods.
#[test]
fn a_declaration_over_a_different_bounded_does_not_shadow() {
    let out = check_build_run(
        "bounded_shadow_narrow",
        r#"
        type W { id: String; wide: bounded[Int; 8]; narrow: bounded[Int; 4]; }
        fn count(xs: bounded[Int; 4]) -> Int { return 8801; }
        fn main() {
            let mut w = W { id: "w1" };
            w.wide.push(1) or raise;
            w.wide.push(2) or raise;
            println("wide=", w.wide.count());
            println("narrow=", count(w.narrow), " ", w.narrow.count());
        }
    "#,
    );
    assert!(out.contains("wide=2"), "{:?}", out);
    assert!(out.contains("narrow=8801 0"), "{:?}", out);
}

/// The DNA fixture's shape: a free `fn count` over four `String`s,
/// beside a list's `count()` in the same program.
#[test]
fn a_four_string_count_and_the_intrinsic_coexist() {
    let out = check_build_run(
        "bounded_shadow_dna_shape",
        r#"
        type W { id: String; s: bounded[Int; 8]; }

        // Rows of `kind` about `entity` whose body contains `needle`.
        fn count(app: String, kind: String, entity: String, needle: String) -> Int {
            return len(app) + len(kind) + len(entity) + len(needle);
        }

        fn main() {
            let mut w = W { id: "w1" };
            w.s.push(1) or raise;
            w.s.push(2) or raise;
            println("rows=", count("ab", "cd", "e", ""));
            println("live=", w.s.count());
        }
    "#,
    );
    assert!(
        out.contains("rows=5"),
        "the four-String declaration must still be called: {:?}",
        out
    );
    assert!(
        out.contains("live=2"),
        "the operation must still answer the list: {:?}",
        out
    );
}

/// The check/build agreement where the two could disagree in silence: a
/// declaration that returns something the operation does not.
#[test]
fn check_and_build_agree_when_the_return_types_differ() {
    let out = check_build_run(
        "bounded_shadow_return_ty",
        r#"
        type W { id: String; s: bounded[Int; 8]; }
        fn count(xs: bounded[Int; 8]) -> String { return "mine"; }
        fn main() {
            let mut w = W { id: "w1" };
            w.s.push(1) or raise;
            let v: String = count(w.s);
            let n: Int = w.s.count();
            println("v=", v, " n=", n);
        }
    "#,
    );
    assert!(out.contains("v=mine n=1"), "{:?}", out);
}

/// A declared `fn at` changes neither `.at(i)` nor `.get(i)` nor an
/// element chain's terminal: method position is the list's.
#[test]
fn get_and_chain_terminals_keep_the_intrinsic() {
    let out = check_build_run(
        "bounded_shadow_get",
        r#"
        type W { id: String; s: bounded[Int; 8]; }
        fn at(xs: bounded[Int; 8], i: Int) -> Int { return 8805; }
        fn count(xs: bounded[Int; 8]) -> Int { return 8801; }
        fn main() {
            let mut w = W { id: "w1" };
            w.s.push(11) or raise;
            w.s.push(22) or raise;
            println("at=", at(w.s, 1));
            println("m_at=", w.s.at(1) or 0);
            println("get=", w.s.get(1) or 0);
            println("chain=", w.s.filter(it > 10).count());
        }
    "#,
    );
    for want in ["at=8805", "m_at=22", "get=22", "chain=2"] {
        assert!(out.contains(want), "missing {:?} in {:?}", want, out);
    }
}
