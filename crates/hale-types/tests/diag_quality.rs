//! GH #241: diagnostic-quality checks — user errors that
//! previously escaped to spanless codegen internal errors now
//! die at check phase, and typo diags carry did-you-mean hints.

use hale_syntax::parse_source;
use hale_types::symbol::Bundle;

fn diags(src: &str) -> Vec<String> {
    let program = parse_source(src).expect("parse");
    let mut programs: std::collections::BTreeMap<
        String,
        &hale_syntax::ast::Program,
    > = std::collections::BTreeMap::new();
    programs.insert("test.hl".to_string(), &program);
    let bundle = Bundle::new(programs);
    let (scope, mut ds) = hale_types::resolve::build_top_scope(&bundle);
    ds.extend(hale_types::check::check_bundle(&bundle, &scope, true));
    ds.iter().map(|d| d.message.clone()).collect()
}

#[test]
fn printing_a_struct_renders_it() {
    // GH #241 made this an error with a span, replacing a spanless
    // codegen crash. GH #469 made it legal instead: the reason it
    // was an error was that nothing rendered records, and now
    // something does. What #241 was actually protecting — that the
    // failure arrives at check phase with a span rather than as a
    // backend internal error — is preserved by the LOCUS case
    // below, which is refused permanently rather than pending an
    // implementation.
    let src = r#"
        type P { x: Int = 0; }
        fn main() {
            let p = P { x: 1 };
            println("p=", p);
        }
    "#;
    let ds = diags(src);
    assert!(
        !ds.iter().any(|m| m.contains("cannot render")),
        "a struct of printable fields renders; got: {:?}",
        ds
    );
}

#[test]
fn printing_a_locus_is_a_check_error() {
    // The exclusion that stays. A locus is flow, not shape, and
    // rendering one would read back the `params` a `@sealed` locus
    // exists to confine (GH #436).
    let src = r#"
        locus Svc { params { n: Int = 1; } }
        main locus App { params { s: Svc = Svc { }; } }
        fn main() { let a = App { }; println("s=", a.s); }
    "#;
    let ds = diags(src);
    assert!(
        ds.iter().any(|m| m.contains("cannot render") && m.contains("`Svc`")),
        "expected printable diag; got: {:?}",
        ds
    );
}

#[test]
fn printing_a_struct_with_an_unprintable_field_is_a_check_error() {
    // Recursion means one bad field anywhere makes the whole
    // record unprintable — the check still has a span and still
    // names the type the author wrote.
    let src = r#"
        type P { blob: Bytes; }
        fn main() {
            let p = P { blob: b"x" };
            println("p=", p);
        }
    "#;
    let ds = diags(src);
    assert!(
        ds.iter().any(|m| m.contains("cannot render") && m.contains("`P`")),
        "expected printable diag; got: {:?}",
        ds
    );
}

#[test]
fn string_plus_struct_renders_it() {
    // The `String + printable` coercion and the printable set are
    // one rule, so this moved with GH #469 for the same reason.
    let src = r#"
        type P { x: Int = 0; }
        fn main() {
            let p = P { x: 1 };
            let s = "v: " + p;
            println(s);
        }
    "#;
    let ds = diags(src);
    assert!(ds.is_empty(), "String + struct now renders; got: {:?}", ds);
}

#[test]
fn string_plus_locus_is_still_a_check_error() {
    let src = r#"
        locus Svc { params { n: Int = 1; } }
        main locus App { params { s: Svc = Svc { }; } }
        fn main() { let a = App { }; println("v: " + a.s); }
    "#;
    let ds = diags(src);
    assert!(
        !ds.is_empty(),
        "expected a diag for String + locus; got none"
    );
}

#[test]
fn printing_an_enum_stays_legal() {
    let src = r#"
        type Light = enum { Red, Green };
        fn main() {
            let l = Light::Red;
            println("light: ", l);
        }
    "#;
    let ds = diags(src);
    assert!(
        !ds.iter().any(|m| m.contains("cannot render")),
        "enum printing must stay legal; got: {:?}",
        ds
    );
}

#[test]
fn abs_on_string_is_a_check_error() {
    let src = r#"
        fn main() {
            println(abs("hi"));
        }
    "#;
    let ds = diags(src);
    assert!(
        ds.iter().any(|m| m.contains("`abs` takes numeric")),
        "expected numeric-builtin diag; got: {:?}",
        ds
    );
}

#[test]
fn field_typo_gets_did_you_mean() {
    let src = r#"
        type Order { quantity: Int = 0; }
        fn main() {
            let o = Order { quantity: 2 };
            println(o.quantty);
        }
    "#;
    let ds = diags(src);
    assert!(
        ds.iter().any(|m| m.contains("did you mean `quantity`")),
        "expected did-you-mean; got: {:?}",
        ds
    );
}

#[test]
fn a_fixed_array_and_a_bounded_are_chain_sources() {
    // These two used to fail with "no field `get`": chains desugar
    // to a loop fetching each element through the source's `get`,
    // and the type-level collections had no such accessor, so they
    // could not anchor a chain at all. They answer `get` now, so the
    // programs below are ordinary (downstream handoff).
    //
    // Kept as a DIAGNOSTIC test rather than only a codegen one: the
    // failure mode was a confusing message on a reasonable program,
    // and the fix is that there is no message.
    for src in [
        r#"
            locus L {
                params { arr: [Int; 4] = [1, 2, 3, 4]; }
                fn c() -> Int { return self.arr.filter(it > 2).count(); }
            }
            fn main() { }
        "#,
        r#"
            fn take(b: bounded[Int; 8]) -> Int {
                return b.filter(it > 2).count();
            }
            fn main() { }
        "#,
    ] {
        let ds = diags(src);
        assert!(
            ds.is_empty(),
            "a chain over a type-level collection should check clean; \
             got: {:?}",
            ds
        );
    }
}

#[test]
fn a_real_field_typo_still_gets_did_you_mean_not_the_chain_hint() {
    // The chain hint must not swallow the ordinary did-you-mean path:
    // `.get` is the chain accessor, but a plain field typo on a struct
    // is not a chain and keeps its own hint.
    let src = r#"
        type Order { quantity: Int = 0; }
        fn main() {
            let o = Order { quantity: 2 };
            println(o.quantty);
        }
    "#;
    let ds = diags(src);
    assert!(
        ds.iter().any(|m| m.contains("did you mean `quantity`")
            && !m.contains("element chain")),
        "did-you-mean must be unaffected by the chain hint; got: {:?}",
        ds
    );
}

/// Locus param defaults are typechecked.
///
/// They were not. `check_locus_member` skipped the `Params` block
/// with a comment claiming defaults "are checked against declared
/// types implicitly when the param is referenced" — they weren't, so
/// a mistyped or unresolvable default passed `hale check` and failed
/// in codegen, which is a check/build divergence on one of the most
/// common things in a Hale program.
///
/// Found while writing an HTTP example: `handler: u` referencing a
/// sibling param checked clean and then failed to build with
/// "unknown identifier `u`" and no location.
#[test]
fn a_param_default_is_typechecked() {
    // A bare name resolves to top-level CONST scope, not to sibling
    // params — verified by giving a const and a param the same name
    // and observing the const win. So this is a genuine unknown
    // identifier, and the diagnostic should say the spelling that
    // works rather than leaving the reader to guess.
    let ds = diags(
        r#"
        locus I { params { n: Int = 0; } }
        locus L { params { a: I = I { }; b: I = a; } }
        fn main() { let l = L { }; }
    "#,
    );
    assert!(
        ds.iter().any(|d| d.contains("unknown identifier `a`")
            && d.contains("self.a")),
        "should name the sibling and the working spelling: {:?}",
        ds
    );

    // Declared-vs-default type mismatch.
    let ds = diags(
        r#"
        locus L { params { n: Int = "nope"; } }
        fn main() { let l = L { }; }
    "#,
    );
    assert!(
        ds.iter()
            .any(|d| d.contains("declared `Int`") && d.contains("`String`")),
        "{:?}",
        ds
    );
}

/// The shapes that must keep working — each of these is a way a
/// default legitimately reaches a value, and a naive check rejects
/// at least one of them.
#[test]
fn legitimate_param_defaults_are_not_rejected() {
    for (what, src) in [
        (
            "self.<sibling>",
            r#"locus L { params { n: Int = 1; m: Int = self.n; } }
               fn main() { let l = L { }; }"#,
        ),
        (
            "a top-level const",
            r#"const B: Int = 7;
               locus L { params { n: Int = B; } }
               fn main() { let l = L { }; }"#,
        ),
        (
            "an opaque multi-segment stdlib handle",
            r#"locus L {
                 params { s: std::io::tcp::Stream = std::io::tcp::Stream { }; }
               }
               fn main() { let l = L { }; }"#,
        ),
        (
            // plain assignability does not know about conformance
            "a locus conforming to the interface the param is typed as",
            r#"interface P { fn go(); }
               locus V1 { fn go() { } }
               locus L { params { p: P = V1 { }; } }
               fn main() { let l = L { }; }"#,
        ),
    ] {
        let ds = diags(src);
        let param_errs: Vec<&String> =
            ds.iter().filter(|d| d.contains("param `")).collect();
        assert!(
            param_errs.is_empty(),
            "{} must be accepted: {:?}",
            what,
            param_errs
        );
    }
}

#[test]
fn a_bounded_place_is_assigned_whole_from_its_own_type_only() {
    // A bounded field copies another of its own type whole (the
    // behaviour is pinned in tests/hale/bounded_whole_assign_test.hl);
    // any other value is refused at the assignment, once, naming the
    // place's type.
    let ok = diags(
        r#"
        type A { xs: bounded[String; 4]; }
        fn main() {
            let mut a = A { };
            let b = A { };
            a.xs = b.xs;
        }
    "#,
    );
    assert!(ok.is_empty(), "a same-typed whole assignment checks clean; got: {ok:?}");
    let ds = diags(
        r#"
        type A { xs: bounded[String; 4]; }
        type B { xs: bounded[String; 8]; }
        fn main() {
            let mut a = A { };
            let b = B { };
            a.xs = b.xs;
            a.xs = "a";
        }
    "#,
    );
    assert_eq!(ds.len(), 2, "one refusal per assignment; got: {ds:?}");
    assert!(ds[0].contains("not assignable from `bounded[String; 8]`"), "got: {ds:?}");
    assert!(
        ds[1].contains(
            "a `bounded[String; 4]` is assigned whole only from another `bounded[String; 4]` or an array literal"
        ),
        "got: {ds:?}"
    );
    // GH #1951: a bounded local is the frame's own list, assigned whole
    // from a place, another local or a literal.
    let ok = diags(
        r#"
        type R { xs: bounded[String; 2]; }
        locus L {
            params { xs: bounded[String; 2]; }
            fn put(r: R) {
                let mut dest = self.xs;
                dest = r.xs;
                dest = ["a", "b"];
                dest = [];
                self.xs = dest;
                self.xs = ["c"];
            }
        }
        fn main() { }
    "#,
    );
    assert!(ok.is_empty(), "a bounded local and a place are assigned whole; got: {ok:?}");
}

#[test]
fn a_route_params_copy_taken_before_the_match_is_warned_at_its_capture_read() {
    // `is_route` writes its `:name` captures into `c.params`; a copy
    // taken before the match never sees them, so `path_param` on it is
    // "" for every route. Warned at the read, naming the working spelling.
    let ds = diags(
        r#"
        fn route(req: std::http::Request) -> String {
            let c = std::http::build_context(req);
            let p = c.params;
            if std::http::is_route(c, "GET", "/m/:model") {
                return std::http::path_param(p, "model");
            }
            return "";
        }
        fn main() { }
    "#,
    );
    let warned: Vec<&String> = ds.iter().filter(|m| m.contains("is a copy of `c.params`")).collect();
    assert_eq!(warned.len(), 1, "one warning at the read; got: {ds:?}");
    assert!(warned[0].contains("`std::http::path_param(c.params, …)`"), "got: {ds:?}");

    // The shapes that read what the match wrote, or need no capture,
    // are not warned: the context's own params after the match, a copy
    // taken after the match, a query read through the early copy.
    let clean = diags(
        r#"
        fn route(req: std::http::Request) -> String {
            let c = std::http::build_context(req);
            let early = c.params;
            if std::http::is_route(c, "GET", "/a/:id") {
                return std::http::path_param(c.params, "id") + std::http::query_param(early, "q");
            }
            if std::http::is_route(c, "GET", "/b/:id") {
                let late = c.params;
                return std::http::path_param(late, "id");
            }
            return "";
        }
        fn main() { }
    "#,
    );
    assert!(!clean.iter().any(|m| m.contains("is a copy of")), "got: {clean:?}");
}

/// An assignment target's field path is resolved as a read's is: a field
/// the owner does not declare is refused with the read path's diagnostic,
/// one level down a child or several. It used to check clean and fail
/// only at the build ("no field `record` on `self.j`").
#[test]
fn an_assignment_target_names_only_declared_fields() {
    let refused = |body: &str, field: &str, owner: &str| {
        let src = format!(
            r#"
            type Pair {{ a: String = ""; b: Int = 0; }}
            type Rec {{ p: Pair = Pair {{ }}; ps: [Pair; 2] = [Pair {{ }}, Pair {{ }}]; }}
            locus Inner {{ params {{ repo: String = "."; rec: Rec = Rec {{ }}; }} }}
            locus Outer {{
                params {{ j: Inner = Inner {{ }}; rec: Rec = Rec {{ }}; }}
                birth() {{ {body} }}
            }}
            fn main() {{ let o = Outer {{ }}; println(o.j.repo); }}
        "#
        );
        let ds = diags(&src);
        let want = format!("no field `{field}` on `{owner}`");
        assert!(ds.iter().any(|m| m.starts_with(&want)), "`{body}`: want {want}; got {ds:?}");
    };
    // the issue's two forms
    refused(r#"self.j.missing = "x";"#, "missing", "Inner");
    refused(r#"self.j.record.repo = "x";"#, "record", "Inner");
    // each shape of a place
    refused(r#"self.nope = 1;"#, "nope", "Outer");
    refused(r#"self.rec.p.c = 1;"#, "c", "Pair");
    refused(r#"self.rec.ps[0].c = 1;"#, "c", "Pair");
    refused(r#"let mut r = Rec { }; r.q = 1;"#, "q", "Rec");
    refused(r#"let h = Inner { }; h.repoo = "x";"#, "repoo", "Inner");
    // a near name is offered
    let ds = diags(
        r#"
        locus Inner { params { repo: String = "."; } }
        locus Outer { params { j: Inner = Inner { }; } birth() { self.j.rpeo = "x"; } }
        fn main() { }
    "#,
    );
    assert!(ds.iter().any(|m| m.contains("no field `rpeo` on `Inner` — did you mean `repo`?")), "{ds:?}");

    // the value is held to the field's type down the path
    let ds = diags(
        r#"
        type Pair { a: String = ""; b: Int = 0; }
        locus Inner { params { repo: String = "."; p: Pair = Pair { }; } }
        locus Outer { params { j: Inner = Inner { }; } birth() { self.j.p.a = 5; } }
        fn main() { }
    "#,
    );
    assert!(ds.iter().any(|m| m.contains("target type `String` not assignable from `Int`")), "{ds:?}");

    // every shape, declared, checks clean
    let ds = diags(
        r#"
        type Pair { a: String = ""; b: Int = 0; }
        type Rec { p: Pair = Pair { }; ps: [Pair; 2] = [Pair { }, Pair { }]; }
        locus Inner { params { repo: String = "."; rec: Rec = Rec { }; } }
        locus Outer {
            params { j: Inner = Inner { }; rec: Rec = Rec { }; n: Int = 0; }
            birth() {
                self.n = 1;
                self.j.repo = "x";
                self.j.rec.p.a = "y";
                self.rec.p.b = 2;
                self.rec.ps[1].a = "z";
                let mut r = Rec { };
                r.p.a = "w";
                r.ps[0].b = 3;
                let h = Inner { };
                h.repo = "v";
            }
        }
        fn main() { }
    "#,
    );
    assert!(ds.is_empty(), "{ds:?}");
}

/// spec/api.md § Error classes: a variant's class is one of the five words,
/// and any other is refused at it, naming the classes.
#[test]
fn an_error_class_is_one_of_the_classes() {
    let ds = diags(
        r#"
        type E = enum { @not_found A, @conflict B(String), @invalid C, @forbidden D, @unavailable F, G };
        type Bad = enum { @missing A, B };
        fn main() { }
    "#,
    );
    let hits: Vec<&String> = ds.iter().filter(|m| m.contains("is no error class")).collect();
    assert_eq!(hits.len(), 1, "{ds:?}");
    assert!(hits[0].starts_with("`@missing` on the variant `A` of `Bad`"), "{ds:?}");
    assert!(hits[0].contains("`@not_found`, `@conflict`, `@invalid`, `@forbidden`, `@unavailable`"), "{ds:?}");
    assert_eq!(ds.len(), 1, "nothing else: {ds:?}");
}

/// `==` on an enum holds only when every payload of every variant has its
/// own `==`, through nested enums; a struct payload is refused at the
/// check, naming the path to it (it failed at the build, "match on
/// TypeRef not supported").
#[test]
fn enum_equality_needs_every_payload_to_compare() {
    let ds = diags(
        r#"
        type P { a: Int; }
        type Inner = enum { X(P), Y };
        type E = enum { A(Int), B(Inner) };
        type F = enum { A(P), B };
        type G = enum { A(Int, String), B(Bytes) };
        type H = enum { A(Int, String), B };
        fn main() {
            let e = E::A(1) == E::A(1);
            let f = F::B != F::B;
            let g = G::A(1, "") == G::A(1, "");
            let h = H::A(1, "") == H::B;
        }
    "#,
    );
    assert!(ds.iter().any(|m| m.starts_with("`==` does not apply to `E`: its variant `B` carries `Inner`, whose variant `X` carries a struct (`P`)")), "{ds:?}");
    assert!(ds.iter().any(|m| m.starts_with("`!=` does not apply to `F`: its variant `A` carries a struct (`P`)")), "{ds:?}");
    assert!(ds.iter().any(|m| m.starts_with("`==` does not apply to `G`: its variant `B` carries a byte string (`Bytes`)")), "{ds:?}");
    assert_eq!(ds.len(), 3, "`H` compares: {ds:?}");
}

/// Review of #1616: a generic enum's monomorph (`Value<P>`, `Value_P`) is
/// judged by its substituted payloads, as an enum carrying it is: a struct
/// argument is refused at the check (it failed at the build), and an `Int`
/// or a comparable enum argument compares.
#[test]
fn a_generic_enums_equality_is_its_arguments() {
    let ds = diags(
        r#"
        type P { n: Int; }
        type Inner = enum { A, B(Int) };
        type Value<T> = enum { Some(T), None };
        type Outer = enum { Has(Value<P>), Empty };
        fn same(a: Value<P>, b: Value<P>) -> Bool { return a == b; }
        fn outer(a: Outer, b: Outer) -> Bool { return a == b; }
        fn ints(a: Value<Int>, b: Value<Int>) -> Bool { return a == b; }
        fn inners(a: Value<Inner>, b: Value<Inner>) -> Bool { return a != b; }
        fn main() { }
    "#,
    );
    assert!(ds.iter().any(|m| m.starts_with("`==` does not apply to `Value_P`: its variant `Some` carries a struct (`P`)")), "{ds:?}");
    assert!(
        ds.iter().any(|m| m.starts_with("`==` does not apply to `Outer`: its variant `Has` carries `Value_P`, whose variant `Some` carries a struct (`P`)")),
        "{ds:?}"
    );
    assert_eq!(ds.len(), 2, "`Value<Int>` and `Value<Inner>` compare: {ds:?}");
}


/// GH #1608 follow-up: a pointer-shaped element stored into a bounded place
/// under a parameter is kept in the frame that calls (a free fn) or in the
/// member's scratch (a locus member). A free fn's call that hands it a
/// place of a locus is refused at the argument, and so is a member doing
/// it at all; a frame-local place, a copy of a record, a scalar element and
/// a free fn's own body are sound.
#[test]
fn an_element_stored_through_a_parameters_place_is_refused_where_it_cannot_last() {
    let ds = diags(
        r#"
        type Row { xs: bounded[String; 4]; n: bounded[Int; 4]; }
        fn fill(r: Row, k: Int) { r.xs.push("x" + to_string(k)) or raise; }
        fn relay(r: Row, k: Int) { fill(r, k); }
        fn ints(r: Row) { r.n.push(1) or raise; }
        locus L {
            params { row: Row = Row { }; }
            fn put(k: Int) {
                fill(self.row, k);
                relay(self.row, k);
                ints(self.row);
                let mut mine = Row { };
                fill(mine, k);
                let copy = self.row;
                fill(copy, k);
                self.row = mine;
            }
            fn through(r: Row, k: Int) {
                r.xs.set(0, "m" + to_string(k)) or raise;
            }
        }
        fn main() { }
    "#,
    );
    let calls: Vec<&String> = ds.iter().filter(|m| m.contains("stores pointer-shaped elements")).collect();
    assert_eq!(calls.len(), 2, "fill(self.row) and relay(self.row); got: {ds:?}");
    assert!(calls.iter().all(|m| m.contains("this locus's arena")), "{ds:?}");
    assert!(calls[0].starts_with("`fill`") && calls[1].starts_with("`relay`"), "{ds:?}");
    let member: Vec<&String> = ds.iter().filter(|m| m.contains("under a parameter of a locus member")).collect();
    assert_eq!(member.len(), 1, "the member's own set; got: {ds:?}");
    assert!(member[0].starts_with("`set` of a `String` element"), "{ds:?}");
    assert_eq!(ds.len(), 3, "nothing else: {ds:?}");
}

/// The stdlib's `std::http::is_route` writes its captures into
/// `ctx.params`: a context a locus holds is refused as its argument, and a
/// frame's own is not.
#[test]
fn is_route_on_a_context_a_locus_holds_is_refused() {
    let ds = diags(
        r#"
        locus Api {
            params { last: std::http::Context = std::http::build_context(std::http::Request { method: "GET", path: "/", body: "" }); }
            fn handle(req: std::http::Request) -> std::http::Response {
                let ctx = std::http::build_context(req);
                if std::http::is_route(ctx, "GET", "/u/:id") {
                    return std::http::Response { status: 200, body: std::http::path_param(ctx.params, "id") };
                }
                if std::http::is_route(self.last, "GET", "/v/:id") {
                    return std::http::Response { status: 200, body: "" };
                }
                return std::http::Response { status: 404, body: "" };
            }
        }
        fn main() { }
    "#,
    );
    let hits: Vec<&String> = ds.iter().filter(|m| m.contains("stores pointer-shaped elements")).collect();
    assert_eq!(hits.len(), 1, "{ds:?}");
    assert!(hits[0].starts_with("`std::http::is_route`"), "{ds:?}");
}

/// Review of #1612: an alias of the element or of the bounded type is the
/// same place (refused); a writer reached through a function value is the
/// writer (refused), and one the check cannot name is refused when handed
/// such a place; an owned record copy is no view (accepted).
#[test]
fn a_parameter_place_writer_is_found_through_aliases_and_fn_values() {
    let refused = |src: &str, why: &str| {
        let ds = diags(src);
        assert!(ds.iter().any(|m| m.contains("pointer-shaped elements")), "{why}: {ds:?}");
    };
    refused(
        r#"
        type Text = String;
        type Row { xs: bounded[Text; 4]; }
        fn fill(r: Row) { r.xs.push("fresh" + to_string(1)) or raise; }
        locus L { params { row: Row = Row { }; } fn put() { fill(self.row); } }
        fn main() { }
    "#,
        "an alias of the element",
    );
    refused(
        r#"
        type Items = bounded[String; 4];
        type Row { xs: Items; }
        fn fill(r: Row) { r.xs.push("fresh" + to_string(1)) or raise; }
        locus L { params { row: Row = Row { }; } fn put() { fill(self.row); } }
        fn main() { }
    "#,
        "an alias of the bounded type",
    );
    refused(
        r#"
        type Row { xs: bounded[String; 4]; }
        fn fill(r: Row) { r.xs.push("fresh" + to_string(1)) or raise; }
        locus L { params { row: Row = Row { }; } fn put() { let f = fill; f(self.row); } }
        fn main() { }
    "#,
        "a writer through a function value",
    );
    refused(
        r#"
        type Row { xs: bounded[String; 4]; }
        fn apply(g: fn (Row) -> (), r: Row) { g(r); }
        locus L { params { row: Row = Row { }; } fn put() { apply(fill_one, self.row); } }
        fn fill_one(r: Row) { r.xs.push("x") or raise; }
        fn main() { }
    "#,
        "a call through a fn the check cannot name",
    );
    let ds = diags(
        r#"
        type Row { xs: bounded[String; 4]; }
        fn fill(r: Row) { let copy = r; copy.xs.push("fresh" + to_string(1)) or raise; }
        locus L { params { row: Row = Row { }; } fn put() { fill(self.row); } }
        fn main() { }
    "#,
    );
    assert!(!ds.iter().any(|m| m.contains("pointer-shaped elements")), "an owned copy is no view: {ds:?}");
}

/// `diags` over a program the snapshot minted, as the toolchain checks
/// it: each use names its declaration (`Snapshot::binding_of`).
fn minted_diags(src: &str) -> Vec<String> {
    let mut program = parse_source(src).expect("parse");
    hale_types::desugar_sequence::desugar_before_check(
        &mut [&mut program],
        &hale_types::desugar_sequence::Sequence { import_renames: &[], default_surface: "" },
    );
    let ids = hale_types::snapshot::mint([("test.hl", &mut program)], &[]);
    let mut programs = std::collections::BTreeMap::new();
    programs.insert("test.hl".to_string(), &program);
    let mut bundle = Bundle::new(programs);
    bundle.snapshot = ids;
    let (scope, mut ds) = hale_types::resolve::build_top_scope(&bundle);
    ds.extend(hale_types::check::check_bundle(&bundle, &scope, true));
    ds.iter().map(|d| d.message.clone()).collect()
}

/// Fifth review of #1612: a type parameter is the fn's own binding, opaque,
/// whatever global type shares its name (a record `T`, a locus `T`): the
/// field path through it may be a writer's place, so the call is refused.
#[test]
fn a_type_parameter_is_not_a_global_type_of_its_name() {
    for global in ["type T { other: Int; }", "type T { xs: bounded[Int; 4]; }", "locus T { }"] {
        let ds = minted_diags(&format!(
            r#"{global}
            type Row {{ xs: bounded[String; 4]; }}
            fn fill<T>(r: T) {{ r.xs.push("fresh" + to_string(1)) or raise; }}
            locus L {{ params {{ row: Row = Row {{ }}; }} fn put() {{ fill(self.row); }} }}
            fn main() {{ }}"#
        ));
        assert!(ds.iter().any(|m| m.contains("pointer-shaped elements")), "{global}: {ds:?}");
    }
}

/// Second review of #1612: a fn value's target follows the binding a call
/// names. Assigned (`f = fill;`), the binding names no one fn and the call
/// is refused for any argument holding such a place; an inner `let f`
/// names nothing after its block, so the outer writer is still refused;
/// a tuple `let` binds each name to its element. A shadowing owned copy
/// (`let r = r;`) is not the parameter, so writing its places is no write
/// through it, and a member's `let r = Row { }` shadowing its parameter is
/// a frame-local place.
#[test]
fn a_parameter_place_writer_follows_bindings_not_spellings() {
    const PRE: &str = r#"
        type Row { xs: bounded[String; 4]; }
        fn fill(r: Row) { r.xs.push("fresh" + to_string(1)) or raise; }
        fn noop(r: Row) { }
        fn gfill<T>(r: Row, value: T) { r.xs.push("fresh" + to_string(1)) or raise; }
        fn gapply<T>(g: fn (T) -> (), x: T) { g(x); }
        fn pass_on(r: Row) { gapply(fill, r); }
        fn gid<T>(x: T) { }
        fn tfill<T>(r: T) { r.xs.push("fresh" + to_string(1)) or raise; }
        fn vfill<T>(r: T) { let mut dst = r.xs; dst.push("fresh" + to_string(1)) or raise; }
        fn afill<T>(r: T) { let mut dst: bounded[String; 4] = r.xs; dst.push("fresh" + to_string(1)) or raise; }
    "#;
    let refused = |body: &str, why: &str| {
        let src = format!("{PRE} locus L {{ params {{ row: Row = Row {{ }}; }} fn put() {{ {body} }} }}\nfn main() {{ }}");
        let ds = minted_diags(&src);
        assert!(ds.iter().any(|m| m.contains("pointer-shaped elements")), "{why}: {ds:?}");
    };
    let accepted = |src: &str, why: &str| {
        let ds = minted_diags(&format!("{PRE}{src}\nfn main() {{ }}"));
        assert!(!ds.iter().any(|m| m.contains("pointer-shaped elements")), "{why}: {ds:?}");
    };
    refused("let mut f = noop; f = fill; f(self.row);", "a binding assigned a writer");
    refused("let mut f = fill; f(self.row); f = noop;", "a binding assigned after the call");
    refused(
        "let f = fill; if true { let f = noop; f(self.row); } f(self.row);",
        "the outer writer after an inner binding's block",
    );
    refused("let (f, n) = (fill, 0); f(self.row);", "a tuple binder");
    accepted(
        "locus L { params { row: Row = Row { }; } fn put() { let (f, n) = (noop, 0); f(self.row); } }",
        "a tuple binder of a non-writer",
    );
    accepted(
        "locus L { params { row: Row = Row { }; } fn put() { let f = fill; if true { let f = noop; f(self.row); } } }",
        "the inner non-writer",
    );
    accepted(
        r#"fn copy_fill(r: Row) { let r = r; r.xs.push("fresh" + to_string(1)) or raise; }
        locus L { params { row: Row = Row { }; } fn put() { copy_fill(self.row); } }"#,
        "a shadowing owned copy",
    );
    accepted(
        "locus L { fn put(r: Row) { let r = Row { }; fill(r); } }",
        "a member's fresh local shadowing its parameter",
    );
    // a generic writer is a writer (third review): its parameter of a
    // concrete record type is written through, and one of a type
    // parameter may be such a record
    refused("gfill(self.row, 1);", "a generic writer");
    // a field path through a type parameter, which the template cannot
    // resolve, may be a bounded place (fourth review)
    refused("tfill(self.row);", "a field path through a type parameter");
    // fifth review, revisited by decisions F.49 (GH #1951): a local bound
    // through a type parameter is the fn's own copy, a bounded one too, so
    // writing it writes no place of the caller's
    accepted(
        "locus L { params { row: Row = Row { }; } fn put() { vfill(self.row); afill(self.row); } }",
        "a local bound from a field path through a type parameter is a copy",
    );
    refused("pass_on(self.row);", "a generic fn handing a type parameter to a fn value");
    accepted(
        "locus L { params { row: Row = Row { }; } fn put() { gid(self.row); } }",
        "a generic fn that writes nothing",
    );
    let ds = minted_diags(&format!(
        "{PRE} locus L {{ fn put(r: Row) {{ fill(r); }} }}\nfn main() {{ }}"
    ));
    assert!(
        ds.iter().any(|m| m.contains("pointer-shaped elements") && m.contains("not this member's")),
        "the member's parameter itself is still refused: {ds:?}"
    );
}

/// GH #1951: a fn, a method and an interface's method return a `bounded`
/// by value (written or through an alias), and an array literal at a
/// declared `bounded[T; N]` site is that bounded. A literal longer than
/// the capacity, an element of another type, a write intrinsic on a call's
/// result and a field default are refused where they are written.
#[test]
fn a_bounded_returns_by_value_and_its_literal_fits_its_capacity() {
    let ok = diags(
        r#"
        type E { code: Int; }
        type Items = bounded[Int; 4];
        type Row { names: bounded[String; 4]; }
        fn names() -> bounded[String; 4] { let mut r = Row { }; r.names.push("a") or discard; return r.names; }
        fn ints() -> bounded[Int; 4] fallible(E) { return [1]; }
        fn none() -> Items { return []; }
        locus L { params { xs: bounded[Int; 4]; } fn get() -> Items { return self.xs; } }
        interface I { fn get() -> bounded[Int; 4]; }
        fn take(xs: bounded[Int; 4]) -> Int { return xs.count(); }
        fn main() {
            let r = Row { names: ["a", "b"] };
            let n = take([1, 2]) + take([]) + names().count() + none().count();
            let e = Row { names: [] };
            let mut mine: bounded[String; 4] = [];
            mine.push("x") or discard;
        }
    "#,
    );
    assert!(ok.is_empty(), "`[]` takes its element type from each declared site: {ok:?}");

    let src = r#"
        type Row { names: bounded[String; 2]; }
        type Def { names: bounded[String; 2] = ["a"]; }
        fn make() -> bounded[Int; 2] { return [1, 2, 3]; }
        fn main() {
            let xs: bounded[Int; 2] = [1, 2, 3];
            let ys: bounded[Int; 2] = ["a"];
            let r = Row { names: [1] };
            make().push(1) or discard;
            make().clear();
        }
    "#;
    let program = parse_source(src).expect("parse");
    let mut programs: std::collections::BTreeMap<String, &hale_syntax::ast::Program> =
        std::collections::BTreeMap::new();
    programs.insert("test.hl".to_string(), &program);
    let bundle = Bundle::new(programs);
    let (scope, mut found) = hale_types::resolve::build_top_scope(&bundle);
    found.extend(hale_types::check::check_bundle(&bundle, &scope, true));
    // Each refusal with the line it is located on.
    let ds: Vec<(usize, String)> = found
        .iter()
        .map(|d| (src[..d.span.start.0 as usize].matches('\n').count() + 1, d.message.clone()))
        .collect();
    let has = |needle: &str, line: usize| {
        assert!(ds.iter().any(|(l, m)| m.contains(needle) && *l == line), "{needle} at line {line}: {ds:?}")
    };
    has("a `bounded[Int; 2]` holds at most 2 elements, and this literal has 3", 4);
    has("a `bounded[Int; 2]` holds at most 2 elements, and this literal has 3", 6);
    has("an element of `String` in a literal of `bounded[Int; 2]`", 7);
    has("an element of `Int` in a literal of `bounded[String; 2]`", 8);
    has("a call's result is no place to push into", 9);
    has("a call's result is no place to clear", 10);
    has("type `Def` field `names`: a `bounded[String; 2]` starts empty and takes no default", 3);
    assert_eq!(ds.len(), 7, "{ds:?}");
}

/// `len` of a `bounded` (written or through an alias) is refused at the
/// check, pointing at `count`: the build has no `len` of one, and the
/// check passed it. `count` on it, and `len` of a String or an array, pass.
#[test]
fn len_of_a_bounded_is_refused_for_count() {
    let ds = diags(
        r#"
        type Items = bounded[Int; 4];
        type Row { xs: bounded[String; 4]; ys: Items; }
        fn main() {
            let r = Row { };
            let a = len(r.xs);
            let b = len(r.ys);
            let c = r.xs.count();
            let d = len("abc");
            let e = len([1, 2, 3]);
        }
    "#,
    );
    let hits: Vec<&String> = ds.iter().filter(|m| m.starts_with("`len` does not apply")).collect();
    assert_eq!(hits.len(), 2, "{ds:?}");
    assert!(hits[0].contains("`bounded[String; 4]`") && hits[0].contains("`x.count()`"), "{hits:?}");
    assert!(hits[1].contains("`bounded[Int; 4]`"), "{hits:?}");
    assert_eq!(ds.len(), 2, "nothing else: {ds:?}");
}

/// `len` of a form locus is refused at the check, pointing at the
/// form's synthesized `len()` (spec/forms.md § Synthesized methods):
/// `len(x)`'s row admits no locus (spec/types.md § Value builtins), and
/// the build refused it with no file or line while the check passed it
/// (downstream handoff). The hint spells the receiver as written: a
/// local, `self`, or a field chain over one. `v.len()`, and `len` of a
/// String, pass.
#[test]
fn len_of_a_form_locus_is_refused_for_its_len_method() {
    let ds = diags(
        r#"
        @form(vec)
        locus V { capacity { heap items of String; } }
        @form(ring_buffer, cap = 4)
        locus R { capacity { pool events of Int; } }
        locus Holder {
            params { v: V = V { }; }
            fn n() -> Int { return len(self.v); }
        }
        fn main() {
            let v = V { };
            let r = R { };
            let a = len(v);
            let b = len(r);
            let c = v.len();
            let d = len("abc");
            let h = Holder { };
        }
    "#,
    );
    let hits: Vec<&String> = ds.iter().filter(|m| m.starts_with("`len` does not apply")).collect();
    assert_eq!(hits.len(), 3, "{ds:?}");
    assert!(hits[0].contains("`V`") && hits[0].contains("`@form(vec)`") && hits[0].contains("`self.v.len()`"), "{hits:?}");
    assert!(hits[1].contains("`V`") && hits[1].contains("`v.len()`"), "{hits:?}");
    assert!(hits[2].contains("`R`") && hits[2].contains("`@form(ring_buffer)`") && hits[2].contains("`r.len()`"), "{hits:?}");
    assert_eq!(ds.len(), 3, "nothing else: {ds:?}");
}

/// A block used as a value takes its trailing `match` as its value
/// (spec/semantics.md, `match` is dual-position: as a block's value), so
/// the match is checked as an expression there: arms of two types are
/// refused at the match, and arms with no value leave the block with
/// none, which the `let` refuses. The same block ending in a tail
/// expression, and a trailing `match` in a fn body, pass.
#[test]
fn a_blocks_trailing_match_is_typed_as_its_value() {
    let ds = diags(
        r#"
        fn tell(n: Int) { println(n); }
        fn main() {
            let a = { let m = 1; match m { 1 -> 2, _ -> "s" } };
            let b = { let m = 1; match m { 1 -> tell(1), _ -> tell(2) } };
            let c = { let m = 1; match m { 1 -> 2, _ -> 3 } };
            let d = { let m = 1; m + 1 };
            match c { 2 -> tell(c), _ -> tell(d) }
        }
    "#,
    );
    assert_eq!(ds.len(), 2, "{ds:?}");
    assert!(ds[0].starts_with("match expression arms have mismatched types: `Int` vs `String`"), "{ds:?}");
    assert!(ds[1].starts_with("let `b` needs a value, and this expression produces none"), "{ds:?}");
}

/// `f[i]` on a `bounded[T; N]` (written or through an alias) is refused
/// at the check in value position and as an assignment target, pointing
/// at `at(f, i)` / `set(f, i, x)` (spec/types.md § bounded[T; N]: the
/// operations are the free intrinsics; `[i]` has no live count to check
/// against). The build refused it with no file or line while the check
/// passed it (downstream handoff). The element type is still what
/// follows, so `.name` after the index is typed as written; `at`, `[i]`
/// on an array, and a `bounded` inside an indexed array pass.
#[test]
fn indexing_a_bounded_is_refused_for_at_and_set() {
    let ds = diags(
        r#"
        type Rec { name: String = ""; }
        type Items = bounded[Rec; 16];
        type Row { xs: [Int; 4] = [0; 4]; }
        locus Store {
            params { items: bounded[Rec; 16]; alias: Items; rows: [Row; 2] = [Row { }, Row { }]; }
            fn read(i: Int) -> String { return self.items[i].name; }
            fn read_alias(i: Int) -> String { return self.alias[i].name; }
            fn write(i: Int) { self.items[i].name = "x"; }
            fn whole(i: Int) -> Rec { let r = self.items[i]; return r; }
            fn fine(i: Int) -> Int { let r = self.items.at(i) or Rec { }; self.rows[0].xs[i] = 1; return self.rows[1].xs[i] + len(r.name); }
        }
        fn main() { let s = Store { }; println(s.read(0)); }
    "#,
    );
    let hits: Vec<&String> = ds.iter().filter(|m| m.starts_with("`[i]` does not apply")).collect();
    assert_eq!(hits.len(), 4, "{ds:?}");
    assert!(hits[0].contains("`bounded[Rec; 16]`") && hits[0].contains("`self.items.at(i) or …`") && hits[0].contains("`self.items.set(i, x) or …`"), "{hits:?}");
    assert!(hits[1].contains("`self.alias.at(i) or …`"), "through the alias: {hits:?}");
    assert!(hits[2].contains("`self.items.set(i, x) or …`"), "the assignment target: {hits:?}");
    assert!(hits[3].contains("`self.items.at(i) or …`"), "{hits:?}");
    assert_eq!(ds.len(), 4, "nothing else: {ds:?}");
}

/// A stage-less chain terminal on a form locus (`v.sum(0.0d)` on a
/// `@form(vec)`) gets the hint an array gets, naming the form's
/// iteration surface (`v.items` for a vec, `m.entries` for a hashmap;
/// spec/forms.md § Iteration surface): until 2026-11-06 it said only
/// "no field `sum` on `V`" (downstream handoff). A method the locus
/// declares is not a terminal and gets no hint.
#[test]
fn a_stage_less_terminal_on_a_form_locus_names_its_iteration_surface() {
    let ds = diags(
        r#"
        @form(vec)
        locus V { capacity { heap items of Decimal; } }
        type E { k: Int; d: Decimal; }
        @form(hashmap)
        locus M { capacity { pool entries of E indexed_by k; } }
        locus Holder {
            params { v: V = V { }; }
            fn total() -> Decimal { return self.v.sum(0.0d); }
        }
        fn main() {
            let v = V { };
            let m = M { };
            let a = v.sum(0.0d);
            let b = m.sum(0.0d);
            let c = v.items.map(it).sum(0.0d);
            let h = Holder { };
        }
    "#,
    );
    let hits: Vec<&String> = ds.iter().filter(|m| m.starts_with("no field `sum`")).collect();
    assert_eq!(hits.len(), 3, "{ds:?}");
    assert!(hits[0].contains("`@form(vec)`") && hits[0].contains("`self.v.items.map(it).sum(…)`"), "{hits:?}");
    assert!(hits[1].contains("`v.items.map(it).sum(…)`"), "{hits:?}");
    assert!(hits[2].contains("`@form(hashmap)`") && hits[2].contains("`m.entries.map(it).sum(…)`"), "{hits:?}");
    assert_eq!(ds.len(), 3, "nothing else: {ds:?}");
}

/// A block used as a value whose trailing `match` leaves without a value
/// in every arm (spec/semantics.md, `match` as a block's value) is a
/// diverging block: refused where a value is required of it and nothing
/// else supplies one — a `let`, a call argument (Int, String, Bytes), a
/// `return`, an assignment, a record field, a Bool condition, an operand
/// of `&&` / `||`, a `while` condition, a match guard (the last four the
/// shapes whose lowering would leave live blocks open after the
/// divergence; downstream handoff review, 2026-11-07) — and legal where
/// a diverging expression is: a match expression's block arm, an `if`
/// expression's arm beside one that supplies the value, an `or`
/// substitute (the review's finding 5: v0.32.7 built the arm shape). The
/// judgment is transitive (an `if … else …` or a nested `match` each of
/// whose branches leaves, an endless `while true`); a trailing `match`
/// with a diverging arm beside a valued one is the join case and passes.
#[test]
fn a_block_whose_trailing_match_leaves_in_every_arm_is_refused() {
    let div = "{ match n { 0 -> { return 1; }, _ -> { return 2; } } }";
    let sdiv = "{ match n { 0 -> { return \"a\"; }, _ -> { return \"b\"; } } }";
    let bdiv = "{ match n { 0 -> { return true; }, _ -> { return false; } } }";
    let src = format!(
        r#"
        type Rec {{ name: String = ""; }}
        type E {{ k: Int = 0; }}
        fn risky(n: Int) -> Int fallible(E) {{ if n > 0 {{ fail E {{ k: n }}; }} return n; }}
        fn twice(n: Int) -> Int {{ return n * 2; }}
        fn shout(s: String) -> String {{ return s + "!"; }}
        fn size(b: Bytes) -> Int {{ return len(b); }}
        fn via_let(n: Int) -> Int {{ let x = {div}; return x; }}
        fn via_arm(n: Int) -> Int {{ let x = match n {{ 0 -> {div}, _ -> 3 }}; return x; }}
        fn via_if(n: Int) -> Int {{ let x = if n > 5 {{ match n {{ 6 -> {{ return 6; }}, _ -> {{ return 7; }} }} }} else {{ 9 }}; return x; }}
        fn via_or(n: Int) -> Int {{ let x = risky(n) or {{ match err.k {{ 1 -> {{ return 21; }}, _ -> {{ return 22; }} }} }}; return x; }}
        fn int_arg(n: Int) -> Int {{ let x = twice({div}); return x; }}
        fn string_arg(n: Int) -> String {{ let x = shout({sdiv}); return x; }}
        fn bytes_arg(n: Int) -> Int {{ let x = size({div}); return x; }}
        fn via_return(n: Int) -> Int {{ return {div}; }}
        fn via_assign(n: Int) -> String {{ let mut s = ""; s = {sdiv}; return s; }}
        fn via_field(n: Int) -> String {{ let r = Rec {{ name: {sdiv} }}; return r.name; }}
        fn via_cond(n: Int) -> Int {{ if {div} {{ return 0; }} return 1; }}
        fn via_and(n: Int, flag: Bool) -> Bool {{ let x = flag && {bdiv}; return x; }}
        fn via_or_op(n: Int, flag: Bool) -> Bool {{ let x = flag || {bdiv}; return x; }}
        fn via_while(n: Int) -> Int {{ while {div} {{ return 5; }} return 6; }}
        fn via_guard(n: Int) -> Int {{ let x = match n {{ 0 if {div} -> 1, _ -> 2 }}; return x; }}
        fn nested(n: Int) -> Int {{
            let x = {{ match n {{
                0 -> {{ if n > 1 {{ return 1; }} else {{ return 2; }} }},
                1 -> {{ match n {{ 1 -> {{ fail_loop(); return 3; }}, _ -> {{ return 4; }} }} }},
                _ -> {{ while true {{ fail_loop(); }} }},
            }} }};
            return x;
        }}
        fn fail_loop() {{ }}
        fn joined(n: Int) -> Int {{ let x = {{ match n {{ 0 -> {{ return 1; }}, _ -> 3 }} }}; return x; }}
        fn main() {{ println(joined(1)); }}
    "#
    );
    let ds = diags(&src);
    let hits: Vec<&String> = ds.iter().filter(|m| m.starts_with("this block ends in a `match` whose every arm leaves without a value")).collect();
    assert_eq!(hits.len(), 13, "{ds:?}");
    assert!(hits[0].contains("give an arm a value, or end the block with `return`"), "{hits:?}");
    assert_eq!(ds.len(), 13, "nothing else, and `via_arm`, `via_if`, `via_or` and `joined` pass: {ds:?}");

    // Legal where a diverging expression is, nested arms included: a
    // match arm beside valued arms, beside none, an `if` arm, an `or`
    // substitute with statements before its match; the diag names none.
    let src = format!(
        r#"
        type E {{ k: Int = 0; }}
        fn risky(n: Int) -> Int fallible(E) {{ if n > 0 {{ fail E {{ k: n }}; }} return n; }}
        fn via_arm(n: Int) -> Int {{ let x = match n {{ 0 -> {{ 10 }}, _ -> {div} }}; return x; }}
        fn all_arms(n: Int) -> Int {{ let x = match n {{ 0 -> {{ return 10; }}, _ -> {div} }}; return x; }}
        fn via_if(n: Int) -> Int {{ let x = if n > 5 {{ match n {{ 6 -> {{ return 6; }}, _ -> {{ return 7; }} }} }} else {{ 9 }}; return x; }}
        fn via_else_if(n: Int) -> Int {{ let x = if n > 5 {{ 1 }} else if n > 2 {{ 2 }} else {div}; return x; }}
        fn via_or(n: Int) -> Int {{ let x = risky(n) or {{ println("err"); match err.k {{ 1 -> {{ return 21; }}, _ -> {{ return 22; }} }} }}; return x; }}
        fn main() {{ println(via_arm(1), all_arms(1), via_if(1), via_else_if(1), via_or(0)); }}
    "#
    );
    let ds = diags(&src);
    assert!(ds.is_empty(), "{ds:?}");
}

/// The one-owner rule (spec/memory.md, invariant 3 of the per-method
/// scratch reclaim): a call publishes one arena for a callee that may
/// write through its arguments, so handing it both a record a field of
/// `self` holds and a parameter, which the caller owns, is refused at the
/// call, in two arguments or in one carrier. The diagnostic names both
/// owners and the fix. A call handing only one owner's storage, a reader,
/// or a local copy beside the held record passes.
#[test]
fn a_writer_handed_a_held_record_and_a_parameter_is_refused() {
    let program = |body: &str| {
        format!(
            r#"
type Bag {{ b: Bytes = b""; }}
locus Sink {{
    params {{ held: Bag = Bag {{ }}; }}
    fn put(x: Bag, p: Bytes) {{ x.b = p; }}
    fn put_two(a: Bag, b: Bag, p: Bytes) {{ a.b = p; b.b = p; }}
    fn read_two(a: Bag, b: Bag) -> Int {{ return len(a.b) + len(b.b); }}
    {body}
}}
fn main() {{ let s = Sink {{ }}; }}
"#
        )
    };
    let refused = |m: &String| m.contains("a record this locus holds");
    let two = diags(&program("fn mixed(x: Bag, p: Bytes) { self.put_two(self.held, x, p); }"));
    let hit: Vec<&String> = two.iter().filter(|m| refused(m)).collect();
    assert_eq!(hit.len(), 1, "two arguments of two owners: {two:?}");
    assert!(
        hit[0].contains("`self.held`") && hit[0].contains("the parameter `x`") && hit[0].contains("Copy one of them into a local record"),
        "the diagnostic names both owners and the fix: {}",
        hit[0]
    );
    let one = diags(&program(
        "fn mixed(x: Bag, p: Bytes, choose: Bool) { self.put(if choose { self.held } else { x }, p); }",
    ));
    assert_eq!(one.iter().filter(|m| refused(m)).count(), 1, "one carrier of two owners: {one:?}");
    // Through a wrapper that hands both on through carriers: the wrapper
    // writes through both its positions, so the call to it is refused.
    let wrapped = diags(&program(
        "fn wrap(a: Bag, b: Bag, p: Bytes) { self.put_two({ a }, { b }, p); }\n    \
         fn mixed(x: Bag, p: Bytes) { self.wrap(self.held, x, p); }",
    ));
    assert_eq!(wrapped.iter().filter(|m| refused(m)).count(), 1, "a wrapper of two owners: {wrapped:?}");
    for ok in [
        "fn only_held(p: Bytes, c: Bool) { self.put(if c { self.held } else { self.held }, p); }",
        "fn only_param(x: Bag, y: Bag, p: Bytes) { self.put_two(x, { y }, p); }",
        "fn reads(x: Bag) -> Int { return self.read_two(self.held, x); }",
        "fn copied(x: Bag, p: Bytes) { let mine = Bag { b: x.b }; self.put_two(self.held, mine, p); }",
    ] {
        let ds = diags(&program(ok));
        assert!(!ds.iter().any(refused), "{ok}: {ds:?}");
    }
}

/// GH #2478: a bounded `push` or `set` on an indexed place whose value may
/// replace the record that holds the list is refused: the place is
/// addressed before the value runs, so the write would land in storage the
/// value retired. The diagnostic names the place and the fix. A place of
/// fields alone (resolved after the value), a value that only reads, and
/// the bound form pass.
#[test]
fn an_indexed_bounded_write_whose_value_replaces_the_place_is_refused() {
    let program = |body: &str| {
        format!(
            r#"
type Holder {{ xs: bounded[Bool; 4]; }}
locus Owner {{
    params {{ recs: [Holder; 2] = [Holder {{ }}, Holder {{ }}]; rec: Holder = Holder {{ }}; }}
    fn fresh() -> Bool {{ self.recs[0] = Holder {{ }}; self.rec = Holder {{ }}; return true; }}
    fn peek() -> Bool {{ return self.recs[0].xs.at(0) or false; }}
    {body}
}}
fn main() {{ let o = Owner {{ }}; }}
"#
        )
    };
    let refused = |m: &String| m.contains("is addressed before the value is evaluated");
    let ds = diags(&program("fn bad(i: Int) { self.recs[i].xs.push(self.fresh()) or discard; }"));
    let hit: Vec<&String> = ds.iter().filter(|m| refused(m)).collect();
    assert_eq!(hit.len(), 1, "an indexed push whose value replaces the place: {ds:?}");
    assert!(
        hit[0].contains("`self.recs[…].xs`") && hit[0].contains("Bind the value to a `let` first"),
        "the diagnostic names the place and the fix: {}",
        hit[0]
    );
    let set = diags(&program("fn bad(i: Int) { self.recs[i].xs.set(0, self.fresh()) or discard; }"));
    assert_eq!(set.iter().filter(|m| refused(m)).count(), 1, "and a set: {set:?}");
    for ok in [
        "fn fields() { self.rec.xs.push(self.fresh()) or discard; }",
        "fn reads(i: Int) { self.recs[i].xs.push(self.peek()) or discard; }",
        "fn bound(i: Int) { let v = self.fresh(); self.recs[i].xs.push(v) or discard; }",
    ] {
        let ds = diags(&program(ok));
        assert!(!ds.iter().any(refused), "{ok}: {ds:?}");
    }
}

/// A stdlib locus's `__` method is the standard library's own: it is how
/// the stdlib's free functions reach a sealed value and may hand back
/// what the value seals (`Credential.__resolved` answers the secret), so a
/// program's own code is refused the call (#2308 review). The program's
/// own `__` methods stay its own.
#[test]
fn a_program_cannot_call_a_stdlib_locus_s_own_method() {
    let src = r#"
        fn main() {
            let c = std::secret::Credential { vault: "x" };
            println(len(c.__resolved()));
        }
    "#;
    let ds = diags(src);
    assert!(
        ds.iter().any(|m| m.contains("`__resolved` is the standard library's own method of `std::secret::Credential`")),
        "expected the stdlib-own-method refusal; got: {:?}",
        ds
    );
    let own = r#"
        locus Pool {
            params { n: Int = 1; }
            fn __inner() -> Int { return self.n; }
            fn outer() -> Int { return self.__inner(); }
        }
        fn main() { let p = Pool { }; println(p.__inner() + p.outer()); }
    "#;
    let ds = diags(own);
    assert!(
        !ds.iter().any(|m| m.contains("standard library's own method")),
        "a program's own `__` method is its own; got: {:?}",
        ds
    );
    // ownership is the declaration's, never the spelling: a program's locus
    // named like the stdlib's keeps its own `__` methods (#2308 review)
    let named_like = r#"
        locus __StdWorkshopCounter {
            params { n: Int = 3; }
            fn __count() -> Int { return self.n; }
        }
        fn main() { let c = __StdWorkshopCounter { }; println(c.__count()); }
    "#;
    let ds = diags(named_like);
    assert!(
        !ds.iter().any(|m| m.contains("standard library's own method")),
        "a program's locus spelled like the stdlib's is the program's; got: {:?}",
        ds
    );
}
