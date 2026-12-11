//! The reclaim boundary is relative to the loop analyzed (F.40 phase 3,
//! E3b, a classified correction; GH #1208).
//!
//! The checker's reclaim model said `reclaim@locus-dissolve` for every
//! allocation that is not sent, while lowering gives a scratch-local
//! free fn (`alloc_routing`'s `scratch_local` row, GH #1148) its own
//! subregion, freed at return. The summary now reads that row: the
//! same classifier over the declarations it holds, so the row
//! (`FnSummary::frame`) and lowering never disagree. A `Local`
//! allocation in a scratch-local fn that is not recursive reclaims at
//! `reclaim@fn-return`, and the boundary is judged relative to the loop:
//! the fn's return falls inside each iteration of a caller's loop and
//! outside every iteration of the fn's own, so a function return is not
//! an iteration's reclamation. Such a fn is a frame with a boundary of
//! its own, like a method's per-call scratch.
//!
//! `Local` is not scratch. A `Local` allocation of a free fn that is not
//! scratch-local lands in its caller's arena; run once per iteration of
//! an unbounded loop in a long-lived frame (`main`, `run`, or a free fn
//! they call), it accumulates there, and the model never said so
//! (`LeakReason::InCallersArena`). A value that escapes the fn (its
//! return value, a store to `self`, a bus payload) keeps its boundary,
//! a recursive fn and a fn whose call leaves the class (an unresolved
//! callee) keep the locus boundary, and a locus instantiation is not a
//! value in the caller's arena (its instance's arena is its own).
//!
//! The old answer is the corrected summary with every fn's frame cleared
//! (`FnSummary::frame`, `None`: not classified) and every
//! `reclaim@fn-return` put back to `reclaim@locus-dissolve`: the verdict
//! reads nothing else that moved. Measured against the base build's
//! `--dump-alloc-summary` on every corpus program, `tests/hale` program,
//! DNA seed and stdlib file whose dump moved, its dump is the base's,
//! line for line.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use hale_frontend::frontend::LoadMode;
use hale_frontend::snapshot::{Config, Snapshot};
use hale_frontend::source::Disk;
use hale_types::alloc_summary::{
    summarize_identified, AllocSummary, Frame, LeakSite, LoopAt, ReclaimScope,
};

#[path = "support/site_keys.rs"]
mod site_keys;
use site_keys::{leak_key, stable_dump};

/// The summary of `src` alone, minted as `app.hl`.
fn summarize(src: &str) -> AllocSummary {
    let mut program = hale_syntax::parse_source(src).expect("parse");
    // F.66: a `bounded` list's operations, written as a load settles them
    // (the check decides which method calls they are)
    if src.contains("bounded[") {
        let snap = Snapshot::from_program(program, Vec::new(), Config::check(true, false))
            .unwrap_or_else(|_| panic!("loads"))
            .settled();
        program = snap.program().expect("the program").clone();
    }
    let ids = hale_types::snapshot::mint([("app.hl", &mut program)], &[]);
    summarize_identified(&[(&program, &ids)], &[])
}

/// The model before the correction, from the corrected summary.
fn old_model(now: &AllocSummary) -> AllocSummary {
    let mut old = now.clone();
    for f in old.fns.values_mut() {
        f.frame = None;
        for s in &mut f.sites {
            if s.reclaim == ReclaimScope::FnReturn {
                s.reclaim = ReclaimScope::EnclosingLocus;
            }
        }
    }
    old
}

/// The leak sites of the program's own fns, now and before.
fn leaks(now: &AllocSummary) -> (Vec<String>, Vec<String>) {
    let own = |s: &AllocSummary, l: &LeakSite| s.is_own(&l.owner);
    let is: Vec<String> = now
        .leak_sites()
        .iter()
        .filter(|l| own(now, l))
        .map(|l| leak_key(now, l))
        .collect();
    let old = old_model(now);
    let was: Vec<String> = old
        .leak_sites()
        .iter()
        .filter(|l| own(&old, l))
        .map(|l| leak_key(&old, l))
        .collect();
    assert!(
        !was.iter().any(|s| s.ends_with("InCallersArena")),
        "the old model has no caller-arena rule"
    );
    (was, is)
}

/// The dump's lines of one fn, from its `fn` line to the next, each
/// site by its ordinal (`site_keys::stable_dump`).
fn fn_block(dump: &str, name: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut inside = false;
    for l in stable_dump(dump).lines() {
        if let Some(rest) = l.strip_prefix("fn ") {
            inside = rest.split_whitespace().next() == Some(name);
        }
        if inside && !l.is_empty() {
            out.push(l.split_whitespace().collect::<Vec<_>>().join(" "));
        }
    }
    out
}

#[test]
fn the_boundary_is_relative_to_the_loop() {
    assert!(
        ReclaimScope::FnReturn.accumulates_in_loop(LoopAt::OwnBody),
        "a fn's return ends no iteration of its own loop"
    );
    assert!(
        !ReclaimScope::FnReturn.accumulates_in_loop(LoopAt::Caller),
        "a fn's return ends each iteration of a caller's loop"
    );
    for at in [LoopAt::OwnBody, LoopAt::Caller] {
        assert!(ReclaimScope::EnclosingLocus.accumulates_in_loop(at));
        assert!(!ReclaimScope::AfterBusDispatch.accumulates_in_loop(at));
    }
}

/// Both loop shapes a caller writes — a `for` over a collection and a
/// `while` with a counter — around a call: a scratch-local fn's local
/// allocation is reclaimed at its return, inside the iteration (no
/// verdict moves, its column does); a caller-arena fn's lands in `run`'s
/// arena and accumulates (it appears). `Row` holds an array, so it is not
/// a plain record and `shout_row` taking one stays on its caller's arena
/// (a plain record param would not, GH #2090:
/// `a_plain_record_param_is_reclaimed_at_return`).
#[test]
fn both_caller_loop_shapes() {
    let src = r#"
        type Row { text: String; pad: [Int; 2] = [0, 0]; }
        @form(vec) locus Rows { capacity { heap items of Row; } }
        fn shout(s: String) -> Int { let t = s + "!"; return len(t); }
        fn shout_row(r: Row) -> Int { let t = r.text + "!"; return len(t); }
        locus App {
            params { rows: Rows = Rows { }; n: Int = 3; total: Int = 0; }
            run() {
                for r in self.rows.items { self.total = self.total + shout(r.text) + shout_row(r); }
                let mut i = 0;
                while i < self.n { self.total = self.total + shout("x") + shout_row(Row { text: "y" }); i = i + 1; }
            }
        }
        fn main() { App { }; }
    "#;
    let now = summarize(src);
    let dump = now.render();
    assert_eq!(
        fn_block(&dump, "shout"),
        [
            "fn shout [invoked-unboundedly, scratch-local]",
            "alloc string-concat local once-per-invocation reclaim@fn-return #1",
            "call <unresolved: len> loop_depth=0 result=escaping=return",
        ]
    );
    assert_eq!(
        fn_block(&dump, "shout_row"),
        [
            "fn shout_row [invoked-unboundedly]",
            "alloc string-concat local ACCUMULATES-UNBOUNDED reclaim@locus-dissolve #1 <-- LEAK",
            "call <unresolved: len> loop_depth=0 result=escaping=return",
        ]
    );
    let (was, is) = leaks(&now);
    let appear: Vec<&String> = is.iter().filter(|s| !was.contains(s)).collect();
    assert_eq!(appear, ["shout_row StringConcat #1 InCallersArena"]);
    assert!(
        was.iter().all(|s| is.contains(s)),
        "nothing goes: {was:?} -> {is:?}"
    );
    // Each shape alone repeats the call.
    for (shape, body) in [
        ("for", "for r in self.rows.items { self.total = self.total + shout_row(r); }"),
        ("while", "let mut i = 0; while i < self.n { self.total = self.total + shout_row(Row { text: \"y\" }); i = i + 1; }"),
    ] {
        let src = format!(
            r#"
            type Row {{ text: String; pad: [Int; 2] = [0, 0]; }}
            @form(vec) locus Rows {{ capacity {{ heap items of Row; }} }}
            fn shout_row(r: Row) -> Int {{ let t = r.text + "!"; return len(t); }}
            locus App {{ params {{ rows: Rows = Rows {{ }}; n: Int = 3; total: Int = 0; }} run() {{ {body} }} }}
            fn main() {{ App {{ }}; }}
            "#
        );
        let (_, is) = leaks(&summarize(&src));
        assert!(is.iter().any(|s| s.starts_with("shout_row StringConcat") && s.ends_with("InCallersArena")), "{shape}: {is:?}");
    }
    // A loop whose trip count is a constant bounds the accumulation.
    let bounded = r#"
        type Row { text: String; pad: [Int; 2] = [0, 0]; }
        fn shout_row(r: Row) -> Int { let t = r.text + "!"; return len(t); }
        locus App { params { total: Int = 0; } run() { let mut i = 0; while i < 100 { self.total = self.total + shout_row(Row { text: "y" }); i = i + 1; } } }
        fn main() { App { }; }
    "#;
    let (_, is) = leaks(&summarize(bounded));
    assert!(
        !is.iter().any(|s| s.starts_with("shout_row StringConcat")),
        "{is:?}"
    );
}

/// The fn's own loop: a scratch-local fn's in-loop local accumulates
/// until the fn returns, bounded by the activation, as a method's is
/// (it goes). So does the value it returns, built in that loop (GH
/// #1490, C2): each iteration's value supersedes the last and dies with
/// the subregion, and the one returned leaves the fn once per call —
/// here once, from `run`'s body outside its loop (it goes too).
#[test]
fn the_fns_own_loop() {
    let src = r#"
        fn pad(n: Int) -> String {
            let mut s = "";
            let mut i = 0;
            while i < n { s = s + "ab" + to_string(i); i = i + 1; }
            return s;
        }
        locus App { params { n: Int = 3; } run() { let x = pad(self.n); println(x); } }
        fn main() { App { }; }
    "#;
    let now = summarize(src);
    assert_eq!(
        fn_block(&now.render(), "pad"),
        [
            "fn pad [scratch-local]",
            "loop while depth=0 #1",
            "alloc string-concat escaping=return once-per-invocation reclaim@locus-dissolve #1",
            "alloc string-concat local per-iteration-reclaim reclaim@fn-return #2",
            "call <unresolved: to_string> loop_depth=1 result=local",
        ]
    );
    let (was, is) = leaks(&now);
    assert_eq!(
        was,
        [
            "pad StringConcat #1 InUnboundedLoop",
            "pad StringConcat #2 InUnboundedLoop"
        ]
    );
    assert!(is.is_empty(), "{is:?}");
}

/// Escaping returns: a scratch-local fn's return value is deep-copied
/// into its caller's arena and keeps its verdict; consumed inside another
/// scratch-local fn it dies with that fn's subregion (it goes).
#[test]
fn escaping_returns() {
    let src = r#"
        fn tag(s: String) -> String { return "<" + s + ">"; }
        fn wrap(s: String) -> Int { let t = tag(s); return len(t); }
        locus App {
            params { n: Int = 3; total: Int = 0; last: String = ""; }
            run() {
                let mut i = 0;
                while i < self.n { self.total = self.total + wrap("x"); self.last = tag("y"); i = i + 1; }
            }
        }
        fn main() { App { }; }
    "#;
    let now = summarize(src);
    let (was, is) = leaks(&now);
    // `tag` is called from `run` (its value lands in run's arena) and
    // from `wrap` (in wrap's subregion): `run` alone still accumulates
    // it, so it stays.
    assert_eq!(was, is);
    assert!(
        is.iter()
            .any(|s| s.starts_with("tag StringConcat") && s.ends_with("InvokedUnboundedly")),
        "{is:?}"
    );
    // Consumed only inside `wrap`, it goes.
    let inner = src.replace("self.last = tag(\"y\"); ", "");
    let now = summarize(&inner);
    let (was, is) = leaks(&now);
    assert!(
        was.iter()
            .any(|s| s.starts_with("tag StringConcat") && s.ends_with("InvokedUnboundedly")),
        "{was:?}"
    );
    assert!(!is.iter().any(|s| s.starts_with("tag ")), "{is:?}");
    // The local temporary inside the return value's concat is `wrap`'s
    // subregion's either way.
    assert!(fn_block(&now.render(), "tag")
        .iter()
        .any(|l| l.contains("local") && l.contains("reclaim@fn-return")));
}

/// A store to `self` and a bus payload keep their boundaries: neither
/// can be written in a scratch-local fn, and the method or hook they are
/// written in keeps its verdict.
#[test]
fn stores_and_bus_payloads() {
    let src = r#"
        type Msg { text: String; }
        locus App {
            params { n: Int = 3; last: String = ""; }
            fn keep(s: String) { self.last = s + "!"; }
            bus { publish "out" of type Msg; }
            run() {
                let mut i = 0;
                while i < self.n { self.keep("x"); "out" <- Msg { text: "m" + to_string(i) }; i = i + 1; }
            }
        }
        fn main() { App { }; }
    "#;
    let now = summarize(src);
    let dump = now.render();
    assert_eq!(
        fn_block(&dump, "App::keep"),
        [
            "fn App::keep [invoked-unboundedly]",
            // GH #1490 (step 4): a concatenation stored whole into a
            // field names the field, as a struct literal's store does.
            "alloc string-concat escaping=self-store per-iteration-reclaim reclaim@locus-dissolve #1 ->self.last",
        ]
    );
    assert_eq!(dump, old_model(&now).render(), "nothing here moves");
    let run = fn_block(&dump, "App::run");
    assert!(
        run.iter().any(|l| l.contains("escaping=bus-send")
            && l.contains("per-iteration-reclaim")
            && l.contains("reclaim@bus-dispatch")),
        "{run:?}"
    );
    assert!(
        !now.fns
            .values()
            .any(|f| matches!(f.frame, Some(Frame::ScratchLocal { .. }))),
        "no fn here is scratch-local"
    );
    let (was, is) = leaks(&now);
    assert_eq!(was, is);
}

/// A recursive scratch-local fn and one whose call leaves the class (an
/// unresolved callee) keep the old answer: the hole's conservative one.
#[test]
fn recursive_and_unresolved_callees() {
    let src = r#"
        fn rep(n: Int) -> String {
            if n <= 0 { return ""; }
            let mut s = "";
            let mut i = 0;
            while i < n { s = s + "x" + to_string(i); i = i + 1; }
            return s + rep(n - 1);
        }
        fn stamp(n: Int) -> String {
            let mut s = "";
            let mut i = 0;
            while i < n { s = s + "x" + (std::io::fs::read_file("/etc/hostname") or ""); i = i + 1; }
            return s;
        }
        locus App { params { n: Int = 3; } run() { println(rep(self.n) + stamp(self.n)); } }
        fn main() { App { }; }
    "#;
    let now = summarize(src);
    let rep = &now.fns[now.resolve(None, "rep").unwrap()];
    assert_eq!(rep.frame, Some(Frame::ScratchLocal { recursive: true }));
    assert!(!rep.frees_at_return());
    let stamp = &now.fns[now.resolve(None, "stamp").unwrap()];
    assert_eq!(
        stamp.frame,
        Some(Frame::CallersArena),
        "a call outside the class demotes the fn, as lowering's row does"
    );
    let dump = now.render();
    assert_eq!(
        fn_block(&dump, "rep")[0],
        "fn rep [scratch-local, recursive]"
    );
    for f in ["rep", "stamp"] {
        let block = fn_block(&dump, f);
        assert!(
            !block.iter().any(|l| l.contains("reclaim@fn-return")),
            "{f}: {block:?}"
        );
        assert!(
            block
                .iter()
                .any(|l| l.contains(" local ") && l.ends_with("<-- LEAK")),
            "{f}: {block:?}"
        );
    }
    let (was, is) = leaks(&now);
    assert_eq!(was, is);
}

/// Both members of a mutual recursion cycle keep the conservative
/// boundary; a sibling without recursion can reclaim at its return.
#[test]
fn mutually_recursive_frames_keep_the_conservative_boundary() {
    let src = r#"
        fn first(n: Int) -> Int {
            if n <= 0 { return 0; }
            let text = "first-" + to_string(n);
            return len(text) + second(n - 1);
        }
        fn second(n: Int) -> Int {
            if n <= 0 { return 0; }
            let text = "second-" + to_string(n);
            return len(text) + first(n - 1);
        }
        fn leaf(n: Int) -> Int { let text = "leaf-" + to_string(n); return len(text); }
        locus App { run() { println(first(3) + leaf(3)); } }
        fn main() { App { }; }
    "#;
    let now = summarize(src);
    for name in ["first", "second"] {
        let row = &now.fns[now.resolve(None, name).unwrap()];
        assert_eq!(
            row.frame,
            Some(Frame::ScratchLocal { recursive: true }),
            "{name}"
        );
        assert!(!row.frees_at_return());
        assert!(row
            .sites
            .iter()
            .any(|s| s.escape == hale_types::alloc_summary::Escape::Local));
        assert!(row
            .sites
            .iter()
            .all(|s| s.reclaim != ReclaimScope::FnReturn));
    }
    let leaf = &now.fns[now.resolve(None, "leaf").unwrap()];
    assert!(leaf.frees_at_return());
    assert!(leaf
        .sites
        .iter()
        .any(|s| s.reclaim == ReclaimScope::FnReturn));
}

/// A locus instantiated in a caller-arena fn run once per iteration is
/// not a value in the caller's arena: its instance's arena is its own,
/// and the fn's dissolve frame destroys it (`std::io::tcp`'s
/// `__handle_one_connection` is the shape). A value literal beside it is.
#[test]
fn a_locus_instance_is_not_in_the_callers_arena() {
    let src = r#"
        type Row { text: String; pad: [Int; 2] = [0, 0]; }
        locus Conn { params { fd: Int = 0; } }
        fn handle(fd: Int, r: Row) -> Int { let c = Conn { fd: fd }; let p = Row { text: r.text }; return len(p.text); }
        locus App { params { n: Int = 3; t: Int = 0; } run() { let mut i = 0; while i < self.n { self.t = self.t + handle(i, Row { text: "r" }); i = i + 1; } } }
        fn main() { App { }; }
    "#;
    let (_, is) = leaks(&summarize(src));
    assert!(
        !is.iter().any(|s| s.contains("StructLit(\"Conn\")")),
        "{is:?}"
    );
    assert!(
        is.iter()
            .any(|s| s.starts_with("handle StructLit(\"Row\")") && s.ends_with("InCallersArena")),
        "{is:?}"
    );
}

/// GH #2090: a fn taking a plain record (scalars, Strings, `bounded`
/// lists and plain records, literal defaults) and building one is
/// scratch-local: its allocations are reclaimed at its return, so a
/// caller's unbounded loop around it accumulates nothing. One that writes
/// into its record parameter's list stays on its caller's arena (the
/// parameter is the caller's value, passed by reference).
#[test]
fn a_plain_record_param_is_reclaimed_at_return() {
    let src = r#"
        type Tag { name: String = ""; }
        type Row { text: String = ""; tags: bounded[Tag; 4]; }
        fn shout_row(r: Row) -> Int {
            let mut v = Row { text: r.text + "!" };
            v.tags = r.tags;
            v.tags.push(Tag { name: r.text + "?" }) or discard;
            return len(v.text) + v.tags.count();
        }
        fn fill(r: Row) -> Int { r.tags.push(Tag { name: r.text + "?" }) or discard; return r.tags.count(); }
        locus App { params { n: Int = 3; t: Int = 0; } run() { let mut i = 0; while i < self.n { self.t = self.t + shout_row(Row { text: "y" }) + fill(Row { text: "z" }); i = i + 1; } } }
        fn main() { App { }; }
    "#;
    let now = summarize(src);
    let dump = now.render();
    assert_eq!(
        fn_block(&dump, "shout_row")[0],
        "fn shout_row [invoked-unboundedly, scratch-local]"
    );
    assert!(
        fn_block(&dump, "fill")[0].starts_with("fn fill [")
            && !fn_block(&dump, "fill")[0].contains("scratch-local"),
        "{dump}"
    );
    let (_, is) = leaks(&now);
    assert!(!is.iter().any(|s| s.starts_with("shout_row")), "{is:?}");
    assert!(
        is.iter()
            .any(|s| s.starts_with("fill ") && s.ends_with("InCallersArena")),
        "{is:?}"
    );
}

/// The advisory says where a caller-arena allocation goes.
#[test]
fn the_callers_arena_wording() {
    let src = r#"
        type Row { text: String; pad: [Int; 2] = [0, 0]; }
        fn shout_row(r: Row) -> Int { let t = r.text + "!"; return len(t); }
        locus App { params { n: Int = 3; t: Int = 0; } run() { let mut i = 0; while i < self.n { self.t = self.t + shout_row(Row { text: "y" }); i = i + 1; } } }
        fn main() { App { }; }
    "#;
    let mut program = hale_syntax::parse_source(src).expect("parse");
    let ids = hale_types::snapshot::mint([("app.hl", &mut program)], &[]);
    let summary = summarize_identified(&[(&program, &ids)], &[]);
    let diags =
        hale_types::alloc_summary::unbounded_alloc_diags(&summary, &[&program], &ids, &[], true);
    let msgs: Vec<&str> = diags
        .iter()
        .map(|d| d.message.as_str())
        .filter(|m| m.contains("shout_row"))
        .collect();
    assert_eq!(msgs.len(), 1, "{msgs:?}");
    assert!(
        msgs[0].starts_with(
            "unbounded allocation: this string-concat in `shout_row` lands in its caller's arena — \
             `shout_row` has no scratch of its own, so its return does not reclaim it — and \
             `shout_row` runs once per iteration of an unbounded loop in a long-lived frame"
        ),
        "{}",
        msgs[0]
    );
}

// --- per target -----------------------------------------------------------

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap()
}

/// The corpus fixtures, the `tests/hale` programs and the DNA seeds.
fn targets() -> Vec<String> {
    let root = root();
    let mut out = Vec::new();
    let mut push_dir = |dir: &str, keep: &dyn Fn(&Path) -> bool| {
        for e in std::fs::read_dir(root.join(dir)).unwrap() {
            let p = e.unwrap().path();
            if keep(&p) {
                out.push(p.strip_prefix(&root).unwrap().to_string_lossy().to_string());
            }
        }
    };
    push_dir("crates/hale-codegen/tests/fixtures/examples", &|p| {
        p.is_dir()
    });
    push_dir("tests/hale", &|p| p.to_string_lossy().ends_with("_test.hl"));
    push_dir("dna", &|p| {
        p.is_dir() && !p.ends_with("tests") && hale_corpus::holds_hl(p)
    });
    // the host's verb program, a seed inside the host's (GH #1490)
    out.push("dna/host/verb".to_string());
    out.sort();
    out
}

fn over_target<T: Send>(
    target: &str,
    f: impl FnOnce(&Snapshot, &AllocSummary) -> T + Send,
) -> Option<T> {
    let path = root().join(target);
    std::thread::scope(|s| {
        std::thread::Builder::new()
            .stack_size(256 << 20)
            .spawn_scoped(s, move || {
                let config = Config::check(path.is_dir(), false);
                let snap = Snapshot::load(&path, LoadMode::WholeSeed, &Disk, config).ok()?;
                let summary = snap.demand_alloc_summary().ok()?;
                Some(f(&snap, summary))
            })
            .unwrap()
            .join()
            .unwrap()
    })
}

/// The summary's frame is lowering's row: over every target, the free
/// fns whose frame is scratch-local are the summary's free fns the
/// lowering view's `alloc_routing` calls scratch-local (`main` aside,
/// which lowering never lowers as a free fn).
#[test]
fn the_frame_is_lowerings_row() {
    let mut marked = 0;
    for t in targets() {
        let Some((column, row)) = over_target(&t, |snap, now| {
            let view = snap.demand_lowering().ok()?;
            let column: BTreeSet<String> = now
                .fns
                .values()
                .filter(|f| matches!(f.frame, Some(Frame::ScratchLocal { .. })))
                .map(|f| f.key.fn_name.clone())
                .collect();
            let row: BTreeSet<String> = now
                .fns
                .keys()
                .filter(|k| {
                    k.locus.is_none()
                        && k.fn_name != "main"
                        && view.alloc_routing.is_scratch_local(&k.fn_name)
                })
                .map(|k| k.fn_name.clone())
                .collect();
            Some((column, row))
        })
        .flatten() else {
            continue;
        };
        assert_eq!(column, row, "{t}: the column and lowering's row disagree");
        marked += column.len();
    }
    assert!(marked > 0, "the targets hold scratch-local fns");
}

/// Per target, what the correction moves in the program's own fns: the
/// leak sites that go (each a site of a fn that frees at return, or a
/// value returned into one), the ones that appear (each in a caller's
/// arena), the ones whose reason moves (a value a fn that frees at
/// return builds in its own loop and returns: its superseded values die
/// with the subregion, so it stays a leak only as the one value per call
/// a long-lived caller keeps — `InUnboundedLoop` to `InvokedUnboundedly`,
/// GH #1490 C2), and the dump's lines that move: a fn's tag
/// (`scratch-local`), a site's reclaim column alone (`reclaim@fn-return`),
/// a site's verdict.
#[derive(Debug, Default, PartialEq)]
struct Moved {
    gone: usize,
    appear: usize,
    reasons: usize,
    tags: usize,
    reclaim: usize,
    verdicts: usize,
}

/// The dump's moved lines, by class (tags, reclaim column, verdict).
fn dump_moves(old: &str, now: &str) -> (usize, usize, usize) {
    assert_eq!(
        old.lines().count(),
        now.lines().count(),
        "the dump keeps its shape"
    );
    let norm = |s: &str| {
        s.replace("reclaim@locus-dissolve", "R")
            .replace("reclaim@fn-return", "R")
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
    };
    let (mut tags, mut reclaim, mut verdicts) = (0, 0, 0);
    for (o, n) in old.lines().zip(now.lines()).filter(|(o, n)| o != n) {
        if o.starts_with("fn ") {
            assert!(
                n.contains("scratch-local"),
                "a fn line moves only by its frame: {o} -> {n}"
            );
            tags += 1;
        } else if o.trim_start().starts_with("alloc ") && norm(o) == norm(n) {
            assert!(
                n.contains("reclaim@fn-return") && o.contains("reclaim@locus-dissolve"),
                "{o} -> {n}"
            );
            reclaim += 1;
        } else {
            assert!(
                o.trim_start().starts_with("alloc "),
                "only a fn's tag and its sites move: {o} -> {n}"
            );
            verdicts += 1;
        }
    }
    (tags, reclaim, verdicts)
}

fn moved(target: &str) -> Option<Moved> {
    over_target(target, |_, now| {
        let (tags, reclaim, verdicts) = dump_moves(&old_model(now).render(), &now.render());
        let (was, is) = leaks(now);
        let frees: BTreeSet<String> = now
            .fns
            .values()
            .filter(|f| f.frees_at_return())
            .map(|f| f.key.display())
            .collect();
        // A reason move: the same site, in-loop before, once per call now.
        let moved_reason = |s: &String| {
            s.strip_suffix(" InvokedUnboundedly").is_some_and(|k| {
                was.contains(&format!("{k} InUnboundedLoop"))
                    && !is.contains(&format!("{k} InUnboundedLoop"))
            })
        };
        let reasons: Vec<&String> = is
            .iter()
            .filter(|s| !was.contains(s) && moved_reason(s))
            .collect();
        for s in &reasons {
            let owner = s.split_whitespace().next().unwrap();
            assert!(
                frees.contains(owner),
                "{target}: {s} moves its reason, and its fn does not free at return"
            );
        }
        let reason_was = |s: &String| {
            reasons.iter().any(|r| {
                r.strip_suffix(" InvokedUnboundedly")
                    .is_some_and(|k| *s == format!("{k} InUnboundedLoop"))
            })
        };
        let gone: Vec<&String> = was
            .iter()
            .filter(|s| !is.contains(s) && !reason_was(s))
            .collect();
        let appear: Vec<&String> = is
            .iter()
            .filter(|s| !was.contains(s) && !moved_reason(s))
            .collect();
        for s in &appear {
            assert!(
                s.ends_with("InCallersArena"),
                "{target}: {s} appears for another reason"
            );
        }
        let callers: BTreeMap<String, BTreeSet<String>> =
            now.fns.values().fold(BTreeMap::new(), |mut m, f| {
                for c in &f.calls {
                    if let hale_types::alloc_summary::Callee::Resolved(k) = &c.callee {
                        m.entry(k.display()).or_default().insert(f.key.display());
                    }
                }
                m
            });
        for s in &gone {
            let owner = s.split_whitespace().next().unwrap();
            assert!(
                frees.contains(owner)
                    || callers
                        .get(owner)
                        .is_some_and(|cs| cs.iter().any(|c| frees.contains(c))),
                "{target}: {s} goes, and neither it nor a caller frees at return"
            );
        }
        Moved {
            gone: gone.len(),
            appear: appear.len(),
            reasons: reasons.len(),
            tags,
            reclaim,
            verdicts,
        }
    })
}

/// The targets whose leak sites or dump move, and how; every other
/// target's stay where they were.
#[test]
fn per_target_moves() {
    let mut moves = Vec::new();
    for t in targets() {
        let Some(m) = moved(&t) else { continue };
        if m != Moved::default() {
            let reasons = if m.reasons > 0 {
                format!(", {} move their reason", m.reasons)
            } else {
                String::new()
            };
            moves.push(format!(
                "{t}: {} go, {} appear{reasons}; dump {} tags, {} reclaim, {} verdicts",
                m.gone, m.appear, m.tags, m.reclaim, m.verdicts
            ));
        }
    }
    assert_eq!(moves, PINNED);
}

/// `factory_field_owner_test` loses `churn`'s in-loop
/// temporary; `dna/host` loses one of its own fns' sites and gains the
/// caller-arena sites of what its body reaches, `Host::run`'s tick
/// (`exit_code` → `alive`) among them. Its one-shot verbs are the verb
/// program's since GH #1490 (`dna/host/verb`), which runs to exit and
/// has no leak site on either side: it moves its dump alone. Every other
/// target moves its dump's tags and reclaim columns alone.
///
/// GH #1490 (C2) adds the scratch-local accumulators — a value built in
/// the fn's own loop and returned — to what the frame decides:
/// `factory_field_owner_test`'s `churn` result also goes (its caller's
/// loop is const-bounded), and in `dna/host` one more goes (dna/core's
/// `words_in_both`) and one moves its reason (`env_words`' result, kept
/// once per call by a long-lived caller; `magnitude_facets`', the other
/// before the split, is verb code the body no longer reaches, and the
/// verb program has no leak site to move); one more of the body's dump
/// verdicts and nine of the verb program's move with them.
///
/// `docs-server` and `http-hello` serve their `on_connection` callback
/// from `std::io::tcp::Listener`, which is the TCP connection substrate's
/// since it left the copy: the callback runs in a per-connection child,
/// so its sites are once per invocation with the frames or without, and
/// no verdict moves (13 and 7 did while the copy's connection helper,
/// freeing at return, was the callback's caller).
///
/// `api_positional_test` (2026-11-14) moves two of its codec's verdicts,
/// as the other programs that call the api codec themselves do
/// (`api_codec_call_test`, `api_decimal_field_test`, ...), and
/// `api_map_wrong_kind_test` (GH #1944) one of its wire maps' codecs.
///
/// `tail_value_returns_test` (GH #1940) is a new target: four fns hand a
/// record or a String back through a tail `match`, `if` or block, whose
/// tags the dump moves into the caller's arena as every returned value's.
///
/// `check_build_parity_shapes_test` (GH #1967, #1968, #1970) is a new
/// target, the same shape: one tag of a value it hands back to its caller
/// moves into the caller's arena; no leak site goes or appears.
///
/// `ends_with_own_fn_test` (GH #1995 S3) is a new target, the same
/// shape: one tag moves into the caller's arena; no leak site goes or
/// appears.
///
/// `bus_wire_type_set_test` (GH #1951 item 4) is a new target, the same
/// shape: one tag of a value one of its fns hands back moves into the
/// caller's arena; no leak site goes or appears.
///
/// `open_slices_test` (GH #1995 S1) is a new target, the same shape: one
/// tag of a value its locus method hands back moves into the caller's
/// arena; no leak site goes or appears.
///
/// `byte_literals_test` (GH #1995 S6) is a new target, the same shape:
/// one tag of a value one of its fns hands back moves into the caller's
/// arena; no leak site goes or appears.
///
/// `dna/api`'s habitat organizations list (organization_list.hl) adds
/// three fns that free at return (`organization_name_ok`,
/// `organizations_origin`, `with_organizations`): three more tags and six
/// more sites reclaimed at return; no leak site goes or appears.
///
/// GH #1758: the core's named-habitat resolver (`local_habitat_dir` now
/// picks the habitat's directory through `habitat_dir_of`, which hands its
/// joined path back to the caller, and the teardown guard's
/// `developer_habitat_projects`, which joins one line per habitat in a loop)
/// leaves five fns of the core that freed at return no longer doing so and
/// nine sites fewer reclaimed at return, in every target over the core; the
/// host's one-shot verb program judges 17 more sites, the new fns' among
/// them. No leak site goes or appears.
///
/// `string_len_test` (GH #1947) is a new target: two of its loops'
/// temporaries go, each in a fn that frees at return (the check above
/// holds every site that goes to that), and three tags of values its fns
/// hand back move into the caller's arena; no leak site appears.
///
/// `freed_keywords_test` (F.47) is a new target: six tags of the values
/// its fns hand back move into the caller's arena; no leak site goes or
/// appears.
///
/// `module_is_a_name_test` (F.57) is a new target: two tags of values its
/// fns hand back move into the caller's arena; no leak site goes or
/// appears.
///
/// `mode_is_a_name_test` (F.61) is a new target: one tag of a value its
/// fns hand back moves into the caller's arena; no leak site goes or
/// appears.
///
/// `crypto_slhdsa_test` (SLH-DSA) is a new target the same way: one tag
/// of a value its fns hand back; no leak site goes or appears.
///
/// `crypto_lms_test` (LMS/HSS verification, F.67) is a new target with
/// no tag and no leak site going or appearing: its `main`'s loop reads 4
/// verdicts, as `crypto_sha256_stream_test`'s does 5.
/// GH #2090 widened the scratch-local class to plain records (taken and
/// built, not returned) and the `bounded` builtins on a fn's own locals, so
/// more fns free at return: every DNA target and the API, JSON and record
/// test programs gain `reclaim@fn-return` sites and tags, and the targets
/// new to this list join on those columns alone. No leak site goes or
/// appears anywhere (the `go` counts are the ones above); `dna/host` reads
/// 4 verdicts where it read 2 and `dna/host/verb` 1462 where it read 1478 —
/// sites the old model judged in their locus that a scratch-local fn's
/// return now reclaims, and in-loop sites of fns now freeing at return.
/// GH #2121's `u64_arith_test`, `u64_codec_test` and `u64_violation_test`
/// are new targets on those columns alone: tags of values their fns hand
/// back, and their codecs' and helpers' fns freeing at return; no leak
/// site goes or appears. GH #2131's `units_u64_violation_test` is one
/// more, as `u64_violation_test` is: the tag of the source text its fn
/// hands back. GH #2132's `fixed_int_arith_test` and
/// `fixed_int_violation_test` are new targets on the tag column alone, the
/// same way, and so is GH #2162's `fixed_int_wide_sum_test`.
/// GH #2240: an insert into a growing form a call builds as a `let`-bound
/// literal and drops is reclaimed at the call's return, the form's
/// dissolve, so each such site reads `reclaim@fn-return` on the reclaim
/// column (the old model put every one back in its locus): 142 more in
/// the core, `dna/organism`, `dna/organization_source` and `dna/ui`, 144
/// in `dna/api`, `dna/operations` and `dna/organization_runtime`, 146 in
/// `dna/host` and `dna/host/verb`, six in `chains_tranche2_test`, two in
/// `identities_and_ranges_test`, and the
/// targets `fixed_int_storage_test`, `or_substitute_interface_test` and
/// `type_alias_test` join on that column alone. No leak site goes or
/// appears.
const PINNED: &[&str] = &[
    "crates/hale-codegen/tests/fixtures/examples/09-functions: 0 go, 0 appear; dump 3 tags, 0 reclaim, 0 verdicts",
    "crates/hale-codegen/tests/fixtures/examples/23-ranges: 0 go, 0 appear; dump 2 tags, 0 reclaim, 0 verdicts",
    "crates/hale-codegen/tests/fixtures/examples/24-default-params: 0 go, 0 appear; dump 2 tags, 0 reclaim, 0 verdicts",
    "crates/hale-codegen/tests/fixtures/examples/27-strings: 0 go, 0 appear; dump 2 tags, 1 reclaim, 0 verdicts",
    "crates/hale-codegen/tests/fixtures/examples/28-to-string: 0 go, 0 appear; dump 2 tags, 5 reclaim, 0 verdicts",
    "crates/hale-codegen/tests/fixtures/examples/29-helpers: 0 go, 0 appear; dump 1 tags, 0 reclaim, 0 verdicts",
    "crates/hale-codegen/tests/fixtures/examples/46-fn-arenas: 0 go, 0 appear; dump 1 tags, 3 reclaim, 0 verdicts",
    "crates/hale-codegen/tests/fixtures/examples/65-hashmap-anchor-churn: 0 go, 0 appear; dump 1 tags, 0 reclaim, 0 verdicts",
    "crates/hale-codegen/tests/fixtures/examples/74-effect-contracts: 0 go, 0 appear; dump 7 tags, 0 reclaim, 0 verdicts",
    "crates/hale-codegen/tests/fixtures/examples/90-unowned-literal-positions: 0 go, 0 appear; dump 1 tags, 2 reclaim, 0 verdicts",
    "crates/hale-codegen/tests/fixtures/examples/92-build-an-api: 0 go, 0 appear; dump 7 tags, 14 reclaim, 0 verdicts",
    "crates/hale-codegen/tests/fixtures/examples/docs-server: 0 go, 0 appear; dump 4 tags, 9 reclaim, 0 verdicts",
    "crates/hale-codegen/tests/fixtures/examples/multi-file-seed: 0 go, 0 appear; dump 2 tags, 1 reclaim, 0 verdicts",
    "dna/api: 1 go, 0 appear, 1 move their reason; dump 755 tags, 2499 reclaim, 1 verdicts",
    "dna/core: 0 go, 0 appear; dump 516 tags, 1484 reclaim, 0 verdicts",
    "dna/host: 2 go, 0 appear; dump 728 tags, 1867 reclaim, 4 verdicts",
    "dna/host/verb: 0 go, 0 appear; dump 728 tags, 1605 reclaim, 1793 verdicts",
    "dna/oidc: 0 go, 0 appear; dump 2 tags, 0 reclaim, 0 verdicts",
    "dna/operations: 0 go, 0 appear; dump 609 tags, 1719 reclaim, 0 verdicts",
    "dna/organism: 0 go, 0 appear; dump 534 tags, 1506 reclaim, 0 verdicts",
    "dna/organization_runtime: 0 go, 0 appear; dump 609 tags, 1719 reclaim, 0 verdicts",
    "dna/organization_source: 0 go, 0 appear; dump 516 tags, 1484 reclaim, 0 verdicts",
    "dna/reflexes: 0 go, 0 appear; dump 23 tags, 27 reclaim, 0 verdicts",
    "dna/ui: 1 go, 0 appear, 1 move their reason; dump 518 tags, 1483 reclaim, 1 verdicts",
    "tests/hale/accept_interface_fallible_test.hl: 0 go, 0 appear; dump 1 tags, 0 reclaim, 0 verdicts",
    "tests/hale/api_bearer_roles_test.hl: 0 go, 0 appear; dump 3 tags, 41 reclaim, 0 verdicts",
    "tests/hale/api_big_reply_test.hl: 0 go, 0 appear; dump 1 tags, 20 reclaim, 0 verdicts",
    "tests/hale/api_binding_run_test.hl: 0 go, 0 appear; dump 2 tags, 0 reclaim, 0 verdicts",
    "tests/hale/api_binding_test.hl: 0 go, 0 appear; dump 2 tags, 28 reclaim, 0 verdicts",
    "tests/hale/api_codec_call_test.hl: 0 go, 0 appear; dump 3 tags, 4 reclaim, 0 verdicts",
    "tests/hale/api_codec_import_test.hl: 0 go, 0 appear; dump 2 tags, 2 reclaim, 0 verdicts",
    "tests/hale/api_context_test.hl: 0 go, 0 appear; dump 2 tags, 49 reclaim, 0 verdicts",
    "tests/hale/api_decimal_field_test.hl: 0 go, 0 appear; dump 0 tags, 0 reclaim, 2 verdicts",
    "tests/hale/api_encode_linear_test.hl: 0 go, 0 appear; dump 2 tags, 3 reclaim, 0 verdicts",
    "tests/hale/api_enum_field_test.hl: 0 go, 0 appear; dump 1 tags, 0 reclaim, 0 verdicts",
    "tests/hale/api_json_value_test.hl: 0 go, 0 appear; dump 1 tags, 0 reclaim, 2 verdicts",
    "tests/hale/api_map_field_test.hl: 0 go, 0 appear; dump 5 tags, 26 reclaim, 0 verdicts",
    "tests/hale/api_map_wrong_kind_test.hl: 0 go, 0 appear; dump 13 tags, 22 reclaim, 3 verdicts",
    "tests/hale/api_optional_field_test.hl: 0 go, 0 appear; dump 1 tags, 2 reclaim, 0 verdicts",
    "tests/hale/api_patch_field_test.hl: 0 go, 0 appear; dump 3 tags, 3 reclaim, 0 verdicts",
    "tests/hale/api_positional_test.hl: 0 go, 0 appear; dump 0 tags, 0 reclaim, 2 verdicts",
    "tests/hale/api_roles_test.hl: 0 go, 0 appear; dump 4 tags, 42 reclaim, 0 verdicts",
    "tests/hale/api_roles_xseed_test.hl: 0 go, 0 appear; dump 2 tags, 38 reclaim, 0 verdicts",
    "tests/hale/api_serve_test.hl: 0 go, 0 appear; dump 3 tags, 27 reclaim, 0 verdicts",
    "tests/hale/api_sleep_loop_latency_test.hl: 0 go, 0 appear; dump 1 tags, 22 reclaim, 0 verdicts",
    "tests/hale/api_value_map_test.hl: 0 go, 0 appear; dump 2 tags, 6 reclaim, 0 verdicts",
    "tests/hale/block_string_test.hl: 0 go, 0 appear; dump 1 tags, 1 reclaim, 0 verdicts",
    "tests/hale/block_tail_return_test.hl: 0 go, 0 appear; dump 2 tags, 0 reclaim, 0 verdicts",
    "tests/hale/bounded_nested_copy_test.hl: 0 go, 0 appear; dump 1 tags, 5 reclaim, 0 verdicts",
    "tests/hale/bounded_part_result_push_test.hl: 0 go, 0 appear; dump 1 tags, 1 reclaim, 0 verdicts",
    "tests/hale/bus_wire_type_set_test.hl: 0 go, 0 appear; dump 1 tags, 0 reclaim, 0 verdicts",
    "tests/hale/byte_literals_test.hl: 0 go, 0 appear; dump 1 tags, 0 reclaim, 0 verdicts",
    "tests/hale/chains_tranche2_test.hl: 0 go, 0 appear; dump 1 tags, 6 reclaim, 0 verdicts",
    "tests/hale/check_build_parity_shapes_test.hl: 0 go, 0 appear; dump 1 tags, 0 reclaim, 0 verdicts",
    "tests/hale/codegen_gaps_test.hl: 0 go, 0 appear; dump 2 tags, 0 reclaim, 0 verdicts",
    "tests/hale/contextual_keywords_test.hl: 0 go, 0 appear; dump 3 tags, 0 reclaim, 0 verdicts",
    "tests/hale/crypto_lms_test.hl: 0 go, 0 appear; dump 0 tags, 0 reclaim, 4 verdicts",
    "tests/hale/crypto_sha256_stream_test.hl: 0 go, 0 appear; dump 0 tags, 0 reclaim, 5 verdicts",
    "tests/hale/crypto_slhdsa_test.hl: 0 go, 0 appear; dump 1 tags, 0 reclaim, 0 verdicts",
    "tests/hale/decorator_stack_test.hl: 0 go, 0 appear; dump 1 tags, 0 reclaim, 0 verdicts",
    "tests/hale/display_test.hl: 0 go, 0 appear; dump 5 tags, 0 reclaim, 0 verdicts",
    "tests/hale/dot_variant_patterns_test.hl: 0 go, 0 appear; dump 2 tags, 0 reclaim, 0 verdicts",
    "tests/hale/ends_with_own_fn_test.hl: 0 go, 0 appear; dump 1 tags, 0 reclaim, 0 verdicts",
    "tests/hale/factory_field_owner_test.hl: 2 go, 0 appear; dump 1 tags, 0 reclaim, 2 verdicts",
    "tests/hale/fixed_int_arith_test.hl: 0 go, 0 appear; dump 4 tags, 0 reclaim, 0 verdicts",
    "tests/hale/fixed_int_storage_test.hl: 0 go, 0 appear; dump 0 tags, 4 reclaim, 0 verdicts",
    "tests/hale/fixed_int_violation_test.hl: 0 go, 0 appear; dump 1 tags, 0 reclaim, 0 verdicts",
    "tests/hale/fixed_int_wide_sum_test.hl: 0 go, 0 appear; dump 1 tags, 0 reclaim, 0 verdicts",
    "tests/hale/float_ieee_compare_test.hl: 0 go, 0 appear; dump 2 tags, 0 reclaim, 0 verdicts",
    "tests/hale/float_widening_surfaces_test.hl: 0 go, 0 appear; dump 4 tags, 0 reclaim, 0 verdicts",
    "tests/hale/freed_keywords_test.hl: 0 go, 0 appear; dump 6 tags, 0 reclaim, 0 verdicts",
    "tests/hale/identities_and_ranges_test.hl: 0 go, 0 appear; dump 1 tags, 2 reclaim, 0 verdicts",
    "tests/hale/import_list_test.hl: 0 go, 0 appear; dump 1 tags, 1 reclaim, 0 verdicts",
    "tests/hale/imported_fn_value_test.hl: 0 go, 0 appear; dump 2 tags, 0 reclaim, 0 verdicts",
    "tests/hale/interface_fallible_test.hl: 0 go, 0 appear; dump 1 tags, 0 reclaim, 0 verdicts",
    "tests/hale/json_enum_field_test.hl: 0 go, 0 appear; dump 1 tags, 2 reclaim, 0 verdicts",
    "tests/hale/json_escape_runs_test.hl: 0 go, 0 appear; dump 4 tags, 0 reclaim, 0 verdicts",
    "tests/hale/json_lone_escapes_test.hl: 0 go, 0 appear; dump 1 tags, 2 reclaim, 0 verdicts",
    "tests/hale/let_block_scope_test.hl: 0 go, 0 appear; dump 5 tags, 0 reclaim, 0 verdicts",
    "tests/hale/literal_default_test.hl: 0 go, 0 appear; dump 1 tags, 0 reclaim, 0 verdicts",
    "tests/hale/local_place_value_test.hl: 0 go, 0 appear; dump 1 tags, 0 reclaim, 0 verdicts",
    "tests/hale/mode_is_a_name_test.hl: 0 go, 0 appear; dump 1 tags, 0 reclaim, 0 verdicts",
    "tests/hale/module_is_a_name_test.hl: 0 go, 0 appear; dump 2 tags, 0 reclaim, 0 verdicts",
    "tests/hale/open_slices_test.hl: 0 go, 0 appear; dump 1 tags, 0 reclaim, 0 verdicts",
    "tests/hale/optional_field_test.hl: 0 go, 0 appear; dump 1 tags, 2 reclaim, 0 verdicts",
    "tests/hale/or_substitute_interface_test.hl: 0 go, 0 appear; dump 0 tags, 1 reclaim, 0 verdicts",
    "tests/hale/process_stdin_test.hl: 0 go, 0 appear; dump 1 tags, 0 reclaim, 1 verdicts",
    "tests/hale/queued_self_cycle_test.hl: 0 go, 0 appear; dump 1 tags, 14 reclaim, 0 verdicts",
    "tests/hale/rest_fallback_body_copies_test.hl: 0 go, 0 appear; dump 1 tags, 2 reclaim, 0 verdicts",
    "tests/hale/rest_fallback_nested_test.hl: 0 go, 0 appear; dump 1 tags, 2 reclaim, 0 verdicts",
    "tests/hale/rest_fallback_self_test.hl: 0 go, 0 appear; dump 1 tags, 2 reclaim, 0 verdicts",
    "tests/hale/rest_fallback_test.hl: 0 go, 0 appear; dump 4 tags, 7 reclaim, 0 verdicts",
    "tests/hale/sigterm_drains_pinned_test.hl: 0 go, 0 appear; dump 1 tags, 21 reclaim, 0 verdicts",
    "tests/hale/sigterm_no_live_drain_reader_test.hl: 0 go, 0 appear; dump 3 tags, 13 reclaim, 0 verdicts",
    "tests/hale/sigterm_runs_drain_hook_test.hl: 0 go, 0 appear; dump 1 tags, 15 reclaim, 0 verdicts",
    "tests/hale/str_index_of_from_test.hl: 0 go, 0 appear; dump 1 tags, 0 reclaim, 0 verdicts",
    "tests/hale/string_append_test.hl: 0 go, 0 appear; dump 3 tags, 0 reclaim, 6 verdicts",
    "tests/hale/string_len_test.hl: 2 go, 0 appear; dump 5 tags, 3 reclaim, 2 verdicts",
    "tests/hale/tail_value_returns_test.hl: 0 go, 0 appear; dump 4 tags, 0 reclaim, 0 verdicts",
    "tests/hale/text_receiver_calls_test.hl: 0 go, 0 appear; dump 2 tags, 1 reclaim, 0 verdicts",
    "tests/hale/type_alias_test.hl: 0 go, 0 appear; dump 0 tags, 1 reclaim, 0 verdicts",
    "tests/hale/u64_arith_test.hl: 0 go, 0 appear; dump 2 tags, 2 reclaim, 0 verdicts",
    "tests/hale/u64_codec_test.hl: 0 go, 0 appear; dump 2 tags, 4 reclaim, 0 verdicts",
    "tests/hale/u64_violation_test.hl: 0 go, 0 appear; dump 1 tags, 0 reclaim, 0 verdicts",
    "tests/hale/units_u64_violation_test.hl: 0 go, 0 appear; dump 1 tags, 0 reclaim, 0 verdicts",
];
