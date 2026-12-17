//! GH #730, second half — a borrow must outlive its holder.
//!
//! A handle stored by name into a locus-carrying field is borrowed,
//! never the holder's to reclaim, so the frame, dispatch or binding
//! that owns it has to last longer than the holder. `hale check`
//! refuses the shapes where it cannot, from position alone, and names
//! the witness call when a parameter carries the handle in. A borrow
//! the holder reads only in `birth()` is birth-scoped and sound. Beside
//! it, the GH #737 notice for a subscription key assigned in `birth()`.

use std::path::{Path, PathBuf};
use std::process::Command;

fn check(src: &str, tag: &str) -> (bool, String) {
    let d: PathBuf = std::env::temp_dir()
        .join(format!("hale_borrow_lifetime_{}_{}", std::process::id(), tag));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    let f = d.join("main.hl");
    std::fs::write(&f, src).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_hale"))
        .args(["check", &f.to_string_lossy()])
        .current_dir(Path::new("/"))
        .output()
        .expect("hale");
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    let _ = std::fs::remove_dir_all(&d);
    (out.status.success(), text)
}

const RULE: &str = "would hold a borrow that does not outlive it";

const LOCAL_INTO_ACCEPTED: &str = "interface Performer { fn perform(x: Int) -> Int; }\nlocus Doubler { fn perform(x: Int) -> Int { return x * 2; } }\nlocus Attempt { params { performer: Performer; } run() { let x = self.performer.perform(1); } }\nlocus Rt { params { performer: Performer = Doubler { }; } fn go() -> Int { return self.performer.perform(2); } }\nlocus Work {\n    params { performer: Performer = Doubler { }; }\n    accept(a: Attempt) { }\n    release(a: Attempt) { }\n    run() { let d = Doubler { }; Attempt { performer: d }; }\n}\nfn main() { Work { }; }\n";
const SELF_FIELD_INTO_ACCEPTED: &str = "interface Performer { fn perform(x: Int) -> Int; }\nlocus Doubler { fn perform(x: Int) -> Int { return x * 2; } }\nlocus Attempt { params { performer: Performer; } run() { let x = self.performer.perform(1); } }\nlocus Rt { params { performer: Performer = Doubler { }; } fn go() -> Int { return self.performer.perform(2); } }\nlocus Work {\n    params { performer: Performer = Doubler { }; }\n    accept(a: Attempt) { }\n    release(a: Attempt) { }\n    run() { Attempt { performer: self.performer }; }\n}\nfn main() { Work { }; }\n";
const LOCAL_INTO_SELF_FIELD: &str = "interface Performer { fn perform(x: Int) -> Int; }\nlocus Doubler { fn perform(x: Int) -> Int { return x * 2; } }\nlocus Attempt { params { performer: Performer; } run() { let x = self.performer.perform(1); } }\nlocus Rt { params { performer: Performer = Doubler { }; } fn go() -> Int { return self.performer.perform(2); } }\nlocus Work {\n    params { rt: Rt = Rt { }; }\n    fn rewire() { let d = Doubler { }; self.rt = Rt { performer: d }; }\n    run() { self.rewire(); }\n}\nfn main() { Work { }; }\n";
const PARAM_WITH_A_BAD_CALLER: &str = "interface Performer { fn perform(x: Int) -> Int; }\nlocus Doubler { fn perform(x: Int) -> Int { return x * 2; } }\nlocus Attempt { params { performer: Performer; } run() { let x = self.performer.perform(1); } }\nlocus Rt { params { performer: Performer = Doubler { }; } fn go() -> Int { return self.performer.perform(2); } }\nlocus Work {\n    params { rt: Rt = Rt { }; }\n    fn rewire(p: Performer) { self.rt = Rt { performer: p }; }\n    run() { let d = Doubler { }; self.rewire(d); }\n}\nfn main() { Work { }; }\n";
const PARAM_WITH_A_GOOD_CALLER: &str = "interface Performer { fn perform(x: Int) -> Int; }\nlocus Doubler { fn perform(x: Int) -> Int { return x * 2; } }\nlocus Attempt { params { performer: Performer; } run() { let x = self.performer.perform(1); } }\nlocus Rt { params { performer: Performer = Doubler { }; } fn go() -> Int { return self.performer.perform(2); } }\nlocus Work {\n    params { rt: Rt = Rt { }; performer: Performer = Doubler { }; }\n    fn rewire(p: Performer) { self.rt = Rt { performer: p }; }\n    run() { self.rewire(self.performer); }\n}\nfn main() { Work { }; }\n";
const HANDLER_LOCAL_INTO_RESIDENT: &str = "interface Performer { fn perform(x: Int) -> Int; }\nlocus Doubler { fn perform(x: Int) -> Int { return x * 2; } }\nlocus Attempt { params { performer: Performer; } run() { let x = self.performer.perform(1); } }\nlocus Rt { params { performer: Performer = Doubler { }; } fn go() -> Int { return self.performer.perform(2); } }\ntype Ping { n: Int = 0; }\ntopic Pings { payload: Ping; subject: \"t.pings\"; }\nlocus Keeper { params { d: Doubler = Doubler { }; } fn go() -> Int { return self.d.perform(3); } }\nlocus Work {\n    accept(k: Keeper) { }\n    bus { subscribe Pings as on_ping; }\n    fn on_ping(p: Ping) { let d = Doubler { }; Keeper { d: d }; }\n    run() { }\n}\nfn main() { Work { }; }\n";
const LOCAL_INTO_FRAME_BINDING: &str = "interface Performer { fn perform(x: Int) -> Int; }\nlocus Doubler { fn perform(x: Int) -> Int { return x * 2; } }\nlocus Attempt { params { performer: Performer; } run() { let x = self.performer.perform(1); } }\nlocus Rt { params { performer: Performer = Doubler { }; } fn go() -> Int { return self.performer.perform(2); } }\nfn main() {\n    let d = Doubler { };\n    let r = Rt { performer: d };\n    println(r.go());\n}\n";
const BIRTH_SCOPED: &str = "interface Performer { fn perform(x: Int) -> Int; }\nlocus Doubler { fn perform(x: Int) -> Int { return x * 2; } }\nlocus Attempt { params { performer: Performer; } run() { let x = self.performer.perform(1); } }\nlocus Rt { params { performer: Performer = Doubler { }; } fn go() -> Int { return self.performer.perform(2); } }\nlocus Rows { params { n: Int = 0; } fn count() -> Int { return self.n; } }\nlocus Step {\n    params { rows: Rows = Rows { }; mine: Int = 0; }\n    birth() { self.mine = self.rows.count(); }\n    run() { println(self.mine); }\n}\nlocus Owner {\n    accept(s: Step) { }\n    run() { let rows = Rows { n: 4 }; Step { rows: rows }; }\n}\nfn main() { Owner { }; }\n";
const KEY_IN_BIRTH: &str = "interface Performer { fn perform(x: Int) -> Int; }\nlocus Doubler { fn perform(x: Int) -> Int { return x * 2; } }\nlocus Attempt { params { performer: Performer; } run() { let x = self.performer.perform(1); } }\nlocus Rt { params { performer: Performer = Doubler { }; } fn go() -> Int { return self.performer.perform(2); } }\ntype Tick { n: Int = 0; }\ntopic Ticks { payload: Tick; subject: \"t.ticks\"; keyed_by n; }\nlocus Feed {\n    params { n: Int = 0; seen: Int = 0; }\n    bus { subscribe Ticks as on_tick where key == self.n; }\n    birth() { self.n = 7; }\n    fn on_tick(t: Tick) { self.seen = self.seen + 1; }\n    run() { }\n}\nfn main() { Feed { }; }\n";

#[test]
fn a_frame_local_into_a_child_of_self_is_refused() {
    let (ok, out) = check(LOCAL_INTO_ACCEPTED, "accepted");
    assert!(!ok && out.contains(RULE) && out.contains("`Attempt.performer`") && out.contains("`d` is a `let` of `Work.run`"), "{out}");
    let (ok, out) = check(LOCAL_INTO_SELF_FIELD, "self_field");
    assert!(!ok && out.contains(RULE) && out.contains("`Rt.performer`") && out.contains("`Work.rewire`"), "{out}");
}

#[test]
fn a_field_of_self_into_a_child_of_self_is_sound() {
    let (ok, out) = check(SELF_FIELD_INTO_ACCEPTED, "self_into_accepted");
    assert!(ok && !out.contains(RULE), "{out}");
}

#[test]
fn a_parameter_is_asked_of_every_caller() {
    let (ok, out) = check(PARAM_WITH_A_BAD_CALLER, "bad_caller");
    assert!(
        !ok && out.contains(RULE) && out.contains("`p` is a parameter of `Work.rewire`") && out.contains("At the call in `run`") && out.contains("the argument `d` is a `let` of that frame"),
        "the witness names the caller and its binding: {out}"
    );
    let (ok, out) = check(PARAM_WITH_A_GOOD_CALLER, "good_caller");
    assert!(ok && !out.contains(RULE), "a caller handing a field of its own self is sound: {out}");
}

#[test]
fn a_handlers_local_into_a_resident_is_refused() {
    let (ok, out) = check(HANDLER_LOCAL_INTO_RESIDENT, "handler");
    assert!(!ok && out.contains(RULE) && out.contains("`Keeper.d`") && out.contains("`Work.on_ping`"), "{out}");
}

#[test]
fn a_frame_local_into_a_frame_binding_is_sound() {
    let (ok, out) = check(LOCAL_INTO_FRAME_BINDING, "frame");
    assert!(ok && !out.contains(RULE), "{out}");
}

#[test]
fn a_borrow_read_only_in_birth_is_birth_scoped() {
    let (ok, out) = check(BIRTH_SCOPED, "birth");
    assert!(ok && !out.contains(RULE), "the engine's shape — rows handed in, copied in birth, never read again: {out}");
}

#[test]
fn a_key_assigned_in_birth_is_noticed() {
    let (ok, out) = check(KEY_IN_BIRTH, "key");
    assert!(ok, "a notice, not a refusal: {out}");
    assert!(out.contains("warning:") && out.contains("GH #737") && out.contains("keys its subscription to `Ticks` by `self.n`"), "{out}");
}

// ---- GH #1048: a handle a method keeps is the same borrow ------------

const KEPT_RULE: &str = "keeps this argument, so";
const ECHO: &str = "locus Echo {\n    params { s: String = \"\"; }\n    fn handle(ctx: std::http::Context) -> std::http::Response {\n        return std::http::Response { status: 200, body: \"[\" + self.s + \"]\" };\n    }\n}\n";

fn with_echo(rest: &str) -> String {
    format!("{ECHO}{rest}")
}

#[test]
fn a_handler_literal_into_a_returned_router_is_refused() {
    let src = with_echo("fn build(dir: String) -> std::http::Router {\n    let r = std::http::Router { };\n    r.add(\"GET\", \"/x\", Echo { s: dir + \"/canned\" });\n    return r;\n}\nfn main() {\n    let r = build(\"some/dir\");\n    println(r.dispatch(std::http::Request { method: \"GET\", path: \"/x\" }).body);\n}\n");
    let (ok, out) = check(&src, "kept_returned");
    assert!(
        !ok && out.contains("`std::http::Router.add` keeps this argument, so `r` holds it as a borrow")
            && out.contains("`Echo { … }` is built in `build`")
            && out.contains("(returned by `build`)")
            && out.contains("GH #730, #1048"),
        "{out}"
    );
    // a `let`-bound handler is the same frame's
    let src = with_echo("fn build(dir: String) -> std::http::Router {\n    let r = std::http::Router { };\n    let h = Echo { s: dir };\n    r.add(\"GET\", \"/x\", h);\n    return r;\n}\nfn main() { let r = build(\"d\"); }\n");
    let (ok, out) = check(&src, "kept_returned_let");
    assert!(!ok && out.contains(KEPT_RULE) && out.contains("`h` is built in `build`"), "{out}");
}

#[test]
fn a_handler_literal_into_a_callers_router_is_refused() {
    let src = with_echo("fn register(r: std::http::Router, dir: String) {\n    r.add(\"GET\", \"/x\", Echo { s: dir + \"/canned\" });\n}\nfn main() {\n    let r = std::http::Router { };\n    register(r, \"some/dir\");\n}\n");
    let (ok, out) = check(&src, "kept_param");
    assert!(!ok && out.contains(KEPT_RULE) && out.contains("(a parameter, the caller's)"), "{out}");
}

#[test]
fn a_handler_literal_into_selfs_router_is_refused() {
    let src = with_echo("locus Api {\n    params { dir: String = \"d\"; router: std::http::Router = std::http::Router { }; }\n    birth() { self.router.add(\"GET\", \"/x\", Echo { s: self.dir + \"/canned\" }); }\n    fn handle(req: std::http::Request) -> std::http::Response { return self.router.dispatch(req); }\n}\nfn main() { let a = Api { }; }\n");
    let (ok, out) = check(&src, "kept_self");
    assert!(
        !ok && out.contains("so `self.router` holds it as a borrow") && out.contains("(owned by `self`)") && out.contains("`Api.birth`"),
        "{out}"
    );
}

#[test]
fn a_router_built_and_used_in_one_frame_is_sound() {
    let src = with_echo("fn main() {\n    let r = std::http::Router { };\n    r.add(\"GET\", \"/x\", Echo { s: \"a\" });\n    let h = Echo { s: \"b\" };\n    r.add(\"GET\", \"/y\", h);\n    println(r.dispatch(std::http::Request { method: \"GET\", path: \"/x\" }).body);\n}\n");
    let (ok, out) = check(&src, "kept_one_frame");
    assert!(ok && !out.contains(KEPT_RULE), "{out}");
}

#[test]
fn a_handler_that_is_a_field_of_the_routers_owner_is_sound() {
    let src = with_echo("locus Api {\n    params { dir: String = \"d\"; echo: Echo = Echo { }; router: std::http::Router = std::http::Router { }; }\n    birth() {\n        self.echo.s = self.dir + \"/canned\";\n        self.router.add(\"GET\", \"/x\", self.echo);\n    }\n    fn handle(req: std::http::Request) -> std::http::Response { return self.router.dispatch(req); }\n}\nfn main() { let a = Api { }; }\n");
    let (ok, out) = check(&src, "kept_field");
    assert!(ok && !out.contains(KEPT_RULE), "{out}");
}

#[test]
fn a_users_own_keeping_method_is_read_from_its_body() {
    // `Registry.register` stores its handle through a container of
    // `self`'s, inside a record — it keeps it, as `Router.add` does
    let src = "interface Job { fn work() -> Int; }\nlocus Once { params { n: Int = 1; } fn work() -> Int { return self.n; } }\ntype Slot { job: Job; }\n@form(vec)\nlocus Slots { capacity { heap items of Slot; } }\nlocus Registry {\n    params { slots: Slots = Slots { }; }\n    fn register(j: Job) { self.slots.push(Slot { job: j }); }\n}\nfn fill() -> Registry {\n    let r = Registry { };\n    r.register(Once { n: 2 });\n    return r;\n}\nfn main() { let r = fill(); }\n";
    let (ok, out) = check(src, "kept_user");
    assert!(!ok && out.contains("`Registry.register` keeps this argument, so `r` holds it as a borrow"), "{out}");
}

#[test]
fn build_refuses_what_check_refuses() {
    // the rule runs on the path `check`, `build`, `run` and `test` share
    let src = with_echo("fn build(dir: String) -> std::http::Router {\n    let r = std::http::Router { };\n    r.add(\"GET\", \"/x\", Echo { s: dir });\n    return r;\n}\nfn main() { let r = build(\"d\"); }\n");
    let d: PathBuf = std::env::temp_dir().join(format!("hale_borrow_lifetime_{}_kept_build", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    let f = d.join("main.hl");
    std::fs::write(&f, src).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_hale"))
        .args(["build", &f.to_string_lossy()])
        .current_dir(Path::new("/"))
        .output()
        .expect("hale");
    let text = String::from_utf8_lossy(&out.stderr).to_string();
    let _ = std::fs::remove_dir_all(&d);
    assert!(!out.status.success() && text.contains(KEPT_RULE), "{text}");
}

// ---- the review of PR #1214: every way a router is reached --------------

/// `hale check` over a seed of several files; `files` are
/// `(relative path, source)`, the entry `main.hl`.
fn check_seed(files: &[(&str, &str)], tag: &str) -> (bool, String) {
    let d: PathBuf = std::env::temp_dir().join(format!("hale_borrow_lifetime_{}_{}", std::process::id(), tag));
    let _ = std::fs::remove_dir_all(&d);
    for (rel, src) in files {
        let f = d.join(rel);
        std::fs::create_dir_all(f.parent().unwrap()).unwrap();
        std::fs::write(&f, src).unwrap();
    }
    let out = Command::new(env!("CARGO_BIN_EXE_hale"))
        .args(["check", &d.join("main.hl").to_string_lossy()])
        .current_dir(Path::new("/"))
        .output()
        .expect("hale");
    let text = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    let _ = std::fs::remove_dir_all(&d);
    (out.status.success(), text)
}

#[test]
fn a_router_reached_by_alias_field_factory_or_record_is_decided() {
    let cases = [
        ("alias", "fn build(dir: String) -> std::http::Router {\n    let r = std::http::Router { };\n    let r2 = r;\n    r2.add(\"GET\", \"/x\", Echo { s: dir });\n    return r;\n}\nfn main() { let r = build(\"d\"); }\n"),
        ("local_field", "locus Api {\n    params { router: std::http::Router = std::http::Router { }; }\n    fn handle(req: std::http::Request) -> std::http::Response { return self.router.dispatch(req); }\n}\nfn build(dir: String) -> Api {\n    let a = Api { };\n    a.router.add(\"GET\", \"/x\", Echo { s: dir });\n    return a;\n}\nfn main() { let a = build(\"d\"); }\n"),
        ("factory", "fn fresh() -> std::http::Router { return std::http::Router { }; }\nfn build(dir: String) -> std::http::Router {\n    let r = fresh();\n    r.add(\"GET\", \"/x\", Echo { s: dir });\n    return r;\n}\nfn main() { let r = build(\"d\"); }\n"),
        ("record", "type Pair { r: std::http::Router; n: Int; }\nfn build(dir: String) -> Pair {\n    let r = std::http::Router { };\n    r.add(\"GET\", \"/x\", Echo { s: dir });\n    return Pair { r: r, n: 1 };\n}\nfn main() { let p = build(\"d\"); }\n"),
    ];
    for (tag, rest) in cases {
        let (ok, out) = check(&with_echo(rest), &format!("kept_{tag}"));
        assert!(!ok && out.contains(KEPT_RULE) && out.contains("(returned by `build`)"), "{tag}: {out}");
    }
}

#[test]
fn a_router_held_by_an_accepted_child_is_selfs() {
    let src = with_echo("locus Child {\n    params { router: std::http::Router = std::http::Router { }; }\n    run() { println(self.router.dispatch(std::http::Request { method: \"GET\", path: \"/x\" }).body); }\n}\nlocus Parent {\n    params { dir: String = \"d\"; }\n    accept(c: Child) { c.router.add(\"GET\", \"/x\", Echo { s: self.dir }); }\n    birth() { Child { }; }\n}\nfn main() { Parent { }; }\n");
    let (ok, out) = check(&src, "kept_accepted");
    assert!(!ok && out.contains("so `c.router` holds it as a borrow") && out.contains("(a child `self` accepted)"), "{out}");
}

#[test]
fn a_literal_handed_through_selfs_keeping_method_is_witnessed() {
    // `install(h)` keeps `h` into `self.router`: the literal at the call
    // in `birth()` is the witness, as a `let` there would be
    let src = with_echo("locus Api {\n    params { dir: String = \"d\"; router: std::http::Router = std::http::Router { }; }\n    birth() { self.install(Echo { s: self.dir }); }\n    fn install(h: std::http::RouteHandler) { self.router.add(\"GET\", \"/x\", h); }\n    fn handle(req: std::http::Request) -> std::http::Response { return self.router.dispatch(req); }\n}\nfn main() { let a = Api { }; }\n");
    let (ok, out) = check(&src, "kept_install");
    assert!(
        !ok && out.contains("`h` is a parameter of `Api.install`") && out.contains("At the call in `birth`") && out.contains("the argument `Echo { … }` is a temporary of that frame"),
        "{out}"
    );
}

#[test]
fn a_router_filled_in_birth_is_decided_even_when_birth_is_all_that_reads_it() {
    // no birth-only exemption for a kept handle: `birth()` can hand the
    // router on (`self.h.r = self.router`) to something that outlives it
    let src = with_echo("locus Holder {\n    params { r: std::http::Router = std::http::Router { }; }\n    fn go(req: std::http::Request) -> std::http::Response { return self.r.dispatch(req); }\n}\nlocus Api {\n    params { dir: String = \"d\"; router: std::http::Router = std::http::Router { }; h: Holder = Holder { }; }\n    birth() {\n        self.router.add(\"GET\", \"/x\", Echo { s: self.dir });\n        self.h.r = self.router;\n    }\n    fn handle(req: std::http::Request) -> std::http::Response { return self.h.go(req); }\n}\nfn main() { let a = Api { }; }\n");
    let (ok, out) = check(&src, "kept_birth_copy");
    assert!(!ok && out.contains("so `self.router` holds it as a borrow"), "{out}");
}

#[test]
fn a_keeping_method_in_an_imported_seed_is_read_from_its_body() {
    let lib = "interface Job { fn work() -> String; }\ntype Slot { job: Job; }\n@form(vec)\nlocus Slots { capacity { heap items of Slot; } }\nlocus Table {\n    params { slots: Slots = Slots { }; }\n    fn register(j: Job) { self.slots.push(Slot { job: j }); }\n}\n";
    let main = "import \"./lib/table\" as tb;\nlocus Once { params { s: String = \"\"; } fn work() -> String { return self.s; } }\nfn fill(dir: String) -> tb::Table {\n    let t = tb::Table { };\n    t.register(Once { s: dir });\n    return t;\n}\nfn main() { let t = fill(\"d\"); }\n";
    let (ok, out) = check_seed(&[("main.hl", main), ("lib/table.hl", lib)], "kept_import");
    assert!(!ok && out.contains("keeps this argument, so `t` holds it as a borrow"), "{out}");
}

#[test]
fn a_literal_built_in_a_loop_into_an_outer_router_is_refused() {
    // a loop body's locus is reclaimed when the next iteration reuses its
    // slot: every route would dispatch to the last handler
    let src = with_echo("fn main() {\n    let r = std::http::Router { };\n    let mut i = 0;\n    while i < 3 {\n        r.add(\"GET\", \"/x\" + to_string(i), Echo { s: to_string(i) });\n        i = i + 1;\n    }\n}\n");
    let (ok, out) = check(&src, "kept_loop");
    assert!(!ok && out.contains("is built inside a loop in `main` and its storage is reused by the next iteration"), "{out}");
}

#[test]
fn sound_shapes_the_review_named_are_accepted() {
    let cases = [
        // a `push` that stores nothing: `Acc` is no container
        ("non_storing_push", "interface Job { fn work() -> Int; }\nlocus Once { params { n: Int = 1; } fn work() -> Int { return self.n; } }\nlocus Acc {\n    params { total: Int = 0; }\n    fn push(j: Job) { self.total = self.total + j.work(); }\n}\nlocus Registry {\n    params { acc: Acc = Acc { }; }\n    fn record(j: Job) { self.acc.push(j); }\n}\nfn fill() -> Registry {\n    let r = Registry { };\n    r.record(Once { n: 2 });\n    return r;\n}\nfn main() { let r = fill(); }\n".to_string()),
        // a shadowed `r` returned earlier is another binding
        ("shadowed_return", with_echo("fn body(dir: String) -> String {\n    if dir == \"\" {\n        let r = \"none\";\n        return r;\n    }\n    let r = std::http::Router { };\n    r.add(\"GET\", \"/x\", Echo { s: dir });\n    return r.dispatch(std::http::Request { method: \"GET\", path: \"/x\" }).body;\n}\nfn main() { println(body(\"d\")); }\n")),
        // an `if` block's handler lives to the frame's end
        ("if_block", with_echo("fn main() {\n    let r = std::http::Router { };\n    if len(\"a\") == 1 {\n        let h = Echo { s: \"d\" };\n        r.add(\"GET\", \"/x\", h);\n        r.add(\"GET\", \"/y\", Echo { s: \"e\" });\n    }\n    println(r.dispatch(std::http::Request { method: \"GET\", path: \"/x\" }).body);\n}\n")),
    ];
    for (tag, src) in cases {
        let (ok, out) = check(&src, &format!("kept_sound_{tag}"));
        assert!(ok && !out.contains(KEPT_RULE), "{tag}: {out}");
    }
}

// ---- GH #2259: a borrow across an import ---------------------------------

const XSEED_LIB: &str = "locus Inner {\n    params { name: String = \"\"; }\n    fn say() -> String { return \"inner \" + self.name; }\n}\nlocus Outer {\n    params { inner: Inner; tag: String = \"\"; }\n    fn show() -> String { return self.tag + \": \" + self.inner.say(); }\n}\n";
const XSEED_TAIL: &str = "fn main() {\n    let o = make(\"a\");\n    println(o.show());\n}\n";

/// The literal's locus is the imported seed's (`lib::Outer`, a mangled
/// name in the merged program): it was looked up by its last segment,
/// found nothing, and the borrow was never decided, so the returned
/// `Outer` read `make`'s reclaimed `Inner`.
#[test]
fn a_borrow_into_an_imported_locus_is_decided_as_in_one_file() {
    let bad = format!(
        "import \"lib\" as lib;\nfn make(tag: String) -> lib::Outer {{\n    let i = lib::Inner {{ name: \"built in make \" + tag }};\n    return lib::Outer {{ inner: i, tag: tag }};\n}}\n{XSEED_TAIL}"
    );
    let (ok, out) = check_seed(&[("main.hl", &bad), ("lib/lib.hl", XSEED_LIB)], "xseed_bad");
    assert!(
        !ok && out.contains(RULE) && out.contains("`lib::Outer.inner`") && out.contains("`i` is a `let` of `make`"),
        "{out}"
    );
    // the control: the same program in one file, refused in the same words
    let same = format!(
        "{XSEED_LIB}fn make(tag: String) -> Outer {{\n    let i = Inner {{ name: \"built in make \" + tag }};\n    return Outer {{ inner: i, tag: tag }};\n}}\n{XSEED_TAIL}"
    );
    let (ok, out) = check(&same, "xseed_same_file");
    assert!(!ok && out.contains(RULE) && out.contains("`Outer.inner`") && out.contains("`i` is a `let` of `make`"), "{out}");
}

#[test]
fn an_imported_holder_that_owns_its_literal_is_sound() {
    // a nested literal is the outer one's, across an import as in one file
    let good = format!(
        "import \"lib\" as lib;\nfn make(tag: String) -> lib::Outer {{\n    return lib::Outer {{ inner: lib::Inner {{ name: \"built in make \" + tag }}, tag: tag }};\n}}\n{XSEED_TAIL}"
    );
    let (ok, out) = check_seed(&[("main.hl", &good), ("lib/lib.hl", XSEED_LIB)], "xseed_good");
    assert!(ok && !out.contains(RULE), "{out}");
}

/// GH #2485: a `@form` container's storing mutator keeps its element as a
/// borrow, so a locus literal built where it is reclaimed before the
/// container is refused: inside a loop body, with the container from
/// outside the loop (its storage is reused by the next iteration), and in
/// a method that stores it into `self`'s own container (gone when the
/// method returns). Both used to compile and read freed memory. Built and
/// stored in the frame that holds the container, it is sound.
const FORM_DECLS: &str = r#"
type Loaded { text: String = ""; }
interface Source { fn kind() -> String; fn load(arg: String) -> Loaded; }
locus Echo {
    fn kind() -> String { return "echo"; }
    fn load(arg: String) -> Loaded { return Loaded { text: arg }; }
}
locus Scheme {
    params { name: String = ""; }
    fn kind() -> String { return self.name; }
    fn load(arg: String) -> Loaded { return Loaded { text: self.name + " " + arg }; }
}
"#;

#[test]
fn a_locus_built_where_it_dies_first_and_stored_into_a_form_is_refused() {
    let in_loop = format!(
        "{FORM_DECLS}@form(vec)\nlocus Sources {{ capacity {{ heap items of Source; }} }}\n\
         fn all(names: String) -> Int {{\n    let all = Sources {{ }};\n    all.push(Echo {{ }});\n    \
         for w in std::str::words(names) {{\n        all.push(Scheme {{ name: w }});\n    }}\n    return all.len();\n}}\n\
         fn main() {{ println(all(\"a b\")); }}\n"
    );
    let (ok, out) = check(&in_loop, "form_in_loop");
    assert!(
        !ok && out.contains("`Sources.push` keeps this argument, so `all` holds it as a borrow")
            && out.contains("built inside a loop"),
        "{out}"
    );
    let in_method = format!(
        "{FORM_DECLS}@form(vec)\nlocus Sources {{\n    capacity {{ heap items of Source; }}\n    \
         fn add(name: String) {{ self.push(Scheme {{ name: name }}); }}\n}}\n\
         fn main() {{ let all = Sources {{ }}; all.add(\"a\"); println(all.len()); }}\n"
    );
    let (ok, out) = check(&in_method, "form_in_method");
    assert!(!ok && out.contains("`Sources.push` keeps this argument, so `self` holds it as a borrow"), "{out}");
    let same_frame = format!(
        "{FORM_DECLS}@form(vec)\nlocus Sources {{ capacity {{ heap items of Source; }} }}\n\
         fn main() {{\n    let all = Sources {{ }};\n    all.push(Echo {{ }});\n    all.push(Scheme {{ name: \"a\" }});\n    \
         println(all.len());\n}}\n"
    );
    let (ok, out) = check(&same_frame, "form_same_frame");
    assert!(ok && !out.contains("keeps this argument"), "{out}");
    // A method the container declares itself is decided by its body: a
    // read-only `append` keeps nothing, so a loop-built argument is sound,
    // while the synthesized `push` beside it still keeps its element.
    let own_method = format!(
        "{FORM_DECLS}@form(vec)\nlocus Sources {{\n    capacity {{ heap items of Source; }}\n    \
         fn append(s: Source) -> Int {{ return len(s.kind()); }}\n}}\n\
         fn main() {{\n    let all = Sources {{ }};\n    for w in std::str::words(\"a b\") {{\n        \
         println(all.append(Scheme {{ name: w }}));\n    }}\n}}\n"
    );
    let (ok, out) = check(&own_method, "form_own_method");
    assert!(ok && !out.contains("keeps this argument"), "a read-only user `append` keeps nothing: {out}");
}
