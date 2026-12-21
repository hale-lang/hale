//! Hot-path allocation lint (2026-07-16) — Lever 3.
//!
//! Two loop-scoped anti-patterns get a warning, so the fast path is
//! the path of least resistance rather than expert folklore:
//!   1. a locus (its own arena / heap buffer) instantiated per loop
//!      iteration — hoist to a reused field;
//!   2. an allocating `recv` in a loop — use `recv_into` with a reused
//!      buffer.
//! The zero-alloc equivalents (reused field, `recv_into`) stay silent.

#[path = "support/entries.rs"]
mod entries;
use hale_syntax::parse_source;
use entries::check_program;
use hale_frontend::snapshot::Config;

/// GH #1948: the advisory is asked for, never the default. `hale check`'s
/// config (and `build`'s, and the editor's) reports none of it, so a
/// first program's ordinary loop and handler come out clean; `hale
/// verify` and `--warn-hot-path` set `hot_path_advisory`, which the
/// helpers above stand in for. A `@hot` fn's findings stay errors.
fn default_check(src: &str) -> Vec<(bool, String)> {
    let snap = entries::load_files(&[("main.hl", src)], Config::check(true, false));
    entries::checked(&snap)
        .into_iter()
        .filter(|d| d.message.contains("hot-path"))
        .map(|d| (d.is_error(), d.message))
        .collect()
}

#[test]
fn by_default_an_ordinary_loop_and_handler_report_nothing() {
    let src = r#"
type Msg { n: Int = 0; }
topic T { payload: Msg; subject: "t"; }
locus Acc { params { n: Int = 0; } }
locus Sink {
    bus { subscribe T as on_msg; }
    fn on_msg(m: Msg) {
        let a = Acc { n: m.n };
        println(a.n);
    }
}
fn main() {
    let mut i = 0;
    while i < 3 {
        let a = Acc { n: i };
        println(a.n);
        i = i + 1;
    }
}
"#;
    assert_eq!(default_check(src), Vec::<(bool, String)>::new());
    // The same program with the advisory asked for reports both.
    let asked = warnings(src);
    assert!(asked.iter().any(|m| m.contains("inside a loop")), "{asked:?}");
    assert!(asked.iter().any(|m| m.contains("inside a bus handler")), "{asked:?}");
}

#[test]
fn by_default_a_hot_fn_still_errors() {
    let src = r#"
locus Acc { params { n: Int = 0; } }
@hot fn spin(x: Int) {
    let mut i = 0;
    while i < x {
        let a = Acc { n: i };
        i = i + 1;
    }
}
fn main() { spin(3); }
"#;
    let found = default_check(src);
    assert!(
        found.iter().any(|(err, m)| *err && m.starts_with("@hot: hot-path allocation")),
        "{found:?}"
    );
}

fn warnings(src: &str) -> Vec<String> {
    let prog = parse_source(src).expect("parse failed");
    check_program(&prog)
        .into_iter()
        .map(|d| d.message)
        .filter(|m| m.contains("hot-path allocation"))
        .collect()
}

// ---- positives: the anti-patterns fire -------------------------------

#[test]
fn locus_instantiated_in_loop_is_flagged() {
    let src = r#"
locus Conn { run() { } }

locus Server {
    run() {
        let mut n = 0;
        while n < 100 {
            let c = Conn { };
            n = n + 1;
        }
    }
}

fn main() { }
"#;
    let ws = warnings(src);
    assert!(
        ws.iter().any(|m| m.contains("locus `Conn`") && m.contains("loop")),
        "expected loop-scoped locus-instantiation warning, got: {:?}",
        ws
    );
}

#[test]
fn bytesbuilder_in_loop_is_flagged() {
    let src = r#"
locus Server {
    run() {
        let mut n = 0;
        while n < 100 {
            let b = std::bytes::BytesBuilder { initial_cap: 4096 };
            n = n + 1;
        }
    }
}

fn main() { }
"#;
    let ws = warnings(src);
    assert!(
        ws.iter().any(|m| m.contains("std::bytes::BytesBuilder")),
        "expected loop-scoped BytesBuilder warning, got: {:?}",
        ws
    );
}

#[test]
fn allocating_recv_path_call_in_loop_is_flagged() {
    let src = r#"
locus Reader {
    params { fd: Int = 0; }
    run() {
        let mut n = 0;
        while n < 100 {
            let msg = std::io::udp::recv(self.fd, 2048) or discard;
            n = n + 1;
        }
    }
}

fn main() { }
"#;
    let ws = warnings(src);
    assert!(
        ws.iter().any(|m| m.contains("std::io::udp::recv") && m.contains("recv_into")),
        "expected loop-scoped allocating-recv warning, got: {:?}",
        ws
    );
}

#[test]
fn allocating_recv_method_call_in_loop_is_flagged() {
    // Method-call form `stream.recv_bytes(n)` — the receiver types as
    // Unknown (stdlib handle locus), so the lint keys off the method
    // name.
    let src = r#"
locus Sink {
    params { s: Int = 0; }
    run() {
        let mut n = 0;
        while n < 100 {
            let chunk = self.s.recv_bytes(4096) or discard;
            n = n + 1;
        }
    }
}

fn main() { }
"#;
    let ws = warnings(src);
    assert!(
        ws.iter().any(|m| m.contains("recv_bytes")),
        "expected method-form allocating-recv warning, got: {:?}",
        ws
    );
}

#[test]
fn for_loop_body_is_a_hot_loop_too() {
    let src = r#"
locus Conn { run() { } }

locus Server {
    run() {
        for i in 0..100 {
            let c = Conn { };
        }
    }
}

fn main() { }
"#;
    let ws = warnings(src);
    assert!(
        ws.iter().any(|m| m.contains("locus `Conn`")),
        "expected for-loop body to count as a hot loop, got: {:?}",
        ws
    );
}

// ---- negatives: the fast path (and non-loop code) stays silent -------

#[test]
fn hoisted_reused_field_is_silent() {
    // The fast path: the builder is a field (allocated once at birth),
    // reused per iteration via recv_into. Nothing instantiated in the
    // loop, nothing flagged.
    let src = r#"
locus Reader {
    params {
        fd: Int = 0;
        buf: std::bytes::BytesBuilder = std::bytes::BytesBuilder { initial_cap: 4096 };
    }
    run() {
        let mut n = 0;
        while n < 100 {
            let got = std::io::udp::recv_into(self.fd, self.buf, 2048) or discard;
            n = n + 1;
        }
    }
}

fn main() { }
"#;
    assert!(
        warnings(src).is_empty(),
        "fast path must be silent, got: {:?}",
        warnings(src)
    );
}

#[test]
fn instantiation_outside_a_loop_is_silent() {
    // A per-invocation instantiation reclaims when the method returns;
    // only loop-scoped allocation is the unambiguous hot-path case.
    let src = r#"
locus Conn { run() { } }

locus Server {
    run() {
        let c = Conn { };
    }
}

fn main() { }
"#;
    assert!(
        warnings(src).is_empty(),
        "non-loop instantiation must be silent, got: {:?}",
        warnings(src)
    );
}

#[test]
fn plain_struct_literal_in_loop_is_silent() {
    // A plain struct/type literal is a value — no arena, no heap
    // buffer — so it's not flagged even in a loop.
    let src = r#"
type Point { x: Int; y: Int; }

locus Server {
    run() {
        let mut n = 0;
        while n < 100 {
            let p = Point { x: 1, y: 2 };
            n = n + 1;
        }
    }
}

fn main() { }
"#;
    assert!(
        warnings(src).is_empty(),
        "plain struct literal must be silent, got: {:?}",
        warnings(src)
    );
}

// ---- Gap D (2026-07-17): handler context, @hot, accept/release ------

fn all_diags(src: &str) -> Vec<(bool, String)> {
    // (is_error, message) pairs — Gap D promotes hot-path findings to
    // errors inside `@hot` fns, so tests need the severity too.
    let prog = parse_source(src).expect("parse failed");
    check_program(&prog)
        .into_iter()
        .map(|d| (d.is_error(), d.message))
        .collect()
}

#[test]
fn builder_in_bus_handler_flagged_at_depth_zero() {
    // A bus handler runs per message — a builder instantiated anywhere
    // in it (no loop needed) is the ~4.5 KB/frame class.
    let src = r#"
type Msg { text: String = ""; }
topic T { payload: Msg; subject: "t"; }
locus Sub {
    params { n: Int = 0; }
    bus { subscribe T as on_msg; }
    fn on_msg(m: Msg) {
        let b = std::bytes::BytesBuilder { };
        self.n = self.n + 1;
    }
}
fn main() { }
"#;
    let ws = warnings(src);
    assert!(
        ws.iter().any(|m| m.contains("bus handler")),
        "expected handler-scoped builder warning, got: {:?}",
        ws
    );
}

#[test]
fn non_handler_method_at_depth_zero_stays_silent() {
    // The same builder in a PLAIN method (not a handler, no loop) is
    // once-per-call scratch — silent.
    let src = r#"
locus L {
    params { n: Int = 0; }
    fn helper() {
        let b = std::bytes::BytesBuilder { };
        self.n = self.n + 1;
    }
    run() { self.helper(); }
}
fn main() { }
"#;
    let ws = warnings(src);
    assert!(ws.is_empty(), "expected no warnings, got: {:?}", ws);
}

#[test]
fn hot_promotes_loop_finding_to_error() {
    let src = r#"
locus L {
    @hot fn spin(x: Int) {
        let mut i = 0;
        while i < x {
            let b = std::bytes::BytesBuilder { };
            i = i + 1;
        }
    }
    run() { }
}
fn main() { }
"#;
    let ds = all_diags(src);
    assert!(
        ds.iter().any(|(is_err, m)| *is_err
            && m.contains("@hot")
            && m.contains("hot-path allocation")),
        "expected @hot-promoted ERROR, got: {:?}",
        ds
    );
}

#[test]
fn hot_snapshot_in_loop_suggests_view() {
    let src = r#"
locus L {
    params { n: Int = 0; }
    @hot fn drainy(b: std::bytes::BytesBuilder, x: Int) {
        let mut i = 0;
        while i < x {
            let s = b.snapshot() or raise;
            self.n = self.n + len(s);
            i = i + 1;
        }
    }
    run() { }
}
fn main() { }
"#;
    let ds = all_diags(src);
    assert!(
        ds.iter().any(|(is_err, m)| *is_err && m.contains(".view()")),
        "expected @hot snapshot()-in-loop hint, got: {:?}",
        ds
    );
}

#[test]
fn snapshot_in_loop_without_hot_stays_silent() {
    // The snapshot hint is @hot-tier — legitimate cold-path uses must
    // not warn by default.
    let src = r#"
locus L {
    params { n: Int = 0; }
    fn drainy(b: std::bytes::BytesBuilder, x: Int) {
        let mut i = 0;
        while i < x {
            let s = b.snapshot() or raise;
            self.n = self.n + len(s);
            i = i + 1;
        }
    }
    run() { }
}
fn main() { }
"#;
    let ds = all_diags(src);
    assert!(
        !ds.iter().any(|(_, m)| m.contains(".view()")),
        "snapshot hint must be @hot-gated, got: {:?}",
        ds
    );
}

#[test]
fn hot_whole_struct_replace_hinted() {
    let src = r#"
type State { a: Int = 0; b: String = ""; }
locus L {
    params { st: State = State { }; }
    @hot fn tick(i: Int, x: Int) {
        let mut j = 0;
        while j < x {
            self.st = State { a: j, b: "z" };
            j = j + 1;
        }
    }
    run() { }
}
fn main() { }
"#;
    let ds = all_diags(src);
    assert!(
        ds.iter().any(|(is_err, m)| *is_err
            && m.contains("whole-struct replace")),
        "expected @hot whole-struct-replace hint, got: {:?}",
        ds
    );
}

#[test]
fn hot_budget_stacking_parses_and_zero_alloc_passes() {
    let src = r#"
locus L {
    @hot @budget(alloc_per_call = 0) fn tight(x: Int) -> Int {
        let mut i = 0;
        let mut acc = 0;
        while i < x { acc = acc + i; i = i + 1; }
        return acc;
    }
    run() { }
}
fn main() { }
"#;
    let ds = all_diags(src);
    assert!(
        !ds.iter().any(|(is_err, _)| *is_err),
        "zero-alloc @hot @budget fn must be clean, got: {:?}",
        ds
    );
}

#[test]
fn accept_without_release_on_daemon_warns() {
    let src = r#"
locus Conn {
    params { fd: Int = -1; }
    run() { }
}
locus Gateway {
    params { served: Int = 0; }
    accept(c: Conn) { self.served = self.served + 1; }
    run() {
        while true {
            std::time::sleep(1ms);
        }
    }
}
fn main() { }
"#;
    let ds = all_diags(src);
    assert!(
        ds.iter().any(|(is_err, m)| !*is_err
            && m.contains("RESIDENT")
            && m.contains("release(c: Conn)")),
        "expected accept-without-release daemon warning, got: {:?}",
        ds
    );
}

#[test]
fn accept_without_release_run_to_exit_stays_silent() {
    // The corpus's accept examples are run-to-exit — the warn is gated
    // on the daemon shape (a literal `while true` in run()).
    let src = r#"
locus Conn { run() { } }
locus Gateway {
    params { served: Int = 0; }
    accept(c: Conn) { self.served = self.served + 1; }
    run() {
        let mut i = 0;
        while i < 3 { i = i + 1; }
    }
}
fn main() { }
"#;
    let ds = all_diags(src);
    assert!(
        !ds.iter().any(|(_, m)| m.contains("RESIDENT")),
        "run-to-exit accept must stay silent, got: {:?}",
        ds
    );
}

#[test]
fn accept_with_release_on_daemon_stays_silent() {
    let src = r#"
locus Conn { run() { } }
locus Gateway {
    params { served: Int = 0; }
    accept(c: Conn) { self.served = self.served + 1; }
    release(c: Conn) { }
    run() {
        while true {
            std::time::sleep(1ms);
        }
    }
}
fn main() { }
"#;
    let ds = all_diags(src);
    assert!(
        !ds.iter().any(|(_, m)| m.contains("RESIDENT")),
        "accept+release must stay silent, got: {:?}",
        ds
    );
}

// ---- GH #402: the factory shape -------------------------------------
//
// The lint matched `Expr::Struct` only, so it saw a locus LITERAL in a
// loop and nothing else. But m90 forbids a method returning a locus,
// which means factoring construction out leaves you with a free fn —
// and `let m = zeros(r, c)` in a loop allocates exactly the same fresh
// arena per iteration, reclaimed only when the enclosing fn returns.
//
// That silence is what let the #402 residual go unnoticed: the leaking
// workload allocated entirely through factories, so the compiler had
// nothing to say while it grew 3888 bytes per training step.

fn factory_warnings(src: &str) -> Vec<String> {
    let prog = parse_source(src).expect("parse failed");
    check_program(&prog)
        .into_iter()
        .map(|d| d.message)
        .filter(|m| m.contains("returns the locus"))
        .collect()
}

const FACTORY: &str = r#"
locus Matrix { params { n: Int = 0; } }

fn zeros(n: Int) -> Matrix {
    let m = Matrix { n: n };
    return m;
}
"#;

#[test]
fn a_let_bound_factory_result_in_a_loop_is_flagged() {
    let src = format!(
        "{}\nfn main() {{\n  let mut i = 0;\n  while i < 10 {{\n    \
         let m = zeros(i);\n    i = i + 1;\n  }}\n}}",
        FACTORY
    );
    let w = factory_warnings(&src);
    assert_eq!(w.len(), 1, "expected exactly one finding: {:?}", w);
    assert!(
        w[0].contains("`zeros`") && w[0].contains("`Matrix`"),
        "the finding must name both the factory and the locus it \
         returns — the author has to know WHICH call allocates: {:?}",
        w
    );
}

/// The advisory tells you to drop the binding, so the unbound form
/// must actually be silent — #403 registers and reclaims an unbound
/// factory temporary at the statement. A lint that flags the fix it
/// recommends is worse than no lint.
#[test]
fn an_unbound_factory_result_in_a_loop_is_silent() {
    let src = format!(
        "{}\nfn size_of(m: Matrix) -> Int {{ return m.n; }}\n\
         fn main() {{\n  let mut i = 0;\n  while i < 10 {{\n    \
         let t = size_of(zeros(i));\n    i = i + 1;\n  }}\n}}",
        FACTORY
    );
    assert!(
        factory_warnings(&src).is_empty(),
        "an unbound factory result is reclaimed at the statement: {:?}",
        factory_warnings(&src)
    );
}

/// Depth 0 is not a hot path — a factory call in straight-line code
/// dissolves at fn exit, which is simply the documented `let` rule.
#[test]
fn a_factory_result_outside_a_loop_is_silent() {
    let src = format!("{}\nfn main() {{ let m = zeros(3); }}", FACTORY);
    assert!(
        factory_warnings(&src).is_empty(),
        "straight-line construction is not a finding"
    );
}

/// A fn that returns a plain value, not a locus, must never trip it.
#[test]
fn a_non_locus_returning_fn_in_a_loop_is_silent() {
    let src = "
fn double(n: Int) -> Int { return n * 2; }
fn main() {
  let mut i = 0;
  while i < 10 { let d = double(i); i = i + 1; }
}
";
    assert!(
        factory_warnings(src).is_empty(),
        "only locus-returning fns allocate an arena per call"
    );
}

// ---- GH #526 (2026-09-05): `@unbounded` acknowledges the advisory ---
//
// Every hot-path advisory ends with "or acknowledge an intentional
// shape with `@unbounded` on the enclosing fn/hook". The walker never
// read the flag, so the acknowledgement did nothing and `hale verify`
// stayed red on a param-bounded fan-out loop (the DNA Phase 0 fixtures
// birth one flow child per `fan`). `@unbounded` silences the advisory;
// `@hot` still hard-errors.

#[test]
fn unbounded_hook_silences_locus_in_loop_advisory() {
    let src = r#"
locus Conn { run() { } }

locus Server {
    params { fan: Int = 4; }
    @unbounded
    run() {
        let mut n = 0;
        while n < self.fan {
            Conn { };
            n = n + 1;
        }
    }
}

fn main() { }
"#;
    let w = warnings(src);
    assert!(w.is_empty(), "@unbounded run() must silence the advisory, got: {:?}", w);
}

#[test]
fn unbounded_fn_silences_locus_in_loop_advisory() {
    let src = r#"
locus Conn { run() { } }

@unbounded
fn spawn_many(n: Int) {
    let mut i = 0;
    while i < n {
        let c = Conn { };
        i = i + 1;
    }
}

fn main() { spawn_many(3); }
"#;
    let w = warnings(src);
    assert!(w.is_empty(), "@unbounded fn must silence the advisory, got: {:?}", w);
}

/// GH #1490: `@bounded_by(<name>)` silences the advisory exactly as
/// `@unbounded` does, on a hook and on a fn.
#[test]
fn bounded_by_silences_locus_in_loop_advisory() {
    let src = r#"
locus Conn { run() { } }

locus Server {
    params { fan: Int = 4; }
    @bounded_by(self.fan)
    run() {
        let mut n = 0;
        while n < self.fan {
            let c = Conn { };
            n = n + 1;
        }
    }
}

@bounded_by(n)
fn spawn_many(n: Int) {
    let mut i = 0;
    while i < n {
        let c = Conn { };
        i = i + 1;
    }
}

fn main() { spawn_many(3); }
"#;
    let w = warnings(src);
    assert!(w.is_empty(), "@bounded_by must silence the advisory, got: {:?}", w);
    // Without it, both warn: the silence is the decorator's.
    let bare = src.replace("@bounded_by(self.fan)", "").replace("@bounded_by(n)", "");
    assert_eq!(warnings(&bare).len(), 2, "{:?}", warnings(&bare));
}

// (`@hot` and `@unbounded` cannot stack — the parser admits only
// `@budget` after `@hot` — so "hot still errors under unbounded" has
// no representable program; the `emit` gate keeps the precedence
// anyway.)

/// `(is_error, message, the source text the span covers)`.
fn diags_with_span_text(src: &str) -> Vec<(bool, String, String)> {
    let prog = parse_source(src).expect("parse failed");
    check_program(&prog)
        .into_iter()
        .map(|d| {
            let text =
                src[d.span.start.as_usize()..d.span.end.as_usize()].to_string();
            (d.is_error(), d.message, text)
        })
        .collect()
}

// ---- a law over the allocation rows (F.40 phase 3, E3a part C) ------
//
// The lint reads the allocation summary's rows, so it sees what the
// summary's walk sees. That walk reaches statements the lint's own
// walk skipped, and an index expression's subscript as the lint's
// walk did.

/// A locus instantiated in a loop inside a publish, or inside a bare
/// `{ … }` block, is a finding: the lint's own walk never entered either
/// statement.
#[test]
fn a_publish_or_a_bare_block_in_a_loop_is_seen() {
    for src in [
        r#"
type Msg { v: Int; }
topic Evt { payload: Msg; subject: "evt"; }
locus Child { params { n: Int = 0; } fn get() -> Int { return self.n; } }
main locus App {
    bus { publish Evt; }
    run() { let mut i = 0; while i < 3 { Evt <- Msg { v: Child { n: i }.get() }; i = i + 1; } }
}
fn main() { App { }; }
"#,
        r#"
locus Child { params { n: Int = 0; } fn get() -> Int { return self.n; } }
main locus App {
    run() { let mut i = 0; while i < 3 { { let c = Child { n: i }; println(c.get()); } i = i + 1; } }
}
fn main() { App { }; }
"#,
    ] {
        let ws = warnings(src);
        assert!(
            ws.len() == 1 && ws[0].contains("locus `Child`") && ws[0].contains("inside a loop"),
            "expected the loop finding, got: {:?}",
            ws
        );
    }
}

/// A subscript is evaluated like any operand, so the summary walks it:
/// a locus instantiated in one, in a loop, is the loop finding. The
/// rows once stopped at the index, and the advisory went quiet.
#[test]
fn an_index_expression_is_in_the_rows() {
    let src = r#"
locus Child { params { n: Int = 0; } fn get() -> Int { return self.n; } }
main locus App {
    run() { let xs = [1, 2, 3]; let mut i = 0; while i < 3 { println(xs[Child { n: 0 }.get()]); i = i + 1; } }
}
fn main() { App { }; }
"#;
    let ws = warnings(src);
    assert!(
        ws.len() == 1 && ws[0].contains("locus `Child`") && ws[0].contains("inside a loop"),
        "expected the loop finding, got: {:?}",
        ws
    );
}

/// The `@hot` rejection of the lint's own walk, word for word.
const HOT_CHILD_IN_LOOP: &str = "@hot: hot-path allocation: locus `Child` is instantiated \
    inside a loop — a fresh instance (its own arena / heap buffer) is allocated every \
    iteration, and reclaimed only when the next iteration replaces it, so an arena \
    create/destroy pair and the instance's whole lifecycle are on the hot path. Hoist it \
    to a reused field, `clear()` and refill one builder, or acknowledge an intentional \
    shape with `@unbounded` on the enclosing fn/hook.";

/// Review finding on the rows switch: a locus built inside an index
/// expression in a `@hot` loop checked clean once the lint read rows
/// that stopped at the index, where the lint's own walk refused it.
/// It is refused again, with the same error at the same span as the
/// control that builds it outside the index.
#[test]
fn hot_refuses_a_locus_built_inside_an_index_expression() {
    let program = |value: &str| {
        format!(
            r#"
locus Child {{
    params {{ n: Int = 0; }}
    fn get() -> Int {{ return self.n; }}
}}
@hot
fn pump() {{
    let xs = [1, 2, 3];
    let mut i = 0;
    while i < 3 {{
        println({value});
        i = i + 1;
    }}
}}
fn main() {{ pump(); }}
"#
        )
    };
    let hot_errors = |src: &str| -> Vec<(String, String)> {
        diags_with_span_text(src)
            .into_iter()
            .filter(|(is_err, m, _)| *is_err && m.contains("hot-path allocation"))
            .map(|(_, m, text)| (m, text))
            .collect()
    };
    let expected = vec![(HOT_CHILD_IN_LOOP.to_string(), "Child { n: 0 }".to_string())];
    assert_eq!(hot_errors(&program("xs[Child { n: 0 }.get()]")), expected, "inside the index");
    assert_eq!(hot_errors(&program("Child { n: 0 }.get()")), expected, "the control");
}

// ---- the cell-read rule's copies (spec/forms.md § Reading a cell) ----

/// A map that reads in place, and fns that write into what they read
/// from it: `NOSET` writes and never sets the value back (a copy on
/// write), `RMW` sets it straight back (no copy).
fn cells(decorator: &str, body: &str) -> String {
    format!(
        r#"
type Level {{ p: Int = 0; q: Int = 0; }}
type Big {{ id: Int = 0; inner: Level = Level {{ }}; }}
@form(hashmap)
locus M {{ capacity {{ pool cells of Big indexed_by id; }} }}
{decorator}
fn walk(m: M, n: Int) -> Int {{
    let mut t = 0;
    let mut i = 0;
    while i < n {{
        let mut e = m.get(i) or Big {{ id: i }};
        e.inner.p = e.inner.p + 1;
        {body}
        i = i + 1;
    }}
    return t;
}}
fn main() {{ let m = M {{ }}; println(walk(m, 3)); }}
"#
    )
}
const NOSET: &str = "t = t + e.inner.p;";
const RMW: &str = "m.set(e);";

#[test]
fn a_cell_copy_in_a_loop_warns_and_names_its_reason() {
    let ds = all_diags(&cells("", NOSET));
    let found: Vec<&(bool, String)> = ds.iter().filter(|(_, m)| m.contains("hot-path copy")).collect();
    assert_eq!(found.len(), 1, "{ds:?}");
    assert!(!found[0].0, "a warning outside @hot: {ds:?}");
    assert!(found[0].1.contains("copy: the value is not set back into its map"), "{ds:?}");
}

#[test]
fn a_cell_copy_in_a_hot_fn_is_an_error() {
    let ds = all_diags(&cells("@hot", NOSET));
    assert!(ds.iter().any(|(is_err, m)| *is_err && m.contains("@hot") && m.contains("hot-path copy")), "{ds:?}");
}

#[test]
fn a_get_modify_set_in_a_hot_loop_is_silent() {
    let ds = all_diags(&cells("@hot", RMW));
    assert!(!ds.iter().any(|(_, m)| m.contains("hot-path copy")), "{ds:?}");
}

#[test]
fn a_cell_copy_counts_against_a_zero_allocation_budget() {
    let ds = all_diags(&cells("@budget(alloc_per_call = 0)", NOSET));
    assert!(
        ds.iter().any(|(is_err, m)| *is_err && m.contains("a copy of a value read from a form's cell")),
        "{ds:?}"
    );
    let ds = all_diags(&cells("@budget(alloc_per_call = 0)", RMW));
    assert!(!ds.iter().any(|(_, m)| m.contains("a copy of a value read from a form's cell")), "{ds:?}");
}

/// A primitive bound from a call's result and handed on to a fn value
/// is no copy at all (review round 3 on #1558): lowering loads and
/// stores an `i64`, and the local-place rule must not report a
/// `place-copy` the `@hot` check would refuse. An array read from a
/// field and handed to a writer is one, and `@hot` refuses it.
#[test]
fn a_primitive_bound_from_a_call_is_no_hot_path_copy() {
    let src = r#"
type In { k: Int = 0; }
fn one() -> Int { return 1; }
fn poke(xs: [In; 2]) { xs[0].k = 8; }
@hot
fn scalar(cb: fn(Int) -> Int) -> Int { let a = one(); let b = a; return cb(b); }
locus H {
    params { arr: [In; 2] = [In { }, In { }]; }
    @hot
    fn compound() { let a = self.arr; poke(a); }
}
fn twice(x: Int) -> Int { return x * 2; }
fn main() { println(scalar(twice)); let h = H { }; }
"#;
    let ds = all_diags(src);
    let copies: Vec<&(bool, String)> = ds.iter().filter(|(_, m)| m.contains("hot-path copy")).collect();
    assert_eq!(copies.len(), 1, "{ds:?}");
    assert!(copies[0].0 && copies[0].1.contains("passed to a call that may write"), "{ds:?}");
}

/// A primitive however it is carried out — an `if`, a `match`, a block,
/// a tuple `let` of a literal or of a tuple field, a method of a known
/// locus named like a form's op — is no copy (review of #1558, finding
/// 3: each was refused at `let b = a` though lowering only moves an
/// `i64`).
#[test]
fn an_inferred_primitive_is_no_hot_path_copy() {
    let src = r#"
type R { ok: Bool = true; n: Int = 0; pair: (Int, Int) = (1, 2); }
locus L { params { v: Int = 3; } fn get() -> Int { return self.v; } }
@hot fn f_if(cb: fn(Int) -> Int, r: R) -> Int { let a = if r.ok { 1 } else { 2 }; let b = a; return cb(b); }
@hot fn f_match(cb: fn(Int) -> Int, r: R) -> Int { let a = match r.n { 0 -> 1, _ -> 2, }; let b = a; return cb(b); }
@hot fn f_block(cb: fn(Int) -> Int, r: R) -> Int { let a = { r.n }; let b = a; return cb(b); }
@hot fn f_tup(cb: fn(Int) -> Int) -> Int { let (a, c) = (1, 2); let b = a; return cb(b) + c; }
@hot fn f_pair(cb: fn(Int) -> Int, r: R) -> Int { let (a, c) = r.pair; let b = a; return cb(b) + c; }
@hot fn f_get(cb: fn(Int) -> Int, l: L) -> Int { let a = l.get(); let b = a; return cb(b); }
fn twice(x: Int) -> Int { return x * 2; }
fn main() { let r = R { }; let l = L { }; println(f_if(twice, r) + f_match(twice, r) + f_block(twice, r) + f_tup(twice) + f_pair(twice, r) + f_get(twice, l)); }
"#;
    let ds = all_diags(src);
    assert!(!ds.iter().any(|(_, m)| m.contains("hot-path copy")), "{ds:?}");
}

/// A call through a parameter declared `fn(Int) -> Int` hands back a
/// primitive, as a declared fn of that signature does: binding its
/// result and copying the binding is no copy (codex review of #1558,
/// post-merge). Lowering loads and stores an `i64`.
#[test]
fn a_typed_callbacks_primitive_result_is_no_hot_path_copy() {
    let src = r#"
@hot fn forward(cb: fn(Int) -> Int) -> Int {
    let a = cb(1);
    let b = a;
    return cb(b);
}
fn identity(x: Int) -> Int { return x; }
fn main() { println(forward(identity)); }
"#;
    let ds = all_diags(src);
    assert!(!ds.iter().any(|(_, m)| m.contains("hot-path copy")), "{ds:?}");
}

/// The copies a store makes are allocations like any other: a place's
/// value stored into a part of a parameter (`h.arr = r.arr`, copied so
/// the caller's two arguments never share a block), and a value stored
/// into a locus's field from outside its methods (the locus's own copy,
/// GH #1561). `@hot` refuses both and a zero-allocation budget counts
/// them (codex review of #1558, post-merge: lowering made three arena
/// allocations the survey did not report). A store of an inline scalar
/// copies nothing, and a locus store in a loop outside `@hot` is the
/// store-latest copy a method's `self.f = v` is: no warning.
#[test]
fn a_stores_copy_counts_against_hot_and_a_zero_allocation_budget() {
    let src = |ann: &str| {
        format!(
            r#"
type In {{ k: Int = 0; }}
type R {{ arr: [In; 2] = [In {{ }}, In {{ }}]; }}
type Holder {{ arr: [In; 2] = [In {{ }}, In {{ }}]; }}
locus L {{ params {{ name: String = ""; r: R = R {{ }}; n: Int = 0; ints: [Int; 3] = [0, 0, 0]; }} }}
{ann} fn put_array(h: Holder, r: R) {{ h.arr = r.arr; }}
{ann} fn put_name(l: L, s: String) {{ l.name = s; }}
{ann} fn put_arr(l: L, r: R) {{ l.r.arr = r.arr; }}
{ann} fn put_n(l: L, n: Int) {{ l.n = n; l.n = l.n + 1; l.r.arr[0].k = n; l.ints[1] = n; }}
fn churn(l: L, s: String, n: Int) {{ let mut i = 0; while i < n {{ l.name = s; i = i + 1; }} }}
fn main() {{ let h = Holder {{ }}; let r = R {{ }}; put_array(h, r); let l = L {{ }}; put_name(l, "x"); put_arr(l, r); put_n(l, 3); churn(l, "y", 3); }}
"#
        )
    };
    let hot = all_diags(&src("@hot"));
    let copies: Vec<&String> = hot.iter().filter(|(e, m)| *e && m.contains("hot-path copy")).map(|(_, m)| m).collect();
    assert_eq!(copies.len(), 3, "{hot:?}");
    assert!(copies[0].contains("a place's value stored into a part of a parameter"), "{hot:?}");
    assert!(copies[1].contains("a value stored into a locus's field from outside its methods"), "{hot:?}");
    assert!(copies[2].contains("a value stored into a locus's field from outside its methods"), "{hot:?}");
    let budget = all_diags(&src("@budget(alloc_per_call = 0)"));
    let over: Vec<&String> =
        budget.iter().filter(|(e, m)| *e && m.contains("hot-path budget exceeded")).map(|(_, m)| m).collect();
    assert_eq!(over.len(), 3, "put_array, put_name and put_arr allocate; put_n does not: {budget:?}");
    assert!(budget.iter().any(|(_, m)| m.contains("a store's copy of its value")), "{budget:?}");
    let plain = all_diags(&src(""));
    assert!(!plain.iter().any(|(_, m)| m.contains("hot-path copy")), "{plain:?}");
}

/// A store into a locus reached by indexing an array of loci (`ls[0].name
/// = s`) copies into that element's arena as a store through a locus
/// parameter does, so it is the same survey site: `@hot` and a zero
/// allocation budget refuse it (codex review of #1566: the summary said
/// `put` allocates nothing, while both targets' IR call
/// `lotus_str_assign_in_place`, which takes a slot copy). A scalar store
/// into the element copies nothing and stays accepted.
#[test]
fn a_store_into_an_element_of_an_array_of_loci_is_a_stores_copy() {
    let src = r#"
locus L { params { name: String = ""; n: Int = 0; } }
@hot @budget(alloc_per_call = 0)
fn put(ls: [L; 2], s: String) { ls[0].name = s; }
@hot @budget(alloc_per_call = 0)
fn put_n(ls: [L; 2], n: Int) { ls[0].n = n; }
fn main() {
    let a = L {}; let b = L {}; let ls = [a, b];
    put(ls, std::str::upper("hello"));
    put_n(ls, 3);
}
"#;
    let ds = all_diags(src);
    let errs: Vec<&String> = ds.iter().filter(|(e, _)| *e).map(|(_, m)| m).collect();
    assert_eq!(errs.len(), 1, "only `put`'s String store copies: {ds:?}");
    assert!(
        errs[0].contains("hot-path copy") && errs[0].contains("a value stored into a locus's field from outside its methods"),
        "{ds:?}"
    );
    let budget = all_diags(&src.replace("@hot ", ""));
    let over: Vec<&String> = budget.iter().filter(|(e, m)| *e && m.contains("hot-path budget exceeded")).map(|(_, m)| m).collect();
    assert_eq!(over.len(), 1, "{budget:?}");
    assert!(over[0].contains("`put`"), "{budget:?}");
}

// ---- a generated codec shares no offset with a file -------------------
//
// Reported from hale-lang/voice: a store in one file, written once in a
// method with no loop, was "a local bound from a place is copied here in
// a loop", and whether it was depended on the length of a constant in
// another file. `json_gen` parsed the codecs it generates at offset 0,
// where their spans coincide with the files' offsets, and the owned-view
// pass's copies are keyed by span: when a statement of a generated
// decoder, inside its loop, had exactly the offsets of the author's
// store, the survey of the decoder took the store's copy for its own.
// The codecs now parse past every file (`JSON_SYNTH_BASE`).

/// The record whose generated parser the seed calls: the first file.
const CODEC_FILE: &str = "type Order { id: Int `json:\"id\"`; name: String `json:\"name\"`; }
fn main() { let o = Order::from_json(\"{}\") or Order { id: 0, name: \"\" }; println(o.id); }
";

/// The statements of `__json_parse_Order` written inside a loop, as the
/// generator writes them: each span relative to the start of its
/// generated source (where it lands when that source is parsed at 0).
fn generated_loop_statements() -> Vec<(u32, u32)> {
    use hale_syntax::ast::{Block, ElseBranch, IfStmt, Stmt, TopDecl};
    fn block(b: &Block, depth: u32, out: &mut Vec<(u32, u32)>) {
        for s in &b.stmts {
            if depth > 0 {
                out.push((s.span().start.0, s.span().end.0));
            }
            match s {
                Stmt::While { body, .. } | Stmt::For { body, .. } => block(body, depth + 1, out),
                Stmt::Block(b) => block(b, depth, out),
                Stmt::If(i) => if_stmt(i, depth, out),
                _ => {}
            }
        }
    }
    fn if_stmt(i: &IfStmt, depth: u32, out: &mut Vec<(u32, u32)>) {
        block(&i.then_block, depth, out);
        match i.else_block.as_deref() {
            Some(ElseBranch::Else(b)) => block(b, depth, out),
            Some(ElseBranch::ElseIf(e)) => if_stmt(e, depth, out),
            None => {}
        }
    }
    let mut probe = parse_source(CODEC_FILE).expect("parse");
    let written = probe.items.len();
    hale_syntax::json_gen::generate_json_parsers(&mut probe);
    let generated = &probe.items[written..];
    let origin = generated.iter().map(|d| d.span().start.0).min().expect("the codecs are generated");
    let mut out = Vec::new();
    for d in generated {
        if let TopDecl::Fn(f) = d {
            if f.name.name == "__json_parse_Order" {
                block(&f.body, 0, &mut out);
            }
        }
    }
    assert!(!out.is_empty(), "the generated parser loops");
    out.into_iter().map(|(s, e)| (s - origin, e - origin)).collect()
}

/// The second file: a method that writes into a local bound from a field,
/// once, in no loop, with the write at `at` (the seed's offset) and
/// `len` bytes long. `None` when the method cannot be laid out there.
fn store_file(base: u32, at: u32, len: u32, hot: bool) -> Option<String> {
    let head = format!(
        "type In {{ k: Int = 0; s: String = \"\"; }}
type R {{ arr: [In; 2] = [In {{ }}, In {{ }}]; }}
locus Keeper {{
    params {{ r: R = R {{ }}; }}
    {}fn flip(v: Int) -> Int {{
        let mut k = self.r.arr;
",
        if hot { "@hot " } else { "" }
    );
    let indent = at.checked_sub(base + head.len() as u32)?;
    // `k[0].k =` and `v;`, the spaces between making up the length
    let gap = len.checked_sub(10).filter(|g| *g >= 1)?;
    Some(format!(
        "{head}{}k[0].k ={}v;\n        return k[0].k;\n    }}\n    run() {{ println(self.flip(1)); }}\n}}\n",
        " ".repeat(indent as usize),
        " ".repeat(gap as usize)
    ))
}

#[test]
fn a_store_at_a_generated_decoders_offsets_is_not_its_copy() {
    use entries::{check_files, load_files};
    let base = {
        let snap = load_files(&[("a.hl", CODEC_FILE), ("b.hl", "fn other() { }\n")], hale_frontend::snapshot::Config::check(true, false));
        snap.file_bases().iter().find(|(_, p, _)| p.ends_with("b.hl")).expect("b.hl").0
    };
    // a statement of the decoder's loop the store can be laid out over
    let (at, end) = generated_loop_statements()
        .into_iter()
        .find(|&(s, e)| store_file(base, s, e - s, true).is_some())
        .expect("a loop statement past the store's head");
    for hot in [false, true] {
        let b = store_file(base, at, end - at, hot).unwrap();
        let start = base + b.find("k[0].k =").unwrap() as u32;
        let stmt_end = base + b.find("v;\n").unwrap() as u32 + 2;
        assert_eq!((start, stmt_end), (at, end), "the store sits at the decoder statement's offsets");
        let found: Vec<String> = check_files(&[("a.hl", CODEC_FILE), ("b.hl", &b)])
            .into_iter()
            .map(|d| d.message)
            .filter(|m| m.contains("hot-path"))
            .collect();
        if !hot {
            assert!(found.is_empty(), "a store written once in no loop: {found:?}");
            continue;
        }
        // `@hot` reports the store's own copy, once, and not in a loop
        assert_eq!(found.len(), 1, "{found:?}");
        assert!(found[0].contains("a local bound from a place is copied here ("), "{found:?}");
    }
}

/// Every generated codec lies past every file of its seed.
#[test]
fn the_generated_codecs_lie_past_every_file() {
    let snap = entries::load_files(&[("a.hl", CODEC_FILE)], hale_frontend::snapshot::Config::check(true, false));
    let mut codecs = 0;
    for program in snap.programs().values() {
        for d in program.items.iter() {
            let hale_syntax::ast::TopDecl::Fn(f) = d else { continue };
            if !f.name.name.starts_with("__json_") {
                continue;
            }
            codecs += 1;
            let at = f.span.start.0;
            assert!(hale_syntax::api_names::is_json_synth_pos(at), "`{}` at {at}", f.name.name);
            assert!(
                !snap.file_bases().iter().any(|(b, _, l)| hale_syntax::file_owns_offset(*b, *l, at)),
                "`{}` at {at} lies in a file",
                f.name.name
            );
        }
    }
    assert!(codecs >= 2, "the parser and the emitter: {codecs}");
}

/// GH #2067: a call's result pushed into a frame's bounded list in a loop,
/// whose callee put a part of its parameter into the record it returns, was
/// reported as "a value another name reaches" while the advice named a
/// call's result as a value nothing else names. The result is fresh at its
/// top level, but a record field given the parameter's record (`Wrap { t:
/// r.t }`) holds the argument's own block, so the push's copy is real and is
/// the one that block needs. It says so, under its own reason. A local or
/// parameter pushed while still named keeps the old reason.
///
/// GH #2099: a `bounded` field given the parameter's list whole (`v.tags =
/// r.tags`, `Sum { tags: r.tags }`) copies the elements deeply, so a callee
/// that builds its result that way hands back a value the push keeps, as
/// one that rebuilds the list from its own values does. Until then the
/// whole assignment kept the argument's elements, and this test pinned the
/// copy at `summary_of(r)`.
#[test]
fn a_call_result_holding_a_parameters_part_is_reported_as_such() {
    let src = r#"
type Tag { name: String = ""; }
type Row { id: String = ""; tags: bounded[Tag; 4]; t: Tag = Tag { }; }
type Rows { items: bounded[Row; 8]; }
type Sum { id: String = ""; tags: bounded[Tag; 4]; }
type Out { items: bounded[Sum; 8]; }
type Wrap { t: Tag = Tag { }; }
type Wraps { items: bounded[Wrap; 8]; }
fn summary_of(r: Row) -> Sum {
    let mut v = Sum { id: r.id };
    v.tags = r.tags;
    return v;
}
fn literal_of(r: Row) -> Sum {
    return Sum { id: r.id, tags: r.tags };
}
fn rebuilt(r: Row) -> Sum {
    let mut v = Sum { id: r.id };
    for t in r.tags {
        v.tags.push(Tag { name: t.name }) or discard;
    }
    return v;
}
fn wrap_of(r: Row) -> Wrap {
    return Wrap { t: r.t };
}
fn summaries(rs: Rows) -> Out {
    let mut out = Out { };
    for r in rs.items {
        out.items.push(summary_of(r)) or discard;
        out.items.push(literal_of(r)) or discard;
    }
    return out;
}
fn fresh(rs: Rows) -> Out {
    let mut out = Out { };
    for r in rs.items {
        out.items.push(rebuilt(r)) or discard;
    }
    return out;
}
fn wraps(rs: Rows) -> Wraps {
    let mut out = Wraps { };
    for r in rs.items {
        out.items.push(wrap_of(r)) or discard;
    }
    return out;
}
fn named(rs: Rows, t: Tag) -> Row {
    let mut acc = Row { };
    for r in rs.items {
        let mut k = Tag { name: r.id };
        acc.tags.push(k) or discard;
        k.name = "after";
        acc.tags.push(t) or discard;
    }
    return acc;
}
fn main() {
    let mut rs = Rows { };
    let mut r = Row { id: "a" };
    r.tags.push(Tag { name: "t" }) or discard;
    rs.items.push(r) or discard;
    println(summaries(rs).items.count(), fresh(rs).items.count(), wraps(rs).items.count(), named(rs, Tag { }).tags.count());
}
"#;
    let config = Config { hot_path_advisory: true, ..Config::check(true, false) };
    let snap = entries::load_files(&[("main.hl", src)], config);
    // Each copy by the text it is reported at.
    let copies: Vec<(&str, String)> = entries::checked(&snap)
        .into_iter()
        .filter(|d| d.message.contains("hot-path copy"))
        .map(|d| (&src[d.span.start.0 as usize..d.span.end.0 as usize], d.message))
        .collect();
    let part = "copy: a call's result holding another name's block stored into a bounded list";
    let reached = "copy: a value another name reaches stored into a bounded list";
    let at = |text: &str| copies.iter().filter(|(t, _)| *t == text).map(|(_, m)| m.as_str()).collect::<Vec<_>>();
    // `wraps`'s push: the part-holding result, under its own reason, and
    // its advice no longer names a call's result as nothing else's.
    let s = at("wrap_of(r)");
    assert_eq!(s.len(), 1, "{copies:?}");
    assert!(s[0].contains(part) && s[0].contains("`Wrap { t: r.t }`"), "{copies:?}");
    assert!(!s[0].contains(reached) && !s[0].contains("a call's result, or"), "{copies:?}");
    // A bounded field copied whole from the parameter's, or rebuilt from
    // literals: the result is stored as it is.
    for text in ["summary_of(r)", "literal_of(r)", "rebuilt(r)"] {
        assert!(at(text).is_empty(), "`{text}`: {copies:?}");
    }
    // `named`: a local still used after the push, and a parameter, are
    // values another name reaches.
    for text in ["k", "t"] {
        let m = at(text);
        assert_eq!(m.len(), 1, "`{text}`: {copies:?}");
        assert!(m[0].contains(reached) && m[0].contains("a call's fresh result"), "`{text}`: {copies:?}");
    }
    assert_eq!(copies.len(), 3, "{copies:?}");
}

/// GH #2088: a payload-free enum is its inline `i32` tag (spec/types.md,
/// the `Enum` row), so a callee that sets one from a part of its parameter (`S {
/// st: r.st }`) hands back nothing of the argument's, and the push keeps
/// its result as it is — as for an `Int` or `Time` field, and as for the
/// same enum rebuilt by a `match`. Since #2072 it was reported as "a call's
/// result holding another name's block", and lowering copied the record
/// for it. A record field (`p: r.p`) and an enum with payloads are blocks,
/// and stay reported; a `String` field never was (a String is immutable, a
/// leaf no write reaches), and still is not.
#[test]
fn a_call_result_holding_a_parameters_inline_scalar_part_is_not_copied() {
    let src = r#"
type St = enum { a, b };
type Pe = enum { a, b(String) };
type P { x: Int = 0; }
type R { n: Int = 0; st: St = St::a; t: Time; p: P = P { }; s: String = ""; pe: Pe = Pe::a; }
type Rs { items: bounded[R; 16]; }
type S { n: Int = 0; st: St = St::a; t: Time; p: P = P { }; s: String = ""; pe: Pe = Pe::a; }
type Ss { items: bounded[S; 16]; }
fn by_enum(r: R) -> S { return S { n: r.n, st: r.st, t: r.t }; }
fn by_match(r: R) -> S {
    return S { n: r.n, st: match r.st { St::a -> St::a, St::b -> St::b }, t: r.t };
}
fn by_int(r: R) -> S { return S { n: r.n, st: St::a, t: r.t }; }
fn by_time(r: R) -> S { return S { st: St::b, t: r.t }; }
fn by_record(r: R) -> S { return S { n: r.n, st: r.st, t: r.t, p: r.p }; }
fn by_string(r: R) -> S { return S { n: r.n, st: r.st, t: r.t, s: r.s }; }
fn by_payload(r: R) -> S { return S { n: r.n, st: r.st, t: r.t, pe: r.pe }; }
fn build(rs: Rs) -> Ss {
    let mut out = Ss { };
    for r in rs.items {
        out.items.push(by_enum(r)) or discard;
        out.items.push(by_match(r)) or discard;
        out.items.push(by_int(r)) or discard;
        out.items.push(by_time(r)) or discard;
        out.items.push(by_record(r)) or discard;
        out.items.push(by_string(r)) or discard;
        out.items.push(by_payload(r)) or discard;
    }
    return out;
}
fn main() {
    let mut rs = Rs { };
    rs.items.push(R { n: 1, st: St::a, t: `2026-05-08T12:00:00Z`, pe: Pe::a }) or discard;
    println(to_string(build(rs).items.count()));
}
"#;
    let config = Config { hot_path_advisory: true, ..Config::check(true, false) };
    let snap = entries::load_files(&[("main.hl", src)], config);
    let errors: Vec<String> = entries::checked(&snap).into_iter().filter(|d| d.is_error()).map(|d| d.message).collect();
    assert_eq!(errors, Vec::<String>::new());
    let copies: Vec<(&str, String)> = entries::checked(&snap)
        .into_iter()
        .filter(|d| d.message.contains("hot-path copy"))
        .map(|d| (&src[d.span.start.0 as usize..d.span.end.0 as usize], d.message))
        .collect();
    let part = "copy: a call's result holding another name's block stored into a bounded list";
    let at = |text: &str| copies.iter().filter(|(t, _)| *t == text).map(|(_, m)| m.as_str()).collect::<Vec<_>>();
    for inline in ["by_enum(r)", "by_match(r)", "by_int(r)", "by_time(r)", "by_string(r)"] {
        assert!(at(inline).is_empty(), "`{inline}`: {copies:?}");
    }
    for block in ["by_record(r)", "by_payload(r)"] {
        let m = at(block);
        assert_eq!(m.len(), 1, "`{block}`: {copies:?}");
        assert!(m[0].contains(part), "`{block}`: {copies:?}");
    }
    assert_eq!(copies.len(), 2, "{copies:?}");
}

/// A downstream handoff: a locus's bounded list, each element read with
/// `at`, a String field cleared, set back (the shape this lint's own text
/// prescribes). The write stays in place and the lowering retires what it
/// replaced, so there is no copy to name, even under `@hot`. (Copying the
/// element first, which fixed the leak in v0.55.0, made `verify` fail.)
#[test]
fn a_locus_lists_set_back_with_a_string_write_is_no_hot_path_copy() {
    let src = r#"
type Slot { seat: String = ""; open: String = ""; tries: Int = 0; }
type Slots { items: bounded[Slot; 16]; }
locus Node {
    params { slots: Slots = Slots { }; }
    @hot
    fn reset() {
        let mut i = 0;
        while i < self.slots.items.count() {
            let mut p = self.slots.items.at(i) or Slot { };
            p.open = "";
            p.tries = 0;
            self.slots.items.set(i, p) or discard;
            i = i + 1;
        }
    }
}
fn main() { let n = Node { }; n.reset(); }
"#;
    let ds = all_diags(src);
    assert!(!ds.iter().any(|(_, m)| m.contains("hot-path copy")), "{ds:?}");
}
