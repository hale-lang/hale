//! GH #382 phase 1 — claims: named bundle-level sentences over the
//! program graph.
//!
//! The motivating shape is multi-tenant isolation: "no path from
//! domain A to domain B" as ONE declaration with a name a contract
//! can cite, instead of per-fn `@effects` contracts scattered across
//! every position with completeness by hope.
//!
//! Discipline (soundness law 4): every judgment form ships with a
//! canary whose claim MUST fail — a checker that cannot fail proves
//! nothing.

#[path = "support/entries.rs"]
mod entries;
use hale_syntax::parse_source;

fn diags(src: &str) -> Vec<String> {
    let program = parse_source(src).expect("parse");
    entries::check_program(&program)
        .into_iter()
        .map(|d| d.message)
        .collect()
}

/// Two wings, isolated except through `CLAIMS`-controlled law. The
/// `delta` wing handles tasks; the `gamma` wing does research. A
/// shared metrics topic is the boundary-crossing temptation.
const TWO_WINGS: &str = r#"
    type Task { id: Int; }
    type Metric { n: Int; }
    topic Tasks   { payload: Task; }
    topic Metrics { payload: Metric; }

    locus DeltaTriage {
        bus { subscribe Tasks as on_task; PUBLISH }
        params { seen: Int = 0; }
        fn on_task(t: Task) {
            self.seen = self.seen + 1;
            BODY
        }
    }

    locus GammaResearch {
        bus { subscribe Metrics as on_metric; }
        params { total: Int = 0; }
        fn on_metric(m: Metric) { self.total = self.total + m.n; }
    }

    group delta_wing = { DeltaTriage };
    group gamma_wing = { GammaResearch };

    locus Gateway {
        bus { publish Tasks; }
        fn intake(id: Int) { Tasks <- Task { id: id }; }
    }

    main locus Org {
        params {
            gw: Gateway = Gateway { };
            triage: DeltaTriage = DeltaTriage { };
            research: GammaResearch = GammaResearch { };
        }
        claims {
            CLAIMS
        }
    }
    fn main() { Org { }; }
"#;

fn two_wings(publish: &str, body: &str, claims: &str) -> String {
    TWO_WINGS
        .replace("PUBLISH", publish)
        .replace("BODY", body)
        .replace("CLAIMS", claims)
}

// ===================== the canary (negative control) =============

/// A bus path from delta to gamma violates the isolation claim, and
/// the witness names the path. This is the negative control: the
/// claim MUST fail here or the checker proves nothing.
#[test]
fn a_bus_path_across_the_boundary_is_a_violation() {
    let ds = diags(&two_wings(
        "publish Metrics;",
        "Metrics <- Metric { n: 1 };",
        "iso_dg: forbid reaches(delta_wing, gamma_wing);",
    ));
    let hit = ds
        .iter()
        .find(|m| m.contains("claim `iso_dg` violated"))
        .unwrap_or_else(|| {
            panic!("the boundary-crossing publish must violate: {:?}", ds)
        });
    assert!(
        hit.contains("DeltaTriage::on_task")
            && hit.contains("Metrics")
            && hit.contains("GammaResearch::on_metric"),
        "the witness must name the full path: {}",
        hit
    );
}

/// The control for the control: with no cross-wing edge, the same
/// claim certifies.
#[test]
fn isolated_wings_certify() {
    let ds = diags(&two_wings(
        "",
        "",
        "iso_dg: forbid reaches(delta_wing, gamma_wing);",
    ));
    assert!(
        !ds.iter().any(|m| m.contains("violated")),
        "no cross-wing edge exists, the claim must hold: {:?}",
        ds
    );
}

/// A call path (no bus) also violates — `reaches` composes both
/// relations by default.
#[test]
fn a_call_path_across_the_boundary_is_a_violation() {
    let src = r#"
        locus B { fn work(n: Int) -> Int { return n * 2; } }
        locus A {
            params { b: B = B { }; }
            fn go(n: Int) -> Int { return self.b.work(n); }
        }
        group a_side = { A };
        group b_side = { B };
        main locus App {
            params { a: A = A { }; }
            claims { iso: forbid reaches(a_side, b_side); }
        }
        fn main() { App { }; }
    "#;
    let ds = diags(src);
    let hit = ds
        .iter()
        .find(|m| m.contains("claim `iso` violated"))
        .unwrap_or_else(|| {
            panic!("a handle-method call must violate: {:?}", ds)
        });
    assert!(
        hit.contains("A::go") && hit.contains("B::work"),
        "the witness must name both ends: {}",
        hit
    );
}

// ===================== via restriction ===========================

/// `via { calls }` excludes bus edges: the bus path that violates
/// the default claim does not violate the calls-only claim.
#[test]
fn via_calls_ignores_a_bus_path() {
    let ds = diags(&two_wings(
        "publish Metrics;",
        "Metrics <- Metric { n: 1 };",
        "iso_calls: forbid reaches(delta_wing, gamma_wing) via { calls };",
    ));
    assert!(
        !ds.iter().any(|m| m.contains("violated")),
        "a bus-only path must not violate a calls-only claim: {:?}",
        ds
    );
}

// ===================== effects(...) sink =========================

/// `forbid reaches(G, effects(C))` — the data-plane form: a group
/// must not reach any declared carrier of a user class.
#[test]
fn reaching_a_user_class_carrier_violates_an_effects_sink() {
    let src = r#"
        effect money;
        @effects(is: {money})
        fn charge(cents: Int) -> Int { return cents; }
        fn quote_helper(n: Int) -> Int { return charge(n); }
        locus Quote { fn handle(n: Int) -> Int { return quote_helper(n); } }
        group quote_api = { Quote };
        main locus App {
            params { q: Quote = Quote { }; }
            claims { read_only: forbid reaches(quote_api, effects(money)); }
        }
        fn main() { App { }; }
    "#;
    let ds = diags(src);
    let hit = ds
        .iter()
        .find(|m| m.contains("claim `read_only` violated"))
        .unwrap_or_else(|| {
            panic!("reaching the money carrier must violate: {:?}", ds)
        });
    assert!(
        hit.contains("charge"),
        "the witness must end at the carrier: {}",
        hit
    );
}

/// The control: a group that never reaches the carrier certifies.
#[test]
fn avoiding_the_carrier_certifies_the_effects_sink() {
    let src = r#"
        effect money;
        @effects(is: {money})
        fn charge(cents: Int) -> Int { return cents; }
        fn calc(n: Int) -> Int { return n * 2; }
        locus Quote { fn handle(n: Int) -> Int { return calc(n); } }
        group quote_api = { Quote };
        main locus App {
            params { q: Quote = Quote { }; }
            claims { read_only: forbid reaches(quote_api, effects(money)); }
        }
        fn main() { App { }; charge(1); }
    "#;
    let ds = diags(src);
    assert!(
        !ds.iter().any(|m| m.contains("violated")),
        "a path avoiding the carrier must certify: {:?}",
        ds
    );
}

// ===================== vocabulary guards =========================

/// Unknown group member = error, never an empty set (the misspelt-
/// effect-class lesson at the group layer), with a did-you-mean.
#[test]
fn an_unknown_group_member_is_an_error() {
    let src = r#"
        locus DeltaTriage { fn go() { } }
        group delta_wing = { DeltaTriag };
        main locus App {
            params { d: DeltaTriage = DeltaTriage { }; }
            claims { }
        }
        fn main() { App { }; }
    "#;
    let ds = diags(src);
    let hit = ds
        .iter()
        .find(|m| m.contains("names no declared locus or fn"))
        .unwrap_or_else(|| {
            panic!("an unknown member must be an error: {:?}", ds)
        });
    assert!(
        hit.contains("Did you mean `DeltaTriage`?"),
        "close names deserve a hint: {}",
        hit
    );
}

/// A qualified member that matches no import is an error — in a
/// single-seed bundle every `a::b` member is one.
#[test]
fn an_unresolved_qualified_member_is_an_error() {
    let src = r#"
        locus A { fn go() { } }
        group g = { nosuch::Thing };
        main locus App {
            params { a: A = A { }; }
            claims { }
        }
        fn main() { App { }; }
    "#;
    let ds = diags(src);
    assert!(
        ds.iter().any(|m| m.contains("does not resolve")),
        "a qualified member with no matching import must error: {:?}",
        ds
    );
}

/// An empty group is a vacuity error unless it opts out.
#[test]
fn an_empty_group_is_a_vacuity_error() {
    let src = r#"
        group probes = { };
        main locus App { claims { } }
        fn main() { App { }; }
    "#;
    let ds = diags(src);
    assert!(
        ds.iter().any(|m| m.contains("holds vacuously")
            || m.contains("resolves to no declarations")),
        "an empty group without may_be_empty must error: {:?}",
        ds
    );
}

/// `may_be_empty` is the explicit opt-out.
#[test]
fn may_be_empty_silences_the_vacuity_guard() {
    let src = r#"
        group probes = { } may_be_empty;
        main locus App { claims { } }
        fn main() { App { }; }
    "#;
    let ds = diags(src);
    assert!(
        !ds.iter().any(|m| m.contains("resolves to no declarations")),
        "may_be_empty must silence the vacuity error: {:?}",
        ds
    );
}

/// A claim naming an undeclared group is an error with a hint.
#[test]
fn an_unknown_group_in_a_claim_is_an_error() {
    let src = r#"
        locus A { fn go() { } }
        group a_side = { A };
        main locus App {
            params { a: A = A { }; }
            claims { iso: forbid reaches(a_side, b_side); }
        }
        fn main() { App { }; }
    "#;
    let ds = diags(src);
    assert!(
        ds.iter().any(|m| m.contains("names group `b_side`")
            && m.contains("never declared")),
        "an undeclared group must be an error: {:?}",
        ds
    );
}

/// An undeclared effect class in `effects(...)` is an error — the
/// `only:`-list lesson, not repeated here.
#[test]
fn an_undeclared_effect_class_in_a_claim_is_an_error() {
    let src = r#"
        effect money;
        locus A { fn go() { } }
        group a_side = { A };
        main locus App {
            params { a: A = A { }; }
            claims { m: forbid reaches(a_side, effects(monye)); }
        }
        fn main() { App { }; }
    "#;
    let ds = diags(src);
    let hit = ds
        .iter()
        .find(|m| m.contains("names effect class `monye`"))
        .unwrap_or_else(|| {
            panic!("an undeclared class must be an error: {:?}", ds)
        });
    assert!(
        hit.contains("Did you mean `money`?"),
        "close names deserve a hint: {}",
        hit
    );
}

/// Duplicate claim names are an error — the name is the
/// contract-of-record.
#[test]
fn duplicate_claim_names_are_an_error() {
    let src = r#"
        locus A { fn go() { } }
        group a_side = { A };
        group b_side = { A };
        main locus App {
            params { a: A = A { }; }
            claims {
                iso: forbid reaches(a_side, b_side) via { bus };
                iso: forbid reaches(b_side, a_side) via { bus };
            }
        }
        fn main() { App { }; }
    "#;
    let ds = diags(src);
    assert!(
        ds.iter().any(|m| m.contains("declared more than once")),
        "duplicate claim names must error: {:?}",
        ds
    );
}

// ===================== surface placement =========================

/// `claims { }` outside `main locus` is a parse error: main is the
/// closed-world gate, so bundle-wide claims cannot be evaluated
/// anywhere earlier.
#[test]
fn claims_outside_main_is_a_parse_error() {
    let src = r#"
        locus NotMain {
            claims { }
        }
        fn main() { }
    "#;
    let errs = parse_source(src).expect_err("must reject");
    assert!(
        errs.iter()
            .any(|e| e.message.contains("only valid inside `main locus`")),
        "got: {:?}",
        errs
    );
}

/// The glob is trailing-only, mirroring the `**` subject rule.
#[test]
fn an_infix_glob_is_a_parse_error() {
    let src = r#"
        group g = { a::*::b };
        fn main() { }
    "#;
    let errs = parse_source(src).expect_err("must reject");
    assert!(
        errs.iter().any(|e| e.message.contains("trailing-only")),
        "got: {:?}",
        errs
    );
}

// ===================== fail-closed unknowns ======================

/// An indirect call (fn-typed param) on a path from a forbid source
/// cannot be certified — unknown ⇒ violation, exactly as
/// `@no_syscall` treats the same shape (#353).
#[test]
fn an_indirect_call_on_the_path_fails_closed() {
    let src = r#"
        locus A { fn go(f: fn(Int) -> Int, n: Int) -> Int { return f(n); } }
        locus B { fn work(n: Int) -> Int { return n; } }
        group a_side = { A };
        group b_side = { B };
        main locus App {
            params { a: A = A { }; }
            claims { iso: forbid reaches(a_side, b_side); }
        }
        fn main() { App { }; }
    "#;
    let ds = diags(src);
    assert!(
        ds.iter().any(|m| m.contains("cannot be certified")
            && m.contains("calls through a function value")),
        "an indirect call must fail closed: {:?}",
        ds
    );
}

// ===================== role groups: `group g = { role R }` =======

/// Two surfaces over one handler locus. `reader` and `editor includes
/// reader`; `add` publishes `Changed`, which `Sink` takes.
const ROLE_PROGRAM: &str = r#"
    role reader;
    role editor includes reader;

    type Change { what: String; }
    type Query { n: Int; }
    topic Changed { payload: Change; }

    locus Todos {
        bus { publish Changed; }
        params { n: Int = 0; }
        fn add(q: Query) -> Int {
            self.n = self.n + q.n;
            Changed <- Change { what: "added" };
            return self.n;
        }
        fn list(q: Query) -> Int { return self.n; }
        fn count(q: Query) -> Int { return self.n + q.n; }
        fn stats(q: Query) -> Int { STATS return self.n; }
    }

    locus Sink {
        bus { subscribe Changed as on_change; }
        params { seen: Int = 0; }
        fn on_change(c: Change) { self.seen = self.seen + 1; }
    }

    api Todo {
        rpc Todos::add requires: [editor];
        rpc Todos::list requires: [reader];
        STATS_ROW
    }
    api Admin { rpc Todos::count requires: [reader]; }

    GROUPS
    group writes = { Sink };

    main locus App {
        params { t: Todos = Todos { }; s: Sink = Sink { }; }
        claims { CLAIMS }
    }
    fn main() { App { }; }
"#;

fn role_program(stats: &str, stats_row: &str, groups: &str, claims: &str) -> String {
    ROLE_PROGRAM
        .replace("STATS_ROW", stats_row)
        .replace("STATS", stats)
        .replace("GROUPS", groups)
        .replace("CLAIMS", claims)
}

/// A reader reaches no write: the group is `Todos::list` and
/// `Todos::count` (the method grain, not the locus, whose `add`
/// publishes), so the claim holds.
#[test]
fn a_role_group_names_the_methods_a_holder_may_call() {
    let ds = diags(&role_program(
        "",
        "",
        "group read_side = { role reader };",
        "reader_writes_nothing: forbid reaches(read_side, writes);",
    ));
    assert!(ds.iter().all(|m| !m.contains("reader_writes_nothing")), "{ds:?}");
}

/// A reader-callable member that reaches the write violates the claim,
/// and the witness is the minimal path from that member.
#[test]
fn a_reader_callable_publish_violates_with_the_minimal_path() {
    let ds = diags(&role_program(
        "Changed <- Change { what: \"peeked\" };",
        "rpc Todos::stats requires: [reader];",
        "group read_side = { role reader };",
        "reader_writes_nothing: forbid reaches(read_side, writes);",
    ));
    let hit = ds
        .iter()
        .find(|m| m.contains("claim `reader_writes_nothing` violated"))
        .unwrap_or_else(|| panic!("the reader's publish must violate: {ds:?}"));
    assert!(
        hit.contains("Todos::stats") && hit.contains("Changed") && hit.contains("Sink::on_change"),
        "the witness names the path: {hit}"
    );
    assert!(!hit.contains("Todos::add"), "the editor's publish is not the reader's: {hit}");
}

/// `includes` closes: an `editor` holds the reader's members too, so
/// its group reaches the write through `add`, while `reader` does not.
#[test]
fn an_editor_group_includes_the_readers_members() {
    let ds = diags(&role_program(
        "",
        "",
        "group read_side = { role reader };\n group edit_side = { role editor };",
        "reader_clean: forbid reaches(read_side, writes);\n editor_writes: forbid reaches(edit_side, writes);",
    ));
    assert!(ds.iter().all(|m| !m.contains("reader_clean")), "{ds:?}");
    let hit = ds
        .iter()
        .find(|m| m.contains("claim `editor_writes` violated"))
        .unwrap_or_else(|| panic!("the editor's add must violate: {ds:?}"));
    assert!(hit.contains("Todos::add"), "{hit}");
}

#[test]
fn an_undeclared_role_is_refused_with_a_did_you_mean() {
    let ds = diags(&role_program("", "", "group read_side = { role readr };", ""));
    assert!(
        ds.iter().any(|m| m.contains("group member `role readr` names no declared role")
            && m.contains("Did you mean `reader`?")),
        "{ds:?}"
    );
}

#[test]
fn a_role_no_row_requires_is_refused_unless_may_be_empty() {
    let src = role_program("", "", "role spare;\n group spare_side = { role spare };", "");
    let ds = diags(&src);
    assert!(
        ds.iter().any(|m| m.contains("no surface row requires role `spare`")),
        "{ds:?}"
    );
    let ok = diags(&src.replace("{ role spare };", "{ role spare } may_be_empty;"));
    assert!(ok.iter().all(|m| !m.contains("spare")), "{ok:?}");
}

// ============ `avoiding` overlap is judged at the function grain =====

/// `A::go` (reader) calls `B::work`; `A::other` (admin) is another
/// method of the same locus.
fn overlap_program(src: &str, dst: &str, gate: &str) -> String {
    r#"
    role reader;
    role admin;
    locus B { fn work(n: Int) -> Int { return n; } }
    locus A {
        params { b: B = B {}; }
        fn go(n: Int) -> Int { return self.b.work(n); }
        fn other(n: Int) -> Int { return n; }
    }
    api S {
        rpc A::go requires: [reader];
        rpc A::other requires: [admin];
        rpc B::work requires: [reader];
    }
    group src = SRC;
    group dst = DST;
    group gate = GATE;
    main locus App {
        params { a: A = A {}; }
        claims { law: forbid reaches(src, dst) avoiding gate; }
    }
    fn main() { App {}; }
    "#
    .replace("SRC", src)
    .replace("DST", dst)
    .replace("GATE", gate)
}

fn overlap_refused(ds: &[String]) -> bool {
    ds.iter().any(|m| m.contains("`avoiding gate` overlaps"))
}

/// A role source and a locus gate share `A::go`: refused before the
/// walk, naming the shared function.
#[test]
fn a_gate_over_a_role_source_s_locus_is_refused() {
    let ds = diags(&overlap_program("{ role reader }", "{ B }", "{ A }"));
    assert!(overlap_refused(&ds), "{ds:?}");
    let hit = ds.iter().find(|m| m.contains("overlaps")).unwrap();
    assert!(hit.contains("A::go"), "names the shared function: {hit}");
}

/// The destination side: a locus source, a role destination, a locus
/// gate sharing `B::work`.
#[test]
fn a_gate_over_a_role_destination_s_locus_is_refused() {
    let ds = diags(&overlap_program("{ A }", "{ role reader }", "{ B }"));
    assert!(overlap_refused(&ds), "{ds:?}");
}

/// A gate that shares only the locus, not a function, with a role
/// endpoint is disjoint at the function grain: not refused.
#[test]
fn a_gate_on_another_method_of_the_endpoint_s_locus_is_not_refused() {
    let ds = diags(&overlap_program(
        "{ role reader }",
        "{ B }",
        "{ role admin }",
    ));
    assert!(!overlap_refused(&ds), "{ds:?}");
}

// ---- the structured-logs law: `stdio`, `program`, `std::log::*` ----

/// The law a standard-practices pack adopts: nothing the program
/// declares reaches a write to standard output or standard error except
/// through the logger.
const LOGS_STRUCTURED: &str =
    "logs_structured: forbid reaches(program, effects(stdio)) avoiding std::log::*;";

fn logging_program(body: &str, claims: &str) -> String {
    format!(
        r#"
    fn report(n: Int) {{
        BODY
    }}

    main locus App {{
        params {{
            sink: std::log::StdoutSink = std::log::StdoutSink {{ }};
            log: std::log::Logger = std::log::Logger {{ name: "app" }};
        }}
        claims {{
            {claims}
        }}
        run() {{
            self.log.info("started");
            report(3);
        }}
    }}
"#
    )
    .replace("BODY", body)
}

/// Pass: the program logs through `std::log`, a sink of which prints;
/// the module is the gate, so no path avoids it.
#[test]
fn a_program_that_logs_through_std_log_holds_the_law() {
    let ds = diags(&logging_program(
        "let c = std::log::ConsoleSink { }; c.write(\"three\");",
        LOGS_STRUCTURED,
    ));
    assert!(ds.is_empty(), "{ds:?}");
}

/// Fail: a bare `println` the program declares is a path that avoids
/// the module, and the witness names the fn that writes.
#[test]
fn a_bare_println_violates_the_law_naming_its_fn() {
    let ds = diags(&logging_program("println(\"count \", n);", LOGS_STRUCTURED));
    let hit = ds
        .iter()
        .find(|m| m.contains("claim `logs_structured` violated"))
        .unwrap_or_else(|| panic!("{ds:?}"));
    assert!(hit.contains("`program` reaches `effects(stdio)`"), "{hit}");
    assert!(hit.contains("witness: `report`"), "{hit}");
}

/// Every writer of fd 1 or 2 carries `stdio`: `eprint`, and the stdlib
/// leaf `std::io::stdout::write_bytes`, not only `println`.
#[test]
fn every_stdout_and_stderr_writer_carries_stdio() {
    for body in ["eprint(\"x\");", "std::io::stdout::write_bytes(\"x\");", "print(n);", "eprintln(n);"] {
        let ds = diags(&logging_program(body, LOGS_STRUCTURED));
        assert!(
            ds.iter().any(|m| m.contains("claim `logs_structured` violated")),
            "{body}: {ds:?}"
        );
    }
}

/// The gate is load-bearing: without `avoiding std::log::*`, the sink
/// the program calls is a path to the terminal, and the witness walks
/// into the module.
#[test]
fn without_the_gate_the_module_s_own_write_is_a_path() {
    let ds = diags(&logging_program(
        "let c = std::log::ConsoleSink { }; c.write(\"three\");",
        "c: forbid reaches(program, effects(stdio));",
    ));
    let hit = ds
        .iter()
        .find(|m| m.contains("claim `c` violated"))
        .unwrap_or_else(|| panic!("{ds:?}"));
    assert!(hit.contains("`report` -> `std::log::ConsoleSink::write`"), "{hit}");
}

/// `stdio` is a sub-class of `syscall`: a law over `syscall` still sees
/// a print, a closed `only: {syscall}` still admits one, and
/// `none: {stdio}` refuses a print while admitting another syscall.
#[test]
fn stdio_is_a_kind_of_syscall() {
    let ds = diags(&logging_program(
        "println(n);",
        "c: forbid reaches(program, effects(syscall));",
    ));
    assert!(ds.iter().any(|m| m.contains("claim `c` violated")), "{ds:?}");

    let only = diags(
        r#"
        @effects(only: {syscall})
        fn say(n: Int) { println(n); }
        fn main() { say(1); }
    "#,
    );
    assert!(only.is_empty(), "only: {{syscall}} admits a print: {only:?}");

    let none = diags(
        r#"
        @effects(none: {stdio})
        fn say(n: Int) { println(n); }
        @effects(none: {stdio})
        fn stamp() -> Int { return std::time::now(); }
        fn main() { say(1); let _ = stamp(); }
    "#,
    );
    assert_eq!(
        none.iter().filter(|m| m.contains("effect assertion violated")).count(),
        1,
        "only the print is refused: {none:?}"
    );
    assert!(none.iter().any(|m| m.contains("`say`")), "{none:?}");
}

/// `std::log::*` resolves to the module's declarations: as a target,
/// the logger the program calls is reached.
#[test]
fn a_stdlib_module_member_resolves_to_its_declarations() {
    let ds = diags(&logging_program(
        "let _ = n;",
        "c: forbid reaches(program, logging);",
    )
    .replace("main locus App", "group logging = { std::log::* };\n    main locus App"));
    let hit = ds
        .iter()
        .find(|m| m.contains("claim `c` violated"))
        .unwrap_or_else(|| panic!("{ds:?}"));
    assert!(hit.contains("std::log::Logger::info"), "{hit}");
}

/// A module the stdlib does not declare in Hale source (`std::math` is
/// lowered natively) is refused, with a did-you-mean when one is close,
/// inline or as a member.
#[test]
fn an_unknown_stdlib_module_is_refused() {
    let ds = diags(&logging_program(
        "let _ = n;",
        &LOGS_STRUCTURED.replace("std::log::*", "std::lgo::*"),
    ));
    let hit = ds
        .iter()
        .find(|m| m.contains("names no stdlib module"))
        .unwrap_or_else(|| panic!("{ds:?}"));
    assert!(hit.contains("Did you mean `std::log::*`?"), "{hit}");

    let ds = diags(
        &logging_program("let _ = n;", "c: forbid reaches(program, effects(stdio)) avoiding gate;")
            .replace("main locus App", "group gate = { std::math::* };\n    main locus App"),
    );
    assert!(ds.iter().any(|m| m.contains("`std::math::*` names no stdlib module")), "{ds:?}");
}

/// A stdlib module counts only where a walk reads stdlib bodies: as a
/// source it is refused.
#[test]
fn a_stdlib_module_as_a_source_is_refused() {
    let ds = diags(
        &logging_program("let _ = n;", "c: forbid reaches(gate, effects(stdio));")
            .replace("main locus App", "group gate = { std::log::* };\n    main locus App"),
    );
    assert!(
        ds.iter().any(|m| m.contains("group `gate` holds a stdlib module")),
        "{ds:?}"
    );
}

/// `program` is built in: declaring a group under the name is refused.
#[test]
fn declaring_a_group_named_program_is_refused() {
    let ds = diags(
        &logging_program("let _ = n;", LOGS_STRUCTURED)
            .replace("main locus App", "group program = { report };\n    main locus App"),
    );
    assert!(ds.iter().any(|m| m.contains("`program` is the built-in group")), "{ds:?}");
}

// ---- a publish inside a stdlib body reaches the stdlib's subscribers ----

fn only_logs(sink: &str, claims: &str) -> String {
    format!(
        r#"
    group app = {{ App }};
    main locus App {{
        params {{
            {sink}
            log: std::log::Logger = std::log::Logger {{ name: "app" }};
        }}
        claims {{
            {claims}
        }}
        run() {{ self.log.info("started"); }}
    }}
"#
    )
}

/// A program that only logs reaches a syscall: the logger publishes on
/// `log.**`, the sink the program instantiates prints. The walk follows
/// the publish out of the logger's body into the sink's handler, as it
/// does for a program's own subscribers; it used to stop at the
/// publish, and the claim held.
#[test]
fn a_program_that_only_logs_reaches_a_syscall_through_its_sink() {
    let ds = diags(&only_logs(
        "sink: std::log::StdoutSink = std::log::StdoutSink { };",
        "c: forbid reaches(app, effects(syscall));",
    ));
    let hit = ds
        .iter()
        .find(|m| m.contains("claim `c` violated"))
        .unwrap_or_else(|| panic!("{ds:?}"));
    assert!(
        hit.contains("`std::log::Logger::emit` -(publishes \"log.**\")-> `std::log::StdoutSink::on_event`"),
        "{hit}"
    );
}

/// The gate still holds the structured-logs law: the sink is in
/// `std::log`, which the law masks.
#[test]
fn the_structured_logs_law_still_holds_through_the_sink() {
    let ds = diags(&only_logs(
        "sink: std::log::StdoutSink = std::log::StdoutSink { };",
        "logs_structured: forbid reaches(program, effects(stdio)) avoiding std::log::*;",
    ));
    assert!(ds.is_empty(), "{ds:?}");
}

/// A sink the program never builds receives nothing: with no sink, the
/// logger's events go nowhere and the claim holds.
#[test]
fn a_sink_the_program_never_builds_is_no_path() {
    let ds = diags(&only_logs("", "c: forbid reaches(app, effects(syscall));"));
    assert!(ds.is_empty(), "{ds:?}");
}

/// A publish through a local binding is a computed subject, not a
/// topic named after the binding: the walk cannot know its
/// subscribers, so it does not certify past it.
#[test]
fn a_publish_through_a_local_binding_is_a_computed_subject() {
    let ds = diags(
        r#"
        type Note { text: String; }
        locus Printer {
            bus { subscribe "note.**" as on_note of type Note; }
            fn on_note(n: Note) { println(n.text); }
        }
        locus Writer {
            bus { publish "note.**" of type Note; }
            fn write(kind: String) {
                let subj = "note." + kind;
                subj <- Note { text: kind };
            }
        }
        group writers = { Writer };
        main locus App {
            params { p: Printer = Printer { }; w: Writer = Writer { }; }
            claims { c: forbid reaches(writers, effects(syscall)); }
            run() { self.w.write("a"); }
        }
    "#,
    );
    assert!(
        ds.iter().any(|m| m.contains("claim `c` cannot be certified") && m.contains("computed subject")),
        "{ds:?}"
    );
}

/// The reverse direction: the program's own publish reaching a stdlib
/// subscriber it builds is a path, rendered as the bus step from the
/// publish. Without the sink there is no path.
#[test]
fn a_program_publish_to_a_stdlib_sink_reaches_a_syscall() {
    let program = |sink: &str| {
        format!(
            r#"
    group app = {{ App }};
    main locus App {{
        params {{ {sink} }}
        bus {{ publish "log.app" of type std::log::LogEvent; }}
        claims {{ c: forbid reaches(app, effects(syscall)); }}
        run() {{
            "log.app" <- std::log::LogEvent {{ level: 1, msg: "raw", path: "app", fields: "", ts: 0 }};
        }}
    }}
"#
        )
    };
    let ds = diags(&program("sink: std::log::StdoutSink = std::log::StdoutSink { };"));
    let hit = ds
        .iter()
        .find(|m| m.contains("claim `c` violated"))
        .unwrap_or_else(|| panic!("{ds:?}"));
    assert!(
        hit.contains("`App::run` -(publishes \"log.app\")-> `std::log::StdoutSink::on_event`"),
        "{hit}"
    );
    let ds = diags(&program(""));
    assert!(!ds.iter().any(|m| m.contains("claim `c`")), "{ds:?}");
}

/// The structured-logs law means "no terminal write that bypasses
/// `std::log`'s sinks": a program that publishes a `LogEvent` to
/// `log.**` itself is logging through a sink, and the law holds. The
/// print is the sink's, inside the module the law masks.
#[test]
fn a_program_publishing_a_log_event_holds_the_structured_logs_law() {
    let ds = diags(
        r#"
    main locus App {
        params { sink: std::log::StdoutSink = std::log::StdoutSink { }; }
        bus { publish "log.app" of type std::log::LogEvent; }
        claims {
            logs_structured: forbid reaches(program, effects(stdio)) avoiding std::log::*;
        }
        run() {
            "log.app" <- std::log::LogEvent { level: 1, msg: "raw", path: "app", fields: "", ts: 0 };
        }
    }
"#,
    );
    assert!(!ds.iter().any(|m| m.contains("logs_structured")), "{ds:?}");
}

/// A gate over the target's stdlib module masks the target, and the
/// claim would hold whatever the program did: refused as a gate that
/// overlaps a declared group is, naming what they share. A target that
/// shares only part of its members with the gate is refused alike; the
/// structured-logs law, whose target is a class, is not.
#[test]
fn a_gate_over_the_target_s_stdlib_module_is_refused() {
    let program = |groups: &str, claim: &str| {
        logging_program("let _ = n;", claim).replace("main locus App", &format!("{groups}\n    main locus App"))
    };
    let ds = diags(&program(
        "group logging = { std::log::* };",
        "c: forbid reaches(program, logging) avoiding logging;",
    ));
    let hit = ds.iter().find(|m| m.contains("`avoiding logging` overlaps `logging`")).unwrap_or_else(|| panic!("{ds:?}"));
    assert!(hit.contains("std::log::Logger"), "names what they share: {hit}");

    let ds = diags(&program(
        "group sinks = { std::log::*, report };",
        "c: forbid reaches(app, sinks) avoiding std::log::*;",
    )
    .replace("main locus App", "group app = { App };\n    main locus App"));
    assert!(ds.iter().any(|m| m.contains("`avoiding std::log::*` overlaps `sinks`")), "{ds:?}");

    assert!(diags(&logging_program("let _ = n;", LOGS_STRUCTURED)).is_empty());
}

// ===================== set difference (F.69, GH #2223) ============

/// The shape GH #2223 asked for: "program minus the command reaches no
/// stdio". `avoiding cli_commands` was refused as an overlap (masking an
/// endpoint weakens the claim silently); a difference states it.
const DIFFERENCE: &str = r#"
    fn print_token() { println("token"); }
    fn serve() { SERVE }
    group cli_commands = { print_token };
    group server_path = program except { cli_commands, main };
    main locus App {
        claims {
            server_logs_structured: forbid reaches(server_path, effects(stdio));
        }
    }
    fn main() { App { }; serve(); print_token(); }
"#;

#[test]
fn a_program_difference_states_what_an_overlapping_gate_could_not() {
    let ds = diags(&DIFFERENCE.replace("SERVE", "let n = 1;"));
    assert!(
        !ds.iter().any(|m| m.contains("overlaps") || m.contains("server_path") || m.contains("violated")),
        "`program except {{ … }}` holds without an overlap refusal: {:?}",
        ds
    );
}

/// The canary: a kept member that prints violates the law, and the
/// witness names it — the difference removed the command, not the law.
#[test]
fn a_difference_bites_when_a_kept_member_prints() {
    let ds = diags(&DIFFERENCE.replace("SERVE", "println(\"serving\");"));
    let hit = ds
        .iter()
        .find(|m| m.contains("claim `server_logs_structured` violated"))
        .unwrap_or_else(|| panic!("a kept member's print must violate: {:?}", ds));
    assert!(hit.contains("serve"), "the witness names the kept member: {hit}");
}

/// An exclusion the base lacks is a misspelling or a stale law, never a
/// no-op: the group would silently keep what the author meant to drop.
#[test]
fn an_exclusion_the_base_lacks_is_refused() {
    let src = r#"
        fn serve() { let n = 1; }
        group server_path = program except { nothing_here };
        main locus App { claims { } }
        fn main() { App { }; serve(); }
    "#;
    let ds = diags(src);
    assert!(
        ds.iter().any(|m| m.contains("names no declared locus or fn")),
        "an unknown exclusion is the unknown-member error: {:?}",
        ds
    );
    let src2 = r#"
        fn serve() { let n = 1; }
        fn other() { let n = 2; }
        group helpers = { other };
        group narrow = { serve };
        group odd = narrow except { helpers };
        main locus App { claims { } }
        fn main() { App { }; serve(); other(); }
    "#;
    let ds = diags(src2);
    assert!(
        ds.iter().any(|m| m.contains("not a member of `narrow`") && m.contains("never a no-op")),
        "an exclusion outside the base is refused: {:?}",
        ds
    );
}

/// Subtracting everything is the vacuity error, unless the group says
/// it may be empty.
#[test]
fn a_difference_leaving_nothing_is_vacuous_unless_may_be_empty() {
    let src = r#"
        fn serve() { let n = 1; }
        group everything = { serve, App, main };
        group nothing = program except { everything }SUFFIX;
        main locus App { claims { } }
        fn main() { App { }; serve(); }
    "#;
    let ds = diags(&src.replace("SUFFIX", ""));
    assert!(
        ds.iter().any(|m| m.contains("resolves to no declarations") && m.contains("leave nothing")),
        "a difference that leaves nothing is vacuous: {:?}",
        ds
    );
    let ds = diags(&src.replace("SUFFIX", " may_be_empty"));
    assert!(
        !ds.iter().any(|m| m.contains("resolves to no declarations")),
        "may_be_empty silences it: {:?}",
        ds
    );
}

/// A difference starts from `program` or a plain group, never from another
/// difference, and its base must exist.
#[test]
fn a_difference_s_base_is_program_or_a_declared_plain_group() {
    let src = r#"
        fn serve() { let n = 1; }
        fn other() { let n = 2; }
        group a = program except { other };
        group b = a except { serve };
        group c = helperz except { serve };
        group helpers = { other };
        main locus App { claims { } }
        fn main() { App { }; serve(); other(); }
    "#;
    let ds = diags(src);
    assert!(
        ds.iter().any(|m| m.contains("group `b`") && m.contains("is itself a difference")),
        "a difference of a difference is refused: {:?}",
        ds
    );
    assert!(
        ds.iter().any(|m| m.contains("group `c`") && m.contains("not a declared group") && m.contains("Did you mean `helpers`")),
        "an unknown base is refused with a hint: {:?}",
        ds
    );
}

/// `{ … } except { … }` is not a form: the base of a difference is named.
#[test]
fn a_member_list_is_not_a_difference_s_base() {
    let src = r#"
        fn serve() { let n = 1; }
        group odd = { serve, main } except { main };
        main locus App { claims { } }
        fn main() { App { }; serve(); }
    "#;
    let err = parse_source(src).err().expect("a member-list base is a parse error");
    assert!(
        format!("{err:?}").contains("declare the member list as a group"),
        "the refusal says what to write instead: {err:?}"
    );
}

// ---- review findings on F.69 (GH #2223) ----

/// A seed of this test's own on disk, `files` as `(relative path, text)`:
/// the pid keeps two runs apart, the tag two tests of one run.
fn seeds_on_disk(tag: &str, files: &[(&str, &str)]) -> std::path::PathBuf {
    let root = std::env::temp_dir().join(format!("hale-claims-difference-{}-{tag}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    for (path, text) in files {
        let p = root.join(path);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(&p, text).unwrap();
    }
    root.canonicalize().unwrap()
}

/// `hale check <dir>`'s diagnostics and the model of the seed at `dir`.
fn check_dir(dir: &std::path::Path) -> (Vec<String>, hale_model::ApplicationModel) {
    let snap = entries::load_dir(dir, hale_frontend::snapshot::Config::check(true, false));
    let ds = entries::checked(&snap).into_iter().map(|d| d.message).collect();
    (ds, entries::model_of(&snap, &[]))
}

/// An application whose difference subtracts from its own `base`, and
/// whose law forbids the difference reaching `forbidden`: `noisy` does.
const DIFFERENCE_APP: &str = r#"
fn forbidden() { println("x"); }
fn noisy() { forbidden(); }
fn quiet() { let n = 1; }
group base = { noisy, quiet };
group guarded = base except { quiet };
group sinks = { forbidden };
main locus App {
    claims { guarded_clean: forbid reaches(guarded, sinks); }
}
fn main() { App { }; noisy(); quiet(); }
"#;

/// Two files of one seed spelling the same inline difference declare one
/// group: a constitution in one file and the main locus in another each
/// forbid `program except { quiet }` reaching stdio, and both laws are
/// judged against the one row (a second file's spelling was refused as
/// "declared more than once").
#[test]
fn one_inline_spelling_across_two_files_of_a_seed_is_one_group() {
    const LAW: &str = r#"
constitution Quiet {
    hush: forbid reaches(program except { quiet }, effects(stdio));
}
"#;
    const MAIN: &str = r#"
fn quiet() { println("the one allowed to speak"); }
fn silent() { let n = 1; }
main locus App {
    claims {
        adopt Quiet;
        hush_here: forbid reaches(program except { quiet }, effects(stdio));
    }
}
fn main() { App { }; silent(); }
"#;
    let root = seeds_on_disk("two-files", &[("law.hl", LAW), ("main.hl", MAIN)]);
    let (ds, model) = check_dir(&root);
    assert!(
        !ds.iter().any(|m| m.contains("declared more than once")),
        "one spelling in two files is one declaration: {ds:?}"
    );
    assert!(!ds.iter().any(|m| m.contains("violated")), "both laws hold (quiet is the only speaker): {ds:?}");
    let rows: Vec<_> = model.entities.groups.iter().filter(|r| r.name.contains("except")).collect();
    assert_eq!(rows.len(), 1, "one row for the spelling: {:?}", rows.iter().map(|r| &r.name).collect::<Vec<_>>());
    // and a violation in either file is judged against that row
    let loud = MAIN.replace("fn silent() { let n = 1; }", "fn silent() { println(\"loud\"); }");
    let root = seeds_on_disk("two-files-loud", &[("law.hl", LAW), ("main.hl", &loud)]);
    let (ds, _) = check_dir(&root);
    let violated: Vec<_> = ds.iter().filter(|m| m.contains("violated")).collect();
    assert_eq!(violated.len(), 2, "both laws, the adopted and the local, are violated by `silent`: {ds:?}");
    // and a host importing the seed sees one group too: the import mangles
    // both synthesized declarations to one name, still told from a
    // declared group's by the spelling's mark
    const HOST: &str = r#"
import "../lib" as libseed;
fn main() { let n = 1; }
"#;
    let root = seeds_on_disk("two-files-host", &[("lib/law.hl", LAW), ("lib/main.hl", MAIN), ("host/main.hl", HOST)]);
    let (ds, model) = check_dir(&root.join("host"));
    assert!(
        !ds.iter().any(|m| m.contains("declared more than once")),
        "imported, one spelling in two files is still one declaration: {ds:?}"
    );
    assert!(!ds.iter().any(|m| m.contains("violated")), "the imported laws hold through the host: {ds:?}");
    let rows: Vec<_> = model.entities.groups.iter().filter(|r| r.name.contains("except")).collect();
    assert_eq!(rows.len(), 1, "one row for the imported spelling: {:?}", rows.iter().map(|r| &r.name).collect::<Vec<_>>());
    let root = seeds_on_disk("two-files-host-loud", &[("lib/law.hl", LAW), ("lib/main.hl", &loud), ("host/main.hl", HOST)]);
    let (ds, _) = check_dir(&root.join("host"));
    let violated: Vec<_> = ds.iter().filter(|m| m.contains("violated")).collect();
    assert_eq!(violated.len(), 2, "both imported laws are violated through the host: {ds:?}");
}

/// An importer of [`DIFFERENCE_APP`] that declares a `base` of its own,
/// over a `benign` that reaches nothing, and a `quiet` of its own.
const DIFFERENCE_IMPORTER: &str = r#"
import "../app" as app;
fn benign() { let n = 1; }
fn quiet() { let n = 2; }
group base = { benign, quiet };
fn main() { benign(); quiet(); }
"#;

/// Finding 1: an imported difference keeps its seed's base and
/// exclusions. Checked through an importer whose own `base` is innocent,
/// the application's law still sees `noisy`, and the model states the
/// difference over the application's `base`, never the importer's: that
/// base relation is what the Lean package's `groupDefs` row subtracts
/// from.
#[test]
fn an_imported_difference_keeps_its_seed_s_base_and_exclusions() {
    let root = seeds_on_disk(
        "import",
        &[("app/app.hl", DIFFERENCE_APP), ("importer/main.hl", DIFFERENCE_IMPORTER)],
    );
    let violated = |ds: &[String]| {
        ds.iter().any(|m| m.contains("guarded_clean") && m.contains("violated") && m.contains("noisy"))
    };
    let (ds, _) = check_dir(&root.join("app"));
    assert!(violated(&ds), "checked directly, the application violates: {ds:?}");
    let (ds, model) = check_dir(&root.join("importer"));
    assert!(violated(&ds), "checked through an importer, it violates the same way: {ds:?}");
    assert_eq!(model.validate(), Ok(()));
    let groups = &model.entities.groups;
    let guarded = groups
        .iter()
        .find(|g| g.name.ends_with("guarded"))
        .unwrap_or_else(|| panic!("no `guarded` row: {groups:?}"));
    let base = &groups[guarded.base.expect("a difference states its base").index()];
    assert_ne!(base.name, "base", "the importer's `base` stood in for the application's: {groups:?}");
    assert!(base.name.ends_with("base"), "{groups:?}");
    let _ = std::fs::remove_dir_all(&root);
}

/// Finding 1: an exclusion may name an imported declaration by its
/// alias, as a base's member may.
#[test]
fn an_exclusion_names_an_imported_declaration_by_its_alias() {
    let program = |excluded: &str| {
        format!(
            r#"
import "../lib" as lib;
group wide = {{ lib::noisy, lib::quiet, App }};
group narrow = wide except {{ {excluded} }};
main locus App {{
    claims {{ narrow_quiet: forbid reaches(narrow, effects(stdio)); }}
}}
fn main() {{ App {{ }}; lib::noisy(); lib::quiet(); }}
"#
        )
    };
    const LIB: &str = "fn noisy() { println(\"x\"); }\nfn quiet() { let n = 1; }\n";
    let root = seeds_on_disk("alias", &[("lib/lib.hl", LIB), ("main/main.hl", &program("lib::noisy"))]);
    let (ds, _) = check_dir(&root.join("main"));
    assert!(ds.is_empty(), "`lib::noisy` resolves as an exclusion, and the law holds without it: {ds:?}");
    let _ = std::fs::remove_dir_all(&root);
    let root = seeds_on_disk("alias-canary", &[("lib/lib.hl", LIB), ("main/main.hl", &program("lib::quiet"))]);
    let (ds, _) = check_dir(&root.join("main"));
    assert!(
        ds.iter().any(|m| m.contains("narrow_quiet") && m.contains("violated") && m.contains("noisy")),
        "the kept `lib::noisy` violates: {ds:?}"
    );
    let _ = std::fs::remove_dir_all(&root);
}

/// Finding 2: a difference's name is declared once, as any group's is.
/// Two declarations of `guarded` are the duplicate error, in either
/// order with a plain group, and the law over the name is not judged
/// against whichever declaration resolved last.
#[test]
fn a_difference_declared_twice_is_refused() {
    let program = |first: &str, second: &str| {
        format!(
            r#"
        fn noisy() {{ println("x"); }}
        fn quiet() {{ let n = 1; }}
        group guarded = {first};
        group guarded = {second};
        main locus App {{ claims {{ c: forbid reaches(guarded, effects(stdio)); }} }}
        fn main() {{ App {{ }}; noisy(); quiet(); }}
    "#
        )
    };
    for (first, second) in [
        ("program except { quiet, main }", "program except { noisy, main }"),
        ("program except { quiet, main }", "{ quiet }"),
        ("{ quiet }", "program except { quiet, main }"),
    ] {
        let ds = diags(&program(first, second));
        assert!(
            ds.iter().any(|m| m.contains("group `guarded` is declared more than once")),
            "`{first}` then `{second}`: {ds:?}"
        );
        assert!(!ds.iter().any(|m| m.contains("claim `c` violated")), "the law is not judged: {ds:?}");
    }
}

/// Finding 3: a difference of a difference is refused with its
/// diagnostic, and the program's model is built without the base
/// relation the refusal names (the check used to panic on it), the
/// group judged by nothing. A difference of itself is the same refusal.
#[test]
fn a_difference_of_a_difference_is_refused_without_a_panic() {
    let src = r#"
        fn f() { let n = 1; }
        fn h() { println("x"); }
        group a = program except { f };
        group b = a except { h };
        group c = c except { h };
        main locus App {
            claims {
                over_b: forbid reaches(b, effects(stdio));
                over_c: forbid reaches(c, effects(stdio));
            }
        }
        fn main() { App { }; f(); h(); }
    "#;
    let ds = diags(src);
    for g in ["b", "c"] {
        assert!(
            ds.iter().any(|m| m.contains(&format!("group `{g}`")) && m.contains("is itself a difference")),
            "`{g}`: {ds:?}"
        );
    }
    assert!(!ds.iter().any(|m| m.contains("violated")), "no law over a refused group is judged: {ds:?}");
    // The model holds together (its consistency check is a debug
    // assertion in the builder; asked here, it holds in a release run
    // too), and states no base for either refused difference.
    let snap = entries::load_files(&[("main.hl", src)], hale_frontend::snapshot::Config::check(true, false));
    let model = entries::model_of(&snap, &[]);
    assert_eq!(model.validate(), Ok(()));
    for g in ["b", "c"] {
        let row = model.entities.groups.iter().find(|r| r.name == g).unwrap_or_else(|| panic!("no `{g}` row"));
        assert_eq!(row.base, None, "`{g}`'s refused base is no relation of the model");
    }
    let a = model.entities.groups.iter().find(|r| r.name == "a").expect("an `a` row");
    assert!(a.base.is_some(), "`a`'s own base, `program`, stands");
}

/// Finding 4: two exclusions may share a member. Membership is judged
/// against the base as declared, and the result is the base less their
/// union: `{ a, b, c, d }` less `{ a, b }` and `{ b, c }` is `{ d }`.
#[test]
fn overlapping_exclusions_subtract_their_union() {
    let program = |d_body: &str| {
        format!(
            r#"
        fn a() {{ println("a"); }}
        fn b() {{ println("b"); }}
        fn c() {{ println("c"); }}
        fn d() {{ {d_body} }}
        group four = {{ a, b, c, d }};
        group left = {{ a, b }};
        group right = {{ b, c }};
        group rest = four except {{ left, right }};
        main locus App {{ claims {{ rest_quiet: forbid reaches(rest, effects(stdio)); }} }}
        fn main() {{ App {{ }}; a(); b(); c(); d(); }}
    "#
        )
    };
    let ds = diags(&program("let n = 1;"));
    assert!(ds.is_empty(), "`rest` is `{{ d }}`, which prints nothing: {ds:?}");
    let ds = diags(&program("println(\"d\");"));
    let hit = ds
        .iter()
        .find(|m| m.contains("claim `rest_quiet` violated"))
        .unwrap_or_else(|| panic!("the kept `d` violates: {ds:?}"));
    assert!(hit.contains("`d`"), "{hit}");
    assert!(!ds.iter().any(|m| m.contains("not a member of")), "{ds:?}");
}

/// Finding 5: a difference whose base holds a role keeps the role's
/// handlers. `mixed except { Sink }` is the reader's `Todos::list` and
/// `Todos::count`, not empty; a reader-callable publish bites through it.
#[test]
fn a_difference_of_a_role_bearing_group_keeps_its_handlers() {
    let groups = "group mixed = { role reader, Sink };\n group guarded = mixed except { Sink };";
    let claim = "reader_writes_nothing: forbid reaches(guarded, writes);";
    let ds = diags(&role_program("", "", groups, claim));
    assert!(ds.is_empty(), "the reader's handlers remain and write nothing: {ds:?}");
    let ds = diags(&role_program(
        "Changed <- Change { what: \"peeked\" };",
        "rpc Todos::stats requires: [reader];",
        groups,
        claim,
    ));
    let hit = ds
        .iter()
        .find(|m| m.contains("claim `reader_writes_nothing` violated"))
        .unwrap_or_else(|| panic!("the reader's publish must violate: {ds:?}"));
    assert!(hit.contains("Todos::stats") && hit.contains("Sink::on_change"), "{hit}");
}

// ---- second review round on F.69 (GH #2223), PR #2341 ----

/// Round 2, finding 1: an exclusion the application cannot answer stays
/// unanswered in it, whoever imports it. The importer's `group omit`
/// would otherwise remove the application's only violating member and
/// turn its unknown-member error into a passing law.
#[test]
fn an_importer_cannot_answer_an_application_s_unknown_exclusion() {
    let app = DIFFERENCE_APP.replace("base except { quiet }", "base except { omit }");
    let importer = DIFFERENCE_IMPORTER.replace("fn main()", "group omit = { app::noisy };\nfn main()");
    let root = seeds_on_disk("unknown-exclusion", &[("app/app.hl", &app), ("importer/main.hl", &importer)]);
    let unknown = |ds: &[String]| ds.iter().any(|m| m.contains("group member `omit` names no declared locus or fn"));
    let (ds, _) = check_dir(&root.join("app"));
    assert!(unknown(&ds), "checked directly, `omit` is unknown: {ds:?}");
    let (ds, model) = check_dir(&root.join("importer"));
    assert!(unknown(&ds), "checked through an importer that declares `omit`, it is still unknown: {ds:?}");
    assert_eq!(model.validate(), Ok(()));
    let _ = std::fs::remove_dir_all(&root);
}

/// The reader fixture with a publishing `Todos::stats` the reader may
/// call, and `mixed` holding the reader's handlers beside a quiet free
/// fn: `guarded` excludes `excluded` from it.
fn handler_locus_program(excluded: &str) -> String {
    role_program(
        "Changed <- Change { what: \"peeked\" };",
        "rpc Todos::stats requires: [reader];",
        &format!(
            "fn still() {{ let n = 1; }}\n group mixed = {{ role reader, still }};\n group only_todos = {{ Todos }};\n group guarded = mixed except {{ {excluded} }};"
        ),
        "reader_writes_nothing: forbid reaches(guarded, writes);",
    )
}

/// The functions the model states as members of `group`.
fn member_fns(model: &hale_model::ApplicationModel, group: &str) -> Vec<String> {
    let gid = model.entities.groups.iter().position(|g| g.name == group).unwrap_or_else(|| panic!("no `{group}` row"));
    model
        .relations
        .group_members
        .iter()
        .filter(|m| m.group.index() == gid)
        .filter_map(|m| match m.member {
            hale_model::EntityRef::Function(f) => Some(model.entities.functions[f.index()].display.clone()),
            _ => None,
        })
        .collect()
}

/// Round 2, finding 2: excluding a locus means the same thing named
/// directly and through a group of it. A base whose role holds the
/// locus's handlers, but not the locus, loses those handlers either way,
/// in the verdict and in the model's member rows (which the Lean
/// package's `groupDefs` re-checks).
#[test]
fn excluding_a_handler_s_locus_directly_or_through_a_group_agrees() {
    for excluded in ["Todos", "only_todos"] {
        let src = handler_locus_program(excluded);
        let ds = diags(&src);
        assert!(ds.is_empty(), "`except {{ {excluded} }}` removes `Todos::stats` with its locus: {ds:?}");
        let snap = entries::load_files(&[("main.hl", &src)], hale_frontend::snapshot::Config::check(true, false));
        let model = entries::model_of(&snap, &[]);
        assert_eq!(model.validate(), Ok(()));
        assert_eq!(member_fns(&model, "guarded"), vec!["still".to_string()], "`except {{ {excluded} }}`");
    }
    // The canary: excluding the free fn keeps the reader's publish.
    let ds = diags(&handler_locus_program("still"));
    assert!(
        ds.iter().any(|m| m.contains("claim `reader_writes_nothing` violated") && m.contains("Todos::stats")),
        "{ds:?}"
    );
}

/// Round 2, finding 3: an exclusion group whose own selection was refused
/// refuses the difference. The unknown member is reported, and no verdict
/// is reached over a set the refused group leaves undefined.
#[test]
fn a_refused_exclusion_group_refuses_the_difference() {
    let src = r#"
        fn forbidden() { println("x"); }
        fn noisy() { forbidden(); }
        fn quiet() { let n = 1; }
        group base = { noisy, quiet };
        group skip = { quiet, unknown };
        group guarded = base except { skip };
        group sinks = { forbidden };
        main locus App {
            claims { guarded_clean: forbid reaches(guarded, sinks); }
        }
        fn main() { App { }; noisy(); quiet(); }
    "#;
    let ds = diags(src);
    assert!(ds.iter().any(|m| m.contains("group member `unknown` names no declared locus or fn")), "{ds:?}");
    assert!(!ds.iter().any(|m| m.contains("guarded_clean")), "no verdict over the undefined difference: {ds:?}");
    // The control: with the member resolved, the law is judged and bites.
    let ds = diags(&src.replace("{ quiet, unknown }", "{ quiet }"));
    assert!(ds.iter().any(|m| m.contains("claim `guarded_clean` violated")), "{ds:?}");
}

/// Round 3: a difference that subtracts a role's handlers through a
/// group, from a base that also holds their locus, keeps the locus as a
/// member (the locus-grain claims read it) and leaves the handlers out of
/// its function set. Only the reader's `stats` publishes here, so the
/// difference reaches no write; the base, which keeps `stats`, does.
fn kept_locus_program(group: &str) -> String {
    role_program(
        "Changed <- Change { what: \"peeked\" };",
        "rpc Todos::stats requires: [reader];",
        "group mixed = { Todos, role reader };\n group readers = { role reader };\n group guarded = mixed except { readers };",
        &format!("c: forbid reaches({group}, writes);"),
    )
    .replace("Changed <- Change { what: \"added\" };", "")
}

#[test]
fn a_role_excluded_through_a_group_stays_out_beside_its_kept_locus() {
    let src = kept_locus_program("guarded");
    let ds = diags(&src);
    assert!(ds.is_empty(), "the excluded `Todos::stats` is no root of `guarded`: {ds:?}");
    let snap = entries::load_files(&[("main.hl", &src)], hale_frontend::snapshot::Config::check(true, false));
    let model = entries::model_of(&snap, &[]);
    assert_eq!(model.validate(), Ok(()));
    let gid = model.entities.groups.iter().position(|g| g.name == "guarded").expect("a `guarded` row");
    assert!(
        model.relations.group_members.iter().any(|m| m.group.index() == gid
            && matches!(m.member, hale_model::EntityRef::LocusDecl(l) if model.entities.loci[l.index()].name == "Todos")),
        "the locus stays a member"
    );
    // The canary: the base keeps `stats`, and the same law over it bites.
    let ds = diags(&kept_locus_program("mixed"));
    assert!(
        ds.iter().any(|m| m.contains("claim `c` violated") && m.contains("Todos::stats")),
        "{ds:?}"
    );
}

/// Round 4: `only edges` reads a difference's destination after its
/// exclusions. The reader's `Inbox::receive` is subtracted through
/// `readers`; `Inbox` stays a member (its `peek` is still executable),
/// but the subtracted handler is no edge into `guarded`. The same law
/// into `mixed`, which keeps it, bites.
const ONLY_EDGES_DIFFERENCE: &str = r#"
role reader;
type Change { what: String; }
type Query { n: Int; }
topic Changed { payload: Change; }
locus Producer {
    bus { publish Changed; }
    fn emit() { Changed <- Change { what: "x" }; }
}
locus Inbox {
    bus { subscribe Changed as receive; }
    params { n: Int = 0; }
    fn receive(c: Change) { self.n = self.n + 1; }
    fn peek(q: Query) -> Int { return self.n; }
}
api Reads { rpc Inbox::receive requires: [reader]; }
group producers = { Producer };
group mixed = { Inbox, role reader };
group readers = { role reader };
group guarded = mixed except { readers };
main locus App {
    params { p: Producer = Producer { }; i: Inbox = Inbox { }; }
    claims { c: only edges producers -> guarded { }; }
    run() { self.p.emit(); }
}
fn main() { App { }; }
"#;

#[test]
fn only_edges_reads_a_difference_s_destination_after_its_exclusions() {
    let ds = diags(ONLY_EDGES_DIFFERENCE);
    assert!(ds.is_empty(), "`Inbox::receive` is excluded from `guarded`: {ds:?}");
    let ds = diags(&ONLY_EDGES_DIFFERENCE.replace("producers -> guarded", "producers -> mixed"));
    assert!(
        ds.iter().any(|m| m.contains("claim `c` violated: un-granted edge `Producer::emit`")
            && m.contains("`Inbox::receive`")),
        "{ds:?}"
    );
}

// ===================== inline differences (F.69, GH #2223) =========

/// The difference written where the operand goes: the parser declares
/// the group and the operand names it, so the law reads the same as the
/// declared form — and bites the same way.
const INLINE: &str = r#"
    fn print_token() { println("token"); }
    fn serve() { SERVE }
    group cli_commands = { print_token };
    main locus App {
        claims {
            quiet: forbid reaches(program except { cli_commands, main }, effects(stdio));
        }
    }
    fn main() { App { }; serve(); print_token(); }
"#;

#[test]
fn an_inline_difference_reads_as_the_declared_one() {
    let ds = diags(&INLINE.replace("SERVE", "let n = 1;"));
    assert!(
        !ds.iter().any(|m| m.contains("violated") || m.contains("overlaps") || m.contains("except@")),
        "an inline `program except {{ … }}` holds and never leaks its name: {:?}",
        ds
    );
    let ds = diags(&INLINE.replace("SERVE", "println(\"serving\");"));
    let hit = ds
        .iter()
        .find(|m| m.contains("claim `quiet` violated"))
        .unwrap_or_else(|| panic!("a kept member's print must violate: {:?}", ds));
    assert!(hit.contains("serve"), "the witness names the kept member: {hit}");
    assert!(
        hit.contains("`program except { cli_commands, main }` reaches"),
        "the violation spells the set as written: {hit}"
    );
}

/// An inline exclusion the base lacks is refused at the operand, with the
/// set spelled as written.
#[test]
fn an_inline_exclusion_the_base_lacks_is_refused_as_written() {
    let src = r#"
        fn serve() { let n = 1; }
        fn other() { let n = 2; }
        group narrow = { serve };
        main locus App {
            claims {
                odd: require sealed(all narrow except { other });
            }
        }
        fn main() { App { }; serve(); other(); }
    "#;
    let ds = diags(src);
    assert!(
        ds.iter().any(|m| m.contains("narrow except { other }") && m.contains("never a no-op")),
        "the refusal spells the inline set as written: {:?}",
        ds
    );
    assert!(!ds.iter().any(|m| m.contains("except@")), "the synthesized name never shows: {:?}", ds);
}

/// `hale check`'s diagnostics and the model of one source file.
fn check_src(src: &str) -> (Vec<String>, hale_model::ApplicationModel) {
    let snap = entries::load_files(&[("main.hl", src)], hale_frontend::snapshot::Config::check(true, false));
    let ds = entries::checked(&snap).into_iter().map(|d| d.message).collect();
    (ds, entries::model_of(&snap, &[]))
}

/// Two operands spelling one set name one group: the model states one
/// row for it, displayed as written and based on `program`, and both
/// laws read it — one bites on the kept `serve`, the other holds. The
/// row's name is the parser's, which no source can write, so a declared
/// group cannot collide with it.
#[test]
fn two_operands_spelling_one_inline_set_name_one_group() {
    let src = r#"
        effect money;
        fn print_token() { println("token"); }
        fn serve() { println("serving"); }
        group cli_commands = { print_token };
        main locus App {
            claims {
                quiet: forbid reaches(program except { cli_commands }, effects(stdio));
                confined: forbid reaches(program except { cli_commands }, effects(money));
            }
        }
        fn main() { App { }; serve(); print_token(); }
    "#;
    let (ds, model) = check_src(src);
    assert!(
        ds.iter().any(|m| m.contains("claim `quiet` violated: `program except { cli_commands }` reaches")
            && m.contains("serve")),
        "{ds:?}"
    );
    assert!(!ds.iter().any(|m| m.contains("confined") || m.contains("except@")), "{ds:?}");
    assert_eq!(model.validate(), Ok(()));
    let groups = &model.entities.groups;
    let inline: Vec<_> = groups.iter().filter(|g| g.display == "program except { cli_commands }").collect();
    assert_eq!(inline.len(), 1, "one row for one spelling: {groups:?}");
    assert!(groups.iter().all(|g| !g.display.contains("except@")), "{groups:?}");
    let base = &groups[inline[0].base.expect("an inline difference states its base").index()];
    assert_eq!(base.name, "program", "{groups:?}");
}

/// An application whose law reads an inline difference over its own
/// `program`: `noisy` prints, so `silent` is violated.
const INLINE_APP: &str = r#"
fn noisy() { println("x"); }
fn quiet() { let n = 1; }
main locus App {
    claims { silent: forbid reaches(program except { quiet }, effects(stdio)); }
}
fn main() { App { }; noisy(); quiet(); }
"#;

/// An importer of [`INLINE_APP`] whose own law spells the same set over
/// its own `program`, which prints nothing.
const INLINE_IMPORTER: &str = r#"
import "../app" as app;
fn benign() { let n = 1; }
fn quiet() { let n = 2; }
main locus Host {
    claims { host_quiet: forbid reaches(program except { quiet }, effects(stdio)); }
}
fn main() { Host { }; benign(); quiet(); }
"#;

/// An inline difference is a group of the seed that wrote it, as a
/// declared one is: imported, its name is mangled like any declaration's,
/// so the importer's same-spelled set is another group over the
/// importer's `program`, and the application's `program` stays its own.
/// The application's law is violated through the importer as it is
/// alone; the importer's holds; the model states both rows, each over its
/// own base, each displayed as written (the imported one under its
/// alias).
#[test]
fn an_imported_inline_difference_is_its_seed_s_own() {
    let root = seeds_on_disk("inline", &[("app/app.hl", INLINE_APP), ("importer/main.hl", INLINE_IMPORTER)]);
    let (ds, _) = check_dir(&root.join("app"));
    assert!(
        ds.iter().any(|m| m.contains("claim `silent` violated") && m.contains("noisy")),
        "checked directly, the application violates: {ds:?}"
    );
    let (ds, model) = check_dir(&root.join("importer"));
    assert!(
        ds.iter().any(|m| m.contains("claim `app::silent` violated") && m.contains("noisy")),
        "checked through an importer, it violates the same way: {ds:?}"
    );
    assert!(!ds.iter().any(|m| m.contains("host_quiet")), "the importer's own set prints nothing: {ds:?}");
    assert!(!ds.iter().any(|m| m.contains("except@") || m.contains("__lib_")), "{ds:?}");
    assert_eq!(model.validate(), Ok(()));
    let groups = &model.entities.groups;
    let row = |display: &str| {
        groups
            .iter()
            .find(|g| g.display == display)
            .unwrap_or_else(|| panic!("no group displayed `{display}`: {groups:?}"))
    };
    let own = row("program except { quiet }");
    let imported = row("app::program except { quiet }");
    assert_ne!(own.name, imported.name, "{groups:?}");
    assert_eq!(groups[own.base.unwrap().index()].name, "program", "{groups:?}");
    assert_eq!(groups[imported.base.unwrap().index()].name, "program@app", "{groups:?}");
    let _ = std::fs::remove_dir_all(&root);
}

// ===================== require listens (F.69, GH #2227) =============

/// A program whose listeners are written three ways: a `std::http::Server`
/// in a param default with a literal host, a `std::io::tcp::Listener` in
/// a hook with a `const` host, and a `std::io::udp::Reader` in a free fn
/// with no `addr` (the stdlib's default, `0.0.0.0`). `HOST`, `LISTENER`
/// and `CLAIMS` are the knobs.
const LISTENS: &str = r#"
    const LOCAL: String = "127.0.0.1";
    const PUBLIC: String = "0.0.0.0";

    locus Hello {
        fn handle(req: std::http::Request) -> std::http::Response {
            return std::http::Response { status: 200, body: "hi" };
        }
    }

    locus Api {
        params {
            host: String = "127.0.0.1";
            srv: std::http::Server = std::http::Server { host: HOST, port: 8080, handler: Hello { } };
        }
    }

    locus Metrics {
        params { n: Int = 0; host: String = "0.0.0.0"; }
        birth() { let l = LISTENER; self.n = 1; }
    }

    fn probe() { let r = std::io::udp::Reader { port: 5000 }; }

    group api_surface = { Api };
    group metrics = { Metrics };
    group probes = { probe };

    main locus App {
        params { api: Api = Api { }; m: Metrics = Metrics { }; }
        claims {
            CLAIMS
        }
    }
    fn main() { App { }; probe(); }
"#;

fn listens(host: &str, listener: &str, claims: &str) -> String {
    LISTENS.replace("HOST", host).replace("LISTENER", listener).replace("CLAIMS", claims)
}

/// The canary: a listener bound to `0.0.0.0` violates, and the witness
/// names the builder, the transport and the value. The `const` is read
/// as the literal it holds, and a field the literal leaves out is the
/// standard library's default (`std::io::udp::Reader`'s `addr` is
/// `0.0.0.0`).
#[test]
fn a_listener_outside_loopback_violates_naming_the_site_and_the_value() {
    let ds = diags(&listens(
        "\"127.0.0.1\"",
        "std::io::tcp::Listener { host: PUBLIC, port: 9 }",
        "metrics_local: require listens(all metrics, loopback);
         probe_local: require listens(all probes, loopback);",
    ));
    let m = ds
        .iter()
        .find(|m| m.contains("claim `metrics_local` violated"))
        .unwrap_or_else(|| panic!("a const of `0.0.0.0` must violate: {:?}", ds));
    assert!(
        m.contains("`Metrics::birth` builds `std::io::tcp::Listener` bound to `0.0.0.0`"),
        "the witness names the hook, the transport and the value: {m}"
    );
    assert!(m.contains("not loopback"), "{m}");
    let p = ds
        .iter()
        .find(|m| m.contains("claim `probe_local` violated"))
        .unwrap_or_else(|| panic!("the udp Reader's default addr is 0.0.0.0: {:?}", ds));
    assert!(p.contains("`probe` builds `std::io::udp::Reader` bound to `0.0.0.0`"), "{p}");
}

/// Loopback written four ways holds: a literal `127.0.0.1`, a `const` of
/// one, `[::1]`, `localhost`, and a Unix socket path on an `Acceptor`.
/// `program except { … }` over the members that listen nowhere holds too:
/// the form says where listeners bind, not that one exists, which is what
/// "only the api is exposed" over the rest of the program needs.
#[test]
fn loopback_listeners_hold_and_a_member_that_listens_nowhere_satisfies_it() {
    for (host, listener) in [
        ("\"127.0.0.1\"", "std::io::tcp::Listener { host: LOCAL, port: 9 }"),
        ("LOCAL", "std::io::tcp::Listener { host: \"[::1]\", port: 9 }"),
        ("\"localhost\"", "std::io::tcp::Listener { host: \"127.0.0.2\" }"),
        ("\"127.0.0.1\"", "std::io::tcp::Acceptor { host: PUBLIC, port: 9, path: \"/tmp/m.sock\" }"),
    ] {
        let ds = diags(&listens(
            host,
            listener,
            "api_local: require listens(all api_surface, loopback);
             metrics_local: require listens(all metrics, loopback);
             rest_local: require listens(all program except { probes, App }, loopback);",
        ));
        assert!(
            !ds.iter().any(|m| m.contains("api_local") || m.contains("metrics_local") || m.contains("rest_local")),
            "{host} / {listener}: every loopback listener must hold: {:?}",
            ds
        );
    }
}

/// An address the checker cannot prove constant — a param read, a call's
/// result — leaves the claim `uncertified`, never held, naming the site
/// and why. A known violation outranks it.
#[test]
fn a_non_constant_address_is_uncertified_naming_the_site_and_why() {
    let ds = diags(&listens(
        "self.host",
        "std::io::tcp::Listener { host: std::env::var(\"HOST\"), port: 9 }",
        "api_local: require listens(all api_surface, loopback);
         metrics_local: require listens(all metrics, loopback);",
    ));
    let a = ds
        .iter()
        .find(|m| m.contains("claim `api_local` cannot be certified"))
        .unwrap_or_else(|| panic!("a param-read host is not constant: {:?}", ds));
    assert!(
        a.contains("`Api` builds `std::http::Server` with an address that is not constant here: it reads `self.host`"),
        "the refusal names the site and the read: {a}"
    );
    assert!(a.contains("string literal or a `const`"), "and says how to fix it: {a}");
    let m = ds
        .iter()
        .find(|m| m.contains("claim `metrics_local` cannot be certified"))
        .unwrap_or_else(|| panic!("a call's result is not constant: {:?}", ds));
    assert!(m.contains("it is the result of a call to `std::env::var`"), "{m}");
    assert!(!ds.iter().any(|m| m.contains("violated")), "nothing known is outside the class: {:?}", ds);

    // A local named like the `const` shadows it: the read is the local's,
    // not constant, however the const spells.
    let ds = diags(
        &LISTENS
            .replace("birth() { let l = LISTENER; self.n = 1; }", "birth() { let PUBLIC = self.host; let l = LISTENER; self.n = 1; }")
            .replace("HOST", "\"127.0.0.1\"")
            .replace("LISTENER", "std::io::tcp::Listener { host: PUBLIC, port: 9 }")
            .replace("CLAIMS", "shadowed: require listens(all metrics, loopback);"),
    );
    let m = ds.iter().find(|m| m.contains("claim `shadowed`")).unwrap_or_else(|| panic!("{:?}", ds));
    assert!(
        m.contains("cannot be certified") && m.contains("it reads `PUBLIC`, a local or a parameter, not a `const`"),
        "a shadowing local is not the const: {m}"
    );

    // A known `0.0.0.0` beside the unknown one: the violation is reported,
    // not the uncertainty.
    let ds = diags(&listens(
        "\"127.0.0.1\"",
        "std::io::tcp::Listener { host: self.host, port: 9 }",
        "mixed: require listens(all program except { App }, loopback);",
    ));
    let m = ds.iter().find(|m| m.contains("claim `mixed`")).unwrap_or_else(|| panic!("{:?}", ds));
    assert!(m.contains("violated") && m.contains("`probe` builds `std::io::udp::Reader` bound to `0.0.0.0`"), "{m}");
    assert!(!m.contains("cannot be certified"), "a violation outranks an unproven address: {m}");
}

/// The form takes `all` and an address class of the vocabulary; `some`,
/// a missing class and an unknown one are parse errors that name what is
/// expected.
#[test]
fn the_listens_form_takes_all_and_a_class_of_the_vocabulary() {
    let bad = |claim: &str| {
        let src = listens("\"127.0.0.1\"", "std::io::tcp::Listener { }", claim);
        match hale_syntax::parse_source(&src) {
            Ok(_) => panic!("`{claim}` must not parse"),
            Err(ds) => ds.iter().map(|d| d.message.clone()).collect::<Vec<_>>().join("\n"),
        }
    };
    let m = bad("x: require listens(some api_surface, loopback);");
    assert!(m.contains("expected `all` before the group in `require listens(all G, loopback)`"), "{m}");
    let m = bad("x: require listens(all api_surface, public);");
    assert!(m.contains("`loopback`") && m.contains("is the one there is"), "{m}");
    let m = bad("x: require listens(all api_surface);");
    assert!(m.contains("an address class after the group"), "the class is not optional: {m}");
    let m = bad("x: require listening(all api_surface, loopback);");
    assert!(m.contains("`listens`"), "the predicate list names it: {m}");
}

/// `hale check`'s model states one `listens` row per site, owned by the
/// function whose body holds it or by the locus for a param default, with
/// the address as read; an unknown one is a row, never a hole.
#[test]
fn the_model_states_every_listener_with_its_owner_and_address() {
    let (_, m) = check_src(&listens(
        "self.host",
        "std::io::tcp::Listener { host: LOCAL, port: 9 }",
        "api_local: require listens(all api_surface, loopback);",
    ));
    let e = &m.entities;
    let rows: Vec<(String, String, hale_model::ListenAddress)> = m
        .relations
        .listens
        .iter()
        .map(|x| {
            let owner = match x.owner {
                hale_model::EntityRef::Function(f) => e.functions[f.index()].display.clone(),
                hale_model::EntityRef::LocusDecl(l) => e.loci[l.index()].display.clone(),
                _ => unreachable!(),
            };
            (owner, x.transport.clone(), x.address.clone())
        })
        .collect();
    assert_eq!(rows.len(), 3, "{rows:?}");
    assert!(rows.contains(&("Api".to_string(), "std::http::Server".to_string(), hale_model::ListenAddress::Unknown("it reads `self.host`".to_string()))), "{rows:?}");
    assert!(rows.contains(&("Metrics::birth".to_string(), "std::io::tcp::Listener".to_string(), hale_model::ListenAddress::Host("127.0.0.1".to_string()))), "{rows:?}");
    assert!(rows.contains(&("probe".to_string(), "std::io::udp::Reader".to_string(), hale_model::ListenAddress::Host("0.0.0.0".to_string()))), "{rows:?}");
    assert!(!m.holes.iter().any(|h| format!("{h:?}").contains("listen")), "an unknown address is a row, not a hole");
}

/// The listeners `api::serve` adds to the main locus are the main locus's
/// sites, at the serve site's address: an `http::Rpc { bind: "host:port" }`
/// by the host half of its bind, a `unix::Rpc { path }` as a Unix socket
/// (loopback by nature), a `ws::Hub { bind }` by its bind. A bind read off
/// a param is not constant.
#[test]
fn serve_sites_are_the_main_locus_s_listeners() {
    const API: &str = r#"
        type Ping { n: Int; }
        type Pong { n: Int; }
        locus Shop {
            fn on_ping(req: Ping, ctx: std::api::Context) -> Pong { return Pong { n: req.n }; }
        }
        api Counter { rpc Shop::on_ping; }
        locus Tokens {
            fn principal(token: String) -> std::api::Principal {
                return std::api::Principal { mode: "bearer", name: "front-desk" };
            }
            fn refused() -> String { return "no such token"; }
        }
        main locus App {
            params {
                shop: Shop = Shop { };
                tokens: Tokens = Tokens { };
                staff: std::api::StaticRoles = std::api::StaticRoles { known: "clerk" };
                addr: String = "0.0.0.0:8794";
                sock: api::Exposure = api::serve(Counter, unix::Rpc { path: "/tmp/shop.sock", roles: self.staff }, as: "counter", receivers: { Shop: self.shop }, bound: 64, on_full: refuse);
                web: api::Exposure = api::serve(Counter, http::Rpc { bind: BIND, codec: json, principals: self.tokens, roles: self.staff }, as: "web", receivers: { Shop: self.shop }, bound: 64, on_full: refuse);
            }
            claims {
                exposed_local: require listens(all program, loopback);
            }
            run() { self.sock.wait(); self.sock.stop(); self.web.stop(); }
        }
        fn main() { App { }; }
    "#;
    let ds = diags(&API.replace("BIND", "\"127.0.0.1:8794\""));
    assert!(!ds.iter().any(|m| m.contains("exposed_local")), "loopback binds hold: {:?}", ds);
    let ds = diags(&API.replace("BIND", "\"[::]:8794\""));
    let m = ds.iter().find(|m| m.contains("claim `exposed_local` violated")).unwrap_or_else(|| panic!("{:?}", ds));
    assert!(m.contains("`App` builds `api::serve` bound to `[::]`"), "the host half of the bind: {m}");
    let ds = diags(&API.replace("BIND", "self.addr"));
    let m = ds.iter().find(|m| m.contains("claim `exposed_local` cannot be certified")).unwrap_or_else(|| panic!("{:?}", ds));
    assert!(m.contains("`App` builds `api::serve` with an address that is not constant here: it reads `self.addr`"), "{m}");
}

// ===================== forbid builds (F.69, GH #2224) ==================

/// A program whose fetch path constructs a `Reader`: in `Fetcher::get`'s
/// own body (`BODY`), in `Http::make`, a callee outside the group
/// (`MAKE_FIELDS`), in `Side`'s param default and hook (built by `get` when
/// `BODY` says so), and through a record type's own default (`Wrapper`).
/// `Vault::open` is the one body that names a credential's `vault`.
/// `BODY`, `Http::make`'s fields and the claims block are the knobs.
const BUILDS: &str = r#"
    type Credential { token: String = ""; vault: String = ""; }
    type Reader { url: String; bearer: Credential = Credential { }; timeout: Int = 30; }
    type Wrapper { n: Int = 0; r: Reader = Reader { url: "wrapped", bearer: Credential { token: "t" } }; }

    locus Http {
        params { n: Int = 0; }
        fn make(url: String) -> Reader { return Reader { url: url, timeout: 5 }; }
    }

    locus Side {
        params { n: Int = 0; r: Reader = Reader { url: "side", bearer: Credential { token: "s" } }; }
        birth() { self.n = 1; }
    }

    locus Fetcher {
        params { n: Int = 0; cred: Credential = Credential { token: "k" }; http: Http = Http { }; }
        fn get(url: String) -> Reader { BODY }
    }

    locus Vault {
        params { n: Int = 0; }
        fn open() -> Credential { return Credential { vault: "main" }; }
    }

    locus Plain {
        params { n: Int = 0; }
        fn ping() { self.n = self.n + 1; }
    }

    group hosted_fetch = { Fetcher };
    group vault_reader = { Vault };

    main locus App {
        params { f: Fetcher = Fetcher { }; v: Vault = Vault { }; p: Plain = Plain { }; }
        claims {
            template_holds: forbid builds(vault_reader, Credential { token });
        }
    }
    fn main() { App { }; }
"#;

/// The template parses as written (the corpus scrapes it): `Http::make`'s
/// fields are `timeout: 5`, and the claims block one law that holds, until a
/// test writes its own in their place.
fn builds(body: &str, make_fields: &str, claims: &str) -> String {
    BUILDS
        .replace("url: url, timeout: 5 }", &format!("url: url, {make_fields} }}"))
        .replace("BODY", body)
        .replace("template_holds: forbid builds(vault_reader, Credential { token });", claims)
}

/// The canary: a literal of the type in a body of the group that sets the
/// named field violates, and the witness names the builder, the type and
/// the field. A literal that sets another field, or a literal of another
/// type setting a field of the same name, is no witness.
#[test]
fn a_literal_setting_the_forbidden_field_violates_naming_the_site() {
    let ds = diags(&builds(
        "return Reader { url: url, bearer: self.cred };",
        "timeout: 5",
        "no_cred: forbid builds(hosted_fetch, Reader { bearer });
         no_timeout: forbid builds(hosted_fetch, Reader { timeout });
         no_token: forbid builds(vault_reader, Credential { token });",
    ));
    let m = ds
        .iter()
        .find(|m| m.contains("claim `no_cred` violated"))
        .unwrap_or_else(|| panic!("a literal setting `bearer` must violate: {:?}", ds));
    assert!(m.contains("`Fetcher::get` builds `Reader` setting `bearer`"), "the witness names the builder, the type and the field: {m}");
    assert!(m.contains("no literal of `Reader` in a body of `hosted_fetch` may set `bearer`"), "{m}");
    assert!(!ds.iter().any(|m| m.contains("no_timeout")), "`timeout` is set by `Http::make`, outside the group's reach here: {:?}", ds);
    assert!(!ds.iter().any(|m| m.contains("no_token")), "`Vault::open` sets `vault`, not `token`: {:?}", ds);
}

/// The walk is transitive, as `reaches` is: a literal in a callee outside
/// the group is the group's when a member calls it, and the witness says
/// how it was reached. A literal of a program locus is a step too: into the
/// locus's `params` defaults (its own rows) and the hooks building it runs.
/// A record type's default is evaluated by the literal that leaves it, so
/// `Wrapper { }` sets `bearer` here and `Wrapper { r: … }` does not.
#[test]
fn the_walk_follows_calls_locus_builds_and_record_defaults() {
    // Through a call.
    let ds = diags(&builds(
        "return self.http.make(url);",
        "bearer: Credential { token: \"m\" }",
        "no_cred: forbid builds(hosted_fetch, Reader { bearer });",
    ));
    let m = ds.iter().find(|m| m.contains("claim `no_cred` violated")).unwrap_or_else(|| panic!("{:?}", ds));
    assert!(m.contains("`Http::make` builds `Reader` setting `bearer` (reached from `hosted_fetch`: Fetcher::get → Http::make)"), "the path is the witness: {m}");
    // Through a locus build: `Side`'s default is `Side`'s own row, reached
    // because `get` builds `Side { }`.
    let ds = diags(&builds(
        "let s = Side { }; return Reader { url: url };",
        "timeout: 5",
        "no_cred: forbid builds(hosted_fetch, Reader { bearer });",
    ));
    let m = ds.iter().find(|m| m.contains("claim `no_cred` violated")).unwrap_or_else(|| panic!("{:?}", ds));
    assert!(m.contains("`Side` builds `Reader` setting `bearer` (reached from `hosted_fetch`: Fetcher::get builds `Side { }`)"), "{m}");
    // Through a record type's default the literal leaves.
    let ds = diags(&builds(
        "let w = Wrapper { }; return Reader { url: url };",
        "timeout: 5",
        "no_cred: forbid builds(hosted_fetch, Reader { bearer });",
    ));
    let m = ds.iter().find(|m| m.contains("claim `no_cred` violated")).unwrap_or_else(|| panic!("a default the literal leaves is evaluated here: {:?}", ds));
    assert!(m.contains("`Fetcher::get` builds `Reader` setting `bearer`"), "the builder owns the default's literal: {m}");
    let ds = diags(&builds(
        "let w = Wrapper { r: Reader { url: url } }; return Reader { url: url };",
        "timeout: 5",
        "no_cred: forbid builds(hosted_fetch, Reader { bearer });",
    ));
    assert!(!ds.iter().any(|m| m.contains("no_cred")), "a default the literal sets is never evaluated: {:?}", ds);
}

/// Holds: a body that sets other fields, a group whose reach never builds
/// the type, and the issue's second law — only the vault reader names
/// `vault` — over `program except { vault_reader }`; the same law over
/// `program` is violated at `Vault::open`. A type nothing in the program
/// builds holds too.
#[test]
fn a_group_whose_reach_sets_no_named_field_holds() {
    let ds = diags(&builds(
        "return Reader { url: url, timeout: 1 };",
        "timeout: 5",
        "no_cred: forbid builds(hosted_fetch, Reader { bearer });
         only_vault_reader_names_vault: forbid builds(program except { vault_reader, App }, Credential { vault });
         nobody_names_vault: forbid builds(program, Credential { vault });
         never_built: forbid builds(program, std::http::BodyReader { bearer });",
    ));
    assert!(!ds.iter().any(|m| m.contains("no_cred")), "{:?}", ds);
    assert!(!ds.iter().any(|m| m.contains("only_vault_reader_names_vault")), "the vault reader is excluded: {:?}", ds);
    let m = ds.iter().find(|m| m.contains("claim `nobody_names_vault` violated")).unwrap_or_else(|| panic!("{:?}", ds));
    assert!(m.contains("`Vault::open` builds `Credential` setting `vault`"), "{m}");
    assert!(!ds.iter().any(|m| m.contains("never_built")), "a standard-library type nothing builds holds: {:?}", ds);
}

/// Fail-closed: a callee the walk cannot resolve (a call through a function
/// value), an assignment through a receiver it cannot type, and a
/// standard-library locus literal setting the named field (an interior
/// whose defaults it cannot see — `SseReader` hands its `bearer` to the
/// `BodyReader` it builds) each leave the claim `uncertified`, naming the
/// site and why. An assignment through a receiver it can type is a set,
/// and a known violation outranks an unknown.
#[test]
fn an_unresolvable_site_in_the_reach_is_uncertified_naming_it() {
    // An indirect call: a member calls through a function value no caller
    // of it fixes, so the walk cannot know what runs there.
    let ds = diags(&builds(
        "return Reader { url: url };",
        "timeout: 5",
        "no_cred: forbid builds(hosted_fetch, Reader { bearer });",
    ).replace("fn get(url: String) -> Reader { ", "fn via(url: String, f: fn(String) -> Reader) -> Reader { return f(url); }\n        fn get(url: String) -> Reader { "));
    let m = ds.iter().find(|m| m.contains("claim `no_cred` cannot be certified")).unwrap_or_else(|| panic!("an indirect call fails closed: {:?}", ds));
    assert!(m.contains("`Fetcher::via` calls through a function value"), "{m}");
    assert!(m.contains("An unresolvable site fails closed"), "{m}");

    // An assignment through an untypable receiver, and one the walk types.
    let ds = diags(&builds(
        "let mut r = self.http.make(url); r.bearer = self.cred; return r;",
        "timeout: 5",
        "no_cred: forbid builds(hosted_fetch, Reader { bearer });",
    ));
    let m = ds.iter().find(|m| m.contains("claim `no_cred` cannot be certified")).unwrap_or_else(|| panic!("an untypable receiver fails closed: {:?}", ds));
    assert!(
        m.contains("`Fetcher::get` assigns `bearer` on a type the walk cannot resolve: the receiver of `r.bearer`: `r` is a local bound to a value whose type the walk cannot see"),
        "the site and why: {m}"
    );
    let ds = diags(&builds(
        "let mut r: Reader = self.http.make(url); r.bearer = self.cred; return r;",
        "timeout: 5",
        "no_cred: forbid builds(hosted_fetch, Reader { bearer });",
    ));
    let m = ds.iter().find(|m| m.contains("claim `no_cred` violated")).unwrap_or_else(|| panic!("an annotated local is typed: {:?}", ds));
    assert!(m.contains("`Fetcher::get` assigns `bearer` of a `Reader`"), "{m}");
    let ds = diags(&builds(
        "self.cred.token = url; return Reader { url: url };",
        "timeout: 5",
        "no_token: forbid builds(hosted_fetch, Credential { token });",
    ));
    let m = ds.iter().find(|m| m.contains("claim `no_token` violated")).unwrap_or_else(|| panic!("a `self` field chain is typed through the locus's params: {:?}", ds));
    assert!(m.contains("`Fetcher::get` assigns `token` of a `Credential`"), "{m}");

    // A standard-library locus literal setting the named field: the
    // interior's defaults are unseen.
    let ds = diags(&builds(
        "let up = std::http::SseReader { req: std::http::ClientRequest { url: std::http::Url { }, body: b\"\" }, bearer: std::secret::Credential { } }; return Reader { url: url };",
        "timeout: 5",
        "no_bearer: forbid builds(hosted_fetch, std::http::BodyReader { bearer });
         no_cred: forbid builds(hosted_fetch, Reader { bearer });",
    ));
    let m = ds.iter().find(|m| m.contains("claim `no_bearer` cannot be certified")).unwrap_or_else(|| panic!("an interior setting the field fails closed: {:?}", ds));
    assert!(
        m.contains("`Fetcher::get` builds `std::http::SseReader` setting `bearer`, a standard-library locus whose defaults and hooks the walk does not enter"),
        "{m}"
    );
    assert!(!ds.iter().any(|m| m.contains("no_cred")), "a `Reader`'s law is untouched by a stdlib literal of another type: {:?}", ds);

    // A known violation outranks an unknown.
    let ds = diags(&builds(
        "let mut r = self.http.make(url); r.bearer = self.cred; return Reader { url: url, bearer: self.cred };",
        "timeout: 5",
        "no_cred: forbid builds(hosted_fetch, Reader { bearer });",
    ));
    let m = ds.iter().find(|m| m.contains("claim `no_cred`")).unwrap_or_else(|| panic!("{:?}", ds));
    assert!(m.contains("violated") && !m.contains("cannot be certified"), "{m}");
}

/// The form's shape: `builds` after `forbid`, a group, a type path and a
/// non-empty field list; each refusal names what is expected. A type never
/// declared, or a field a locus has not, is `invalid`.
#[test]
fn the_builds_form_names_what_it_expects() {
    let bad = |claim: &str| {
        let src = builds("return Reader { url: url };", "timeout: 5", claim);
        match hale_syntax::parse_source(&src) {
            Ok(_) => panic!("`{claim}` must not parse"),
            Err(ds) => ds.iter().map(|d| d.message.clone()).collect::<Vec<_>>().join("\n"),
        }
    };
    let m = bad("x: forbid build(hosted_fetch, Reader { bearer });");
    assert!(m.contains("expected `reaches`, `builds`, `flows` or `concurrent` after `forbid`"), "{m}");
    let m = bad("x: forbid builds(hosted_fetch, Reader);");
    assert!(m.contains("expected `{` and the fields a literal of `Reader` must not set"), "{m}");
    let m = bad("x: forbid builds(hosted_fetch, Reader { });");
    assert!(m.contains("`{ }` names no field"), "{m}");
    let m = bad("x: forbid builds(hosted_fetch, { bearer });");
    assert!(m.contains("expected a type path after the group"), "{m}");
    let ds = diags(&builds(
        "return Reader { url: url };",
        "timeout: 5",
        "unknown_type: forbid builds(hosted_fetch, Nope { bearer });
         unknown_field: forbid builds(hosted_fetch, Fetcher { zzz });
         unknown_group: forbid builds(nobody, Reader { bearer });",
    ));
    let m = ds.iter().find(|m| m.contains("claim `unknown_type`")).unwrap_or_else(|| panic!("{:?}", ds));
    assert!(m.contains("names type `Nope`, which is never declared"), "{m}");
    let m = ds.iter().find(|m| m.contains("claim `unknown_field`")).unwrap_or_else(|| panic!("{:?}", ds));
    assert!(m.contains("`Fetcher` has no field `zzz`") && m.contains("`cred`"), "{m}");
    let m = ds.iter().find(|m| m.contains("claim `unknown_group`")).unwrap_or_else(|| panic!("{:?}", ds));
    assert!(m.contains("names group `nobody`, which is never declared"), "{m}");
}

/// `hale check`'s model states one `builds` row per construction site —
/// owned by the function whose body holds it or by the locus for a param
/// default — with the type as resolved (a standard-library locus marked
/// opaque), how the fields are set and which; a row is never a hole.
#[test]
fn the_model_states_every_construction_with_its_owner_type_and_fields() {
    let (_, m) = check_src(&builds(
        "let mut r: Reader = self.http.make(url); r.bearer = self.cred; let up = std::http::SseReader { req: std::http::ClientRequest { url: std::http::Url { }, body: b\"\" }, bearer: std::secret::Credential { } }; return r;",
        "timeout: 5",
        "no_cred: forbid builds(hosted_fetch, Reader { bearer });",
    ));
    let e = &m.entities;
    let rows: Vec<(String, String, bool, &str, Vec<String>)> = m
        .relations
        .builds
        .iter()
        .map(|x| {
            let owner = match x.owner {
                hale_model::EntityRef::Function(f) => e.functions[f.index()].display.clone(),
                hale_model::EntityRef::LocusDecl(l) => e.loci[l.index()].display.clone(),
                _ => unreachable!(),
            };
            let (ty, opaque) = match &x.ty {
                hale_model::BuiltType::Known { display, opaque, .. } => (display.clone(), *opaque),
                hale_model::BuiltType::Unknown(w) => (format!("?{w}"), false),
            };
            let how = match x.how {
                hale_model::BuildKind::Literal => "literal",
                hale_model::BuildKind::Assign => "assign",
                hale_model::BuildKind::Call => "call",
            };
            (owner, ty, opaque, how, x.fields.clone())
        })
        .collect();
    let has = |o: &str, t: &str, op: bool, how: &str, fs: &[&str]| {
        assert!(
            rows.iter().any(|(ro, rt, rop, rh, rf)| ro == o && rt == t && *rop == op && *rh == how && rf.iter().map(String::as_str).eq(fs.iter().copied())),
            "no row ({o}, {t}, {op}, {how}, {fs:?}) in {rows:?}"
        );
    };
    has("Fetcher::get", "Reader", false, "assign", &["bearer"]);
    has("Fetcher::get", "std::http::SseReader", true, "literal", &["bearer", "req"]);
    has("Fetcher::get", "std::http::ClientRequest", false, "literal", &["body", "url"]);
    has("Fetcher::get", "std::secret::Credential", true, "literal", &[]);
    has("Plain::ping", "Plain", false, "assign", &["n"]);
    has("Fetcher", "Credential", false, "literal", &["token"]);
    has("Http::make", "Reader", false, "literal", &["timeout", "url"]);
    has("Side", "Reader", false, "literal", &["bearer", "url"]);
    has("Side", "Credential", false, "literal", &["token"]);
    has("Vault::open", "Credential", false, "literal", &["vault"]);
    has("App", "Fetcher", false, "literal", &[]);
    assert!(!rows.iter().any(|(_, t, ..)| t.starts_with('?')), "every literal here resolves: {rows:?}");
    assert!(!m.holes.iter().any(|h| format!("{h:?}").contains("build")), "a construction is a row, not a hole");
}

/// One seed in two files: the group and the law in one, the literal in the
/// other. A spelling is one declaration across a seed's files, so the walk
/// finds the literal and the law is judged over both.
#[test]
fn a_literal_in_another_file_of_the_seed_is_the_group_s() {
    let a = r#"
        type Credential { token: String = ""; }
        type Reader { url: String; bearer: Credential = Credential { }; }
        locus Fetcher {
            params { n: Int = 0; }
            fn get(url: String) -> Reader { return make(url); }
        }
        group hosted_fetch = { Fetcher };
        main locus App {
            params { f: Fetcher = Fetcher { }; }
            claims { no_cred: forbid builds(hosted_fetch, Reader { bearer }); }
        }
        fn main() { App { }; }
    "#;
    let b = r#"
        fn make(url: String) -> Reader { return Reader { url: url, bearer: Credential { token: "b" } }; }
    "#;
    let snap = entries::load_files(&[("a.hl", a), ("b.hl", b)], hale_frontend::snapshot::Config::check(true, false));
    let ds: Vec<String> = entries::checked(&snap).into_iter().map(|d| d.message).collect();
    let m = ds.iter().find(|m| m.contains("claim `no_cred` violated")).unwrap_or_else(|| panic!("{:?}", ds));
    assert!(m.contains("`make` builds `Reader` setting `bearer` (reached from `hosted_fetch`: Fetcher::get → make)"), "{m}");
}


/// Review of #2350. What building a locus evaluates is the walk's, all the
/// way down and no further: a locus a default builds is built too (its
/// defaults and its hooks run); a literal that supplies a param never
/// evaluates that param's default; a field assignment builds nothing; and
/// a locus with no params has no field a law can name.
const NESTED_BUILDS: &str = r#"
    type Swatch { shade: Int = 0; }

    locus Brush {
        params { n: Int = 0; s: Swatch = Swatch { shade: 7 }; }
        birth() { let w = Swatch { shade: 9 }; self.n = w.shade; }
    }

    locus Kit {
        params { n: Int = 0; brush: Brush = Brush { }; }
    }

    locus Box {
        params { n: Int = 0; sample: Swatch = Swatch { shade: 4 }; }
    }

    locus Counter {
        params { ticks: Int = 0; }
        birth() { let w = Swatch { shade: 1 }; self.ticks = w.shade; }
        fn tick() { self.ticks = self.ticks + 1; }
    }

    locus Empty {
        params { }
    }

    locus Assembler {
        params { n: Int = 0; }
        fn assemble() { let k = Kit { }; self.n = 1; }
    }

    locus Packer {
        params { n: Int = 0; }
        fn pack() { let b = Box { sample: Swatch { } }; self.n = 1; }
    }

    locus DefaultPacker {
        params { n: Int = 0; }
        fn pack() { let b = Box { }; self.n = 2; }
    }

    locus Poker {
        params { n: Int = 0; }
        fn poke(c: Counter) { c.tick(); self.n = 1; }
    }

    group assembler = { Assembler };
    group packer = { Packer };
    group packer_default = { DefaultPacker };
    group poker = { Poker };

    main locus App {
        params {
            a: Assembler = Assembler { };
            p: Packer = Packer { };
            d: DefaultPacker = DefaultPacker { };
            k: Poker = Poker { };
            e: Empty = Empty { };
        }
        claims {
            template_holds: forbid builds(poker, Swatch { shade });
        }
    }
    fn main() { App { }; }
"#;

#[test]
fn a_build_evaluates_what_it_runs_and_nothing_it_skips() {
    let ds = diags(&NESTED_BUILDS.replace(
        "template_holds: forbid builds(poker, Swatch { shade });",
        "nested: forbid builds(assembler, Swatch { shade });
         overridden: forbid builds(packer, Swatch { shade });
         defaulted: forbid builds(packer_default, Swatch { shade });
         poked: forbid builds(poker, Swatch { shade });
         no_field: forbid builds(poker, Empty { label });",
    ));
    // A locus a default builds is built: its default's literal and its
    // hook's are both in the reach.
    let m = ds.iter().find(|m| m.contains("claim `nested` violated")).unwrap_or_else(|| panic!("a locus a default builds is built: {:?}", ds));
    assert!(m.contains("`Brush` builds `Swatch` setting `shade` (reached from `assembler`: Assembler::assemble builds `Kit { }` builds `Brush { }`)"), "{m}");
    // With the default clean, the nested locus's hook is the witness.
    let ds2 = diags(&NESTED_BUILDS.replace("s: Swatch = Swatch { shade: 7 }", "s: Swatch = Swatch { }").replace(
        "template_holds: forbid builds(poker, Swatch { shade });",
        "nested: forbid builds(assembler, Swatch { shade });",
    ));
    let m = ds2.iter().find(|m| m.contains("claim `nested` violated")).unwrap_or_else(|| panic!("the nested locus's hook runs: {:?}", ds2));
    assert!(m.contains("`Brush::birth` builds `Swatch` setting `shade` (reached from `assembler`: Assembler::assemble builds `Brush { }` → Brush::birth)"), "{m}");
    // A supplied param's default never runs; an omitted one does.
    assert!(!ds.iter().any(|m| m.contains("overridden")), "`Box {{ sample: … }}` never evaluates `sample`'s default: {:?}", ds);
    let m = ds.iter().find(|m| m.contains("claim `defaulted` violated")).unwrap_or_else(|| panic!("`Box {{ }}` evaluates the default: {:?}", ds));
    assert!(m.contains("`Box` builds `Swatch` setting `shade`"), "{m}");
    // A method writing its own field builds nothing: `Counter::birth` is
    // not run by `c.tick()`.
    assert!(!ds.iter().any(|m| m.contains("poked")), "a field write is no construction: {:?}", ds);
    // A paramless locus has no field to name.
    let m = ds.iter().find(|m| m.contains("claim `no_field`")).unwrap_or_else(|| panic!("{:?}", ds));
    assert!(m.contains("`Empty` has no field `label` — it has no params"), "{m}");
}

/// Review of #2350, round 2. Two params whose defaults leave one record
/// default each keep its rows; a group locus's defaults are followed into
/// the loci they build; a helper a default calls is walked; an argument
/// default runs only at a call that leaves the argument out, by the caller.
const EVALUATED_DEFAULTS: &str = r#"
    type Swatch { shade: Int = 0; }
    type Wrap { n: Int = 0; s: Swatch = Swatch { shade: 3 }; }

    locus Two {
        params { a: Wrap = Wrap { }; b: Wrap = Wrap { }; }
    }

    locus Brush {
        params { n: Int = 0; s: Swatch = Swatch { shade: 7 }; }
    }

    locus Kit {
        params { n: Int = 0; brush: Brush = Brush { }; }
    }

    locus Holder {
        params { n: Int = 0; s: Swatch = make_swatch(); }
    }

    fn make_swatch() -> Swatch { return Swatch { shade: 2 }; }

    fn paint(n: Int, s: Swatch = Swatch { shade: 5 }) -> Int { return n + s.shade; }

    locus TwoBuilder {
        params { n: Int = 0; }
        fn go() { let t = Two { a: Wrap { s: Swatch { } } }; self.n = 1; }
    }

    locus Maker {
        params { n: Int = 0; }
        fn go() { let h = Holder { }; self.n = 1; }
    }

    locus SuppliedMaker {
        params { n: Int = 0; }
        fn go() { let h = Holder { s: Swatch { } }; self.n = 1; }
    }

    locus Painter {
        params { n: Int = 0; }
        fn go() { self.n = paint(1); }
    }

    locus SuppliedPainter {
        params { n: Int = 0; }
        fn go() { self.n = paint(1, Swatch { }); }
    }

    group two_builder = { TwoBuilder };
    group kit = { Kit };
    group maker = { Maker };
    group supplied_maker = { SuppliedMaker };
    group painter = { Painter };
    group supplied_painter = { SuppliedPainter };

    main locus App {
        params {
            t: TwoBuilder = TwoBuilder { };
            m: Maker = Maker { };
            s: SuppliedMaker = SuppliedMaker { };
            p: Painter = Painter { };
            q: SuppliedPainter = SuppliedPainter { };
        }
        claims {
            template_holds: forbid builds(supplied_painter, Swatch { shade });
        }
    }
    fn main() { App { }; }
"#;

#[test]
fn every_default_a_build_or_a_call_evaluates_is_walked_and_no_other() {
    let ds = diags(&EVALUATED_DEFAULTS.replace(
        "template_holds: forbid builds(supplied_painter, Swatch { shade });",
        "two: forbid builds(two_builder, Swatch { shade });
         nested: forbid builds(kit, Swatch { shade });
         helper: forbid builds(maker, Swatch { shade });
         helper_supplied: forbid builds(supplied_maker, Swatch { shade });
         arg_default: forbid builds(painter, Swatch { shade });
         arg_supplied: forbid builds(supplied_painter, Swatch { shade });",
    ));
    // `b`'s default still leaves `Wrap`'s default to run.
    let m = ds.iter().find(|m| m.contains("claim `two` violated")).unwrap_or_else(|| panic!("the other param's default still runs: {:?}", ds));
    assert!(m.contains("`Two` builds `Swatch` setting `shade`"), "{m}");
    // A group locus's default builds a locus whose default sets the field.
    let m = ds.iter().find(|m| m.contains("claim `nested` violated")).unwrap_or_else(|| panic!("a group locus's builds are followed: {:?}", ds));
    assert!(m.contains("`Brush` builds `Swatch` setting `shade` (reached from `kit`: Kit builds `Brush { }`)"), "{m}");
    // A helper a default calls.
    let m = ds.iter().find(|m| m.contains("claim `helper` violated")).unwrap_or_else(|| panic!("a helper a default calls is walked: {:?}", ds));
    assert!(m.contains("`make_swatch` builds `Swatch` setting `shade` (reached from `maker`: Maker::go builds `Holder { }` → make_swatch)"), "{m}");
    assert!(!ds.iter().any(|m| m.contains("helper_supplied")), "a supplied param's default calls nothing: {:?}", ds);
    // An argument default runs at the call that leaves it out, by the caller.
    let m = ds.iter().find(|m| m.contains("claim `arg_default` violated")).unwrap_or_else(|| panic!("an omitted argument's default runs: {:?}", ds));
    assert!(m.contains("`Painter::go` builds `Swatch` setting `shade`"), "{m}");
    assert!(!ds.iter().any(|m| m.contains("arg_supplied")), "a supplied argument's default never runs: {:?}", ds);
}

/// Review of #2350, round 3. An argument default is expanded at the call by
/// the checker's own resolution of the callee, however the receiver is
/// written (an inferred local is the annotated one); a const an evaluated
/// default reads is evaluated there, its initializer's calls walked.
const TYPED_DEFAULTS: &str = r#"
    type Swatch { shade: Int = 0; }

    fn make_swatch() -> Swatch { return Swatch { shade: 2 }; }

    const HOUSE: Swatch = make_swatch();

    fn tint(n: Int, s: Swatch = HOUSE) -> Int { return n + s.shade; }

    locus Brushes {
        params { n: Int = 0; }
        fn paint(k: Int, s: Swatch = Swatch { shade: 6 }) -> Int { return k + s.shade; }
    }

    locus Inferred {
        params { n: Int = 0; brushes: Brushes = Brushes { }; }
        fn go() { let b = self.brushes; self.n = b.paint(1); }
    }

    locus Annotated {
        params { n: Int = 0; brushes: Brushes = Brushes { }; }
        fn go() { let b: Brushes = self.brushes; self.n = b.paint(1); }
    }

    locus Tinter {
        params { n: Int = 0; }
        fn go() { self.n = tint(1); }
    }

    group inferred = { Inferred };
    group annotated = { Annotated };
    group tinter = { Tinter };

    main locus App {
        params { i: Inferred = Inferred { }; a: Annotated = Annotated { }; t: Tinter = Tinter { }; }
        claims {
            template_holds: forbid builds(tinter, Swatch { n });
        }
    }
    fn main() { App { }; }
"#;

#[test]
fn an_argument_default_is_the_checker_s_callee_s_and_a_const_read_is_evaluated() {
    let ds = diags(&TYPED_DEFAULTS.replace(
        "template_holds: forbid builds(tinter, Swatch { n });",
        "inferred_paint: forbid builds(inferred, Swatch { shade });
         annotated_paint: forbid builds(annotated, Swatch { shade });
         tinted: forbid builds(tinter, Swatch { shade });",
    ));
    for (claim, who) in [("inferred_paint", "Inferred::go"), ("annotated_paint", "Annotated::go")] {
        let m = ds.iter().find(|m| m.contains(&format!("claim `{claim}` violated"))).unwrap_or_else(|| panic!("`{claim}`: the omitted argument's default runs: {:?}", ds));
        assert!(m.contains(&format!("`{who}` builds `Swatch` setting `shade`")), "{m}");
    }
    let m = ds.iter().find(|m| m.contains("claim `tinted` violated")).unwrap_or_else(|| panic!("a const a default reads is evaluated: {:?}", ds));
    assert!(m.contains("`make_swatch` builds `Swatch` setting `shade` (reached from `tinter`: Tinter::go → make_swatch)"), "{m}");
}

/// Review of #2350, round 4. A name is a const read when the checker says
/// so on that evaluation path: an `or` handler's `err` is the error, never
/// a const of the same spelling. And a method a record field's default
/// calls on an inferred receiver is the checker's callee there, its
/// argument defaults expanded, as an annotated receiver's are.
const CHECKER_READS: &str = r#"
    type Swatch { shade: Int = 0; }
    type E { k: Int = 0; }

    const err: Swatch = Swatch { shade: 1 };

    fn risky(n: Int) -> Int fallible(E) { if n > 0 { fail E { k: n }; } return n; }

    locus Handler {
        params { n: Int = 0; }
        fn go() { let x = risky(1) or { err.k }; self.n = x; }
    }

    locus Painter {
        params { n: Int = 0; }
        fn choose(k: Int, s: Swatch = Swatch { shade: 8 }) -> Int { return k + s.shade; }
    }

    fn make_painter() -> Painter { return Painter { }; }

    type Pick { v: Int = make_painter().choose(1); w: Int = 0; }

    locus Easel {
        params { n: Int = 0; }
        fn go() { let k = Pick { }; self.n = k.v; }
    }

    group handler = { Handler };
    group easel = { Easel };

    main locus App {
        params { h: Handler = Handler { }; e: Easel = Easel { }; }
        claims {
            template_holds: forbid builds(handler, Swatch { shade });
        }
    }
    fn main() { App { }; }
"#;

#[test]
fn a_const_read_and_a_callee_are_the_checker_s_on_their_evaluation_path() {
    let ds = diags(CHECKER_READS);
    assert!(!ds.iter().any(|m| m.contains("template_holds")), "`err` in a handler is the error, not the const: {:?}", ds);
    // The same program with the const renamed holds too: the verdict never
    // depended on the spelling.
    let ds = diags(&CHECKER_READS.replace("const err: Swatch", "const other: Swatch"));
    assert!(!ds.iter().any(|m| m.contains("template_holds")), "{:?}", ds);
    // `Pick { }` evaluates `v`'s default, whose call on a receiver the walk
    // cannot type by syntax (a call's result) is the checker's
    // `Painter::choose`, leaving `s`: its default runs, by the builder.
    let ds = diags(&CHECKER_READS.replace(
        "template_holds: forbid builds(handler, Swatch { shade });",
        "picked: forbid builds(easel, Swatch { shade });",
    ));
    let m = ds.iter().find(|m| m.contains("claim `picked` violated")).unwrap_or_else(|| panic!("the checker's callee leaves `s`: {:?}", ds));
    assert!(m.contains("`Easel::go` builds `Swatch` setting `shade`"), "{m}");
    assert!(!m.contains("cannot be certified"), "{m}");
}

/// Review of #2350, round 5. Consts that share dependencies cost the walk
/// one expansion per const, never one per path between them: twelve consts
/// each reading the one below twice are 4096 paths and twelve initializers.
#[test]
fn shared_const_initializers_are_expanded_once_per_root() {
    let mut consts = String::from("const C0: Int = 1;\n");
    for i in 1..=12 {
        consts.push_str(&format!("const C{i}: Int = C{} + C{};\n", i - 1, i - 1));
    }
    let src = format!(
        r#"
        type Swatch {{ shade: Int = 0; }}
        {consts}
        locus Reader {{
            params {{ n: Int = 0; }}
            fn go() {{ self.n = C12; }}
        }}
        group reader = {{ Reader }};
        main locus App {{
            params {{ r: Reader = Reader {{ }}; }}
            claims {{ quiet: forbid builds(reader, Swatch {{ shade }}); }}
        }}
        fn main() {{ App {{ }}; }}
    "#
    );
    let before = hale_types::builds::const_expansions_on_this_thread();
    let ds = diags(&src);
    let expanded = hale_types::builds::const_expansions_on_this_thread() - before;
    assert!(!ds.iter().any(|m| m.contains("quiet")), "{:?}", ds);
    assert!(expanded >= 13, "the walk read every const: {expanded}");
    assert!(expanded <= 64, "the walk expanded {expanded} const initializers for 13 consts");
}

/// Review of #2350, round 5 (second). The const cache keys an initializer
/// by its depth too: a read met first at a shallow depth must not hide a
/// deeper read of the same const that reaches the depth bound, so the rows
/// — the unknown row at the bound among them — are the same in either
/// operand order.
#[test]
fn the_const_rows_never_depend_on_the_order_reads_are_met_in() {
    let mut consts = String::from("const Y0: Int = 1;\n");
    for i in 1..=20 {
        consts.push_str(&format!("const Y{i}: Int = Y{} + 1;\n", i - 1));
    }
    consts.push_str("const D0: Int = Y20;\n");
    for i in 1..=20 {
        consts.push_str(&format!("const D{i}: Int = D{} + 1;\n", i - 1));
    }
    let program = |sum: &str| {
        format!(
            r#"
            type Swatch {{ shade: Int = 0; }}
            {consts}
            locus Reader {{
                params {{ n: Int = 0; }}
                fn go() {{ self.n = {sum}; }}
            }}
            group reader = {{ Reader }};
            main locus App {{
                params {{ r: Reader = Reader {{ }}; }}
                claims {{ quiet: forbid builds(reader, Swatch {{ shade }}); }}
            }}
            fn main() {{ App {{ }}; }}
        "#
        )
    };
    let unknown_rows = |src: &str| -> Vec<(String, u32, u32)> {
        let (_, m) = check_src(src);
        let mut rows: Vec<(String, u32, u32)> = m
            .relations
            .builds
            .iter()
            .filter_map(|b| match &b.ty {
                hale_model::BuiltType::Unknown(w) => match m.provenance.records.get(b.provenance.index()) {
                    Some(hale_model::Provenance::Source { span, .. }) => Some((w.clone(), span.0, span.1)),
                    _ => Some((w.clone(), 0, 0)),
                },
                _ => None,
            })
            .collect();
        rows.sort();
        rows
    };
    // The sum is the program's last line but one, so every const's span is
    // the same in both programs.
    let a = unknown_rows(&program("Y20 + D20"));
    let b = unknown_rows(&program("D20 + Y20"));
    assert!(!a.is_empty(), "the deep path reaches the depth bound: {a:?}");
    assert_eq!(a, b, "the unknown rows and their sites are the same in both orders");
    let ds = diags(&program("Y20 + D20"));
    assert!(ds.iter().any(|m| m.contains("claim `quiet` cannot be certified")), "{:?}", ds);
}

/// Review of #2350, round 7. A literal past the depth bound is two facts at
/// one span — the fields it sets (known) and the defaults it leaves
/// (unknown) — and the model keeps both: the known write is the
/// violation's witness, never folded into the unknown row.
#[test]
fn a_literal_at_the_depth_bound_keeps_its_known_write_beside_the_unknown() {
    let mut types = String::from("type T0 { n: Int = 0; }\n");
    for i in 1..=33 {
        types.push_str(&format!("type T{i} {{ n: Int = 0; next: T{} = T{} {{ n: 1 }}; }}\n", i - 1, i - 1));
    }
    let src = format!(
        r#"
        {types}
        locus Builder {{
            params {{ n: Int = 0; }}
            fn go() {{ let t = T33 {{ n: 1 }}; self.n = t.n; }}
        }}
        group builder = {{ Builder }};
        main locus App {{
            params {{ b: Builder = Builder {{ }}; }}
            claims {{ deep: forbid builds(builder, T1 {{ n }}); }}
        }}
        fn main() {{ App {{ }}; }}
    "#
    );
    let (_, m) = check_src(&src);
    let at_t1: Vec<&hale_model::Builds> = m
        .relations
        .builds
        .iter()
        .filter(|b| matches!(&b.ty, hale_model::BuiltType::Known { name, .. } if name == "T1"))
        .collect();
    assert_eq!(at_t1.len(), 1, "{:?}", m.relations.builds);
    let pid = at_t1[0].provenance;
    assert_eq!(at_t1[0].fields, vec!["n".to_string()], "the known write keeps its field");
    assert!(
        m.relations.builds.iter().any(|b| b.provenance == pid && matches!(b.ty, hale_model::BuiltType::Unknown(_))),
        "the unknown default sits beside it at the same span: {:?}",
        m.relations.builds
    );
    let ds = diags(&src);
    let d = ds.iter().find(|d| d.contains("claim `deep`")).unwrap_or_else(|| panic!("{:?}", ds));
    assert!(d.contains("violated") && d.contains("builds `T1` setting `n`"), "the known write is the witness: {d}");
}

// ---- F.69 (GH #2226): `forbid flows(Source, args(Sinks))` ----

/// Voice's first law, shaped as a fixture: a request's prompt never
/// reaches the stream. The api takes a request, writes a ticket (no
/// prompt field) and publishes the ticket's JSON; the prompt goes only to
/// the model call. The template holds as written.
const FLOWS: &str = r#"
    type Request { prompt: String; model: String; caller: String; }
    type Ticket { id: Int; model: String; caller: String; }
    type PromptMsg { text: String; }
    topic Prompts { payload: PromptMsg; }

    fn stream_publish(subject: String, body: String) { println(subject + " " + body); }
    fn ticket_json(t: Ticket) -> String { return f"{t.id}:{t.model}:{t.caller}"; }
    fn complete(model: String, prompt: String) -> String { return model + prompt; }

    locus Api {
        bus { publish Prompts; }
        params { next: Int = 0; last: String = ""; }
        fn submit(req: Request) -> Int {
            let t = Ticket { id: self.next, model: req.model, caller: req.caller };
            self.next = self.next + 1;
            let answer = complete(req.model, req.prompt);
            stream_publish("tickets", ticket_json(t));
            return t.id;
        }
    }

    locus Sink {
        bus { subscribe Prompts as on_prompt; }
        params { n: Int = 0; }
        fn on_prompt(m: PromptMsg) { self.n = self.n + 1; }
    }

    group stream_publish = { stream_publish };

    main locus App {
        params { api: Api = Api { }; sink: Sink = Sink { }; }
        claims {
            no_prompt_in_the_stream: forbid flows(Request.prompt, args(stream_publish));
        }
    }
    fn main() { App { }; }
"#;

/// The template with `submit`'s publish line replaced and the claims block's
/// law in place of the template's.
fn flows_prog(publish: &str, extra: &str, claims: &str) -> String {
    FLOWS
        .replace("stream_publish(\"tickets\", ticket_json(t));", publish)
        .replace("fn main() { App { }; }", &format!("fn main() {{ App {{ }}; }}\n{extra}"))
        .replace("no_prompt_in_the_stream: forbid flows(Request.prompt, args(stream_publish));", claims)
}

/// The template holds: the ticket carries no prompt, and the prompt's one
/// call is the model's.
#[test]
fn a_prompt_kept_out_of_the_stream_holds() {
    let ds = diags(FLOWS);
    assert!(!ds.iter().any(|m| m.contains("no_prompt_in_the_stream")), "{ds:#?}");
}

/// The canary: a helper that formats the prompt into a header, published
/// beside the ticket, violates — the witness names the caller, the sink,
/// the argument and the path through the helper.
#[test]
fn a_helper_formatting_the_prompt_into_a_header_violates() {
    let ds = diags(&flows_prog(
        "stream_publish(header_of(req), ticket_json(t));",
        "fn header_of(r: Request) -> String { return f\"x-prompt: {r.prompt}\"; }",
        "no_prompt_in_the_stream: forbid flows(Request.prompt, args(stream_publish));",
    ));
    let m = ds.iter().find(|m| m.contains("claim `no_prompt_in_the_stream` violated")).unwrap_or_else(|| panic!("{ds:#?}"));
    assert!(m.contains("`Api::submit` passes a value of `Request.prompt` to `stream_publish` as argument 1"), "{m}");
    assert!(m.contains("from a read of `.prompt` in `header_of`: header_of → Api::submit"), "{m}");
}

/// A bus hop's payload is a place the walk does not follow — whoever
/// subscribes reads it back — so a prompt published on a topic leaves the
/// law uncertified, naming the hop; so does a prompt kept in the locus's
/// own state, which another method reads back.
#[test]
fn a_prompt_on_a_bus_hop_or_in_locus_state_is_uncertified() {
    for (publish, note) in [
        ("Prompts <- PromptMsg { text: req.prompt }; stream_publish(\"tickets\", ticket_json(t));", "a bus hop's payload, published on `Prompts`"),
        ("self.last = req.prompt; stream_publish(\"tickets\", ticket_json(t));", "`self.last`, a field of the locus, read back by its methods"),
    ] {
        let ds = diags(&flows_prog(publish, "", "no_prompt_in_the_stream: forbid flows(Request.prompt, args(stream_publish));"));
        let m = ds.iter().find(|m| m.contains("claim `no_prompt_in_the_stream` cannot be certified")).unwrap_or_else(|| panic!("{publish}: {ds:#?}"));
        assert!(m.contains(&format!("a value of `Request.prompt` reaches {note} in `Api::submit`")), "{m}");
        assert!(!ds.iter().any(|m| m.contains("violated")), "{ds:#?}");
    }
}

/// A violation outranks an unknown: the prompt on a bus hop and in a
/// header both, the header is the witness.
#[test]
fn a_known_flow_outranks_an_unfollowed_one() {
    let ds = diags(&flows_prog(
        "Prompts <- PromptMsg { text: req.prompt }; stream_publish(f\"x-prompt: {req.prompt}\", ticket_json(t));",
        "",
        "no_prompt_in_the_stream: forbid flows(Request.prompt, args(stream_publish));",
    ));
    assert!(ds.iter().any(|m| m.contains("claim `no_prompt_in_the_stream` violated")), "{ds:#?}");
    assert!(!ds.iter().any(|m| m.contains("cannot be certified")), "{ds:#?}");
}

/// A whole request handed to the sink hands it the prompt inside: the
/// argument's type holds the source's type, and that is the witness. A
/// request handed to a standard-library call (formatting it) makes the
/// call's value a value of the prompt.
#[test]
fn a_value_holding_the_source_type_carries_its_field() {
    let ds = diags(&flows_prog(
        "stream_whole(req); stream_publish(\"tickets\", ticket_json(t));",
        "fn stream_whole(r: Request) { println(r.model); }\ngroup whole_sink = { stream_whole };",
        "no_whole: forbid flows(Request.prompt, args(whole_sink));",
    ));
    let m = ds.iter().find(|m| m.contains("claim `no_whole` violated")).unwrap_or_else(|| panic!("{ds:#?}"));
    assert!(m.contains("`Api::submit` passes a value holding a `Request` to `stream_whole` as argument 1"), "{m}");
}

/// A call the walk cannot follow, handed the prompt, is unknown: a function
/// value could be the sink.
#[test]
fn a_prompt_handed_to_a_function_value_is_uncertified() {
    let ds = diags(&flows_prog(
        "let f: fn(String, String) -> () = stream_publish; f(\"tickets\", req.prompt);",
        "",
        "no_prompt_in_the_stream: forbid flows(Request.prompt, args(stream_publish));",
    ));
    let m = ds.iter().find(|m| m.contains("claim `no_prompt_in_the_stream` cannot be certified")).unwrap_or_else(|| panic!("{ds:#?}"));
    assert!(m.contains("to a call the walk cannot follow as argument 2"), "{m}");
    assert!(m.contains("function value"), "{m}");
}

/// Voice's second law, shaped as a fixture: a credential never reaches a
/// log line. A login that logs the user it read off the credential
/// violates; one that logs a constant holds. The sink is a stdlib module
/// written inline, the logger's methods its members.
#[test]
fn a_credential_in_a_log_line_violates_and_a_constant_holds() {
    let prog = |line: &str| {
        format!(
            r#"
        type Credential {{ token: String; user: String; }}
        locus Auth {{
            params {{ log: std::log::Logger = std::log::Logger {{ name: "auth" }}; n: Int = 0; }}
            fn login(c: Credential) -> Bool {{
                {line}
                return c.token != "";
            }}
        }}
        main locus App {{
            params {{ auth: Auth = Auth {{ }}; }}
            claims {{ no_credential_in_logs: forbid flows(Credential, args(std::log::*)); }}
        }}
        fn main() {{ App {{ }}; }}
    "#
        )
    };
    let ds = diags(&prog("self.log.info(f\"login {c.user}\");"));
    let m = ds.iter().find(|m| m.contains("claim `no_credential_in_logs` violated")).unwrap_or_else(|| panic!("{ds:#?}"));
    assert!(m.contains("`Auth::login` passes a value of `Credential` to `std::log::Logger::info` as argument 1"), "{m}");
    let ds = diags(&prog("self.log.info(\"login attempt\");"));
    assert!(!ds.iter().any(|m| m.contains("no_credential_in_logs")), "{ds:#?}");
}

/// The form names what it expects where it stops, and a type, a field or a
/// group that does not resolve is `invalid` at its operand — a misspelt
/// field never holds vacuously.
#[test]
fn the_flows_form_names_what_it_expects() {
    for (law, want) in [
        ("x: forbid flows(, args(g));", "expected the source after `forbid flows(`"),
        ("x: forbid flows(Request.prompt stream_publish);", "expected `,` and the sinks after the source"),
        ("x: forbid flows(Request.prompt, stream_publish);", "expected `args(G)` after the source"),
        ("x: forbid flows(Request.prompt, args(app::x));", "an inline sink names a stdlib module"),
    ] {
        let src = flows_prog("stream_publish(\"tickets\", ticket_json(t));", "", law);
        let err = hale_syntax::parse_source(&src).err().unwrap_or_else(|| panic!("{law} parses"));
        assert!(format!("{err:?}").contains(want), "{law}: {err:?}");
    }
    for (law, want) in [
        ("x: forbid flows(Requst.prompt, args(stream_publish));", "names type `Requst`, which is never declared"),
        ("x: forbid flows(Request.promt, args(stream_publish));", "`Request` has no field `promt`"),
        ("x: forbid flows(Request.prompt, args(streams));", "names group `streams`, which is never declared"),
        ("x: forbid flows(Request, args(std::nope::*));", "std::nope"),
        // A public path names functions too; a function is no source type
        // (review of #2352).
        ("x: forbid flows(std::str::find, args(stream_publish));", "names type `std::str::find`, which is never declared"),
    ] {
        let ds = diags(&flows_prog("stream_publish(\"tickets\", ticket_json(t));", "", law));
        assert!(ds.iter().any(|m| m.contains(want)), "{law}: {ds:#?}");
    }
    // A standard-library type resolves.
    let ds = diags(&flows_prog("stream_publish(\"tickets\", ticket_json(t));", "", "x: forbid flows(std::secret::Credential, args(stream_publish));"));
    assert!(!ds.iter().any(|m| m.contains("claim `x`")), "{ds:#?}");
}

// ---- F.69 (LN4): the temporal claims over the transition system ----

/// A request/reply protocol: the client asks once at birth, the server
/// answers each request. `// PROTO_CLAIMS` is the claims block; `//
/// SERVER_EXTRA` adds members to the server. Both are comments, so the
/// template parses as it stands (the corpus extracts it).
const PROTOCOL: &str = r#"
type Ask { n: Int = 0; }
topic Requests { payload: Ask; subject: "rr.requests"; }
topic Replies { payload: Ask; subject: "rr.replies"; }

locus Server {
    bus { subscribe Requests as on_request; publish Replies; }
    fn on_request(a: Ask) { Replies <- a; }
    // SERVER_EXTRA
}

locus Client {
    bus { publish Requests; subscribe Replies as on_reply; }
    fn on_reply(a: Ask) { }
    birth() { Requests <- Ask { n: 1 }; }
}

group server = { Server };
group client = { Client };

main locus App {
    params { client: Client = Client { }; server: Server = Server { }; }
    claims {
        // PROTO_CLAIMS
    }
}
fn main() { App { }; }
"#;

fn protocol(server_extra: &str, claims: &str) -> String {
    PROTOCOL.replace("// SERVER_EXTRA", server_extra).replace("// PROTO_CLAIMS", claims)
}

const NO_REPLY_WITHOUT_REQUEST: &str = "answered: require always(published(topic Replies) <= delivered(topic Requests at server))
            invariant published(topic Replies) + sending(topic Replies) <= delivered(topic Requests at server);";

/// The RFC's acceptance: a bus request protocol's safety — no reply
/// without a request — holds through a stated invariant.
#[test]
fn no_reply_without_a_request_holds_through_its_invariant() {
    let ds = diags(&protocol("", NO_REPLY_WITHOUT_REQUEST));
    assert!(ds.is_empty(), "{ds:#?}");
}

/// Without the invariant the claim is not inductive on its own: the
/// reply's send moves `published` before anything says a request came.
#[test]
fn a_claim_that_is_not_inductive_asks_for_an_invariant() {
    let ds = diags(&protocol("", "answered: require always(published(topic Replies) <= delivered(topic Requests at server));"));
    assert!(
        ds.iter().any(|d| d.contains("claim `answered` is uncertified: it is not inductive: a send of `Replies` by the delivery of `Requests` to `Server::on_request` can leave `published(topic Replies) <= delivered(topic Requests at server)`; state an `invariant` it follows from")),
        "{ds:#?}"
    );
}

/// The canary: a server that also replies from its `run` breaks the
/// protocol, and the refusal names that step and where it sends.
#[test]
fn a_reply_without_a_request_breaks_the_invariant_at_its_step() {
    let broken = "fn nudge() { Replies <- Ask { n: 0 }; }\n    run() { self.nudge(); }";
    let ds = diags(&protocol(broken, NO_REPLY_WITHOUT_REQUEST));
    assert!(
        ds.iter().any(|d| d.contains("claim `answered` is uncertified: the invariant is not inductive: `Server`'s `run` can leave `published(topic Replies) + sending(topic Replies) <= delivered(topic Requests at server)`")
            && d.contains("A run of the transition system gets there")),
        "{ds:#?}"
    );
}

/// A wrong invariant is refused, naming the step that leaves it.
#[test]
fn a_wrong_invariant_is_refused_naming_the_step() {
    let wrong = "answered: require always(published(topic Replies) <= delivered(topic Requests at server))
            invariant published(topic Replies) <= delivered(topic Requests at server);";
    let ds = diags(&protocol("", wrong));
    assert!(
        ds.iter().any(|d| d.contains("the invariant is not inductive: a send of `Replies` by the delivery of `Requests` to `Server::on_request` can leave")),
        "{ds:#?}"
    );
    // An invariant the start breaks is refused as such.
    let start = "answered: require always(published(topic Replies) <= delivered(topic Requests at server))
            invariant born(client) >= 1;";
    let ds = diags(&protocol("", start));
    assert!(ds.iter().any(|d| d.contains("the invariant `born(client) >= 1` does not hold at the start, where every count is zero")), "{ds:#?}");
    // An invariant that holds but does not give the claim.
    let weak = "answered: require always(published(topic Replies) <= 0)
            invariant published(topic Replies) + sending(topic Replies) <= delivered(topic Requests at server);";
    let ds = diags(&protocol("", weak));
    assert!(ds.iter().any(|d| d.contains("the invariant does not imply `published(topic Replies) <= 0`")), "{ds:#?}");
}

/// A claim the start breaks is violated, not merely unproved.
#[test]
fn a_claim_false_at_the_start_is_violated() {
    let ds = diags(&protocol("", "nonsense: require always(born(server) >= 1);"));
    assert!(ds.iter().any(|d| d.contains("claim `nonsense` is violated: `born(server) >= 1` does not hold at the start")), "{ds:#?}");
}

/// `before` over births follows the static tower's birth order, and is
/// refused the other way round.
#[test]
fn before_follows_the_birth_order() {
    assert!(diags(&protocol("", "ordered: require before(birth(client), birth(server));")).is_empty());
    let ds = diags(&protocol("", "backwards: require before(birth(server), birth(client));"));
    assert!(ds.iter().any(|d| d.contains("claim `backwards` is uncertified")), "{ds:#?}");
    // Through an invariant: no reply is delivered before a request is.
    let replied = "replied: require before(deliver(topic Requests at server), deliver(topic Replies at client))
            invariant pending(topic Replies at client) + delivered(topic Replies at client) + sending(topic Replies) <= delivered(topic Requests at server);";
    let ds = diags(&protocol("", replied));
    assert!(ds.is_empty(), "{ds:#?}");
}

/// `forbid concurrent`: the server's handler is never enabled while the
/// client is still to be born, shown through an invariant.
#[test]
fn concurrent_steps_are_ruled_out_through_an_invariant() {
    let apart = "apart: forbid concurrent(deliver(topic Requests at server), birth(client))
            invariant pending(topic Requests at server) + delivered(topic Requests at server) + sending(topic Requests) <= born(client);";
    assert!(diags(&protocol("", apart)).is_empty(), "{:#?}", diags(&protocol("", apart)));
    // Without one, the two may both be enabled as far as the system knows.
    let ds = diags(&protocol("", "apart: forbid concurrent(deliver(topic Requests at server), birth(client));"));
    assert!(ds.iter().any(|d| d.contains("can both be enabled in one state; state an `invariant` that rules it out")), "{ds:#?}");
}

/// An `on_failure` body is a step whose outputs are unknown: a claim over
/// what it might send is refused, naming it.
#[test]
fn an_unknown_step_is_named_in_the_refusal() {
    let src = protocol("", NO_REPLY_WITHOUT_REQUEST)
        .replace("params { client: Client = Client { }; server: Server = Server { }; }", "params { client: Client = Client { }; server: Server = Server { }; failed: Int = 0; }\n    on_failure(c: Server, err: ClosureViolation) { self.failed = self.failed + 1; }");
    let ds = diags(&src);
    assert!(
        ds.iter().any(|d| d.contains("can leave") && d.contains("without bound") && d.contains("its outputs are unknown")),
        "{ds:#?}"
    );
}

/// Every operand names something; a misspelt one is invalid, never
/// vacuously held.
#[test]
fn a_temporal_claim_names_declared_topics_and_groups() {
    let ds = diags(&protocol("", "bad: require always(published(topic Reply) <= delivered(topic Requests at servers));"));
    assert!(ds.iter().any(|d| d.contains("names topic `Reply`, which is never declared")), "{ds:#?}");
    assert!(ds.iter().any(|d| d.contains("names group `servers`, which is never declared") && d.contains("Did you mean `server`?")), "{ds:#?}");
}

/// The parser's refusals name what the forms expect.
#[test]
fn the_temporal_forms_parse_and_refuse_with_what_they_expect() {
    let parse = |claims: &str| hale_syntax::parse_source(&protocol("", claims)).err().map(|d| format!("{d:?}")).unwrap_or_default();
    assert!(parse("x: require always(published(topic Replies) <= 1);").is_empty());
    assert!(parse("x: require always(2 * published(topic Replies) - 1 < pending(topic Requests at server) + 3 and born(client) == 1);").is_empty());
    assert!(parse("x: require always(published(topic Replies));").contains("expected a comparison"));
    assert!(parse("x: require always(publish(topic Replies) <= 1);").contains("expected a count"));
    assert!(parse("x: require before(born(client), birth(server));").contains("expected an event"));
    assert!(parse("x: require always(published(topic Replies at server) <= 1);").contains("`at G` belongs to `pending`, `delivered`, `sending` and `tokens`"));
    assert!(parse("x: require always(pending(Replies) <= 1);").contains("expected `topic`"));
    assert!(parse("x: forbid concurrent(run(client));").contains("the second event of `forbid concurrent(e₁, e₂)`"));
}

/// Review: a number past the checker's range is refused before any
/// verdict, never wrapped (`9223372036854775807 <= -2` normalized past
/// `i64` used to read as true in a release build and panic in a debug one).
#[test]
fn a_number_past_the_checker_s_range_is_refused() {
    let ds = diags(&protocol("", "huge: require always(9223372036854775807 <= -2);"));
    assert!(ds.iter().any(|d| d.contains("claim `huge` is uncertified: `9223372036854775807` is past the checker's range")), "{ds:#?}");
    // Review: a sum past `i64` folded by the parser is pinned, never
    // wrapped to a small number (2⁶⁴ read as 0 proved `0 == 0`).
    let ds = diags(&protocol("", "sum: require always(9223372036854775807 + 9223372036854775807 + 2 == 0);"));
    assert!(ds.iter().any(|d| d.contains("claim `sum` is uncertified") && d.contains("is past the checker's range")), "{ds:#?}");
    let ds = diags(&protocol("", "back: require always(-9223372036854775807 - 9223372036854775807 - 2 == 0);"));
    assert!(ds.iter().any(|d| d.contains("claim `back` is uncertified") && d.contains("is past the checker's range")), "{ds:#?}");
    // Review: a diagnostic rendering a pinned `i64::MIN` beside a count
    // (the missing comparison's) neither panics nor prints `- -`.
    let src = protocol("", "edge: require always(published(topic Replies) - 9223372036854775807 - 9223372036854775807);");
    let err = hale_syntax::parse_source(&src).err().map(|d| format!("{d:?}")).unwrap_or_default();
    assert!(err.contains("published(topic Replies) - 9223372036854775808"), "{err}");
    assert!(!err.contains("- -"), "{err}");
    let err = hale_syntax::parse_source(&protocol("", "lead: require always(-9223372036854775807 * published(topic Replies) - 9223372036854775807 * published(topic Replies));"))
        .err()
        .map(|d| format!("{d:?}"))
        .unwrap_or_default();
    assert!(err.contains("expected a comparison"), "{err}");
    // In range, the fold is exact.
    let ds = diags(&protocol("", "exact: require always(4294967296 - 4294967295 >= 1);"));
    assert!(ds.is_empty(), "{ds:#?}");
    let ds = diags(&protocol("", "small: require always(7 <= -2);"));
    assert!(ds.iter().any(|d| d.contains("claim `small` is violated")), "{ds:#?}");
    let ds = diags(&protocol(
        "",
        "hinted: require always(published(topic Replies) >= 0) invariant published(topic Replies) >= -9223372036854775807;",
    ));
    assert!(ds.iter().any(|d| d.contains("is past the checker's range")), "{ds:#?}");
}

/// A subscription that takes a topic through a pattern taking other
/// subjects too mixes them in one counter: a count over the topic cannot be
/// stated, and the claim says so rather than counting what it cannot.
#[test]
fn a_count_a_wildcard_subscription_mixes_is_refused() {
    let src = protocol("", "mixed: require always(delivered(topic Requests) <= published(topic Requests));")
        .replace("locus Client {", "locus Tap {\n    bus { subscribe \"rr.**\" as on_any of type Ask; }\n    fn on_any(a: Ask) { }\n}\n\nlocus Client {")
        .replace("params { client: Client = Client { }; server: Server = Server { }; }", "params { client: Client = Client { }; server: Server = Server { }; tap: Tap = Tap { }; }");
    let ds = diags(&src);
    assert!(
        ds.iter().any(|d| d.contains("claim `mixed` is uncertified: `delivered(topic Requests)` cannot be counted: `Tap::on_any` takes it through the pattern `rr.**`")),
        "{ds:#?}"
    );
    // Review: under `at G`, only `G`'s subscriptions are read — the tap
    // outside `server` mixes nothing the count reads.
    let scoped = src.replace(
        "mixed: require always(delivered(topic Requests) <= published(topic Requests));",
        "scoped: require always(delivered(topic Requests at server) >= 0);",
    );
    let ds = diags(&scoped);
    assert!(ds.is_empty(), "{ds:#?}");
}

// ---- F.69 (LN4): progress and conservation ----

/// A work line: a source sends two jobs at its birth, a relay answers each
/// job with one done, a sink takes the dones. `// LINE_RELAY` is the
/// relay's handler body, `// LINE_CLAIMS` the claims block: comments, so
/// the template parses as it stands.
const LINE: &str = r#"
type Job { n: Int = 0; }
topic Work { payload: Job; subject: "line.work"; }
topic Done { payload: Job; subject: "line.done"; }

locus Sink {
    params { finished: Int = 0; }
    bus { subscribe Done as on_done; }
    fn on_done(j: Job) { self.finished = self.finished + j.n; }
}

locus Relay {
    bus { subscribe Work as on_work; publish Done; }
    fn on_work(j: Job) {
        // LINE_RELAY
    }
}

locus Source {
    bus { publish Work; }
    birth() {
        Work <- Job { n: 1 };
        Work <- Job { n: 2 };
    }
}

group relay = { Relay };
group sink = { Sink };

main locus Line {
    params { sink: Sink = Sink { }; relay: Relay = Relay { }; source: Source = Source { }; }
    claims {
        // LINE_CLAIMS
    }
}
fn main() { Line { }; }
"#;

fn line(relay: &str, claims: &str) -> String {
    LINE.replace("// LINE_RELAY", relay).replace("// LINE_CLAIMS", claims)
}

const DRAINED: &str = "drained: require eventually(pending(topic Work at relay) == 0) under fair(relay)
            decreases tokens(topic Work);";

/// The RFC's acceptance: progress under fairness, proved through a stated
/// ranking — the relay's queue empties, whatever the source sent, because
/// every job in flight is one the relay's delivery takes away.
#[test]
fn progress_holds_through_its_ranking() {
    let ds = diags(&line("Done <- j;", DRAINED));
    assert!(ds.is_empty(), "{ds:#?}");
}

/// A ranking's or a conserved count's numbers past the checker's range
/// are refused before any verdict, as a safety claim's are.
#[test]
fn progress_numbers_past_the_checker_s_range_are_refused() {
    let huge = "drained: require eventually(pending(topic Work at relay) == 0) under fair(relay)
            decreases tokens(topic Work) + 9223372036854775807;";
    let ds = diags(&line("Done <- j;", huge));
    assert!(ds.iter().any(|d| d.contains("claim `drained` is uncertified: `9223372036854775807` is past the checker's range")), "{ds:#?}");
    let kept = "kept: require conserves(tokens(topic Work) + tokens(topic Done) - 9223372036854775807) across relay;";
    let ds = diags(&line("Done <- j;", kept));
    assert!(ds.iter().any(|d| d.contains("claim `kept` is uncertified: `-9223372036854775807` is past the checker's range")), "{ds:#?}");
}

/// A wrong ranking is refused, naming the step that raises it: the
/// source's send adds to the relay's queue, which alone is no ranking.
#[test]
fn a_wrong_ranking_is_refused_with_the_step_that_raises_it() {
    let wrong = "drained: require eventually(pending(topic Work at relay) == 0) under fair(relay)
            decreases pending(topic Work at relay);";
    let ds = diags(&line("Done <- j;", wrong));
    assert!(
        ds.iter().any(|d| d.contains("claim `drained` is uncertified: the ranking `pending(topic Work at relay)` can rise by 1 at a send of `Work` by the birth of `Source`")),
        "{ds:#?}"
    );
}

/// No ranking, no proof; and a fair group whose steps lower nothing is
/// refused, naming the fact no step of it helps.
#[test]
fn progress_needs_a_ranking_and_a_fair_group_that_lowers_it() {
    let ds = diags(&line("Done <- j;", "drained: require eventually(pending(topic Work at relay) == 0) under fair(relay);"));
    assert!(ds.iter().any(|d| d.contains("state the ranking it is proved through: `decreases <count>`")), "{ds:#?}");
    let unfair = "drained: require eventually(pending(topic Work at relay) == 0) under fair(sink)
            decreases tokens(topic Work);";
    let ds = diags(&line("Done <- j;", unfair));
    assert!(
        ds.iter().any(|d| d.contains("where `pending(topic Work at relay) == 0` fails, no step of `fair(sink)` lowers the ranking `tokens(topic Work)`")),
        "{ds:#?}"
    );
}

/// Conservation: the relay turns each job into one done, so the jobs and
/// dones in flight are conserved across it; a relay that answers only some
/// jobs is refused, naming its delivery and what it moves the count by.
#[test]
fn conservation_holds_across_a_relay_that_answers_every_job() {
    let kept = "kept: require conserves(tokens(topic Work) + tokens(topic Done)) across relay;";
    assert!(diags(&line("Done <- j;", kept)).is_empty(), "{:#?}", diags(&line("Done <- j;", kept)));
    let ds = diags(&line("if j.n > 1 { Done <- j; }", kept));
    assert!(
        ds.iter().any(|d| d.contains("claim `kept` is uncertified: the delivery of `Work` to `Relay::on_work` moves `tokens(topic Work) + tokens(topic Done)` by -1 to 0")),
        "{ds:#?}"
    );
}

/// The forms' parse refusals, and an undeclared fair group.
#[test]
fn the_progress_forms_parse_and_name_their_groups() {
    let parse = |claims: &str| hale_syntax::parse_source(&line("Done <- j;", claims)).err().map(|d| format!("{d:?}")).unwrap_or_default();
    assert!(parse("x: require eventually(born(sink) >= 1);").contains("expected `under fair(G)`"));
    assert!(parse("x: require conserves(tokens(topic Work));").contains("expected `across G`"));
    assert!(parse("x: require eventually(born(sink) >= 1) under fair(relay) decreases tokens(topic Work) invariant born(sink) >= 0;").is_empty());
    let ds = diags(&line("Done <- j;", "x: require eventually(pending(topic Work at relay) == 0) under fair(relays) decreases tokens(topic Work);"));
    assert!(ds.iter().any(|d| d.contains("names group `relays`, which is never declared")), "{ds:#?}");
}

/// A downstream handoff's claim: a store served over
/// `http::Rest` never reaches `std::http`. It held on 0.54.0; on 0.55.0
/// the store's synthesized error reply reached `finish`, whose new
/// `on_full: wait` room let a call in through `ingress`, and so every
/// transport's `frame`, `http::Rest`'s parse included. The room holds
/// admitted calls now, and letting one in frames nothing.
#[test]
fn a_served_receiver_does_not_reach_the_transports_framing() {
    let src = r#"
        type Card { id: Int; }
        type Saved { ok: Bool; }
        type Missing { why: String; }
        locus CardStore {
            fn save(c: Card) -> Saved fallible(Missing) {
                if c.id < 0 { fail Missing { why: "no id" }; }
                return Saved { ok: true };
            }
        }
        api Cards { rpc CardStore::save; }
        locus Tokens {
            fn principal(token: String) -> std::api::Principal {
                return std::api::Principal { mode: "bearer", name: "desk" };
            }
            fn refused() -> String { return "no such token"; }
        }
        group store_g = { CardStore };
        group net_g = { std::http::* };
        main locus App {
            params {
                store: CardStore = CardStore { };
                tokens: Tokens = Tokens { };
                web: api::Exposure = api::serve(Cards, http::Rest { bind: "127.0.0.1:0", codec: json, principals: self.tokens }, as: "cards", bound: 8, on_full: refuse);
            }
            claims { store_never_dials_http: forbid reaches(store_g, net_g); }
        }
        fn main() { App { }; }
    "#;
    let ds = diags(src);
    assert!(!ds.iter().any(|m| m.contains("type error") || m.contains("missing field")), "the program checks: {ds:?}");
    assert!(!ds.iter().any(|m| m.contains("store_never_dials_http")), "{ds:?}");
}

/// GH #2534: a call through an in-process client is an edge to the handler
/// of the row it names, and to no other. The hop through the exposure's
/// runtime reached every exposure's receivers, so a client of one surface
/// was blamed for what only another surface's handler reaches.
#[test]
fn an_in_process_call_reaches_its_own_handler_and_no_other() {
    let src = r#"
        type Work { key: Int; }
        type Answer { value: Int; }
        locus Secret { fn peek() -> Int { return 42; } }
        locus Store {
            params { s: Secret = Secret { }; }
            fn run_one(w: Work) -> Answer { return Answer { value: self.s.peek() }; }
        }
        api Stored { rpc Store::run_one; }
        locus Other { fn run_one(w: Work) -> Answer { return Answer { value: 1 }; } }
        api Others { rpc Other::run_one; }
        locus Server {
            params {
                store: Store = Store { };
                other: Other = Other { };
                api: api::Exposure = api::serve(Stored, intra_process::Rpc { }, as: "stored", bound: 8, on_full: wait);
                api2: api::Exposure = api::serve(Others, intra_process::Rpc { }, as: "others", bound: 8, on_full: wait);
            }
        }
        locus Asker {
            params { db: api::Client = api::client(Stored, intra_process::Client { exposure: "stored" }); }
            run() { let a = self.db.store_run_one(Work { key: 1 }); }
        }
        locus OtherAsker {
            params { db: api::Client = api::client(Others, intra_process::Client { exposure: "others" }); }
            run() { let a = self.db.other_run_one(Work { key: 1 }); }
        }
        group askers = { Asker };
        group other_askers = { OtherAsker };
        group secrets = { Secret };
        main locus App {
            params { server: Server = Server { }; a: Asker = Asker { }; b: OtherAsker = OtherAsker { }; }
            placement {
                server: cooperative(pool = db) where async_io;
                a: cooperative(pool = edge) where async_io;
                b: cooperative(pool = edge) where async_io;
            }
            claims {
                asker_reaches_secret: forbid reaches(askers, secrets);
                other_asker_reaches_secret: forbid reaches(other_askers, secrets);
            }
        }
        fn main() { App { }; }
    "#;
    let ds = diags(src);
    let violated: Vec<&String> = ds.iter().filter(|m| m.contains("violated")).collect();
    assert!(
        violated.iter().any(|m| m.contains("`asker_reaches_secret` violated")
            && m.contains("`__ApiClient_Stored::store_run_one` -> `Store::run_one` -> `Secret::peek`")),
        "the call is an edge to its handler: {ds:?}"
    );
    assert!(!ds.iter().any(|m| m.contains("other_asker_reaches_secret")), "a client of `Others` reaches only its own handler: {ds:?}");
}

/// GH #2534 (#2558 review): a call to a row that `requires` roles runs its
/// exposure's role source before the handler, so the call's edges reach the
/// role source the exposure it names asks: its `holds`, and a revised
/// source's `grants`. A client of a surface whose exposure asks no source
/// is not blamed for it.
#[test]
fn an_in_process_call_reaches_the_role_source_that_admits_it() {
    let program = |source: &str, roles_ty: &str| {
        format!(
            r#"
        type Work {{ key: Int; }}
        type Answer {{ value: Int; }}
        locus Secret {{ fn peek() -> Int {{ return 42; }} }}
        locus Store {{ fn run_one(w: Work) -> Answer {{ return Answer {{ value: 1 }}; }} }}
        api Stored {{ rpc Store::run_one requires: [reader]; }}
        {source}
        locus Server {{
            params {{
                store: Store = Store {{ }};
                policy: {roles_ty} = {roles_ty} {{ }};
                api: api::Exposure = api::serve(Stored, intra_process::Rpc {{ roles: self.policy }}, as: "stored", bound: 8, on_full: wait);
            }}
        }}
        locus Asker {{
            params {{ db: api::Client = api::client(Stored, intra_process::Client {{ exposure: "stored" }}); }}
            run() {{ let a = self.db.store_run_one(Work {{ key: 1 }}); }}
        }}
        group askers = {{ Asker }};
        group secrets = {{ Secret }};
        main locus App {{
            params {{ server: Server = Server {{ }}; a: Asker = Asker {{ }}; }}
            placement {{
                server: cooperative(pool = db) where async_io;
                a: cooperative(pool = edge) where async_io;
            }}
            claims {{ asker_reaches_secret: forbid reaches(askers, secrets); }}
        }}
        fn main() {{ App {{ }}; }}
    "#
        )
    };
    let plain = program(
        "locus Policy { params { s: Secret = Secret { }; } fn holds(p: std::api::Principal, r: String) -> Bool { return self.s.peek() > 0; } }",
        "Policy",
    );
    let ds = diags(&plain);
    assert!(!ds.iter().any(|m| m.contains("type error") && !m.contains("claim")), "the program checks: {ds:?}");
    assert!(
        ds.iter().any(|m| m.contains("`asker_reaches_secret` violated")
            && m.contains("`__ApiClient_Stored::store_run_one` -> `Policy::holds` -> `Secret::peek`")),
        "the call reaches the role source that admits it: {ds:?}"
    );
    let revised = program(
        "locus Revising { params { s: Secret = Secret { }; } fn holds(p: std::api::Principal, r: String) -> Bool { return false; } fn grants(p: std::api::Principal) -> std::api::Grants { return std::api::Grants { roles: \"reader\", revision: self.s.peek() }; } }",
        "Revising",
    );
    let ds = diags(&revised);
    assert!(!ds.iter().any(|m| m.contains("type error") && !m.contains("claim")), "the program checks: {ds:?}");
    assert!(
        ds.iter().any(|m| m.contains("`asker_reaches_secret` violated")
            && m.contains("`__ApiClient_Stored::store_run_one` -> `Revising::grants` -> `Secret::peek`")),
        "the call reaches a revised source's grants: {ds:?}"
    );
    // a revised source states its revision for every call, a row that
    // requires nothing included; and it is asked in place of `holds`
    let unprotected = revised.replace("rpc Store::run_one requires: [reader];", "rpc Store::run_one;");
    let ds = diags(&unprotected);
    assert!(
        ds.iter().any(|m| m.contains("`asker_reaches_secret` violated") && m.contains("`Revising::grants` -> `Secret::peek`")),
        "a revised source is asked for an unprotected row: {ds:?}"
    );
    let holds_only = program(
        "locus Revising { params { s: Secret = Secret { }; } fn holds(p: std::api::Principal, r: String) -> Bool { return self.s.peek() > 0; } fn grants(p: std::api::Principal) -> std::api::Grants { return std::api::Grants { roles: \"reader\", revision: 1 }; } }",
        "Revising",
    );
    let ds = diags(&holds_only);
    assert!(!ds.iter().any(|m| m.contains("asker_reaches_secret")), "a revised source's `holds` is not asked: {ds:?}");
    // a role source written in place is the one asked
    let inline = plain.replace("roles: self.policy", "roles: Policy { }").replace("policy: Policy = Policy { };", "");
    let ds = diags(&inline);
    assert!(
        ds.iter().any(|m| m.contains("`asker_reaches_secret` violated") && m.contains("`Policy::holds` -> `Secret::peek`")),
        "a role source written in place: {ds:?}"
    );
}
