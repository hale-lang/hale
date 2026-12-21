//! GH #470: stdlib values carry their real nominal types.
//!
//! The change has two failure directions and both need pins:
//!
//!   - fail-open (the bug): a wrong-arity method coerced to a stdlib
//!     interface unchecked and corrupted memory at the fat-pointer
//!     call — the negative pins here keep that impossible;
//!   - false errors (the risk of the fix): the tightened checker
//!     rejecting CORRECT stdlib use — the positive pins here (and
//!     `tests/hale/router_middleware_test.hl`, which also RUNS the
//!     accepted program) keep the acceptance surface honest.
//!
//! Plus one consistency canary: the literal path keeps a tolerant
//! branch for renamed-but-not-Hale-declared handles. Today that
//! branch is DEAD (every `__Std` rename target is declared in the
//! `.hl` stdlib); the canary makes adding a rename without a
//! declaration a conscious act rather than a silent regression to
//! the old permissiveness.

#[path = "support/entries.rs"]
mod entries;
use hale_syntax::ast::Program;
use hale_syntax::parse_source;
use hale_types::Bundle;
use std::collections::BTreeMap;

fn errors(src: &str) -> Vec<String> {
    let program = parse_source(src).expect("parse");
    entries::check_program(&program)
        .into_iter()
        .filter(|d| d.is_error())
        .map(|d| d.message)
        .collect()
}

const GOOD_MW: &str = "
    locus GoodMw {
        fn before(ctx: std::http::Context) -> std::http::Context {
            return ctx;
        }
        fn after(ctx: std::http::Context, resp: std::http::Response) -> std::http::Response {
            return resp;
        }
    }
";

const BAD_MW: &str = "
    locus BadMw {
        fn before(ctx: std::http::Context) -> std::http::Context {
            return ctx;
        }
        fn after(ctx: std::http::Context) -> std::http::Context {
            return ctx;
        }
    }
";

#[test]
fn the_correct_middleware_contract_is_accepted() {
    let src = format!(
        "{GOOD_MW}
        fn main() {{
            let r = std::http::Router {{}};
            r.use(GoodMw {{}});
        }}"
    );
    assert!(
        errors(&src).is_empty(),
        "the tightened checker must not reject the CORRECT contract: {:?}",
        errors(&src)
    );
}

#[test]
fn the_wrong_arity_middleware_is_refused_with_the_public_spelling() {
    let src = format!(
        "{BAD_MW}
        fn main() {{
            let r = std::http::Router {{}};
            r.use(BadMw {{}});
        }}"
    );
    let errs = errors(&src);
    assert!(
        errs.iter()
            .any(|m| m.contains("after") && m.contains("arity")),
        "wrong-arity `after` must be refused: {:?}",
        errs
    );
    // The diagnostic must speak the user's spelling — a mangled
    // `__StdHttpMiddleware` appears nowhere in their source.
    assert!(
        errs.iter().any(|m| m.contains("std::http::Middleware")),
        "the refusal must name the PUBLIC interface spelling: {:?}",
        errs
    );
}

#[test]
fn stdlib_interfaces_in_user_signatures_coerce_and_refuse() {
    // A USER fn taking a stdlib interface: the same structural
    // verification applies at the user call site.
    let ok = format!(
        "{GOOD_MW}
        fn take(m: std::http::Middleware) {{ }}
        fn main() {{ take(GoodMw {{}}); }}"
    );
    assert!(
        errors(&ok).is_empty(),
        "a satisfying locus must coerce at a user fn site: {:?}",
        errors(&ok)
    );
    let bad = format!(
        "{BAD_MW}
        fn take(m: std::http::Middleware) {{ }}
        fn main() {{ take(BadMw {{}}); }}"
    );
    assert!(
        errors(&bad)
            .iter()
            .any(|m| m.contains("after") && m.contains("arity")),
        "a non-satisfying locus must be refused at a user fn site: {:?}",
        errors(&bad)
    );
}

#[test]
fn stdlib_method_calls_check_name_and_arity() {
    // The tolerance that hid an invalid workspace fixture for
    // months: `Router.get` does not exist (the method is `add`).
    let unknown = "
        fn main() {
            let r = std::http::Router {};
            r.get(\"/\");
        }
    ";
    assert!(
        !errors(unknown).is_empty(),
        "a nonexistent stdlib method must be an error"
    );
    let wrong_arity = "
        fn main() {
            let r = std::http::Router {};
            r.add(\"GET\", \"/\");
        }
    ";
    assert!(
        !errors(wrong_arity).is_empty(),
        "a wrong-arity stdlib method call must be an error"
    );
}

#[test]
fn stdlib_type_annotations_are_real_types() {
    let ok = "
        fn main() {
            let r: std::http::Router = std::http::Router {};
        }
    ";
    assert!(
        errors(ok).is_empty(),
        "a stdlib literal must satisfy its own annotation: {:?}",
        errors(ok)
    );
    let bad = "
        fn main() {
            let x: Int = std::http::Router {};
        }
    ";
    assert!(
        errors(bad)
            .iter()
            .any(|m| m.contains("std::http::Router")),
        "the mismatch must name the stdlib type publicly: {:?}",
        errors(bad)
    );
}

#[test]
fn non_stdlib_qualified_literals_keep_the_historical_tolerance() {
    // Only `std::` roots gained the unknown-name error on the
    // permissive single-file entry; other qualified literals
    // (cross-seed shapes with no renames in a one-file check) stay
    // permissive there exactly as before. The whole-program entry
    // (`check_program`, GH #911 B1) applies the B2 rule instead: a
    // qualifier no seed declares is a located error naming the
    // qualifier — pinned below so the two entries never drift
    // silently.
    let src = "
        fn main() {
            somelib::Widget {};
        }
    ";
    let program = parse_source(src).expect("parse");
    let mut programs: BTreeMap<String, &Program> = BTreeMap::new();
    programs.insert(String::new(), &program);
    let permissive: Vec<String> = entries::check_bundle(&Bundle::new(programs))
        .into_iter()
        .filter(|d| d.is_error())
        .map(|d| d.message)
        .collect();
    assert!(
        permissive.is_empty(),
        "non-std qualified literals must stay permissive on the single-file entry: {:?}",
        permissive
    );
    let strict = errors(src);
    assert!(
        strict
            .iter()
            .any(|m| m.contains("`somelib` is not an import or a type of this seed")),
        "the whole-program entry must refuse an undeclared qualifier by name: {:?}",
        strict
    );
}

#[test]
fn every_renamed_std_target_is_declared_or_consciously_exempt() {
    // The literal path keeps a tolerant branch for a rename whose
    // target has no Hale-source declaration (a Rust-implemented
    // handle). That branch is UNREACHABLE today; a rename added
    // without a declaration would silently reopen the old
    // permissive typing for that name. Make it a decision instead.
    const EXEMPT: &[&str] = &[];
    // The bundled stdlib, and the runtime of `api::serve` (GH #1417,
    // `API_RUNTIME_SOURCE`, and the hub's, `API_HUB_SOURCE`), and the TCP
    // substrate (`TCP_SERVE_SOURCE`, and the Listener on it, `TCP_LISTENER_SOURCE`),
    // which join a program that serves or names them, and the observe
    // backends (`OBSERVE_SOURCE`), which join one that holds one as a param,
    // and the client binding's runtime (`API_CLIENT_SOURCE`, and the in-process
    // client's, `API_INTRA_CLIENT_SOURCE`), which joins one
    // that holds a client, and the streamed body readers (`HTTP_READ_SOURCE`),
    // which join one that names them.
    let mut declared = std::collections::BTreeSet::new();
    for source in [hale_stdlib::AP_SOURCE, hale_stdlib::API_RUNTIME_SOURCE, hale_stdlib::API_HUB_SOURCE, hale_stdlib::API_H2_SOURCE, hale_stdlib::API_GRPC_SOURCE, hale_stdlib::TCP_SERVE_SOURCE, hale_stdlib::TCP_LISTENER_SOURCE, hale_stdlib::OBSERVE_SOURCE, hale_stdlib::API_CLIENT_SOURCE, hale_stdlib::API_INTRA_CLIENT_SOURCE, hale_stdlib::HTTP_READ_SOURCE, hale_stdlib::SHA256_SOURCE, hale_stdlib::PQC_SOURCE, hale_stdlib::MONOCYPHER_SOURCE, hale_stdlib::CREDENTIAL_KEY_SOURCE, hale_stdlib::HYBRID_SOURCE, hale_stdlib::LMS_SOURCE, hale_stdlib::SLHDSA_SOURCE, hale_stdlib::API_REST_FALLBACK_SOURCE, hale_stdlib::IO_TLS_SOURCE] {
        let program = hale_syntax::parse_source(source).expect("the bundled stdlib source must parse");
        for item in &program.items {
            match item {
                hale_syntax::ast::TopDecl::Locus(l) => {
                    declared.insert(l.name.name.clone());
                }
                hale_syntax::ast::TopDecl::Type(t) => {
                    declared.insert(t.name.name.clone());
                }
                hale_syntax::ast::TopDecl::Interface(i) => {
                    declared.insert(i.name.name.clone());
                }
                _ => {}
            }
        }
    }
    let mut undeclared: Vec<String> = Vec::new();
    for (path, target) in hale_stdlib::PATH_RENAMES {
        if target.starts_with("__Std")
            && !declared.contains(*target)
            && !EXEMPT.contains(target)
        {
            undeclared.push(format!("{} -> {}", path.join("::"), target));
        }
    }
    assert!(
        undeclared.is_empty(),
        "renamed __Std targets with no .hl declaration (add the \
         declaration, or add to EXEMPT with a comment explaining \
         why permissive typing is intended): {:?}",
        undeclared
    );
}

#[test]
fn fallible_handle_methods_are_enforced_at_check_time() {
    // The checker twin of codegen's must-address backstop (PR
    // #217): with handles nominal, a bare fallible handle method
    // is a CHECK error, not a codegen surprise.
    let bare = "
        fn work() -> Int fallible(IoError) {
            let f = std::io::file::open(\"/tmp/x\", \"w\") or raise;
            f.write_line(\"hi\");
            return 1;
        }
        fn main() { let n = work() or 0; }
    ";
    assert!(
        errors(bare)
            .iter()
            .any(|m| m.contains("`f.write_line` can fail (IoError) and this call says nothing about it")),
        "a bare fallible handle method must be refused: {:?}",
        errors(bare)
    );
    let addressed = "
        fn work() -> Int fallible(IoError) {
            let f = std::io::file::open(\"/tmp/x\", \"w\") or raise;
            f.write_line(\"hi\") or raise;
            let line = f.read_line();
            return len(line);
        }
        fn main() { let n = work() or 0; }
    ";
    assert!(
        errors(addressed).is_empty(),
        "the documented File pattern must typecheck: {:?}",
        errors(addressed)
    );
}

#[test]
fn renamed_stdlib_fns_check_against_their_real_signatures() {
    // The surface table's stale fd-era `open -> Int` row used to
    // win; the registered Hale-source wrapper is authoritative now.
    let wrong_arity = "
        fn work() -> Int fallible(IoError) {
            let f = std::io::file::open(\"/tmp/x\") or raise;
            return 1;
        }
        fn main() { let n = work() or 0; }
    ";
    assert!(
        !errors(wrong_arity).is_empty(),
        "open takes (path, mode) — one arg must be refused"
    );
    let nominal_return = "
        fn work() -> Int fallible(IoError) {
            let f = std::io::file::open(\"/tmp/x\", \"w\") or raise;
            let b: Bool = f;
            return 1;
        }
        fn main() { let n = work() or 0; }
    ";
    assert!(
        errors(nominal_return)
            .iter()
            .any(|m| m.contains("std::io::file::File")),
        "open's success type is the File handle, named publicly: {:?}",
        errors(nominal_return)
    );
}
