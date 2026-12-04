//! GH #2264: a `bound` claim says the same of an application checked
//! alone and of the same application a test imports. (The application
//! holds its client as `api::client(…)`, the one way a program holds a
//! transport, GH #2272.)
//!
//! Checked alone, `program` holds the bodies of the api runtime a
//! `std::api::http::Client` appends, which recurse (`Router::handle`);
//! through a test, the application's `program` is its own seed's
//! declarations (GH #2217), which the walk enters without meeting the
//! recursion. `bound` refused every recursion, so the first said the
//! claim was violated and the second that it held. A recursion repeats
//! what it carries, and this one carries no `touching` site: both hold.

use std::path::{Path, PathBuf};
use std::process::Command;

const LIB: &str = r#"effect touching;

@effects(is: { touching })
fn touch() -> Int { return 1; }
"#;

const APP: &str = r#"import "../lib" as lib;

type Q { n: Int; }
locus Svc { fn get(q: Q) -> Q { return q; } }
api Shelf { rpc Svc::get; }

locus Keys {
    fn bearer(role: String) -> String { return ""; }
}

main locus App {
    params {
        keys: Keys = Keys { };
        shelf: api::Client = api::client(Shelf, http::Client { base: "http://127.0.0.1:1", principals: self.keys });
    }
    claims {
        never_touches: bound touching <= 0 on paths from program;
    }
    fn look() -> Int {
        return match self.shelf.svc_get(Q { n: 1 }) {
            ShelfSvcGetOutcome::Result(q) -> q.n,
            _ -> 0,
        };
    }
}

fn main() {
    let a = App { };
    println(a.look());
}
"#;

const TEST: &str = r#"import ".." as app;

fn main() {
    let a = app::App { };
    println(a.look());
}
"#;

fn seed(tag: &str, keys: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("hale_bound_alone_{}_{}", std::process::id(), tag));
    let _ = std::fs::remove_dir_all(&d);
    let app = APP.replace("return \"\";", keys);
    for (rel, src) in [("lib/lib.hl", LIB), ("app/main.hl", app.as_str()), ("app/tests/app_test.hl", TEST)] {
        let f = d.join(rel);
        std::fs::create_dir_all(f.parent().unwrap()).unwrap();
        std::fs::write(f, src).unwrap();
    }
    d
}

fn check(target: &Path) -> (bool, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_hale")).arg("check").arg(target).output().expect("hale");
    (out.status.success(), format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr)))
}

#[test]
fn a_bound_says_the_same_alone_and_through_a_test() {
    let d = seed("holds", "return \"\";");
    let (alone_ok, alone) = check(&d.join("app"));
    let (test_ok, test) = check(&d.join("app/tests/app_test.hl"));
    let _ = std::fs::remove_dir_all(&d);
    assert!(alone_ok && !alone.contains("never_touches"), "alone, no `touching` site is reached: {alone}");
    assert!(test_ok && !test.contains("never_touches"), "through the test, the same: {test}");
}

/// The control: the principals' `bearer` touches. Both refuse, with the
/// same count.
#[test]
fn a_carried_site_is_counted_alone_and_through_a_test() {
    let d = seed("touches", "return to_string(lib::touch());");
    let (alone_ok, alone) = check(&d.join("app"));
    let (test_ok, test) = check(&d.join("app/tests/app_test.hl"));
    let _ = std::fs::remove_dir_all(&d);
    // `bearer_for` asks the principals once per role, in a loop: the
    // carrier is reached from inside it, unbounded, on both sides
    let reached = "carry an unbounded number of `touching` sites (limit 0) — a carrier is reached from inside a loop";
    assert!(!alone_ok && alone.contains("claim `never_touches` violated") && alone.contains(reached), "{alone}");
    assert!(!test_ok && test.contains("claim `app::never_touches` violated") && test.contains(reached), "{test}");
}
