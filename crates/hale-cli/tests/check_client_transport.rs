//! GH #2272: a client's transport is written only as `api::client(…)`'s
//! second argument.
//!
//! A `std::api::http::Client` held as a param of its own checked clean,
//! and every claim over a call through it held: the client's runtime,
//! which declares the transport, joins only a program holding an
//! `api::client(…)` param, so the call named a locus nothing declared,
//! resolved nowhere and recorded no unknown. The build refused it, with a
//! codegen error. The check refuses it now, at the spelling, as the build
//! does. A client held as `api::client(…)` is judged through its
//! principals (the control).

use std::path::{Path, PathBuf};
use std::process::Command;

const BARE: &str = r#"effect touching;

@effects(is: { touching })
fn touch() -> Int { return 1; }

locus Keys {
    fn bearer(role: String) -> String { return to_string(touch()); }
}

locus Caller {
    params {
        c: std::api::http::Client = std::api::http::Client { base: "http://127.0.0.1:1", principals: Keys { } };
    }
    fn ask() -> String { return self.c.bearer_for(""); }
}

group callers = { Caller };

main locus App {
    params { k: Caller = Caller { }; }
    claims {
        never_touches: forbid reaches(callers, effects(touching));
        touches_none: bound touching <= 0 on paths from callers;
    }
}

fn main() {
    let a = App { };
    println(a.k.ask());
}
"#;

const CLIENT: &str = r#"effect touching;

@effects(is: { touching })
fn touch() -> Int { return 1; }

type Q { n: Int; }
locus Svc { fn get(q: Q) -> Q { return q; } }
api Shelf { rpc Svc::get; }

locus Keys {
    fn bearer(role: String) -> String { return to_string(touch()); }
}

locus Desk {
    params {
        creds: Keys = Keys { };
        shelf: api::Client = api::client(Shelf, http::Client { base: "http://127.0.0.1:1", principals: self.creds });
    }
    fn look() -> Int {
        return match self.shelf.svc_get(Q { n: 1 }) {
            ShelfSvcGetOutcome::Result(q) -> q.n,
            _ -> 0,
        };
    }
}

group desks = { Desk };

main locus App {
    params { desk: Desk = Desk { }; }
    claims {
        never_touches: forbid reaches(desks, effects(touching));
        touches_none: bound touching <= 0 on paths from desks;
    }
    run() { println(to_string(self.desk.look())); }
}

fn main() { App { }; }
"#;

const REFUSAL: &str = "`std::api::http::Client` is a client's transport, written only as `api::client(…)`'s second argument";

fn seed(tag: &str, src: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("hale_client_transport_{}_{}", std::process::id(), tag));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    std::fs::write(d.join("main.hl"), src).unwrap();
    d
}

fn hale(args: &[&str], target: &Path) -> (bool, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_hale")).args(args).arg(target).output().expect("hale");
    (out.status.success(), format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr)))
}

#[test]
fn a_transport_outside_api_client_is_refused_by_the_check_as_by_the_build() {
    let d = seed("bare", BARE);
    let bin = d.join("app.bin");
    let (ok, check) = hale(&["check"], &d);
    let (built, build) = hale(&["build", "-o", bin.to_str().unwrap()], &d);
    let _ = std::fs::remove_dir_all(&d);
    assert!(!ok && check.matches(REFUSAL).count() == 2, "the type and the literal, each refused:\n{check}");
    assert!(check.contains("main.hl:12:12:") && check.contains("main.hl:12:37:"), "{check}");
    assert!(!built && build.contains(REFUSAL) && !build.contains("codegen error"), "{build}");
}

/// The control: held as `api::client(…)`, the client's `bearer_for`
/// reaches the principals' `bearer`, so both claims are violated through it.
#[test]
fn a_clients_principals_are_reached_through_its_calls() {
    let d = seed("client", CLIENT);
    let (ok, out) = hale(&["check"], &d);
    let _ = std::fs::remove_dir_all(&d);
    assert!(!ok && !out.contains(REFUSAL), "{out}");
    assert!(out.contains("claim `never_touches` violated") && out.contains("`Desk::look`") && out.contains("Keys::bearer"), "{out}");
    assert!(out.contains("claim `touches_none` violated"), "{out}");
}
