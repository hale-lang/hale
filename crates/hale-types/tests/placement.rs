//! F.31 (2026-05-23) — placement block typecheck rules.
//!
//! The parser already enforces "main-only" and Ident keying.
//! Typecheck-side validation adds:
//!   1. Field exists in this locus's params block.
//!   2. Field type is a locus type.
//!   3. No duplicate field keys across placement entries.
//!   4. Rule 6: an instance that runs pinned (a `pinned` entry's, an
//!      adapter binding's) realizes a locus that declares neither
//!      `accept()` nor a birth or dissolve closure (F.40 phase 0; read
//!      off the placement table since phase 3, C7, when lowering's
//!      spanless refusal was deleted).

#[path = "support/entries.rs"]
mod entries;
use hale_syntax::parse_source;
use entries::check_program;

fn check(src: &str) -> Vec<String> {
    let prog = parse_source(src).expect("parse failed");
    check_program(&prog)
        .into_iter()
        .map(|d| d.message)
        .collect()
}

#[test]
fn canonical_placement_typechecks_clean() {
    let src = r#"
locus Worker { run() { } }

main locus App {
    params {
        w: Worker = Worker { };
    }
    placement {
        w: pinned;
    }
}

fn main() { App { }; }
"#;
    let msgs = check(src);
    assert!(
        msgs.iter().all(|m| !m.contains("placement")),
        "expected clean placement typecheck, got: {:?}",
        msgs
    );
}

#[test]
fn placement_with_unknown_field_rejected() {
    let src = r#"
locus Worker { run() { } }

main locus App {
    params {
        w: Worker = Worker { };
    }
    placement {
        missing: pinned;
    }
}

fn main() { App { }; }
"#;
    let msgs = check(src);
    assert!(
        msgs.iter().any(|m|
            m.contains("placement") && m.contains("missing")
            && m.contains("params")),
        "expected diagnostic about unknown field `missing`, got: {:?}",
        msgs
    );
}

#[test]
fn placement_on_non_locus_field_rejected() {
    let src = r#"
main locus App {
    params {
        n: Int = 0;
    }
    placement {
        n: pinned;
    }
}

fn main() { App { }; }
"#;
    let msgs = check(src);
    assert!(
        msgs.iter().any(|m|
            m.contains("placement") && m.contains("not a locus type")),
        "expected diagnostic about non-locus type, got: {:?}",
        msgs
    );
}

#[test]
fn placement_duplicate_field_rejected() {
    let src = r#"
locus Worker { run() { } }

main locus App {
    params {
        w: Worker = Worker { };
    }
    placement {
        w: pinned;
        w: cooperative;
    }
}

fn main() { App { }; }
"#;
    let msgs = check(src);
    assert!(
        msgs.iter().any(|m|
            m.contains("duplicate") && m.contains("w")),
        "expected diagnostic about duplicate field, got: {:?}",
        msgs
    );
}

#[test]
fn placement_two_siblings_distinct_placements_clean() {
    let src = r#"
locus Worker { run() { } }

main locus App {
    params {
        a: Worker = Worker { };
        b: Worker = Worker { };
    }
    placement {
        a: pinned(core = 1);
        b: pinned(core = 2);
    }
}

fn main() { App { }; }
"#;
    let msgs = check(src);
    assert!(
        msgs.iter().all(|m| !m.contains("placement")),
        "expected two-sibling placement to typecheck clean, got: {:?}",
        msgs
    );
}

#[test]
fn placement_cooperative_with_pool_clean() {
    let src = r#"
locus Worker { run() { } }

main locus App {
    params {
        w: Worker = Worker { };
    }
    placement {
        w: cooperative(pool = io);
    }
}

fn main() { App { }; }
"#;
    let msgs = check(src);
    assert!(
        msgs.iter().all(|m| !m.contains("placement")),
        "expected cooperative-with-pool placement to typecheck clean, got: {:?}",
        msgs
    );
}

#[test]
fn placement_unspecified_field_uses_default() {
    // A locus without a placement entry doesn't need one; it
    // defaults to cooperative(pool = main) at codegen time.
    // Typecheck should not require placement coverage.
    let src = r#"
locus Worker { run() { } }

main locus App {
    params {
        a: Worker = Worker { };
        b: Worker = Worker { };
    }
    placement {
        a: pinned;
        // b deliberately not mentioned
    }
}

fn main() { App { }; }
"#;
    let msgs = check(src);
    assert!(
        msgs.iter().all(|m| !m.contains("placement")),
        "expected partial placement coverage to typecheck clean, got: {:?}",
        msgs
    );
}

// ---- F.31 Phase 5: single-threaded-method invariant ----

#[test]
fn cross_pool_self_field_call_rejected() {
    // `self.db.query()` invoked from main locus's body. main is
    // on `cooperative(main)` by default; `db` is placed pinned,
    // so it owns its own thread. The direct call crosses pools
    // and must be rejected.
    let src = r#"
locus DB {
    fn query() { }
}

main locus App {
    params {
        db: DB = DB { };
    }
    placement {
        db: pinned;
    }
    run() {
        self.db.query();
    }
}

fn main() { App { }; }
"#;
    let msgs = check(src);
    assert!(
        msgs.iter().any(|m| m.contains("cross-pool method call")),
        "expected cross-pool diagnostic, got: {:?}",
        msgs
    );
}

#[test]
fn same_pool_self_field_call_accepted() {
    // Both main (App) and `db` are on the default `cooperative(main)`
    // pool — App declares no placement entry for db, so it inherits.
    // The direct call is intra-pool and must typecheck clean.
    let src = r#"
locus DB {
    fn query() { }
}

main locus App {
    params {
        db: DB = DB { };
    }
    run() {
        self.db.query();
    }
}

fn main() { App { }; }
"#;
    let msgs = check(src);
    assert!(
        msgs.iter().all(|m| !m.contains("cross-pool")),
        "expected same-pool call to typecheck clean, got: {:?}",
        msgs
    );
}

#[test]
fn different_named_cooperative_pools_rejected() {
    // App on default `cooperative(main)`, db on
    // `cooperative(pool = io)`. Different named pools → different
    // OS threads under M:N scheduling → cross-pool call.
    let src = r#"
locus DB {
    fn query() { }
}

main locus App {
    params {
        db: DB = DB { };
    }
    placement {
        db: cooperative(pool = io);
    }
    run() {
        self.db.query();
    }
}

fn main() { App { }; }
"#;
    let msgs = check(src);
    assert!(
        msgs.iter().any(|m| m.contains("cross-pool method call")),
        "expected cross-pool diagnostic between named pools, got: {:?}",
        msgs
    );
}

#[test]
fn bus_send_does_not_trigger_cross_pool_check() {
    // `"subject" <- value;` is the legal cross-pool path. It must
    // not trigger a cross-pool diagnostic — bus dispatch handles
    // the boundary.
    let src = r#"
type Ping { n: Int; }

topic tick { payload: Ping; }

locus DB {
    bus { subscribe "tick" as on_tick of type Ping; }
    fn on_tick(p: Ping) { }
}

main locus App {
    params {
        db: DB = DB { };
    }
    placement {
        db: pinned;
    }
    bus { publish "tick" of type Ping; }
    run() {
        "tick" <- Ping { n: 1 };
    }
}

fn main() { App { }; }
"#;
    let msgs = check(src);
    assert!(
        msgs.iter().all(|m| !m.contains("cross-pool")),
        "expected bus send to be exempt from cross-pool check, got: {:?}",
        msgs
    );
}

#[test]
fn cross_pool_call_on_plain_form_locus_rejected_with_upgrade_hint() {
    // F.32-0 (2026-05-24): plain `@form(...)` loci no longer
    // get the cross-pool exemption. The 3ec6391 first-cut
    // assumed the form ABI serialized cell access; bench-prep
    // for F.32-1 surfaced that the runtime has no
    // synchronization on `lotus_hashmap_set` / `_grow` and
    // concurrent writers double-free during grow. F.32-0
    // restores single-pool default for plain `@form(...)`;
    // the diagnostic now points authors at the upgrade path
    // (`sync = serialized` or `sync = striped`, lands in
    // F.32-1α/β).
    //
    // Pre-F.32-0 behavior (kept for history): the diagnostic
    // was skipped for any `@form(...)` receiver. Test was
    // named `cross_pool_call_on_form_bearing_locus_accepted`.
    let src = r#"
type Counter { name: String; v: Int = 0; }

@form(hashmap)
locus Registry {
    capacity { pool counters of Counter indexed_by name; }
    fn render() { }
}

main locus App {
    params {
        registry: Registry = Registry { };
    }
    placement {
        registry: pinned;
    }
    run() {
        self.registry.render();
    }
}

fn main() { App { }; }
"#;
    let msgs = check(src);
    let cross_pool: Vec<_> = msgs.iter()
        .filter(|m| m.contains("cross-pool"))
        .collect();
    assert_eq!(
        cross_pool.len(),
        1,
        "expected exactly one cross-pool diagnostic; got msgs: {:?}",
        msgs
    );
    let msg = cross_pool[0];
    assert!(
        msg.contains("self.registry.render"),
        "diagnostic should name the offending call site: {}",
        msg
    );
    assert!(
        msg.contains("`Registry` is `@form(...)`"),
        "diagnostic should flag the receiver as form-bearing: {}",
        msg
    );
    assert!(
        msg.contains("sync = serialized") && msg.contains("sync = striped"),
        "upgrade hint should name both serialized and striped: {}",
        msg
    );
    assert!(
        msg.contains("F.32"),
        "upgrade hint should reference the F.32 delivery plan: {}",
        msg
    );
}

// F.31 (downstream handoff 2026-07-15): the cross-pool-form check
// infers the receiver's pool per INSTANCE at the call site — the
// enclosing locus's own placement of the field, else the field
// co-locates with its owner. Two loci that each hold their OWN
// `@form` field are two independent, single-threaded maps; each is
// only ever touched by its owner's pool, so there is no shared
// access to synchronize and the check must NOT flag them (the old
// type-global pool assignment collapsed the type to one pool and
// false-flagged every owner but the first — forcing byte-identical
// twin types as a workaround). A genuine cross-pool access — a form
// field explicitly placed off its owner — still flags, and still
// carries the sync-discipline hint.

#[test]
fn separate_per_owner_form_fields_on_distinct_pools_build_clean() {
    // Two workers on two pools, each with its OWN `reg` field, each
    // calling `self.reg.set(...)` on its own instance. These are
    // separate maps, each single-threaded — no cross-pool sharing,
    // so no diagnostic. (Pre-F.31 this false-flagged the second
    // worker because `Registry` was pinned type-globally to `io`.)
    let src = r#"
type Entry { k: Int; v: Int; }
type Tick { n: Int; }

@form(hashmap)
locus Registry {
    capacity { pool entries of Entry indexed_by k; }
}

locus IoWorker {
    params { reg: Registry = Registry { }; }
    bus { subscribe "tick" as on_tick of type Tick; }
    fn on_tick(t: Tick) {
        self.reg.set(Entry { k: t.n, v: 1 });
    }
}

locus CompWorker {
    params { reg: Registry = Registry { }; }
    bus { subscribe "tick" as on_tick of type Tick; }
    fn on_tick(t: Tick) {
        self.reg.set(Entry { k: t.n, v: 2 });
    }
}

main locus App {
    params {
        io: IoWorker = IoWorker { };
        cpu: CompWorker = CompWorker { };
    }
    placement {
        io: cooperative(pool = io);
        cpu: cooperative(pool = compute);
    }
    bus { publish "tick" of type Tick; }
    run() { }
}

fn main() { App { }; }
"#;
    let msgs = check(src);
    let cross_pool: Vec<_> =
        msgs.iter().filter(|m| m.contains("cross-pool")).collect();
    assert!(
        cross_pool.is_empty(),
        "separate per-owner `@form` fields (each single-threaded) must \
         NOT be flagged cross-pool; got: {:?}",
        cross_pool
    );
}

#[test]
fn off_owner_placed_form_field_flags_cross_pool_with_sync_hint() {
    // A GENUINE cross-pool access: `reg` is a field of `App` (on the
    // main pool) but is explicitly PLACED on `io`, so its instance
    // lives on a different pool than the enclosing locus that calls
    // into it. The direct `self.reg.set(...)` crosses pools and must
    // flag, carrying the sync-discipline upgrade hint.
    let src = r#"
type Entry { k: Int; v: Int; }

@form(hashmap)
locus Registry {
    capacity { pool entries of Entry indexed_by k; }
}

main locus App {
    params { reg: Registry = Registry { }; }
    placement { reg: cooperative(pool = io); }
    run() {
        self.reg.set(Entry { k: 1, v: 1 });
    }
}

fn main() { App { }; }
"#;
    let msgs = check(src);
    let cross_pool: Vec<_> =
        msgs.iter().filter(|m| m.contains("cross-pool")).collect();
    assert!(
        !cross_pool.is_empty(),
        "off-owner-placed `@form` field access must flag cross-pool; got: {:?}",
        msgs
    );
    let combined = cross_pool
        .iter()
        .map(|m| m.as_str())
        .collect::<Vec<&str>>()
        .join("\n");
    assert!(
        combined.contains("sync = serialized")
            || combined.contains("sync = striped"),
        "genuine cross-pool `@form` access should carry the sync-discipline \
         hint: {}",
        combined
    );
}

// F.40 phase 3, P1: the F.31 rule reads the placement table. The caller
// is each instance of the enclosing locus, in the domain the table gives
// it, and the receiver is that instance's row at the field, however the
// field's type is written. The legacy per-type map read a field's type
// only as a single-segment locus name, so a field typed by a qualified
// path (K-1), an alias or a contract (K-6) was no receiver at all.

fn cross_pool(src: &str) -> Vec<String> {
    check(src).into_iter().filter(|m| m.contains("cross-pool method call")).collect()
}

/// K-1: a root field typed by a qualified stdlib path is a locus, placed
/// like any other, and a direct call into it from the root's thread is
/// the same F.31 error.
#[test]
fn a_qualified_locus_field_is_placed() {
    let src = r#"
main locus App {
    params {
        log: std::log::Logger = std::log::Logger { name: "app" };
    }
    placement {
        log: cooperative(pool = io);
    }
    run() {
        self.log.info("up");
    }
}

fn main() { App { }; }
"#;
    assert_eq!(
        cross_pool(src),
        ["cross-pool method call: `self.log.info` invokes a method on locus `std::log::Logger` placed \
          `cooperative(pool = io)`, but the enclosing locus `App` is placed `cooperative(pool = main)`. \
          Cross-pool coordination must go through the bus, not a direct call. See spec/types.md \
          § \"Single-threaded-method invariant (F.31)\"."],
    );
}

/// K-6: a root field typed by an alias is the declaration the alias
/// names, and one typed by a contract holds the implementation that was
/// built; either, placed off the root's thread, is a receiver the F.31
/// rule judges, named by the declaration it realizes. Rule 2 refuses
/// the contract-typed field's placement entry, as it did before; the
/// F.31 error now stands beside that refusal.
#[test]
fn an_aliased_or_contract_typed_root_field_is_placed() {
    let aliased = r#"
type Held = Holder;

locus Holder {
    fn poke() { }
}

main locus App {
    params {
        h: Held = Holder { };
    }
    placement {
        h: pinned;
    }
    run() {
        self.h.poke();
    }
}

fn main() { App { }; }
"#;
    assert_eq!(
        cross_pool(aliased),
        ["cross-pool method call: `self.h.poke` invokes a method on locus `Holder` placed `pinned (at `h`)`, \
          but the enclosing locus `App` is placed `cooperative(pool = main)`. Cross-pool coordination must go \
          through the bus, not a direct call. See spec/types.md § \"Single-threaded-method invariant (F.31)\"."],
    );
    let contract = r#"
interface Counter {
    fn count() -> Int;
}

locus Churner {
    fn count() -> Int { return 3; }
}

main locus App {
    params {
        j: Counter = Churner { };
    }
    placement {
        j: cooperative(pool = io);
    }
    run() {
        let n = self.j.count();
    }
}

fn main() { App { }; }
"#;
    assert_eq!(
        check(contract),
        [
            "placement entry: field `j` has type `Counter` which is not a locus type; placement applies only \
             to locus instances",
            "cross-pool method call: `self.j.count` invokes a method on locus `Churner` placed \
             `cooperative(pool = io)`, but the enclosing locus `App` is placed `cooperative(pool = main)`. \
             Cross-pool coordination must go through the bus, not a direct call. See spec/types.md \
             § \"Single-threaded-method invariant (F.31)\".",
        ],
    );
}

/// K-3 and K-7, agreement: one type built in two domains, and a locus
/// `fn main` builds directly (the entry's construction, which the legacy
/// map did not hold), each call their own fields from their own thread.
/// Off the root a field co-locates with its owner, per instance, so
/// nothing is flagged.
#[test]
fn an_instance_calling_its_own_field_is_never_cross_pool() {
    let src = r#"
locus K {
    fn poke() { }
}

locus W {
    params {
        k: K = K { };
    }
    run() {
        self.k.poke();
    }
}

main locus App {
    params {
        a: W = W { };
        b: W = W { };
    }
    placement {
        a: pinned;
    }
}

fn main() {
    let side = W { };
    App { };
}
"#;
    assert_eq!(cross_pool(src), Vec::<String>::new());
}

/// K-8: a root field that holds an instance built elsewhere runs in its
/// holder's domain, whatever an entry names for it: the entry decides
/// nothing (GH #890 refuses it, as before), so the root's call into the
/// field is not cross-pool. The legacy owner-relative read
/// (`enclosing_field_placement`) took the entry's pool and drew the F.31
/// error beside that refusal.
#[test]
fn a_held_root_field_runs_in_its_holders_domain() {
    let src = r#"
locus W {
    fn poke() { }
}

main locus App {
    params {
        w: W = W { };
    }
    placement {
        w: pinned;
    }
    run() {
        self.w.poke();
    }
}

fn main() {
    let held = W { };
    App { w: held };
}
"#;
    assert_eq!(cross_pool(src), Vec::<String>::new());
    let errs = errors(src);
    assert_eq!(errs.len(), 1, "{errs:?}");
    assert!(errs[0].contains(UNCONSUMED), "{}", errs[0]);
}

// ---------------------------------------------------------------
// Dead bus receiver (a downstream handoff 2026-06-02): a locus that
// subscribes to the bus but is placed cooperative on a non-main
// pool never receives a cell — only main-cooperative or pinned
// loci get delivery. The toolchain used to accept it silently.
// These lock in the diagnostic and its precision (no false
// positives on pinned / main / non-subscribing / intra-locus).
// ---------------------------------------------------------------

// Corrected 2026-06-03 (a downstream app over-fire handoff): a non-main
// cooperative subscriber is a dead receiver only when its run() ALSO
// makes a blocking call that starves the pool thread. Placement alone
// over-fired on event-driven subscribers (reader/dispatcher shapes),
// which receive fine. The error message no longer claims "will never
// fire" flatly.
const DEAD_RX: &str = "monopolizes the pool's thread";

fn dead_receiver_src(placement_spec: &str, run_body: &str) -> String {
    format!(
        r#"
type Tick {{ n: Int; }}

locus Gateway {{
    bus {{ subscribe "tick" as on_tick of type Tick; }}
    fn on_tick(t: Tick) {{ }}
    run() {{ {run_body} }}
}}

locus Feed {{
    bus {{ publish "tick" of type Tick; }}
    run() {{ "tick" <- Tick {{ n: 1 }}; }}
}}

main locus App {{
    params {{
        gw: Gateway = Gateway {{ }};
        feed: Feed  = Feed {{ }};
    }}
    placement {{
        gw: {placement_spec};
    }}
}}

fn main() {{ App {{ }}; }}
"#
    )
}

/// A blocking `run()` body.
///
/// GH #829: `recv_into`'s `buf` is a `std::bytes::BytesBuilder`, and
/// the checker now says so. These fixtures used to pass `0` there —
/// a program `hale check` accepted and `hale build` refused, which
/// is what the whole `check_build_divergences` ratchet is against.
/// The blocking call is the point of the fixture; the buffer just
/// has to be real.
const BLOCKING_RUN: &str =
    "let b = std::bytes::BytesBuilder { initial_cap: 64 };\n\
     let n = std::io::tls::recv_into(0, b, 64);";

#[test]
fn cooperative_nonmain_subscriber_blocking_rejected() {
    // The gateway shape: non-main cooperative subscriber whose run()
    // blocks — still rejected (its blocking call starves the dispatch).
    let msgs = check(&dead_receiver_src("cooperative(pool = ws)", BLOCKING_RUN));
    assert!(
        msgs.iter().any(|m| m.contains(DEAD_RX)),
        "a non-main cooperative subscriber with a blocking run() is a dead \
         receiver and must be rejected; got: {:?}",
        msgs
    );
}

#[test]
fn cooperative_nonmain_subscriber_event_driven_compiles() {
    // The downstream reader shape: non-main cooperative subscriber that does
    // NOT block (handlers + a sleep loop) — receives fine, must NOT be
    // rejected. This is the over-fire the correction fixes.
    let msgs = check(&dead_receiver_src(
        "cooperative(pool = prices)",
        "std::time::sleep(60s);",
    ));
    assert!(
        !msgs.iter().any(|m| m.contains(DEAD_RX)),
        "an event-driven (non-blocking) non-main cooperative subscriber \
         receives fine and must not be rejected; got: {:?}",
        msgs
    );
}

#[test]
fn pinned_subscriber_not_rejected() {
    // Pinned owns its thread (+ mailbox) — never a dead receiver, even
    // with a blocking run().
    let msgs = check(&dead_receiver_src("pinned", BLOCKING_RUN));
    assert!(
        !msgs.iter().any(|m| m.contains(DEAD_RX)),
        "pinned subscribers receive bus cells (per-locus mailbox); must not \
         be flagged: {:?}",
        msgs
    );
}

#[test]
fn main_cooperative_subscriber_not_rejected() {
    // main-pool cooperative subscriber, even blocking, is not the
    // dead-receiver error (main's sliced sleep drains; at most a
    // blocking warning).
    let msgs = check(&dead_receiver_src("cooperative(pool = main)", BLOCKING_RUN));
    assert!(
        !msgs.iter().any(|m| m.contains(DEAD_RX)),
        "main-pool cooperative subscribers are not the dead-receiver error: {:?}",
        msgs
    );
}

#[test]
fn cooperative_nonmain_nonsubscriber_not_rejected() {
    // A non-main cooperative locus that does NOT subscribe is fine.
    let src = r#"
locus Worker { run() { } }

main locus App {
    params { w: Worker = Worker { }; }
    placement { w: cooperative(pool = compute); }
}

fn main() { App { }; }
"#;
    let msgs = check(src);
    assert!(
        !msgs.iter().any(|m| m.contains(DEAD_RX)),
        "a non-subscribing locus must not be flagged regardless of pool: {:?}",
        msgs
    );
}

#[test]
fn intra_locus_self_pub_sub_not_rejected() {
    // Publishes AND subscribes the same topic itself → the intra-locus
    // optimization devirtualizes it to a direct self.handler() call,
    // which delivers on any pool. Flagging it would be a false positive.
    let src = r#"
type Ev { n: Int; }

locus SelfLoop {
    bus {
        publish   "ev" of type Ev;
        subscribe "ev" as on_ev of type Ev;
    }
    fn on_ev(e: Ev) { }
    run() { "ev" <- Ev { n: 1 }; }
}

main locus App {
    params { s: SelfLoop = SelfLoop { }; }
    placement { s: cooperative(pool = ws); }
}

fn main() { App { }; }
"#;
    let msgs = check(src);
    assert!(
        !msgs.iter().any(|m| m.contains(DEAD_RX)),
        "intra-locus self-publish→self-subscribe is devirtualized and \
         delivers on any pool; must not be flagged: {:?}",
        msgs
    );
}

// ---------------------------------------------------------------
// Blocking-syscall-on-a-cooperative-pool (a downstream handoff #2). A
// cooperative (non-async_io) locus that calls a known-blocking
// stdlib op in run() stalls co-scheduled loci. hale's first
// WARNING (non-fatal) — a single-purpose blocking server is
// legitimate, so it's surfaced, not rejected.
// ---------------------------------------------------------------

const BLOCKS_WARN: &str = "holds the pool's OS thread";

fn blocking_src(placement_spec: &str, run_body: &str) -> String {
    format!(
        r#"
locus Gateway {{
    run() {{ {run_body} }}
}}

main locus App {{
    params {{ gw: Gateway = Gateway {{ }}; }}
    placement {{ gw: {placement_spec}; }}
}}

fn main() {{ App {{ }}; }}
"#
    )
}

#[test]
fn cooperative_blocking_run_warns() {
    let msgs = check(&blocking_src(
        "cooperative(pool = ws)",
        BLOCKING_RUN,
    ));
    assert!(
        msgs.iter().any(|m| m.contains(BLOCKS_WARN)),
        "expected a blocking-on-cooperative-pool warning; got: {:?}",
        msgs
    );
}

#[test]
fn pinned_blocking_run_not_warned() {
    let msgs = check(&blocking_src(
        "pinned",
        BLOCKING_RUN,
    ));
    assert!(
        !msgs.iter().any(|m| m.contains(BLOCKS_WARN)),
        "pinned owns its own thread; blocking is fine: {:?}",
        msgs
    );
}

#[test]
fn async_io_blocking_run_not_warned() {
    let msgs = check(&blocking_src(
        "cooperative(pool = ws) where async_io",
        BLOCKING_RUN,
    ));
    assert!(
        !msgs.iter().any(|m| m.contains(BLOCKS_WARN)),
        "async_io parks on I/O readiness; must not warn: {:?}",
        msgs
    );
}

#[test]
fn cooperative_nonblocking_run_not_warned() {
    let msgs = check(&blocking_src("cooperative(pool = ws)", "let x = 1 + 1;"));
    assert!(
        !msgs.iter().any(|m| m.contains(BLOCKS_WARN)),
        "no blocking call in run(); must not warn: {:?}",
        msgs
    );
}

#[test]
fn blocking_inside_while_loop_warns() {
    // The blocking call is nested in `while true { ... }` — exercises
    // the full-recursion walk into loop bodies.
    let msgs = check(&blocking_src(
        "cooperative(pool = ws)",
        "let b = std::bytes::BytesBuilder { initial_cap: 64 };\n\
         while true { let n = std::io::tls::recv_into(0, b, 64); }",
    ));
    assert!(
        msgs.iter().any(|m| m.contains(BLOCKS_WARN)),
        "a blocking call inside a loop in run() must warn: {:?}",
        msgs
    );
}

// ---------------------------------------------------------------
// Interprocedural deepening (2026-06-04): the warning now follows
// the call graph, so a run() that blocks through a helper fn or a
// `self.method` is flagged just like a literal blocking op. The
// dead-receiver ERROR deliberately stays direct-call-only.
// ---------------------------------------------------------------

#[test]
fn blocking_via_free_fn_helper_warns() {
    // run() itself has no stdlib blocking op — it calls a free fn
    // that does. The interprocedural walk must still warn.
    let src = r#"
fn pump(fd: Int, buf: std::bytes::BytesBuilder) -> Int {
    return std::io::tcp::recv_into(fd, buf, 64);
}

locus Gateway {
    params { buf: std::bytes::BytesBuilder = std::bytes::BytesBuilder { initial_cap: 64 }; }
    run() { let n = pump(0, self.buf); }
}

main locus App {
    params { gw: Gateway = Gateway { }; }
    placement { gw: cooperative(pool = ws); }
}

fn main() { App { }; }
"#;
    let msgs = check(src);
    assert!(
        msgs.iter().any(|m| m.contains(BLOCKS_WARN) && m.contains("pump()")),
        "blocking reached through a free-fn helper must warn (naming the \
         helper); got: {:?}",
        msgs
    );
}

#[test]
fn blocking_via_self_method_warns() {
    // run() calls `self.pull()`, whose body blocks. The intra-locus
    // method call graph must propagate the block to run().
    let src = r#"
locus Gateway {
    params { buf: std::bytes::BytesBuilder = std::bytes::BytesBuilder { initial_cap: 64 }; }
    fn pull() { let n = std::io::tcp::recv_into(0, self.buf, 64); }
    run() { self.pull(); }
}

main locus App {
    params { gw: Gateway = Gateway { }; }
    placement { gw: cooperative(pool = ws); }
}

fn main() { App { }; }
"#;
    let msgs = check(src);
    assert!(
        msgs.iter()
            .any(|m| m.contains(BLOCKS_WARN) && m.contains("self.pull()")),
        "blocking reached through a self-method must warn; got: {:?}",
        msgs
    );
}

#[test]
fn blocking_via_transitive_free_fn_warns() {
    // run() -> outer() -> inner() (blocks). Two hops; the fixpoint
    // must taint `outer` from `inner`, then flag run()'s `outer()`.
    let src = r#"
fn inner(fd: Int, buf: std::bytes::BytesBuilder) -> Int { return std::io::tcp::recv_into(fd, buf, 64); }
fn outer(fd: Int, buf: std::bytes::BytesBuilder) -> Int { return inner(fd, buf); }

locus Gateway {
    params { buf: std::bytes::BytesBuilder = std::bytes::BytesBuilder { initial_cap: 64 }; }
    run() { let n = outer(0, self.buf); }
}

main locus App {
    params { gw: Gateway = Gateway { }; }
    placement { gw: cooperative(pool = ws); }
}

fn main() { App { }; }
"#;
    let msgs = check(src);
    assert!(
        msgs.iter().any(|m| m.contains(BLOCKS_WARN) && m.contains("outer()")),
        "blocking two fn-hops deep must warn; got: {:?}",
        msgs
    );
}

#[test]
fn nonblocking_helper_not_warned() {
    // run() calls a helper that does NOT block — no false positive.
    let src = r#"
fn compute(x: Int) -> Int { return x + x; }

locus Gateway {
    run() { let n = compute(21); }
}

main locus App {
    params { gw: Gateway = Gateway { }; }
    placement { gw: cooperative(pool = ws); }
}

fn main() { App { }; }
"#;
    let msgs = check(src);
    assert!(
        !msgs.iter().any(|m| m.contains(BLOCKS_WARN)),
        "a non-blocking helper must not produce a false warning; got: {:?}",
        msgs
    );
}

#[test]
fn dead_receiver_stays_direct_only_helper_blocking_warns_not_errors() {
    // A non-main cooperative SUBSCRIBER whose run() blocks only via a
    // helper fn. Per the scope decision, the dead-receiver ERROR stays
    // direct-call-only (no error here), but the pool-stall WARNING
    // does fire interprocedurally.
    let src = r#"
type Tick { n: Int; }

fn pump(fd: Int, buf: std::bytes::BytesBuilder) -> Int { return std::io::tcp::recv_into(fd, buf, 64); }

locus Gateway {
    params { buf: std::bytes::BytesBuilder = std::bytes::BytesBuilder { initial_cap: 64 }; }
    bus { subscribe "tick" as on_tick of type Tick; }
    fn on_tick(t: Tick) { }
    run() { let n = pump(0, self.buf); }
}

locus Feed {
    bus { publish "tick" of type Tick; }
    run() { "tick" <- Tick { n: 1 }; }
}

main locus App {
    params {
        gw: Gateway = Gateway { };
        feed: Feed  = Feed { };
    }
    placement { gw: cooperative(pool = ws); }
}

fn main() { App { }; }
"#;
    let msgs = check(src);
    assert!(
        !msgs.iter().any(|m| m.contains(DEAD_RX)),
        "the dead-receiver ERROR is direct-call-only; blocking via a helper \
         must NOT raise it; got: {:?}",
        msgs
    );
    assert!(
        msgs.iter().any(|m| m.contains(BLOCKS_WARN)),
        "blocking via a helper on a cooperative subscriber must still warn; \
         got: {:?}",
        msgs
    );
}

// ---------------------------------------------------------------
// GH #830: the lint's leaf set is the effects registry's `block`
// classification, not a hand list. It used to be a hand list of 11
// paths, so a `run()` that blocked through `io::stdin::read_line`,
// `io::file::read_line`, `udp::recv`, `std::http::get`,
// `tcp::connect` or `process::read_stdout` warned only if it ALSO
// touched one of the 11.
// ---------------------------------------------------------------

/// The 11 paths the hand list named, kept as a pin: every one must
/// still be a blocking leaf under the derived set. Eight of them
/// (`tcp::{recv_into, recv_stamped_into, __recv, __recv_bytes,
/// __accept_one}`, `tls::{recv_into, recv_stamped_into, recv_bytes}`)
/// are also in `ASYNC_IO_PARKING` — which is exactly why this lint does NOT
/// subtract the park list: it never looks at an async_io placement
/// (the walk `continue`s on the `where async_io` constraint), and on
/// a classic pool those leaves take their blocking path.
#[test]
fn the_eleven_hand_listed_paths_are_still_blocking_leaves() {
    use hale_types::stdlib_surface::holds_cooperative_worker;
    for p in [
        vec!["std", "io", "tcp", "recv_into"],
        vec!["std", "io", "tcp", "recv_stamped_into"],
        vec!["std", "io", "tcp", "__recv"],
        vec!["std", "io", "tcp", "__recv_bytes"],
        vec!["std", "io", "tcp", "__accept_one"],
        vec!["std", "io", "tls", "recv_into"],
        vec!["std", "io", "tls", "recv_stamped_into"],
        vec!["std", "io", "tls", "recv_bytes"],
        vec!["std", "process", "run"],
        vec!["std", "process", "wait"],
        vec!["std", "process", "__wait_pid"],
    ] {
        assert!(
            holds_cooperative_worker(&p),
            "{} was a blocking leaf before the registry derivation and must \
             stay one",
            p.join("::")
        );
    }
}

/// The omissions GH #830 names, now covered by the same derivation.
#[test]
fn the_registry_block_rows_the_hand_list_omitted_are_leaves_now() {
    use hale_types::stdlib_surface::holds_cooperative_worker;
    for p in [
        vec!["std", "io", "stdin", "read_line"],
        vec!["std", "io", "stdin", "read_byte"],
        vec!["std", "io", "stdin", "read_line_status"],
        vec!["std", "io", "file", "read_line"],
        vec!["std", "io", "udp", "recv"],
        vec!["std", "io", "udp", "recv_into"],
        vec!["std", "io", "udp", "recv_with_source"],
        vec!["std", "http", "get"],
        vec!["std", "http", "post"],
        vec!["std", "http", "request"],
        vec!["std", "io", "tcp", "connect"],
        vec!["std", "io", "tcp", "accept_one"],
        vec!["std", "io", "tls", "upgrade"],
        vec!["std", "process", "read_stdout"],
        vec!["std", "process", "read_stderr"],
    ] {
        assert!(
            holds_cooperative_worker(&p),
            "{} carries `block` in the registry and must be a blocking leaf",
            p.join("::")
        );
    }
}

/// A pure / non-blocking row is not a leaf, and neither is the one
/// deliberate exclusion.
#[test]
fn non_blocking_rows_and_the_sleep_carve_out_are_not_leaves() {
    use hale_types::stdlib_surface::holds_cooperative_worker;
    for p in [
        // `sleep` carries `block` but a cooperative pool slices it
        // into ≤100ms chunks and drains the bus between them.
        vec!["std", "time", "sleep"],
        vec!["std", "time", "monotonic"],
        vec!["std", "io", "tcp", "send"],
        vec!["std", "str", "len"],
        vec!["println"],
        vec!["std", "io", "udp", "send"],
    ] {
        assert!(
            !holds_cooperative_worker(&p),
            "{} must not be a blocking leaf",
            p.join("::")
        );
    }
}

#[test]
fn cooperative_stdin_read_warns() {
    // The regression GH #830 asks for: a classic-pool `run()` that
    // blocks ONLY through stdin. Under the hand list this was silent.
    let msgs = check(&blocking_src(
        "cooperative(pool = io)",
        "while true { let line = std::io::stdin::read_line(); }",
    ));
    assert!(
        msgs.iter().any(|m| m.contains(BLOCKS_WARN)
            && m.contains("std::io::stdin::read_line")),
        "a classic-pool run() reading stdin must warn; got: {:?}",
        msgs
    );
}

#[test]
fn cooperative_udp_recv_warns() {
    let msgs = check(&blocking_src(
        "cooperative(pool = net)",
        "while true { let b = std::io::udp::recv(0, 64); }",
    ));
    assert!(
        msgs.iter().any(|m| m.contains(BLOCKS_WARN)
            && m.contains("std::io::udp::recv")),
        "a classic-pool run() on udp::recv must warn; got: {:?}",
        msgs
    );
}

#[test]
fn async_io_udp_recv_not_warned() {
    // #828's park list: `udp::recv` parks on an async_io pool. Here
    // the silence comes from the placement walk skipping `where
    // async_io` outright — which is why this lint must not subtract
    // the park list a second time.
    let msgs = check(&blocking_src(
        "cooperative(pool = net) where async_io",
        "while true { let b = std::io::udp::recv(0, 64); }",
    ));
    assert!(
        !msgs.iter().any(|m| m.contains(BLOCKS_WARN)),
        "udp::recv parks on async_io; must not warn: {:?}",
        msgs
    );
}

#[test]
fn cooperative_http_get_warns() {
    let msgs = check(&blocking_src(
        "cooperative(pool = api)",
        "while true { let r = std::http::get(\"http://h/\"); }",
    ));
    assert!(
        msgs.iter()
            .any(|m| m.contains(BLOCKS_WARN) && m.contains("std::http::get")),
        "a classic-pool run() making an http request must warn; got: {:?}",
        msgs
    );
}

#[test]
fn cooperative_sleep_loop_not_warned() {
    // The prescribed event-driven shape, and the fix BOTH blocking
    // diagnostics name. `sleep` carries `block` in the registry, so
    // a naive "every block row" leaf set would have the lint flag
    // its own advice.
    let msgs = check(&blocking_src(
        "cooperative(pool = ws)",
        "while true { std::time::sleep(50ms); }",
    ));
    assert!(
        !msgs.iter().any(|m| m.contains(BLOCKS_WARN)),
        "a sliced `time::sleep` loop keeps the pool's bus drain \
         serviced; must not warn: {:?}",
        msgs
    );
}

// === Topology Phase 1a (2026-07-04): pinned(cores = ...) ======

#[test]
fn placement_pinned_cores_range_clean() {
    let src = r#"
locus Worker { run() { } }

main locus App {
    params {
        w: Worker = Worker { };
    }
    placement {
        w: pinned(cores = 4..=11);
    }
}

fn main() { App { }; }
"#;
    let msgs = check(src);
    assert!(
        msgs.iter().all(|m| !m.contains("placement")),
        "expected pinned(cores = 4..=11) to typecheck clean, got: {:?}",
        msgs
    );
}

#[test]
fn placement_pinned_cores_set_clean() {
    let src = r#"
locus Worker { run() { } }

main locus App {
    params {
        w: Worker = Worker { };
    }
    placement {
        w: pinned(cores = {2, 4, 6});
    }
}

fn main() { App { }; }
"#;
    let msgs = check(src);
    assert!(
        msgs.iter().all(|m| !m.contains("placement")),
        "expected pinned(cores = {{2, 4, 6}}) to typecheck clean, got: {:?}",
        msgs
    );
}

#[test]
fn placement_pinned_cores_empty_range_rejected() {
    // `4..4` is exclusive and selects nothing — a definite
    // authoring error, caught statically (bounds are literals).
    let src = r#"
locus Worker { run() { } }

main locus App {
    params {
        w: Worker = Worker { };
    }
    placement {
        w: pinned(cores = 4..4);
    }
}

fn main() { App { }; }
"#;
    let msgs = check(src);
    assert!(
        msgs.iter().any(|m|
            m.contains("placement") && m.contains("selects no cores")),
        "expected empty-range diagnostic, got: {:?}",
        msgs
    );
}

#[test]
fn placement_pinned_cores_backwards_inclusive_range_rejected() {
    let src = r#"
locus Worker { run() { } }

main locus App {
    params {
        w: Worker = Worker { };
    }
    placement {
        w: pinned(cores = 8..=4);
    }
}

fn main() { App { }; }
"#;
    let msgs = check(src);
    assert!(
        msgs.iter().any(|m|
            m.contains("placement") && m.contains("selects no cores")),
        "expected empty-range diagnostic for 8..=4, got: {:?}",
        msgs
    );
}

#[test]
fn placement_pinned_cores_duplicate_set_element_rejected() {
    let src = r#"
locus Worker { run() { } }

main locus App {
    params {
        w: Worker = Worker { };
    }
    placement {
        w: pinned(cores = {2, 4, 2});
    }
}

fn main() { App { }; }
"#;
    let msgs = check(src);
    assert!(
        msgs.iter().any(|m|
            m.contains("placement") && m.contains("duplicate core")),
        "expected duplicate-core diagnostic, got: {:?}",
        msgs
    );
}

// === Topology Phase 1b (2026-07-05): topology { } + node/l3 ====

#[test]
fn topology_and_node_l3_placement_clean() {
    let src = r#"
locus W { run() { } }

main locus App {
    topology {
        reserve cores 0..1;
        node 0 {
            l3 fast { cores 1..3; }
            l3 slow { cores 3..5; }
        }
    }
    params {
        a: W = W { };
        b: W = W { };
    }
    placement {
        a: pinned(node = 0);
        b: pinned(l3 = fast);
    }
}

fn main() { App { }; }
"#;
    let msgs = check(src);
    assert!(
        msgs.iter().all(|m| !m.contains("topology") && !m.contains("placement")),
        "expected clean topology + node/l3 placement, got: {:?}",
        msgs
    );
}

#[test]
fn topology_undeclared_node_rejected() {
    let src = r#"
locus W { run() { } }
main locus App {
    topology { node 0 { l3 x { cores 1..3; } } }
    params { w: W = W { }; }
    placement { w: pinned(node = 7); }
}
fn main() { App { }; }
"#;
    let msgs = check(src);
    assert!(
        msgs.iter().any(|m| m.contains("node `7`") && m.contains("does not declare")),
        "expected undeclared-node diagnostic, got: {:?}",
        msgs
    );
}

#[test]
fn topology_undeclared_l3_rejected() {
    let src = r#"
locus W { run() { } }
main locus App {
    topology { node 0 { l3 fast { cores 1..3; } } }
    params { w: W = W { }; }
    placement { w: pinned(l3 = nope); }
}
fn main() { App { }; }
"#;
    let msgs = check(src);
    assert!(
        msgs.iter().any(|m| m.contains("cache domain `nope`") && m.contains("does not declare")),
        "expected undeclared-l3 diagnostic, got: {:?}",
        msgs
    );
}

#[test]
fn topology_node_l3_without_block_rejected() {
    let src = r#"
locus W { run() { } }
main locus App {
    params { w: W = W { }; }
    placement { w: pinned(node = 0); }
}
fn main() { App { }; }
"#;
    let msgs = check(src);
    assert!(
        msgs.iter().any(|m| m.contains("needs a `topology") ),
        "expected 'needs a topology block' diagnostic, got: {:?}",
        msgs
    );
}

#[test]
fn topology_duplicate_node_id_rejected() {
    let src = r#"
locus W { run() { } }
main locus App {
    topology {
        node 0 { l3 a { cores 1..3; } }
        node 0 { l3 b { cores 3..5; } }
    }
    params { w: W = W { }; }
    placement { w: pinned(node = 0); }
}
fn main() { App { }; }
"#;
    let msgs = check(src);
    assert!(
        msgs.iter().any(|m| m.contains("duplicate NUMA node id `0`")),
        "expected duplicate-node diagnostic, got: {:?}",
        msgs
    );
}

#[test]
fn topology_duplicate_l3_name_rejected() {
    let src = r#"
locus W { run() { } }
main locus App {
    topology {
        node 0 { l3 hot { cores 1..3; } }
        node 1 { l3 hot { cores 3..5; } }
    }
    params { w: W = W { }; }
    placement { w: pinned(l3 = hot); }
}
fn main() { App { }; }
"#;
    let msgs = check(src);
    assert!(
        msgs.iter().any(|m| m.contains("duplicate L3 domain name `hot`")),
        "expected duplicate-l3-name diagnostic, got: {:?}",
        msgs
    );
}

#[test]
fn topology_overlapping_domains_rejected() {
    let src = r#"
locus W { run() { } }
main locus App {
    topology {
        node 0 {
            l3 a { cores 1..4; }
            l3 b { cores 3..6; }
        }
    }
    params { w: W = W { }; }
    placement { w: pinned(node = 0); }
}
fn main() { App { }; }
"#;
    let msgs = check(src);
    assert!(
        msgs.iter().any(|m| m.contains("core 3 is claimed by both")),
        "expected overlapping-domains diagnostic, got: {:?}",
        msgs
    );
}

#[test]
fn topology_domain_overlaps_reserved_rejected() {
    let src = r#"
locus W { run() { } }
main locus App {
    topology {
        reserve cores 0..3;
        node 0 { l3 a { cores 2..5; } }
    }
    params { w: W = W { }; }
    placement { w: pinned(node = 0); }
}
fn main() { App { }; }
"#;
    let msgs = check(src);
    assert!(
        msgs.iter().any(|m| m.contains("both `reserve`d")),
        "expected reserved-overlap diagnostic, got: {:?}",
        msgs
    );
}

/// GH #2439: a direct pin onto a reserved core is refused, as a domain
/// on one is; one outside the reserve is clean.
#[test]
fn pinned_core_on_a_reserved_core_rejected() {
    let src = r#"
locus W { run() { } }
main locus App {
    topology {
        reserve cores 0..2;
        node 0 { l3 a { cores 2..5; } }
    }
    params { w: W = W { }; v: W = W { }; }
    placement { w: pinned(core = 1); v: pinned(cores = 3..5); }
}
fn main() { App { }; }
"#;
    let msgs = check(src);
    assert!(
        msgs.iter().any(|m| m.contains("placement entry `w`") && m.contains("core 1 is `reserve`d")),
        "expected the reserved-pin diagnostic, got: {:?}",
        msgs
    );
    assert!(!msgs.iter().any(|m| m.contains("placement entry `v`")), "{:?}", msgs);
}

/// GH #2439 review: a named pool's core affinity binds its worker thread,
/// so a reserved core is refused there too.
#[test]
fn pool_core_on_a_reserved_core_rejected() {
    let src = r#"
locus W { run() { } }
main locus App {
    topology {
        reserve cores 0..2;
        node 0 { l3 a { cores 2..5; } }
    }
    params { w: W = W { }; v: W = W { }; }
    placement { w: cooperative(pool = workers, core = 1); v: cooperative(pool = others, cores = 3..5); }
}
fn main() { App { }; }
"#;
    let msgs = check(src);
    assert!(
        msgs.iter().any(|m| m.contains("placement entry `w`") && m.contains("core 1 is `reserve`d")),
        "expected the reserved-pool diagnostic, got: {:?}",
        msgs
    );
    assert!(!msgs.iter().any(|m| m.contains("placement entry `v`")), "{:?}", msgs);
}

// === Topology Phase 1c (2026-07-05): replicas ================

#[test]
fn replicas_clean() {
    let src = r#"
locus W { run() { } }

main locus App {
    params { workers: W = W { }; }
    placement { workers: pinned(cores = 4..12, replicas = 8); }
}

fn main() { App { }; }
"#;
    let msgs = check(src);
    assert!(
        msgs.iter().all(|m| !m.contains("placement") && !m.contains("replicas")),
        "expected clean replicas placement, got: {:?}",
        msgs
    );
}

#[test]
fn replicas_zero_rejected() {
    let src = r#"
locus W { run() { } }

main locus App {
    params { w: W = W { }; }
    placement { w: pinned(cores = 4..12, replicas = 0); }
}

fn main() { App { }; }
"#;
    let msgs = check(src);
    assert!(
        msgs.iter().any(|m| m.contains("replicas = 0") && m.contains("at least 1")),
        "expected replicas>=1 diagnostic, got: {:?}",
        msgs
    );
}

#[test]
fn replicas_composes_with_node() {
    let src = r#"
locus W { run() { } }

main locus App {
    topology { node 0 { l3 fast { cores 4..8; } } }
    params { w: W = W { }; }
    placement { w: pinned(node = 0, replicas = 4); }
}

fn main() { App { }; }
"#;
    let msgs = check(src);
    assert!(
        msgs.iter().all(|m| !m.contains("placement") && !m.contains("replicas")),
        "expected clean node+replicas placement, got: {:?}",
        msgs
    );
}

// ---------------------------------------------------------------
// Pool starvation (downstream handoff 2026-07-14): two statically
// non-returning run() bodies on one cooperative pool — the pool
// runs each run() to completion in birth order, so the second
// never starts. Silent at runtime (bus handlers still fire at
// sleep/yield drains), so the typechecker warns. The real-world
// shape: a publish-only 1s metronome on pool `main` starved the
// main locus's own run() — boot "completed" with no ports bound.
// ---------------------------------------------------------------

const STARVED: &str = "never start";

#[test]
fn two_nonreturning_runs_on_one_pool_warn() {
    let src = r#"
locus W1 { run() { while true { std::time::sleep(1ms); } } }
locus W2 { run() { while true { std::time::sleep(1ms); } } }

main locus App {
    params {
        a: W1 = W1 { };
        b: W2 = W2 { };
    }
    placement {
        a: cooperative(pool = io);
        b: cooperative(pool = io);
    }
}

fn main() { App { }; }
"#;
    let msgs = check(src);
    let warn = msgs.iter().find(|m| m.contains(STARVED));
    let warn = warn.unwrap_or_else(|| {
        panic!("expected a pool-starvation warning, got: {:?}", msgs)
    });
    assert!(warn.contains("`io`"), "should name the pool: {}", warn);
    assert!(warn.contains("`a`") && warn.contains("`b`"), "should name both fields: {}", warn);
}

#[test]
fn metronome_starves_main_locus_run_warns() {
    // The exact real-world shape: `while !self.draining { sleep; publish }`
    // metronome with NO placement entry (defaults to pool main) + a main
    // locus whose own run() never returns.
    let src = r#"
type TickMsg { n: Int; }

locus Metronome {
    params { n: Int = 0; }
    bus { publish "tick" of type TickMsg; }
    run() {
        while !self.draining {
            std::time::sleep(1s);
            "tick" <- TickMsg { n: self.n };
        }
    }
}

main locus App {
    params {
        metro: Metronome = Metronome { };
    }
    run() {
        while true { std::time::sleep(1s); }
    }
}

fn main() { App { }; }
"#;
    let msgs = check(src);
    let warn = msgs.iter().find(|m| m.contains(STARVED));
    let warn = warn.unwrap_or_else(|| {
        panic!("expected the metronome-vs-main starvation warning, got: {:?}", msgs)
    });
    assert!(warn.contains("`Metronome`"), "should name the metronome: {}", warn);
    assert!(warn.contains("`App`"), "should name the main locus: {}", warn);
    assert!(
        warn.contains("params-init"),
        "the pool-main flavor should explain the boot-hang shape: {}",
        warn
    );
}

#[test]
fn metronome_with_explicit_pool_main_also_warns() {
    let src = r#"
locus Metronome {
    run() { while !self.draining { std::time::sleep(1s); } }
}

main locus App {
    params { metro: Metronome = Metronome { }; }
    placement { metro: cooperative(pool = main); }
    run() { while true { std::time::sleep(1s); } }
}

fn main() { App { }; }
"#;
    let msgs = check(src);
    assert!(
        msgs.iter().any(|m| m.contains(STARVED)),
        "explicit pool=main must warn like the default: {:?}",
        msgs
    );
}

#[test]
fn one_nonreturning_plus_event_driven_no_warning() {
    let src = r#"
locus Loop { run() { while true { std::time::sleep(1s); } } }
locus Quiet { run() { std::time::sleep(1ms); } }

main locus App {
    params {
        l: Loop = Loop { };
        q: Quiet = Quiet { };
    }
    placement {
        l: cooperative(pool = io);
        q: cooperative(pool = io);
    }
}

fn main() { App { }; }
"#;
    let msgs = check(src);
    assert!(
        !msgs.iter().any(|m| m.contains(STARVED)),
        "one forever-run + one event-driven locus is the sanctioned shape: {:?}",
        msgs
    );
}

#[test]
fn nonreturning_runs_on_different_pools_no_warning() {
    let src = r#"
locus W1 { run() { while true { std::time::sleep(1ms); } } }
locus W2 { run() { while true { std::time::sleep(1ms); } } }

main locus App {
    params {
        a: W1 = W1 { };
        b: W2 = W2 { };
    }
    placement {
        a: cooperative(pool = io);
        b: cooperative(pool = net);
    }
}

fn main() { App { }; }
"#;
    let msgs = check(src);
    assert!(
        !msgs.iter().any(|m| m.contains(STARVED)),
        "separate pools each run their own run(): {:?}",
        msgs
    );
}

#[test]
fn bounded_and_breaking_loops_no_warning() {
    let src = r#"
locus Counted {
    run() {
        let mut i = 0;
        while i < 3 { std::time::sleep(1ms); i = i + 1; }
    }
}
locus Breaks {
    run() {
        while true { std::time::sleep(1ms); break; }
    }
}

main locus App {
    params {
        c: Counted = Counted { };
        b: Breaks = Breaks { };
    }
    placement {
        c: cooperative(pool = io);
        b: cooperative(pool = io);
    }
}

fn main() { App { }; }
"#;
    let msgs = check(src);
    assert!(
        !msgs.iter().any(|m| m.contains(STARVED)),
        "loops that exit are not statically non-returning: {:?}",
        msgs
    );
}

#[test]
fn flag_flipped_by_handler_no_warning() {
    // `while !self.stop` where a bus handler assigns the flag: the loop
    // can exit (handlers fire during sleep-slice drains) — must not warn.
    let src = r#"
type Halt { n: Int; }

locus Stoppable {
    params { stop: Bool = false; }
    bus { subscribe "halt" as on_halt of type Halt; }
    fn on_halt(h: Halt) { self.stop = true; }
    run() { while !self.stop { std::time::sleep(1s); } }
}
locus Loop { run() { while true { std::time::sleep(1s); } } }

main locus App {
    params {
        s: Stoppable = Stoppable { };
        l: Loop = Loop { };
    }
    placement {
        s: cooperative(pool = io);
        l: cooperative(pool = io);
    }
}

fn main() { App { }; }
"#;
    let msgs = check(src);
    assert!(
        !msgs.iter().any(|m| m.contains(STARVED)),
        "a handler-assigned exit flag makes the loop exitable: {:?}",
        msgs
    );
}

#[test]
fn never_assigned_flag_warns() {
    // `while !self.f` where nothing ever assigns `f` (default false):
    // provably never flips — counts as non-returning.
    let src = r#"
locus Stuck {
    params { f: Bool = false; }
    run() { while !self.f { std::time::sleep(1s); } }
}
locus Loop { run() { while true { std::time::sleep(1s); } } }

main locus App {
    params {
        s: Stuck = Stuck { };
        l: Loop = Loop { };
    }
    placement {
        s: cooperative(pool = io);
        l: cooperative(pool = io);
    }
}

fn main() { App { }; }
"#;
    let msgs = check(src);
    assert!(
        msgs.iter().any(|m| m.contains(STARVED)),
        "a never-assigned false flag is a forever loop: {:?}",
        msgs
    );
}

#[test]
fn pinned_partner_no_warning() {
    let src = r#"
locus W1 { run() { while true { std::time::sleep(1ms); } } }
locus W2 { run() { while true { std::time::sleep(1ms); } } }

main locus App {
    params {
        a: W1 = W1 { };
        b: W2 = W2 { };
    }
    placement {
        a: cooperative(pool = io);
        b: pinned;
    }
}

fn main() { App { }; }
"#;
    let msgs = check(src);
    assert!(
        !msgs.iter().any(|m| m.contains(STARVED)),
        "pinned owns its thread — no pool sharing: {:?}",
        msgs
    );
}

#[test]
fn async_io_pool_no_starvation_warning() {
    let src = r#"
locus W1 { run() { while true { std::time::sleep(1ms); } } }
locus W2 { run() { while true { std::time::sleep(1ms); } } }

main locus App {
    params {
        a: W1 = W1 { };
        b: W2 = W2 { };
    }
    placement {
        a: cooperative(pool = io) where async_io;
        b: cooperative(pool = io) where async_io;
    }
}

fn main() { App { }; }
"#;
    let msgs = check(src);
    assert!(
        !msgs.iter().any(|m| m.contains(STARVED)),
        "async_io run-cells are parkable coros — runs interleave: {:?}",
        msgs
    );
}

#[test]
fn dead_receiver_error_suppresses_starvation_warning() {
    // When the dead-receiver ERROR fires for a pool, the starvation
    // warning for that pool stays quiet (the error already says the
    // thread is monopolized).
    let src = r#"
type Tick { n: Int; }

locus Gateway {
    params { buf: std::bytes::BytesBuilder = std::bytes::BytesBuilder { initial_cap: 64 }; }
    bus { subscribe "tick" as on_tick of type Tick; }
    fn on_tick(t: Tick) { }
    run() { while true { let n = std::io::tls::recv_into(0, self.buf, 64); } }
}

locus Feed {
    bus { publish "tick" of type Tick; }
    run() { while true { "tick" <- Tick { n: 1 }; } }
}

main locus App {
    params {
        gw: Gateway = Gateway { };
        feed: Feed  = Feed { };
    }
    placement {
        gw: cooperative(pool = ws);
        feed: cooperative(pool = ws);
    }
}

fn main() { App { }; }
"#;
    let msgs = check(src);
    assert!(
        msgs.iter().any(|m| m.contains(DEAD_RX)),
        "the dead-receiver error should fire: {:?}",
        msgs
    );
    assert!(
        !msgs.iter().any(|m| m.contains(STARVED)),
        "the starvation warning is suppressed when the error already fired: {:?}",
        msgs
    );
}

// === GH #826: a pinned placement forbids a loop ====================
//
// A `pinned` entry gives its field its own OS thread; the join record
// (the deferred-dissolve slot and the `pthread_t` beside it) is one
// alloca per instantiation SITE, so a site inside a loop overwrites it
// every iteration and the scope-exit flush joins only the LAST
// instance — every earlier thread is orphaned with its arena live.
// `placement { }` is main-only, so the reachable shape is the main
// locus itself instantiated inside a loop. Judged since F.40 phase 3,
// C7 over the placement table's root constructions
// (`hale_types::lowering_laws`), which the harness demands too.

/// The GH #826 rejection, keyed on a substring stable across message
/// edits.
const PINNED_LOOP: &str = "is instantiated inside a loop, but its";

/// Error-severity messages only. The hot-path lint WARNS about the
/// same literal, so a message-only assertion could not tell a
/// rejection from an advisory.
fn errors(src: &str) -> Vec<String> {
    let prog = parse_source(src).expect("parse failed");
    check_program(&prog)
        .into_iter()
        .filter(|d| d.is_error())
        .map(|d| d.message)
        .collect()
}

fn pinned_app(body: &str) -> String {
    format!(
        r#"
locus Worker {{
    params {{ id: Int = 0; }}
    run() {{ }}
}}

main locus App {{
    params {{
        w: Worker = Worker {{ id: 1 }};
    }}
    placement {{
        w: pinned;
    }}
}}

fn main() {{
{}
    return 0;
}}
"#,
        body
    )
}

#[test]
fn pinned_placement_locus_in_while_loop_rejected() {
    let msgs = errors(&pinned_app(
        "    let mut i = 0;\n    while i < 3 { App { }; i = i + 1; }",
    ));
    assert!(
        msgs.iter().any(|m| m.contains(PINNED_LOOP)
            && m.contains("`App`")
            && m.contains("`w`")),
        "expected the GH #826 rejection naming the locus and the pinned \
         field, got: {:?}",
        msgs
    );
}

#[test]
fn pinned_placement_locus_in_for_loop_rejected() {
    let msgs = errors(&pinned_app("    for i in 0..3 { App { }; }"));
    assert!(
        msgs.iter().any(|m| m.contains(PINNED_LOOP)),
        "a `for` body is a loop body too: {:?}",
        msgs
    );
}

#[test]
fn pinned_placement_let_bound_in_loop_rejected() {
    let msgs = errors(&pinned_app(
        "    let mut i = 0;\n    while i < 3 { let a = App { }; i = i + 1; }",
    ));
    assert!(
        msgs.iter().any(|m| m.contains(PINNED_LOOP)),
        "a `let`-bound instantiation takes the same per-site slot: {:?}",
        msgs
    );
}

#[test]
fn pinned_placement_in_nested_block_in_loop_rejected() {
    let msgs = errors(&pinned_app(
        "    let mut i = 0;\n    while i < 3 {\n        if i > 0 {\n            App { };\n        }\n        i = i + 1;\n    }",
    ));
    assert!(
        msgs.iter().any(|m| m.contains(PINNED_LOOP)),
        "loop depth survives an inner block: {:?}",
        msgs
    );
}

#[test]
fn pinned_placement_in_locus_method_loop_rejected() {
    // The loop lives in a locus method body, not a free fn — the
    // walker has to reach locus members, not just top-level
    // `TopDecl::Fn`.
    let src = r#"
locus Worker {
    params { id: Int = 0; }
    run() { }
}

locus Driver {
    fn spin() {
        let mut i = 0;
        while i < 3 {
            App { };
            i = i + 1;
        }
    }
}

main locus App {
    params {
        w: Worker = Worker { id: 1 };
        d: Driver = Driver { };
    }
    placement {
        w: pinned;
    }
}

fn main() { App { }; return 0; }
"#;
    let msgs = errors(src);
    assert!(
        msgs.iter().any(|m| m.contains(PINNED_LOOP)),
        "a loop inside a locus method is a loop: {:?}",
        msgs
    );
}

#[test]
fn pinned_placement_outside_a_loop_is_clean() {
    let msgs = errors(&pinned_app("    App { };\n    App { };"));
    assert!(
        !msgs.iter().any(|m| m.contains(PINNED_LOOP)),
        "two straight-line sites are two slots — both are joined: {:?}",
        msgs
    );
}

#[test]
fn cooperative_placement_in_a_loop_is_clean() {
    // The control that isolates `pinned`: a cooperative field spawns
    // no thread of its own, and GH #815 already reclaims the whole
    // tree per iteration.
    let src = r#"
locus Worker {
    params { id: Int = 0; }
    run() { }
}

main locus App {
    params {
        w: Worker = Worker { id: 1 };
    }
    placement {
        w: cooperative(pool = io);
    }
}

fn main() {
    let mut i = 0;
    while i < 3 { App { }; i = i + 1; }
    return 0;
}
"#;
    let msgs = errors(src);
    assert!(
        !msgs.iter().any(|m| m.contains(PINNED_LOOP)),
        "only `pinned` spawns the per-instance thread: {:?}",
        msgs
    );
}

#[test]
fn no_placement_block_in_a_loop_is_clean() {
    let src = r#"
locus Worker {
    params { id: Int = 0; }
    run() { }
}

main locus App {
    params {
        w: Worker = Worker { id: 1 };
    }
}

fn main() {
    let mut i = 0;
    while i < 3 { App { }; i = i + 1; }
    return 0;
}
"#;
    let msgs = errors(src);
    assert!(
        !msgs.iter().any(|m| m.contains(PINNED_LOOP)),
        "no placement block, no pinned thread: {:?}",
        msgs
    );
}

#[test]
fn factory_called_in_a_loop_is_not_flagged() {
    // The literal is not in a loop, so the pinned entry is flushed at
    // `boot`'s own fn exit and every call joins its own thread
    // (verified under LSan). The check is positional on purpose: this
    // shape is the fix, not a hole.
    let src = r#"
locus Worker {
    params { id: Int = 0; }
    run() { }
}

main locus App {
    params {
        w: Worker = Worker { id: 1 };
    }
    placement {
        w: pinned;
    }
}

fn boot() { App { }; }

fn main() {
    let mut i = 0;
    while i < 3 { boot(); i = i + 1; }
    return 0;
}
"#;
    let msgs = errors(src);
    assert!(
        !msgs.iter().any(|m| m.contains(PINNED_LOOP)),
        "a fn call in a loop is not a locus literal in a loop: {:?}",
        msgs
    );
}

#[test]
fn pinned_loop_diagnostic_points_at_the_placement_entry() {
    let src = pinned_app(
        "    let mut i = 0;\n    while i < 3 { App { }; i = i + 1; }",
    );
    let prog = parse_source(&src).expect("parse failed");
    let diag = check_program(&prog)
        .into_iter()
        .find(|d| d.is_error() && d.message.contains(PINNED_LOOP))
        .expect("GH #826 rejection");
    let entry = diag
        .related
        .first()
        .cloned()
        .expect("the rejection carries the placement entry");
    let (rspan, label) = (entry.span, entry.label);
    assert!(
        label.contains("pinned") && label.contains("`w`"),
        "related label names the placed field: {:?}",
        label
    );
    let text = &src[rspan.start.as_usize()..rspan.end.as_usize()];
    assert!(
        text.contains("pinned"),
        "related span should cover the placement entry, covers {:?}",
        text
    );
}

// === GH #890: a placement entry no instantiation consumes ========
//
// A placement entry reaches codegen as an override on the NEXT locus
// LITERAL lowered for its field. A factory call lowers none — the
// literal is inside the factory, already born and run by the time the
// value comes back — so the entry sat untaken until the next field's
// turn through the params-init loop reset it: no thread, no pool, no
// diagnostic. The A/B in the issue differed only in the default's
// spelling, and the factory spelling had one fewer `pthread_create`
// call site in the binary and ran in strict declaration order.
//
// The rule is not factory-shaped: EVERY entry must be consumed by
// exactly one instantiation, whether the value comes from the params
// default or from the init at the instantiation site. Judged since F.40
// phase 3, C7 over the placement table's root and its constructions
// (`hale_types::lowering_laws`), which the harness demands too.

const UNCONSUMED: &str = "names a field no locus literal initialises";

#[test]
fn placement_over_a_factory_default_is_rejected() {
    let src = r#"
locus Worker { run() { } }

fn make_worker() -> Worker { Worker { } }

main locus App {
    params {
        a: Worker = make_worker();
        b: Int = 7;
    }
    placement {
        a: pinned;
    }
}

fn main() { App { }; }
"#;
    let msgs = errors(src);
    assert!(
        msgs.iter().any(|m| m.contains(UNCONSUMED)),
        "a factory default carries no placement: {:?}",
        msgs
    );
}

#[test]
fn placement_over_a_locus_literal_default_stays_clean() {
    // The control half of the issue's A/B: the same program with the
    // default spelled as the literal. This one honours the entry.
    let src = r#"
locus Worker { run() { } }

fn make_worker() -> Worker { Worker { } }

main locus App {
    params {
        a: Worker = Worker { };
        b: Int = 7;
    }
    placement {
        a: pinned;
    }
}

fn main() { App { }; }
"#;
    let msgs = errors(src);
    assert!(
        !msgs.iter().any(|m| m.contains(UNCONSUMED)),
        "a locus-literal default consumes the entry: {:?}",
        msgs
    );
}

#[test]
fn placement_over_a_factory_supplied_at_the_site_is_rejected() {
    // The other half of the backstop. The field has no default, so the
    // value — and the placement with it — comes from the init at the
    // instantiation site. A call there drops the entry exactly as a
    // factory default does.
    let src = r#"
locus Worker { run() { } }

fn make_worker() -> Worker { Worker { } }

main locus App {
    params {
        a: Worker;
        b: Int = 7;
    }
    placement {
        a: pinned;
    }
}

fn main() { App { a: make_worker() }; }
"#;
    let msgs = errors(src);
    assert!(
        msgs.iter().any(|m| m.contains(UNCONSUMED)),
        "a call at the instantiation site carries no placement: {:?}",
        msgs
    );
}

#[test]
fn placement_over_a_literal_supplied_at_the_site_stays_clean() {
    // Its control: a no-default placed field IS honoured when the site
    // writes the literal, and that shape must keep working.
    let src = r#"
locus Worker { run() { } }

main locus App {
    params {
        a: Worker;
        b: Int = 7;
    }
    placement {
        a: pinned;
    }
}

fn main() { App { a: Worker { } }; }
"#;
    let msgs = errors(src);
    assert!(
        !msgs.iter().any(|m| m.contains(UNCONSUMED)),
        "a literal at the instantiation site consumes the entry: {:?}",
        msgs
    );
}

#[test]
fn a_default_every_site_overrides_is_not_a_dropped_placement() {
    // The default is dead text here — every instantiation supplies the
    // field with a literal, so the entry IS consumed and the default's
    // spelling never reaches codegen. Flagging it would be a false
    // positive.
    let src = r#"
locus Worker { run() { } }

fn make_worker() -> Worker { Worker { } }

main locus App {
    params {
        a: Worker = make_worker();
        b: Int = 7;
    }
    placement {
        a: pinned;
    }
}

fn main() { App { a: Worker { } }; }
"#;
    let msgs = errors(src);
    assert!(
        !msgs.iter().any(|m| m.contains(UNCONSUMED)),
        "an overridden default is not a dropped entry: {:?}",
        msgs
    );
}

#[test]
fn cooperative_pool_over_a_factory_default_is_rejected() {
    // The drop is not pinned-only: the parallel pool override rides
    // the same slot, so `cooperative(pool = X)` over a factory-built
    // field silently leaves the locus on main.
    let src = r#"
locus Worker { run() { } }

fn make_worker() -> Worker { Worker { } }

main locus App {
    params {
        a: Worker = make_worker();
    }
    placement {
        a: cooperative(pool = io);
    }
}

fn main() { App { }; }
"#;
    let msgs = errors(src);
    assert!(
        msgs.iter().any(|m| m.contains(UNCONSUMED)),
        "a pool entry over a factory default is dropped too: {:?}",
        msgs
    );
}

#[test]
fn unconsumed_placement_diagnostic_points_at_the_entry() {
    let src = r#"
locus Worker { run() { } }

fn make_worker() -> Worker { Worker { } }

main locus App {
    params {
        a: Worker = make_worker();
    }
    placement {
        a: pinned;
    }
}

fn main() { App { }; }
"#;
    let prog = parse_source(src).expect("parse failed");
    let diag = check_program(&prog)
        .into_iter()
        .find(|d| d.is_error() && d.message.contains(UNCONSUMED))
        .expect("GH #890 rejection");
    assert!(
        diag.message.contains("a: Worker = Worker { };"),
        "the message spells the literal form: {:?}",
        diag.message
    );
    let primary = &src[diag.span.start.as_usize()..diag.span.end.as_usize()];
    assert_eq!(
        primary, "make_worker()",
        "the primary span covers the initialiser that drops the entry"
    );
    let entry = diag
        .related
        .first()
        .cloned()
        .expect("the rejection carries the placement entry");
    let (rspan, label) = (entry.span, entry.label);
    assert!(
        label.contains("`a`") && label.contains("placed"),
        "related label names the placed field: {:?}",
        label
    );
    let text = &src[rspan.start.as_usize()..rspan.end.as_usize()];
    assert!(
        text.contains("pinned"),
        "related span should cover the placement entry, covers {:?}",
        text
    );
}

#[test]
fn an_imported_seeds_main_placement_is_not_flagged() {
    // An imported seed's main locus is renamed `__lib_*` and marked
    // `imported` by the cross-seed rename pass (GH #1104 piece 5, here
    // by hand), and is not the deployment root: the entry is the
    // seed's own, so its entries never reach the plan and flagging them
    // (as a drop the author could fix) would be a false positive. The
    // same scope rule rule 17's check uses.
    let src = r#"
locus Worker { run() { } }

fn make_worker() -> Worker { Worker { } }

main locus __lib_App {
    params {
        a: Worker = make_worker();
    }
    placement {
        a: pinned;
    }
}

fn main() { }
"#;
    let mut prog = parse_source(src).expect("parse failed");
    for item in &mut prog.items {
        if let hale_syntax::ast::TopDecl::Locus(l) = item {
            l.imported = l.name.name.starts_with("__lib_");
        }
    }
    let msgs: Vec<String> =
        check_program(&prog).into_iter().filter(|d| d.is_error()).map(|d| d.message).collect();
    assert!(
        !msgs.iter().any(|m| m.contains(UNCONSUMED)),
        "an imported seed's main is not the deployment root: {:?}",
        msgs
    );
}

/// F.40 phase 3, C7: rule 18 judges the placement table's constructions
/// of the root, every literal of the root declaration wherever a scope
/// holds it. The walk it replaced did not descend into a block
/// statement, so this program checked clean and lowering then refused
/// it without a span. (Spelled without a raw string so the corpus does
/// not harvest it.)
#[test]
fn a_factory_supplied_at_a_site_inside_a_block_statement_is_rejected() {
    let src = "locus Worker { run() { } }\n\
               fn make_worker() -> Worker { return Worker { }; }\n\
               main locus App { params { a: Worker; } placement { a: pinned; } }\n\
               fn main() {\n\
               \x20   {\n\
               \x20       App { a: make_worker() };\n\
               \x20   }\n\
               }\n";
    let msgs = errors(src);
    assert!(
        msgs.iter().any(|m| m.contains(UNCONSUMED) && m.contains("the value supplied for `a` here is a call")),
        "expected rule 18 at the site inside the block, got: {:?}",
        msgs
    );
}

// Rule 6 (F.31), judged by the checker since F.40 phase 0. Before
// that the only evaluator was a spanless CodegenError at lowering,
// so `hale check` and the LSP accepted a program `hale build` refused.

#[test]
fn pinned_locus_that_accepts_children_is_refused_at_the_entry() {
    let src = r#"
locus Child { run() { } }
locus Coord {
    accept(c: Child) { }
    run() { }
}

main locus App {
    params {
        w: Coord = Coord { };
    }
    placement {
        w: pinned;
    }
}

fn main() { App { }; }
"#;
    let msgs = check(src);
    assert!(
        msgs.iter().any(|m| m.contains("placement entry `w`")
            && m.contains("`Coord` is placed `pinned`")
            && m.contains("accept()")
            && m.contains("rule 6")),
        "expected the rule 6 refusal at the placement entry, got: {:?}",
        msgs
    );
}

#[test]
fn pinned_locus_with_a_birth_closure_is_refused_at_the_entry() {
    let src = r#"
locus Worker {
    params { n: Int = 0; }
    closure ready { self.n ~~ self.n within 0; epoch birth; }
    run() { }
}

main locus App {
    params {
        w: Worker = Worker { };
    }
    placement {
        w: pinned;
    }
}

fn main() { App { }; }
"#;
    let msgs = check(src);
    assert!(
        msgs.iter().any(|m| m.contains("placement entry `w`")
            && m.contains("`birth`")
            && m.contains("rule 6")),
        "expected the rule 6 refusal for a birth closure, got: {:?}",
        msgs
    );
}

#[test]
fn pinned_locus_with_a_dissolve_closure_is_refused_at_the_entry() {
    let src = r#"
locus Worker {
    params { n: Int = 0; }
    closure settled { self.n ~~ self.n within 0; epoch dissolve; }
    run() { }
}

main locus App {
    params {
        w: Worker = Worker { };
    }
    placement {
        w: pinned;
    }
}

fn main() { App { }; }
"#;
    let msgs = check(src);
    assert!(
        msgs.iter().any(|m| m.contains("placement entry `w`") && m.contains("rule 6")),
        "expected the rule 6 refusal for a dissolve closure, got: {:?}",
        msgs
    );
}

/// A closure with no `epoch` clause is a dissolve closure (the AST's
/// one rule), so it is refused too: a first cut of this rule looked
/// only for a written `epoch dissolve` and let it through `hale
/// check` while `hale build` refused it.
#[test]
fn pinned_locus_with_an_epoch_less_closure_is_refused_as_dissolve() {
    let src = r#"
locus Worker {
    params { n: Int = 0; }
    closure settled { self.n ~~ self.n within 0; }
    run() { }
}

main locus App {
    params {
        w: Worker = Worker { };
    }
    placement {
        w: pinned;
    }
}

fn main() { App { }; }
"#;
    let msgs = check(src);
    assert!(
        msgs.iter().any(|m| m.contains("placement entry `w`")
            && m.contains("dissolve is the default")
            && m.contains("rule 6")),
        "expected the rule 6 refusal for an epoch-less (dissolve) closure, got: {:?}",
        msgs
    );
}

#[test]
fn pinned_locus_with_an_explicit_closure_is_clean() {
    let src = r#"
locus Worker {
    params { n: Int = 0; }
    closure audited { self.n ~~ self.n within 0; epoch explicit; }
    run() { }
}

main locus App {
    params {
        w: Worker = Worker { };
    }
    placement {
        w: pinned;
    }
}

fn main() { App { }; }
"#;
    let msgs = check(src);
    assert!(
        msgs.iter().all(|m| !m.contains("rule 6")),
        "an explicit closure fires on the pinned thread, got: {:?}",
        msgs
    );
}

/// The epochs that fire on the pinned thread itself ship today
/// (example 40's pinned heartbeat with `epoch duration`, the pinned
/// restart tests with `epoch inline`, DNA's nerves connection): rule
/// 6 restricts only what the cascade must route.
#[test]
fn pinned_locus_with_inline_tick_and_duration_closures_is_clean() {
    let src = r#"
locus Worker {
    params { n: Int = 0; }
    closure fatal { epoch inline; }
    closure steady { self.n ~~ self.n within 0; epoch tick; }
    closure paced { self.n ~~ self.n within 0; epoch duration(20ms); }
    run() { }
}

main locus App {
    params {
        w: Worker = Worker { };
    }
    placement {
        w: pinned;
    }
}

fn main() { App { }; }
"#;
    let msgs = check(src);
    assert!(
        msgs.iter().all(|m| !m.contains("rule 6")),
        "inline, tick and duration closures are not restricted on a pinned locus, got: {:?}",
        msgs
    );
}

#[test]
fn the_same_locus_placed_cooperative_is_clean() {
    let src = r#"
locus Child { run() { } }
locus Coord {
    accept(c: Child) { }
    closure fatal { epoch inline; }
    run() { }
}

main locus App {
    params {
        w: Coord = Coord { };
    }
    placement {
        w: cooperative(pool = workers);
    }
}

fn main() { App { }; }
"#;
    let msgs = check(src);
    assert!(
        msgs.iter().all(|m| !m.contains("rule 6")),
        "rule 6 restricts pinned placement only, got: {:?}",
        msgs
    );
}

/// B-2 (F.40 phase 3, P1 3 of 6): a subscriber's `bounded(N, …)` is
/// legal only on a main-queue registration (spec/decisions.md F.37, its
/// scope facts), and a locus nested under a root field placed off main
/// registers on that field's thread. The rule read the legacy label,
/// which called the nested locus same-thread and accepted the bound; it
/// reads the placement table now, and refuses it with the message a
/// placed field always got.
fn bounded_nested_under(placement: &str) -> String {
    format!(
        r#"
type P {{ n: Int; }}
topic T {{ payload: P; }}

locus Kid {{
    params {{ got: Int = 0; }}
    bus {{ subscribe T as on_t bounded(4, drop_old); }}
    fn on_t(p: P) {{ self.got = self.got + 1; }}
}}

locus Owner {{
    params {{ k: Kid = Kid {{ }}; }}
}}

main locus App {{
    params {{ o: Owner = Owner {{ }}; }}
    placement {{ o: {placement}; }}
    bus {{ publish T; }}
    run() {{ T <- P {{ n: 1 }}; }}
}}

fn main() {{ App {{ }}; }}
"#
    )
}

#[test]
fn a_bounded_subscriber_nested_off_main_is_refused() {
    const REFUSED: &str = "subscriber `bounded(N, ...)` is only supported on main-queue subscribers at v1, and \
                           `Kid` is placed off-main — its pool/mailbox ring is already bounded with \
                           producer-blocking backpressure (GH #125)";
    for placement in ["pinned", "cooperative(pool = io)"] {
        let msgs = check(&bounded_nested_under(placement));
        assert_eq!(
            msgs.iter().filter(|m| m.as_str() == REFUSED).count(),
            1,
            "under `{placement}`: {msgs:?}"
        );
    }
    let msgs = check(&bounded_nested_under("cooperative(pool = main)"));
    assert!(!msgs.iter().any(|m| m.contains("bounded(N, ...)")), "on main the bound is legal: {msgs:?}");
}

fn assert_adapter_rule6_at_binding(src: &str, conflict: &str) {
    let program = parse_source(src).expect("parse");
    let diags = check_program(&program);
    let refusals: Vec<_> = diags.iter().filter(|d| d.is_error()).collect();
    assert_eq!(refusals.len(), 1, "one binding refusal: {diags:?}");
    let diag = refusals[0];
    assert!(
        diag.message.contains("adapter binding for topic `Beat`")
            && diag.message.contains(conflict)
            && diag.message.contains("rule 6"),
        "{diag:?}"
    );
    assert_eq!(&src[diag.span.start.as_usize()..diag.span.end.as_usize()], "Coord");
    assert!(diag.span.start.as_usize() > src.find("bindings").unwrap());
}

#[test]
fn adapter_binding_cannot_accept_children_but_a_cooperative_instance_can() {
    let src = r#"
type Ping { n: Int; }
topic Beat { payload: Ping; }
locus Child { }
locus Coord {
    accept(c: Child) { }
    fn send(subject: String, bytes: Bytes) { }
}
main locus App {
    bindings { Beat: Coord { }; }
    bus { publish Beat; }
}
fn main() { App { }; }
"#;
    assert_adapter_rule6_at_binding(src, "accept()");
    let cooperative = src.replace(
        "bindings { Beat: Coord { }; }",
        "params { c: Coord = Coord { }; } placement { c: cooperative(pool = io); }",
    );
    let msgs = errors(&cooperative);
    assert!(msgs.is_empty(), "the restriction belongs to the binding: {msgs:?}");
}

#[test]
fn adapter_binding_refuses_cascade_closures_but_allows_inline_closures() {
    let src = r#"
type Ping { n: Int; }
topic Beat { payload: Ping; }
locus Coord {
    params { n: Int = 0; }
    closure ready { self.n ~~ self.n within 0; epoch birth; }
    fn send(subject: String, bytes: Bytes) { }
}
main locus App {
    bindings { Beat: Coord { }; }
    bus { publish Beat; }
}
fn main() { App { }; }
"#;
    for epoch in ["epoch birth;", "epoch dissolve;", ""] {
        assert_adapter_rule6_at_binding(&src.replace("epoch birth;", epoch), "dissolve is the default");
    }
    let inline = src.replace("self.n ~~ self.n within 0; epoch birth;", "epoch inline;");
    let msgs = errors(&inline);
    assert!(msgs.is_empty(), "inline closures run on the adapter's thread: {msgs:?}");
}

// Rule 6 over the placement table (F.40 phase 3, C7): the judgment
// reads what each pinned instance realizes, so the shapes the entry
// walk missed, which lowering then refused without a span, are refused
// here, located. Each program's only error is the refusal, so it pins
// exactly what the deleted lowering refusal used to say late. (The
// third shape, a field the checker types `Unknown`, is a `std::` locus
// today, and none declares either feature: that its pinned row realizes
// the stdlib's declaration, where the law reads it, is pinned in
// `placement_table.rs`.)

fn the_only_error(src: &str) -> String {
    let msgs = errors(src);
    assert_eq!(msgs.len(), 1, "expected the rule 6 refusal and nothing else, got: {:?}", msgs);
    msgs.into_iter().next().unwrap()
}

/// `accept()` written with no parameter: the entry walk read the
/// resolved `accept_param`, which a parameterless accept leaves empty,
/// while lowering keyed on the member.
#[test]
fn pinned_locus_with_a_parameterless_accept_is_refused_at_the_entry() {
    let src = r#"
locus Coord {
    accept() { }
    run() { }
}

main locus App {
    params {
        w: Coord = Coord { };
    }
    placement {
        w: pinned;
    }
}

fn main() { App { }; }
"#;
    let msg = the_only_error(src);
    assert!(
        msg.starts_with("placement entry `w`: `Coord` is placed `pinned` but declares `accept()`")
            && msg.ends_with("(rule 6)"),
        "expected the rule 6 refusal for a parameterless accept, got: {msg}"
    );
}

/// An adapter inline in `bindings { }` has a thread of its own with no
/// placement entry naming it: the entry walk never saw it.
#[test]
fn an_adapter_binding_that_accepts_children_is_refused_at_the_binding_entry() {
    let src = r#"
type Tick { n: Int; }
topic Beat { payload: Tick; subject: "beat"; }

locus Child { run() { } }
locus Sink {
    accept(c: Child) { }
    fn send(subject: String, bytes: Bytes) { }
}

locus Pub {
    bus { publish Beat; }
    run() { Beat <- Tick { n: 1 }; }
}

main locus App {
    params { p: Pub = Pub { }; }
    bindings { Beat: Sink { }; }
}

fn main() { App { }; }
"#;
    assert_eq!(
        the_only_error(src),
        "adapter binding for topic `Beat`: `Sink` runs on its own pinned thread but declares `accept()`: a pinned locus owns its own thread and cannot \
         accept children; drop the feature from the adapter locus (rule 6)"
    );
}

#[test]
fn an_adapter_binding_with_a_dissolve_closure_is_refused_at_the_binding_entry() {
    let src = r#"
type Tick { n: Int; }
topic Beat { payload: Tick; subject: "beat"; }

locus Sink {
    params { sent: Int = 0; }
    closure settled { self.sent ~~ self.sent within 0; }
    fn send(subject: String, bytes: Bytes) { self.sent = self.sent + 1; }
}

locus Pub {
    bus { publish Beat; }
    run() { Beat <- Tick { n: 1 }; }
}

main locus App {
    params { p: Pub = Pub { }; }
    bindings { Beat: Sink { }; }
}

fn main() { App { }; }
"#;
    let msg = the_only_error(src);
    assert!(
        msg.starts_with("adapter binding for topic `Beat`: `Sink` runs on its own pinned thread")
            && msg.contains("dissolve is the default")
            && msg.ends_with("(rule 6)"),
        "expected the rule 6 refusal for an adapter's dissolve closure, got: {msg}"
    );
}

// Rule 6's witness (F.40 phase 4, W2): the refusal's message is as
// above, and its related locations are the chain the law walks, in
// order: the entry that pins the instance, the declaration it
// realizes, and the member that conflicts.

/// The only error's related locations, each as (the source text at its
/// span's start, up to `len` bytes, and its note).
fn rule_6_witness(src: &str) -> Vec<(String, String)> {
    let program = parse_source(src).expect("parse");
    let diags = check_program(&program);
    let errors: Vec<_> = diags.iter().filter(|d| d.is_error()).collect();
    assert_eq!(errors.len(), 1, "the rule 6 refusal and nothing else: {diags:?}");
    assert!(errors[0].message.ends_with("(rule 6)"), "{:?}", errors[0]);
    errors[0]
        .related
        .iter()
        .map(|r| {
            assert_eq!(r.origin, hale_syntax::SpanOrigin::Seed, "{r:?}");
            let at = &src[r.span.start.as_usize()..r.span.end.as_usize()];
            (at.lines().next().unwrap_or("").to_string(), r.label.clone())
        })
        .collect()
}

#[test]
fn rule_6_at_a_placement_entry_witnesses_the_entry_the_declaration_and_the_accept() {
    let src = r#"
locus Child { run() { } }
locus Coord {
    accept(c: Child) { }
    run() { }
}

main locus App {
    params {
        w: Coord = Coord { };
    }
    placement {
        w: pinned;
    }
}

fn main() { App { }; }
"#;
    assert_eq!(
        rule_6_witness(src),
        [
            ("w: pinned;".to_string(), "the instance runs on a thread of its own: field `w` is placed `pinned` here".to_string()),
            ("Coord".to_string(), "the instance realizes `Coord`, declared here".to_string()),
            ("accept(c: Child) { }".to_string(), "`Coord` declares `accept()` here".to_string()),
        ]
    );
}

#[test]
fn rule_6_at_a_placement_entry_witnesses_a_birth_closure_by_its_assertion() {
    let src = r#"
locus Worker {
    params { n: Int = 0; }
    closure audited { epoch inline; }
    closure ready { self.n ~~ self.n within 0; epoch birth; }
    run() { }
}

main locus App {
    params {
        w: Worker = Worker { };
    }
    placement {
        w: pinned;
    }
}

fn main() { App { }; }
"#;
    let witness = rule_6_witness(src);
    assert_eq!(witness.len(), 3, "{witness:?}");
    assert_eq!(witness[1].0, "Worker");
    assert_eq!(
        witness[2],
        (
            "self.n ~~ self.n within 0;".to_string(),
            "`Worker`'s closure `ready` fires inside the lifecycle cascade, at epoch `birth`: its assertion is here"
                .to_string()
        )
    );
    // A written `epoch dissolve` is named as written.
    let dissolve = rule_6_witness(&src.replace("epoch birth;", "epoch dissolve;"));
    assert!(dissolve[2].1.contains("at epoch `dissolve`: its assertion"), "{dissolve:?}");
}

#[test]
fn rule_6_at_an_adapter_binding_witnesses_the_binding_the_declaration_and_the_closure() {
    let src = r#"
type Tick { n: Int; }
topic Beat { payload: Tick; subject: "beat"; }

locus Sink {
    params { sent: Int = 0; }
    closure settled { self.sent ~~ self.sent within 0; }
    fn send(subject: String, bytes: Bytes) { self.sent = self.sent + 1; }
}

locus Pub {
    bus { publish Beat; }
    run() { Beat <- Tick { n: 1 }; }
}

main locus App {
    params { p: Pub = Pub { }; }
    bindings { Beat: Sink { }; }
}

fn main() { App { }; }
"#;
    assert_eq!(
        rule_6_witness(src),
        [
            (
                "Beat: Sink { };".to_string(),
                "the adapter runs on a thread of its own: topic `Beat` is bound to it here".to_string()
            ),
            ("Sink".to_string(), "the instance realizes `Sink`, declared here".to_string()),
            (
                "self.sent ~~ self.sent within 0;".to_string(),
                "`Sink`'s closure `settled` fires inside the lifecycle cascade, at epoch `dissolve` (no `epoch` is \
                 written, and dissolve is the default): its assertion is here"
                    .to_string()
            ),
        ]
    );
}

/// Replicas are one entry: the refusal is said once, not per replica.
#[test]
fn a_replicated_pinned_entry_is_refused_once() {
    let src = r#"
locus Worker {
    params { n: Int = 0; }
    closure settled { self.n ~~ self.n within 0; }
    run() { }
}

main locus App {
    params {
        w: Worker = Worker { };
    }
    placement {
        w: pinned(cores = 0..2, replicas = 2);
    }
}

fn main() { App { }; }
"#;
    let msg = the_only_error(src);
    assert!(msg.contains("placement entry `w`") && msg.ends_with("(rule 6)"), "got: {msg}");
}

// GH #1561: a store into a locus's field is that locus's own work, as a
// method call on it is, so F.31 refuses it across pools: a store down
// `self.w`, a free fn handed `self.w` that stores into its parameter's
// field (directly or through another fn), and a store through a local
// bound to `self.w`. Lowering writes the value into the field's locus's
// arena and retires what it replaces, which only that locus's thread
// may do (a foreign-thread store crashed 5 runs in 12). A store into an
// inline scalar slot (an `Int` gate a test raises) does no arena work and
// is not refused, as a cross-pool field read is not.

fn cross_pool_stores(src: &str) -> Vec<String> {
    check(src).into_iter().filter(|m| m.contains("cross-pool field store")).collect()
}

/// GH #1566: a default that hands a locus built for an io-placed field
/// (`srv`'s handler) an instance a field of `main` holds (`self.a`) makes
/// one instance that both pools reach: refused where the alias is made,
/// however the value gets there — directly, through a block's local,
/// through a builder's parameter, or through a local in the builder (the
/// three spellings the review of 64f5c2bf2 ran into a crash). The same
/// pool on both sides, and a builder that builds its own instance, are
/// accepted.
#[test]
fn a_default_handing_an_instance_across_pools_is_refused_where_it_is_made() {
    let program = |placement: &str, handler: &str| {
        format!(
            r#"locus W {{
    params {{ name: String = ""; }}
    fn set(s: String) {{ self.name = s; }}
}}
locus Routes {{
    params {{ w: W; }}
    fn handle(req: std::http::Request) -> std::http::Response {{
        self.w.name = std::str::upper("x");
        self.w.set(std::str::upper("x"));
        return std::http::Response {{ status: 200, body: "ok" }};
    }}
}}
fn mk(w: W) -> Routes {{ return Routes {{ w: w }}; }}
fn mk2(w: W) -> Routes {{ let r = Routes {{ w: w }}; return r; }}
fn mk_own() -> Routes {{ return Routes {{ w: W {{ }} }}; }}
fn pair1(w: W) -> (Routes, Int) {{ return (Routes {{ w: w }}, 1); }}
main locus App {{
    params {{
        a: W = W {{ }};
        srv: std::http::Server = std::http::Server {{ host: "127.0.0.1", port: 0, handler: {handler} }};
    }}
    placement {{ {placement} }}
    run() {{ }}
}}
fn main() {{ App {{ }}; }}
"#
        )
    };
    let apart = "srv: cooperative(pool = io);";
    let together = "srv: cooperative(pool = io); a: cooperative(pool = io);";
    let aliases = |src: &str| -> Vec<String> { check(src).into_iter().filter(|m| m.contains("cross-pool")).collect() };
    for (handler, needle) in [
        ("Routes { w: self.a }", "handing it to `Routes`"),
        ("Routes { w: { let x = self.a; x } }", "handing it to `Routes`"),
        ("mk(self.a)", "`mk(…)` hands it to `Routes`"),
        ("mk2(self.a)", "`mk2(…)` hands it to `Routes`"),
        ("pair1(self.a).0", "`pair1(…)` hands it to `Routes`"),
    ] {
        let got = aliases(&program(apart, handler));
        assert!(got.len() == 1 && got[0].starts_with("cross-pool alias:") && got[0].contains(needle), "{handler}: {got:#?}");
        assert!(got[0].contains("cooperative(pool = main)") && got[0].contains("cooperative(pool = io)"), "{}", got[0]);
        let src = program(together, handler);
        assert!(aliases(&src).is_empty(), "{handler}, same pool: {:?}", check(&src));
    }
    let src = program(apart, "mk_own()");
    assert!(aliases(&src).is_empty(), "{:?}", check(&src));
}

/// A builder that returns a tuple keeps both of its parts on the field
/// the tuple fills: a part handed on to a holder that runs elsewhere —
/// here a stdlib server, built on its own pool — is an instance two
/// pools reach, refused where it is handed.
#[test]
fn a_part_of_a_tuple_field_handed_across_pools_is_refused() {
    let program = |placement: &str| {
        format!(
            r#"locus W {{ params {{ name: String = ""; }} }}
locus Routes {{
    params {{ w: W; }}
    fn handle(req: std::http::Request) -> std::http::Response {{
        self.w.name = std::str::upper("x");
        return std::http::Response {{ status: 200, body: "ok" }};
    }}
}}
fn pair() -> (Routes, W) {{ let w = W {{ }}; return (Routes {{ w: w }}, w); }}
main locus App {{
    params {{
        pr: (Routes, W) = pair();
        srv: std::http::Server = std::http::Server {{ host: "127.0.0.1", port: 0, handler: self.pr.0 }};
    }}
    placement {{ {placement} }}
    run() {{ }}
}}
fn main() {{ App {{ }}; }}
"#
        )
    };
    let got: Vec<String> = check(&program("srv: cooperative(pool = io);")).into_iter().filter(|m| m.contains("cross-pool")).collect();
    assert!(
        got.len() == 1 && got[0].contains("cross-pool alias: `Routes` (`self.pr.0`)") && got[0].contains("handing it to `std::http::Server`"),
        "{got:#?}"
    );
    let src = program("");
    assert!(check(&src).iter().all(|m| !m.contains("cross-pool")), "{:?}", check(&src));
}

const STORE_LOCI: &str = r#"
locus W {
    params { name: String = ""; n: Int = 0; }
    fn setname(s: String) { self.name = s; }
}
fn put(w: W, s: String) { w.name = s; }
fn relay(x: W, s: String) { put(x, s); }
fn bump(w: W) { w.n = w.n + 1; }
fn reads(w: W) -> Int { return w.n; }
"#;

#[test]
fn a_store_into_a_cross_pool_field_is_refused() {
    let src = format!(
        r#"{STORE_LOCI}
main locus App {{
    params {{ w: W = W {{ }}; }}
    placement {{ w: cooperative(pool = p); }}
    run() {{
        self.w.name = "direct";
        put(self.w, "free fn");
        relay(self.w, "two calls down");
        bump(self.w);
        self.w.n = 5;
        let held = self.w;
        held.name = "alias";
        held.n = 3;
        put(held, "through a local");
        let n = reads(self.w);
    }}
}}
fn main() {{ App {{ }}; }}
"#
    );
    let got = cross_pool_stores(&src);
    let tail = "placed `cooperative(pool = p)`, but the enclosing locus `App` is placed \
                `cooperative(pool = main)`. A store into a locus's field is that locus's own work, as a \
                method call on it is: give `W` a method that makes the store and reach it through the bus. \
                See spec/types.md § \"Single-threaded-method invariant (F.31)\".";
    assert_eq!(
        got,
        [
            format!("cross-pool field store: `self.w.name = …` stores into a field of locus `W` (`self.w`) {tail}"),
            format!(
                "cross-pool field store: `put(…)` stores, through its argument 1, into a field of locus `W` \
                 (`self.w`) {tail}"
            ),
            format!(
                "cross-pool field store: `relay(…)` stores, through its argument 1, into a field of locus `W` \
                 (`self.w`) {tail}"
            ),
            format!("cross-pool field store: `held.name = …` stores into a field of locus `W` (`held`) {tail}"),
            format!(
                "cross-pool field store: `put(…)` stores, through its argument 1, into a field of locus `W` \
                 (`held`) {tail}"
            ),
        ],
        "a free fn that only reads its parameter (`reads`) is not a store, and a store into an inline \
         scalar slot (`self.w.n = 5`, `held.n = 3`, `bump`'s `w.n = w.n + 1`) is one plain store with \
         no arena work, which the rule leaves to the program, as it leaves a cross-pool field read"
    );
}

/// The same stores on the instance's own pool are the locus's own,
/// exactly as a method call on it is: nothing is refused.
#[test]
fn a_store_into_a_same_pool_field_is_accepted() {
    let src = format!(
        r#"{STORE_LOCI}
main locus App {{
    params {{ w: W = W {{ }}; }}
    run() {{
        self.w.name = "direct";
        put(self.w, "free fn");
        relay(self.w, "two calls down");
        let held = self.w;
        held.n = 3;
    }}
}}
fn main() {{ App {{ }}; }}
"#
    );
    assert_eq!(cross_pool_stores(&src), Vec::<String>::new());
    assert!(check(&src).iter().all(|m| !m.contains("cross-pool")), "{:?}", check(&src));
}

// GH #1561, F.31 completeness: the method call `self.w.m()` refuses is
// refused however the handle reaches the call — through a local bound
// to the field (`let w = self.w; w.m()`), a `for` over an array's
// elements, a free fn handed the handle that calls a method on its
// parameter (directly or one fn down), or anything reached below the
// field (`self.h.ws[i].m()`: a nested instance, an element included,
// runs in its holder's domain); and a store through such an element is
// refused as a store down `self.w` is. An inline scalar store is not,
// as everywhere else.

const CALL_LOCI: &str = r#"
locus W {
    params { name: String = ""; n: Int = 0; }
    fn setname(s: String) { self.name = s; }
    fn count() -> Int { return self.n; }
}
locus Holder {
    params { ws: [W; 2] = [W { }, W { }]; one: W = W { }; }
    fn tick() { }
}
fn poke(w: W) { w.setname("free fn"); }
fn relay(x: W) { poke(x); }
fn harmless(w: W) -> Int { return 1; }
"#;

fn f31(src: &str) -> Vec<String> {
    check(src).into_iter().filter(|m| m.contains("cross-pool")).collect()
}

const F31_BODY: &str = r#"
        let held = self.w;
        held.setname("alias");
        poke(self.w);
        relay(held);
        let n = harmless(self.w);
        self.h.ws[1].setname("element");
        self.h.ws[0].name = "element store";
        self.h.ws[0].n = 3;
        self.h.one.setname("nested");
        let el = self.h.ws[0];
        el.n = 4;
        el.name = "through a local";
        for x in self.h.ws { x.setname("each"); }
"#;

#[test]
fn a_method_call_on_a_cross_pool_handle_is_refused_however_it_is_reached() {
    let src = format!(
        r#"{CALL_LOCI}
main locus App {{
    params {{ w: W = W {{ }}; h: Holder = Holder {{ }}; }}
    placement {{ w: cooperative(pool = p); h: pinned; }}
    run() {{ {F31_BODY} }}
}}
fn main() {{ App {{ }}; }}
"#
    );
    let got = f31(&src);
    let w = "placed `cooperative(pool = p)`, but the enclosing locus `App` is placed `cooperative(pool = main)`.";
    let h = "placed `pinned (at `h`)`, but the enclosing locus `App` is placed `cooperative(pool = main)`.";
    let call = "Cross-pool coordination must go through the bus, not a direct call. See spec/types.md § \
                \"Single-threaded-method invariant (F.31)\".";
    let store = "A store into a locus's field is that locus's own work, as a method call on it is: give `Holder` a \
                 method that makes the store and reach it through the bus. See spec/types.md § \
                 \"Single-threaded-method invariant (F.31)\".";
    assert_eq!(
        got,
        [
            format!("cross-pool method call: `held.setname` invokes a method on locus `W` {w} {call}"),
            format!("cross-pool method call: `poke(…)` invokes, through its argument 1, a method on locus `W` (`self.w`) {w} {call}"),
            format!("cross-pool method call: `relay(…)` invokes, through its argument 1, a method on locus `W` (`held`) {w} {call}"),
            format!("cross-pool method call: `self.h.ws[…].setname` invokes a method on a locus held by `Holder` (`self.h`) {h} {call}"),
            format!("cross-pool field store: `self.h.ws[…].name = …` stores into a field of a locus held by `Holder` (`self.h`) {h} {store}"),
            format!("cross-pool method call: `self.h.one.setname` invokes a method on a locus held by `Holder` (`self.h`) {h} {call}"),
            format!("cross-pool field store: `el.name = …` stores into a field of a locus held by `Holder` (`el`) {h} {store}"),
            format!("cross-pool method call: `x.setname` invokes a method on a locus held by `Holder` (`self.h`) {h} {call}"),
        ],
        "`harmless` calls no method on its parameter, and `self.h.ws[0].n = 3` and `el.n = 4` (a local \
         bound to that element, typed as the element) are inline scalar stores"
    );
}

/// The same reaches on the instance's own pool are the locus's own: no
/// refusal.
#[test]
fn a_method_call_on_a_same_pool_handle_is_accepted_however_it_is_reached() {
    let src = format!(
        r#"{CALL_LOCI}
main locus App {{
    params {{ w: W = W {{ }}; h: Holder = Holder {{ }}; }}
    run() {{ {F31_BODY} }}
}}
fn main() {{ App {{ }}; }}
"#
    );
    assert_eq!(f31(&src), Vec::<String>::new());
}

// GH #1561 (codex review of #1566): a local's origin follows it through
// rebinds, branches and loops. `w = self.b` after `let mut w = self.a`
// makes `w` the io pool's W (its store lowered to an assign-in-place and
// a retire flush on that W's arena from main's thread); so does `w = w`
// after `let mut w = self.b`, a rebind in one branch of an `if`, or one at
// the end of a loop body the next iteration stores through. A block's own
// `let` shadows only within the block: after it, the outer `w` is `a`
// again.

fn rebind_program(body: &str) -> String {
    format!(
        r#"
locus W {{
    params {{ name: String = ""; active: Bool = false; }}
    run() {{
        while self.active && !self.draining {{
            self.name = std::str::upper("worker");
            yield;
        }}
    }}
}}
main locus App {{
    params {{ a: W = W {{}}; b: W = W {{ active: true }}; }}
    placement {{ b: cooperative(pool = io) where async_io; }}
    run() {{
        {body}
    }}
}}
fn main() {{ App {{}}; }}
"#
    )
}

#[test]
fn a_rebound_local_keeps_every_handle_it_may_hold() {
    for body in [
        "let mut w = self.a;\n        w = self.b;\n        w.name = \"main\";",
        "let mut w = self.b;\n        w = w;\n        w.name = \"main\";",
        "let mut w = self.a;\n        if self.a.active { w = self.b; }\n        w.name = \"main\";",
        "let mut w = self.a;\n        let mut i = 0;\n        while i < 2 { w.name = \"main\"; w = self.b; i = i + 1; }",
        "let mut w = self.a;\n        let v = if self.a.active { self.b } else { self.a };\n        w = v;\n        w.name = \"main\";",
    ] {
        let got = cross_pool_stores(&rebind_program(body));
        assert_eq!(got.len(), 1, "{body}: {got:#?}");
        assert!(
            got[0].starts_with("cross-pool field store: `w.name = …` stores into a field of locus `W` (`w`) placed `cooperative(pool = io)`"),
            "{body}: {}",
            got[0]
        );
    }
}

#[test]
fn a_block_scoped_shadow_leaves_the_outer_local_as_it_was() {
    for body in [
        "let w = self.a;\n        { let w = self.b; }\n        w.name = \"main\";",
        "let mut w = self.a;\n        w = self.a;\n        w.name = \"main\";",
        "let mut w = self.b;\n        w = self.a;\n        w.name = \"main\";",
        "let w = self.a;\n        match 1 { _ -> { let w = self.b; } }\n        w.name = \"main\";",
    ] {
        let src = rebind_program(body);
        assert_eq!(cross_pool_stores(&src), Vec::<String>::new(), "{body}");
        assert!(check(&src).iter().all(|m| !m.contains("cross-pool")), "{body}: {:?}", check(&src));
    }
}

// GH #1561, the origins a local may take a cross-pool handle from, each
// closed: a free fn handed one (it may return it, or a field read
// through it), a call through a fn value declared to return a locus type
// (any instance of that type: one on another pool is enough), a tuple,
// array or record holding one and a part read back out of it, a `for`
// over an array literal of handles, and a method returning a tuple or
// array holding one of its fields. (A method may not return a locus
// value itself: the checker refuses the declaration.)

fn origin_program(extra: &str, body: &str) -> String {
    format!(
        r#"
locus W {{
    params {{ name: String = ""; active: Bool = false; }}
    run() {{ while self.active && !self.draining {{ self.name = std::str::upper("worker"); yield; }} }}
}}
locus H {{ params {{ b: W = W {{ }}; }} }}
fn id_w(w: W) -> W {{ return w; }}
fn part(h: H) -> W {{ return h.b; }}
fn put_in(w: W) -> (W, Int) {{ return (w, 1); }}
fn count_of(w: W) -> Int {{ return len(w.name); }}
fn fresh(w: W) -> W {{ return W {{ }}; }}
main locus App {{
    params {{ a: W = W {{}}; b: W = W {{ active: true }}; h: H = H {{ }}; }}
    placement {{ b: cooperative(pool = io) where async_io; h: cooperative(pool = io2); }}
    fn pair() -> (W, Int) {{ return (self.b, 1); }}
    fn arr() -> [W; 1] {{ return [self.b]; }}
    {extra}
    run() {{ {body} }}
}}
fn main() {{ App {{}}; }}
"#
    )
}

#[test]
fn every_origin_of_a_cross_pool_handle_reaches_the_store() {
    for body in [
        "let w = id_w(self.b); w.name = \"x\";",
        "let w = part(self.h); w.name = \"x\";",
        "let p = (self.b, 1); let w = p.0; w.name = \"x\";",
        "let ws = [self.a, self.b]; let w = ws[1]; w.name = \"x\";",
        "for w in [self.a, self.b] { w.name = \"x\"; }",
        "let p = self.pair(); let w = p.0; w.name = \"x\";",
        "let q = self.arr(); let w = q[0]; w.name = \"x\";",
        "let p = put_in(self.b); let w = p.0; w.name = \"x\";",
    ] {
        let got = cross_pool_stores(&origin_program("", body));
        assert_eq!(got.len(), 1, "{body}: {got:#?}");
        assert!(got[0].starts_with("cross-pool field store: `w.name = …`"), "{body}: {}", got[0]);
    }
    // through a fn value returning `W`: `b` is a W on io, so the call may
    // hand it back
    let got = cross_pool_stores(&origin_program("fn with(f: fn() -> W) { let w = f(); w.name = \"x\"; }", ""));
    assert_eq!(got.len(), 1, "{got:#?}");
    assert!(got[0].contains("locus `W`") && got[0].contains("cooperative(pool = io)"), "{}", got[0]);
}

#[test]
fn a_same_pool_origin_is_accepted_whatever_carries_it() {
    for body in [
        "let w = id_w(self.a); w.name = \"x\";",
        "let p = (self.a, 1); let w = p.0; w.name = \"x\";",
        "let ws = [self.a, self.a]; let w = ws[1]; w.name = \"x\";",
        "for w in [self.a, self.a] { w.name = \"x\"; }",
        // a result whose type can neither be nor hold nor be held by the
        // argument's carries none of it
        "let n = count_of(self.b); let w = self.a; w.name = to_string(n);",
    ] {
        let src = origin_program("", body);
        assert_eq!(cross_pool_stores(&src), Vec::<String>::new(), "{body}");
    }
    // a method may not return a locus: the declaration is refused, which
    // is what closes that origin
    let src = origin_program("fn pick() -> W { return self.b; }", "");
    assert!(check(&src).iter().any(|m| m.contains("methods on loci may not return locus values")), "{:?}", check(&src));
}

/// A stdlib call's result carries an argument's handle only when its
/// declared type can be that argument's: `std::metrics::gauge(<a
/// registry on another pool>, ..)` returns a gauge of the caller's, so a
/// call on it is no cross-pool call (the DNA head's pulse does this).
#[test]
fn a_stdlib_result_of_another_type_carries_no_cross_pool_origin() {
    let src = r#"
locus Senses {
    params { registry: std::metrics::Registry = std::metrics::Registry { namespace: "s" }; }
}
main locus App {
    params { senses: Senses = Senses { }; }
    placement { senses: cooperative(pool = senses); }
    run() {
        let pulse = std::metrics::gauge(self.senses.registry, "pulse", std::metrics::labels_empty());
        pulse.set(1.0);
    }
}
fn main() { App { }; }
"#;
    assert!(check(src).iter().all(|m| !m.contains("cross-pool")), "{:?}", check(src));
}

// GH #1561: the provenance a local carries for the cross-pool rule, one
// row per witness — every program the reviews of #1566 posted (codex,
// both rounds), the flow sources the coordinator listed, and the
// accepted neighbour of each. A row is a `run()` body (and, when it needs
// one, an extra member of `App`) over one setup: `a` on main, `b` on an
// io pool, `h` (holding a `W`) on another. `Refused(needle)`: exactly one
// cross-pool diagnostic, containing the needle; `Accepted`: none.

enum Want {
    Refused(&'static str),
    Accepted,
    /// A shape an existing rule already refuses (the needle names it):
    /// no origin can flow that way.
    Illegal(&'static str),
}

fn provenance_program(extra: &str, body: &str) -> String {
    format!(
        r#"
locus W {{
    params {{ name: String = ""; active: Bool = false; n: Int = 0; rec: R = R {{ }}; }}
    run() {{
        while self.active && !self.draining {{
            self.name = std::str::upper("worker");
            yield;
        }}
    }}
    fn step() -> Bool {{
        self.name = std::str::upper("step");
        return true;
    }}
}}
locus H {{ params {{ b: W = W {{ }}; }} }}
locus H2 {{
    params {{ ws: [W; 2] = [W {{ }}, W {{ }}]; }}
    fn put(w: W) {{ self.ws[0] = w; }}
    fn give(out: [W; 2]) {{ out[0] = self.ws[0]; }}
}}
locus Node {{ params {{ w: W; }} fn ping() {{ }} }}
type R {{ name: String = ""; }}
fn id_w(w: W) -> W {{ return w; }}
fn part(h: H) -> W {{ return h.b; }}
fn put_in(w: W) -> (W, Int) {{ return (w, 1); }}
fn count_of(w: W) -> Int {{ return len(w.name); }}
fn fresh(w: W) -> R {{ return R {{ name: "fresh" }}; }}
fn ok() -> Int fallible(String) {{ return 1; }}
fn maybe_w(w: W) -> W fallible(String) {{ return w; }}
fn pick_t(w: W) -> W {{ let (x, y) = (w, 1); return x; }}
fn rep2(w: W) -> [W; 2] {{ return [w; 2]; }}
fn pick_s(w: W, a: W) -> W {{ {{ let w = a; }} return w; }}
fn install(ws: [W; 2], w: W) {{ ws[0] = w; }}
fn install2(ws: [W; 2], w: W) {{ install(ws, w); }}
fn fill(h: H2, w: W) {{ h.ws[0] = w; }}
fn poke_el(ws: [W; 2]) {{ ws[0].name = "x"; }}
fn fill_h(h: H2, w: W) {{ install(h.ws, w); }}
fn fill_alias(h: H2, w: W) {{ let alias = h; alias.ws[0] = w; }}
fn pick_i(a: W, w: W) -> W {{ let mut ws = [a, a]; install(ws, w); return ws[0]; }}
fn pick_p(ws: [W; 2], w: W) -> W {{ install(ws, w); return ws[0]; }}
fn copy_r(w: W) -> R {{ return w.rec; }}
fn via_free(f: fn() -> W) {{ let w = f(); w.name = "x"; }}
fn make_free(f: fn() -> W) -> W {{ return f(); }}
fn mk_w() -> W {{ return W {{ }}; }}
fn pick_o(a: W, b: W) -> W {{ let mut ws = [a, a]; observe_o(ws, b); return ws[0]; }}
fn observe_o(ws: [W; 2], b: W) {{ }}
locus H3 {{
    params {{ ws: [W; 2] = [W {{ }}, W {{ }}]; w: W = W {{ }}; n: Int = 0; }}
    fn poke() {{ self.ws[0].name = "main"; }}
    fn poke_w() {{ self.w.name = "main"; }}
    fn call() {{ let ok = self.ws[0].step(); }}
    fn poke_via() {{ self.poke(); }}
    fn count() {{ self.n = self.n + 1; self.ws[0].n = 1; }}
    fn poke_alias() {{ let w = self.ws[0]; w.name = "main"; }}
    fn poke_put() {{ put_w(self.ws[0]); }}
    fn call_alias() {{ let w = self.ws[0]; let ok = w.step(); }}
    fn poke_alias_n() {{ let w = self.ws[0]; w.n = 1; }}
}}
locus H4 {{ params {{ rec: R = R {{ }}; ws: [W; 2] = [W {{ }}, W {{ }}]; }} }}
fn poke_h(h: H3) {{ h.poke(); }}
fn put_w(w: W) {{ w.name = "main"; }}
fn make_h2() -> H2 {{ return H2 {{ }}; }}
fn pass_h2(h: H2) -> H2 {{ return h; }}
fn make_h3(w: W) -> H3 {{ return H3 {{ ws: [w, w] }}; }}
fn make_hs() -> [H2; 1] {{ return [make_h2()]; }}
fn mk_t() -> (H5, Int) {{ return (H5 {{ }}, 1); }}
fn mk_node(w: W) -> Node {{ return Node {{ w: w }}; }}
fn mk_node2(w: W) -> Node {{ let r = Node {{ w: w }}; return r; }}
fn mk_node3() -> Node {{ return Node {{ w: W {{ }} }}; }}
locus H5 {{ fn put(w: W) {{ w.name = "main"; }} }}
main locus App {{
    params {{ a: W = W {{}}; b: W = W {{ active: true }}; h: H = H {{ }}; c: W = W {{ }}; ws: [W; 2] = [W {{ }}, W {{ }}]; k: H = H {{ }}; k2: H2 = H2 {{ }}; k3: H3 = H3 {{ }}; r: R = R {{ }}; bl: bounded[W; 4]; }}
    fn stash_w(w: W) {{ self.ws[0] = w; }}
    fn give(out: [W; 2]) {{ out[0] = self.b; }}
    fn give_a(out: [W; 2]) {{ out[0] = self.a; }}
    placement {{ b: cooperative(pool = io) where async_io; h: cooperative(pool = io2); }}
    fn pair() -> (W, Int) {{ return (self.b, 1); }}
    fn arr() -> [W; 1] {{ return [self.b]; }}
    {extra}
    run() {{
        {body}
    }}
}}
fn main() {{ App {{}}; }}
"#
    )
}

const LONG_CHAIN: &str = "let mut w0 = self.a; let mut w1 = self.a;
        let mut w2 = self.a; let mut w3 = self.a;
        let mut w4 = self.a; let mut w5 = self.a;
        let mut w6 = self.a; let mut w7 = self.a;
        let mut w8 = self.a; let mut w9 = self.a;
        let mut i = 0;
        while i < 20 {
            w0.name = \"main\";
            w0 = w1; w1 = w2; w2 = w3; w3 = w4; w4 = w5;
            w5 = w6; w6 = w7; w7 = w8; w8 = w9; w9 = self.b;
            i = i + 1;
        }";

#[test]
fn cross_pool_provenance_table() {
    use Want::*;
    let rows: &[(&str, &str, &str, Want)] = &[
        // round 1: a rebind keeps what it may hold
        ("rebind", "", "let mut w = self.a; w = self.b; w.name = \"main\";", Refused("`w.name = …`")),
        ("self rebind", "", "let mut w = self.b; w = w; w.name = \"main\";", Refused("`w.name = …`")),
        ("rebind in an if", "", "let mut w = self.a; if self.a.active { w = self.b; } w.name = \"main\";", Refused("`w.name = …`")),
        ("same-pool rebind", "", "let mut w = self.b; w = self.a; w.name = \"main\";", Accepted),
        ("block shadow", "", "let w = self.a; { let w = self.b; } w.name = \"main\";", Accepted),
        ("match-arm shadow", "", "let w = self.a; match 1 { _ -> { let w = self.b; } } w.name = \"main\";", Accepted),
        // round 2
        ("block tail", "", "let w = { let x = self.b; x }; w.name = \"main\";", Refused("`w.name = …`")),
        ("if tail", "", "let w = if true { let x = self.b; x } else { self.a }; w.name = \"main\";", Refused("`w.name = …`")),
        ("block tail, same pool", "", "let w = { let x = self.a; x }; w.name = \"main\";", Accepted),
        ("rebind then shadow", "", "let mut w = self.a; { w = self.b; let w = self.a; } w.name = \"main\";", Refused("`w.name = …`")),
        ("shadow then rebind", "", "let mut w = self.a; { let w = self.b; } w = self.a; w.name = \"main\";", Accepted),
        (
            "while condition",
            "",
            "let mut w = self.a; let mut i = 0; while i < 2 && w.step() { w = self.b; i = i + 1; }",
            Refused("`w.step`"),
        ),
        ("loop-carried store", "", "let mut w = self.a; let mut i = 0; while i < 2 { w.name = \"main\"; w = self.b; i = i + 1; }", Refused("`w.name = …`")),
        ("long chain", "", LONG_CHAIN, Refused("`w0.name = …`")),
        ("fresh record from a cross-pool argument", "", "let mut r = fresh(self.b); r.name = \"main\";", Accepted),
        ("fresh record, read", "", "let r = fresh(self.b); let s = r.name;", Accepted),
        // the flow sources
        ("identity fn", "", "let w = id_w(self.b); w.name = \"x\";", Refused("`w.name = …`")),
        ("identity fn, same pool", "", "let w = id_w(self.a); w.name = \"x\";", Accepted),
        ("a field read through a handle param", "", "let w = part(self.h); w.name = \"x\";", Refused("`w.name = …`")),
        ("a result of another type", "", "let n = count_of(self.b); let w = self.a; w.name = to_string(n);", Accepted),
        ("tuple element", "", "let p = (self.b, 1); let w = p.0; w.name = \"x\";", Refused("`w.name = …`")),
        ("array element", "", "let ws = [self.a, self.b]; let w = ws[1]; w.name = \"x\";", Refused("`w.name = …`")),
        ("array element, same pool", "", "let ws = [self.a, self.a]; let w = ws[1]; w.name = \"x\";", Accepted),
        ("for over a literal", "", "for w in [self.a, self.b] { w.name = \"x\"; }", Refused("`w.name = …`")),
        ("for over a literal, same pool", "", "for w in [self.a, self.a] { w.name = \"x\"; }", Accepted),
        ("method returning a tuple of a field", "", "let p = self.pair(); let w = p.0; w.name = \"x\";", Refused("`w.name = …`")),
        ("method returning an array of a field", "", "let q = self.arr(); let w = q[0]; w.name = \"x\";", Refused("`w.name = …`")),
        ("fn returning a tuple of its parameter", "", "let p = put_in(self.b); let w = p.0; w.name = \"x\";", Refused("`w.name = …`")),
        ("fn value returning a locus type", "fn with(f: fn() -> W) { let w = f(); w.name = \"x\"; }", "", Refused("`w.name = …`")),
        // GH #1566: a locus that runs here holding an instance that runs
        // elsewhere shares one instance across pools — refused where the
        // alias is made (a literal's param, a store into a locus, a call
        // that hands its argument to an instance it builds), so nothing
        // after it carries the handle on
        ("a locus literal holding a cross-pool handle", "", "let n = Node { w: self.b }; n.ping();", Refused("handing it to `Node`")),
        ("... a same-pool handle", "", "let n = Node { w: self.a }; n.ping();", Accepted),
        ("... a part of that literal is the handle", "", "let n = Node { w: self.b }; n.w.name = \"x\";", Refused("handing it to `Node`")),
        ("... through a block's local", "", "let n = Node { w: { let x = self.b; x } }; n.ping();", Refused("handing it to `Node`")),
        ("... through a builder's parameter", "", "let n = mk_node(self.b); n.ping();", Refused("`mk_node(…)` hands it to `Node`")),
        ("... through a builder's local", "", "let n = mk_node2(self.b); n.ping();", Refused("`mk_node2(…)` hands it to `Node`")),
        ("... a builder handed a same-pool handle", "", "let n = mk_node2(self.a); n.ping();", Accepted),
        ("... a builder building its own", "", "let n = mk_node3(); n.ping();", Accepted),
        ("scalar store through a local", "", "let w = self.b; w.n = 3;", Accepted),
        ("pulse-style stdlib result of another type", "", "let r = std::str::upper(self.b.name); let w = self.a; w.name = r;", Accepted),
        // round 3: a part written joins into its container
        ("array element written", "", "let mut ws = [self.a, self.a]; ws[0] = self.b; let w = ws[0]; w.name = \"main\";", Refused("`w.name = …`")),
        ("array element written, same pool", "", "let mut ws = [self.a, self.a]; ws[0] = self.a; let w = ws[0]; w.name = \"main\";", Accepted),
        ("a handle stored into a local locus's field", "", "let h = H { }; h.b = self.b; h.b.name = \"x\";", Illegal("cannot assign an existing locus value into locus-typed field")),
        // round 3: an operand or fallback that may be skipped
        ("&& may skip its right operand", "", "let mut w = self.b; let flag = false && { w = self.a; true }; w.name = \"main\";", Refused("`w.name = …`")),
        ("|| may skip its right operand", "", "let mut w = self.b; let flag = true || { w = self.a; false }; w.name = \"main\";", Refused("`w.name = …`")),
        ("&& skipped, same pool", "", "let mut w = self.a; let flag = false && { w = self.a; true }; w.name = \"main\";", Accepted),
        ("or fallback may be skipped", "", "let mut w = self.b; let n = ok() or { w = self.a; 0 }; w.name = \"main\";", Refused("`w.name = …`")),
        ("or fallback skipped, same pool", "", "let mut w = self.a; let n = ok() or { w = self.a; 0 }; w.name = \"main\";", Accepted),
        ("or substitute value", "", "let w = maybe_w(self.a) or self.b; w.name = \"x\";", Refused("`w.name = …`")),
        ("or success value", "", "let w = maybe_w(self.b) or self.a; w.name = \"x\";", Refused("`w.name = …`")),
        ("or, same pool both ways", "", "let w = maybe_w(self.a) or self.a; w.name = \"x\";", Accepted),
        // round 3: tuple bindings and array repetition, in bodies and summaries
        ("tuple let in a helper", "", "let w = pick_t(self.b); w.name = \"main\";", Refused("`w.name = …`")),
        ("tuple let in a helper, same pool", "", "let w = pick_t(self.a); w.name = \"main\";", Accepted),
        ("tuple let", "", "let (x, n) = (self.b, 1); x.name = \"x\";", Refused("`x.name = …`")),
        ("array repetition in a helper", "", "let ws = rep2(self.b); let w = ws[0]; w.name = \"main\";", Refused("`w.name = …`")),
        ("array repetition", "", "let ws = [self.b; 2]; let w = ws[0]; w.name = \"main\";", Refused("`w.name = …`")),
        // round 3: a helper's shadow is its own binding
        ("helper shadowing its parameter", "", "let w = pick_s(self.b, self.a); w.name = \"main\";", Refused("`w.name = …`")),
        ("helper shadowing its parameter, same pool", "", "let w = pick_s(self.a, self.b); w.name = \"main\";", Accepted),
        // audit: every other form that can carry a handle
        ("match tail", "", "let w = match 1 { _ -> self.b, }; w.name = \"x\";", Refused("`w.name = …`")),
        ("match binding of the scrutinee", "", "match self.b { w -> { w.name = \"x\"; } }", Refused("`w.name = …`")),
        ("tuple pattern in a match", "", "match (self.b, 1) { (w, n) -> { w.name = \"x\"; }, _ -> { } }", Refused("`w.name = …`")),
        ("tuple pattern in a match, same pool", "", "match (self.a, 1) { (w, n) -> { w.name = \"x\"; }, _ -> { } }", Accepted),
        ("a handle stored into a field of self", "", "self.c = self.b;", Illegal("cannot assign an existing locus value into locus-typed field")),
        ("a handle stored into an element of an array field of self", "", "self.ws[0] = self.b; let w = self.ws[0]; w.name = \"x\";", Refused("storing it into `self.ws[…]` hands it to `App`")),
        (
            "... by another member",
            "fn stash() { self.ws[0] = self.b; }",
            "let w = self.ws[1]; w.name = \"x\";",
            Refused("storing it into `self.ws[…]` hands it to `App`"),
        ),
        ("... a same-pool handle", "", "self.ws[0] = self.a; let w = self.ws[0]; w.name = \"x\";", Accepted),
        ("a handle stored into a field of a same-pool child", "", "self.k.b = self.b; self.k.b.name = \"x\";", Refused("storing it into `self.k.b` hands it to `App`")),
        ("... a same-pool handle", "", "self.k.b = self.a; self.k.b.name = \"x\";", Accepted),
        // round 4: a helper's write into its argument reaches the caller
        ("helper writing an argument into an array", "", "let mut ws = [self.a, self.a]; install(ws, self.b); let w = ws[0]; w.name = \"main\";", Refused("`w.name = …`")),
        ("... one call down", "", "let mut ws = [self.a, self.a]; install2(ws, self.b); let w = ws[0]; w.name = \"main\";", Refused("`w.name = …`")),
        ("... a same-pool handle", "", "let mut ws = [self.a, self.a]; install(ws, self.a); let w = ws[0]; w.name = \"main\";", Accepted),
        ("helper writing into another locus through a handle param", "", "fill(self.k2, self.b); let w = self.k2.ws[0]; w.name = \"x\";", Refused("storing it into `self.k2` through `fill(…)` hands it to `App`")),
        ("... a same-pool handle", "", "fill(self.k2, self.a); let w = self.k2.ws[0]; w.name = \"x\";", Accepted),
        ("own method writing an argument into a field", "", "self.stash_w(self.b); let w = self.ws[0]; w.name = \"x\";", Refused("storing it into `self.ws` through `self.stash_w(…)` hands it to `App`")),
        ("... a same-pool handle", "", "self.stash_w(self.a); let w = self.ws[0]; w.name = \"x\";", Accepted),
        ("another locus's method writing an argument into its field", "", "self.k2.put(self.b); let w = self.k2.ws[0]; w.name = \"x\";", Refused("storing it into `self.k2.ws` through `self.k2.put(…)` hands it to `App`")),
        ("... a same-pool handle", "", "self.k2.put(self.a); let w = self.k2.ws[0]; w.name = \"x\";", Accepted),
        ("helper storing through an element of its array argument", "", "poke_el([self.b, self.a]);", Refused("`poke_el(…)` stores")),
        ("... same-pool elements", "", "poke_el([self.a, self.a]);", Accepted),
        // a method's own field written into its parameter, per instance
        ("own method writing its cross-pool field into an argument", "", "let mut ws = [self.a, self.a]; self.give(ws); let w = ws[0]; w.name = \"x\";", Refused("`w.name = …`")),
        ("... its same-pool field", "", "let mut ws = [self.a, self.a]; self.give_a(ws); let w = ws[0]; w.name = \"x\";", Accepted),
        (
            "another locus's method writing a field that holds a cross-pool handle",
            "",
            "fill(self.k2, self.b); let mut ws = [self.a, self.a]; self.k2.give(ws); let w = ws[0]; w.name = \"x\";",
            Refused("storing it into `self.k2` through `fill(…)` hands it to `App`"),
        ),
        ("... a field of its own", "", "let mut ws = [self.a, self.a]; self.k2.give(ws); let w = ws[0]; w.name = \"x\";", Accepted),
        // calls with no body to read: the bounded-list intrinsics store
        // their value; a fn value may write any argument into any other
        ("bounded-list push", "", "self.bl.push(self.b) or discard; let w = self.bl.at(0) or self.a; w.name = \"x\";", Refused("storing it into `self.bl` through `.push(…)` hands it to `App`")),
        ("... a same-pool handle", "", "self.bl.push(self.a) or discard; let w = self.bl.at(0) or self.a; w.name = \"x\";", Accepted),
        (
            "fn value handed a container and a handle",
            "fn via(f: fn([W; 2], W), ws: [W; 2]) { f(ws, self.b); let w = ws[0]; w.name = \"x\"; }",
            "",
            Refused("`w.name = …`"),
        ),
        (
            "... a same-pool handle",
            "fn via(f: fn([W; 2], W), ws: [W; 2]) { f(ws, self.a); let w = ws[0]; w.name = \"x\"; }",
            "",
            Accepted,
        ),
        // round 5: a write's target followed to its roots through helpers
        ("helper writing through a part of its parameter", "", "let h = H2 { }; fill_h(h, self.b); let w = h.ws[0]; w.name = \"main\";", Refused("storing it into `h` through `fill_h(…)` hands it to `H2`")),
        ("... a same-pool handle", "", "let h = H2 { }; fill_h(h, self.a); let w = h.ws[0]; w.name = \"main\";", Accepted),
        ("helper writing through an alias of its parameter", "", "let h = H2 { }; fill_alias(h, self.b); let w = h.ws[0]; w.name = \"main\";", Refused("storing it into `h` through `fill_alias(…)` hands it to `H2`")),
        ("... a same-pool handle", "", "let h = H2 { }; fill_alias(h, self.a); let w = h.ws[0]; w.name = \"main\";", Accepted),
        // round 5: a callee's write is seen by the helper's later return
        ("helper returning what a call installed", "", "let w = pick_i(self.a, self.b); w.name = \"main\";", Refused("`w.name = …`")),
        ("... a same-pool handle", "", "let w = pick_i(self.a, self.a); w.name = \"main\";", Accepted),
        ("helper returning what a call installed in its parameter", "", "let mut ws = [self.a, self.a]; let w = pick_p(ws, self.b); w.name = \"x\";", Refused("`w.name = …`")),
        // a fn value's result inside a free fn: any instance of its type
        ("free fn storing through a fn value's result", "", "via_free(mk_w);", Refused("`via_free(…)` stores, through a fn value's result")),
        ("free fn returning a fn value's result", "", "let w = make_free(mk_w); w.name = \"x\";", Refused("`w.name = …`")),
        // round 5: a call's result of a data type is a copy
        ("a record returned by a helper from a cross-pool locus", "", "let mut r = copy_r(self.b); r.name = \"main\";", Accepted),
        ("... read", "", "let r = copy_r(self.b); let s = r.name;", Accepted),
        // round 4: a plain record copied in is the receiving locus's own
        ("a record copied into self from a cross-pool locus", "", "self.r = self.b.rec; self.r.name = \"main\";", Accepted),
        ("a record copied into a local", "", "let mut r = self.b.rec; r.name = \"main\";", Accepted),
        ("a record copied through a local handle", "", "let w = self.b; let mut r = w.rec; r.name = \"main\";", Accepted),
        ("... but a store into the locus's own record", "", "self.b.rec.name = \"main\";", Refused("`self.b.rec.name = …`")),
        // round 6: an instance the walk built is one instance, whichever
        // binding reaches it
        (
            "a write through an alias of a built locus, read through the other",
            "",
            "let h = H2 { }; let alias = h; alias.ws[0] = self.b; let w = h.ws[0]; w.name = \"main\";",
            Refused("storing it into `alias.ws[…]` hands it to `H2`"),
        ),
        (
            "... the other way round",
            "",
            "let h = H2 { }; let alias = h; h.ws[0] = self.b; alias.ws[0].name = \"main\";",
            Refused("storing it into `h.ws[…]` hands it to `H2`"),
        ),
        ("... same pool", "", "let h = H2 { }; let alias = h; alias.ws[0] = self.a; let w = h.ws[0]; w.name = \"main\";", Accepted),
        // a method's stores through what its receiver's fields hold, on an
        // instance the walk built
        ("a built locus's method stores through its field", "", "let h = H3 { ws: [self.b, self.a] }; h.poke();", Refused("handing it to `H3`")),
        ("... same pool", "", "let h = H3 { ws: [self.a, self.a] }; h.poke();", Accepted),
        ("... through the field itself", "", "let h = H3 { w: self.b }; h.poke_w();", Refused("handing it to `H3`")),
        ("... a method call through its field", "", "let h = H3 { ws: [self.b, self.a] }; h.call();", Refused("handing it to `H3`")),
        ("... through its own method", "", "let h = H3 { ws: [self.b, self.a] }; h.poke_via();", Refused("handing it to `H3`")),
        ("... through a free fn", "", "poke_h(H3 { ws: [self.b, self.a] });", Refused("handing it to `H3`")),
        (
            "... through a method's parameter",
            "fn poke_p(h: H3) { h.poke(); }",
            "self.poke_p(H3 { ws: [self.b, self.a] });",
            Refused("handing it to `H3`"),
        ),
        ("... a parameter handed a same-pool instance", "fn poke_p(h: H3) { h.poke(); }", "self.poke_p(H3 { ws: [self.a, self.a] });", Accepted),
        ("... a handle written in after it was built", "", "let h = H3 { }; h.ws[0] = self.b; h.poke();", Refused("storing it into `h.ws[…]` hands it to `H3`")),
        ("... a scalar slot only", "", "let h = H3 { ws: [self.b, self.a] }; h.count();", Refused("handing it to `H3`")),
        ("... stored into a field, then its method", "", "self.k3 = H3 { ws: [self.b, self.a] }; self.k3.poke();", Refused("handing it to `H3`")),
        ("... stored into a field, same pool", "", "self.k3 = H3 { ws: [self.a, self.a] }; self.k3.poke();", Accepted),
        (
            "... stored into a field, then read out",
            "",
            "self.k3 = H3 { ws: [self.b, self.a] }; let w = self.k3.ws[0]; w.name = \"main\";",
            Refused("handing it to `H3`"),
        ),
        ("... the table's own instance", "", "self.k3.poke();", Accepted),
        // round 7: an instance a helper builds or is handed keeps its
        // identity through the return
        (
            "an instance a helper builds, written through one copy, read through another",
            "",
            "let h = make_h2(); let alias = h; alias.ws[0] = self.b; let w = h.ws[0]; w.name = \"main\";",
            Refused("storing it into `alias.ws[…]` hands it to `H2`"),
        ),
        ("... same pool", "", "let h = make_h2(); let alias = h; alias.ws[0] = self.a; let w = h.ws[0]; w.name = \"main\";", Accepted),
        (
            "an instance handed back through a helper",
            "",
            "let h = pass_h2(H2 { }); let alias = h; alias.ws[0] = self.b; let w = h.ws[0]; w.name = \"main\";",
            Refused("storing it into `alias.ws[…]` hands it to `H2`"),
        ),
        ("a helper's instance holding its argument, its method", "", "let h = make_h3(self.b); h.poke();", Refused("`make_h3(…)` hands it to `H3`")),
        ("... same pool", "", "let h = make_h3(self.a); h.poke();", Accepted),
        // a method's held stores through its own locals and helpers
        ("a method's store through a local bound to its field", "", "let h = H3 { ws: [self.b, self.a] }; h.poke_alias();", Refused("handing it to `H3`")),
        ("... same pool", "", "let h = H3 { ws: [self.a, self.a] }; h.poke_alias();", Accepted),
        ("... a scalar slot", "", "let h = H3 { ws: [self.b, self.a] }; h.poke_alias_n();", Refused("handing it to `H3`")),
        ("a method's store through a helper handed its field", "", "let h = H3 { ws: [self.b, self.a] }; h.poke_put();", Refused("handing it to `H3`")),
        ("a method's call through a local bound to its field", "", "let h = H3 { ws: [self.b, self.a] }; h.call_alias();", Refused("handing it to `H3`")),
        // a plain record read off an instance the walk built is a copy
        ("a record field of a built instance holding a cross-pool handle", "", "let h = H4 { ws: [self.b, self.a] }; let mut r = h.rec; r.name = \"main\";", Refused("handing it to `H4`")),
        ("... its handle field", "", "let h = H4 { ws: [self.b, self.a] }; let w = h.ws[0]; w.name = \"main\";", Refused("handing it to `H4`")),
        // a receiver whose locus type the walk cannot tell: any method of
        // the name
        ("a built instance's method, on an element of a local array", "", "let hs = [H3 { ws: [self.b, self.a] }]; hs[0].poke();", Refused("handing it to `H3`")),
        ("... same pool", "", "let hs = [H3 { ws: [self.a, self.a] }]; hs[0].poke();", Accepted),
        // round 8: a builder returning its instance inside an array
        (
            "an instance a helper builds, returned inside an array",
            "",
            "let hs = make_hs(); let h = hs[0]; let alias = h; alias.ws[0] = self.b; let w = h.ws[0]; w.name = \"main\";",
            Refused("storing it into `alias.ws[…]` hands it to `H2`"),
        ),
        (
            "... same pool",
            "",
            "let hs = make_hs(); let h = hs[0]; let alias = h; alias.ws[0] = self.a; let w = h.ws[0]; w.name = \"main\";",
            Accepted,
        ),
        // a method of an element of an array of loci, by its element type
        ("a method on an array element storing into its argument", "", "let hs = [H5 { }]; hs[0].put(self.b);", Refused("`put(…)` stores, through its argument 1")),
        ("... same pool", "", "let hs = [H5 { }]; hs[0].put(self.a);", Accepted),
        ("... through a nested array", "", "let hss = [[H5 { }]]; hss[0][0].put(self.b);", Refused("`put(…)` stores, through its argument 1")),
        ("... an element bound to a local", "", "let hs = [H5 { }]; let h = hs[0]; h.put(self.b);", Refused("`put(…)` stores, through its argument 1")),
        // a part of a tuple, by its part's type
        ("a method on a tuple part storing into its argument", "", "let t = mk_t(); t.0.put(self.b);", Refused("`put(…)` stores, through its argument 1")),
        ("... same pool", "", "let t = mk_t(); t.0.put(self.a);", Accepted),
        ("... a tuple literal's part", "", "let t = (H5 { }, 1); t.0.put(self.b);", Refused("`put(…)` stores, through its argument 1")),
        // a holder taken out of an array keeps its type
        (
            "a record field of a holder taken out of an array",
            "",
            "let hs = [H4 { ws: [self.b, self.a] }]; let h = hs[0]; let mut r = h.rec; r.name = \"main\";",
            Refused("handing it to `H4`"),
        ),
        (
            "... its handle field",
            "",
            "let hs = [H4 { ws: [self.b, self.a] }]; let h = hs[0]; let w = h.ws[0]; w.name = \"main\";",
            Refused("handing it to `H4`"),
        ),
        // a callee declared after its caller is walked before it is known
        ("a known callee declared after its caller", "", "let w = pick_o(self.a, self.b); w.name = \"main\";", Accepted),
    ];
    let mut failures = Vec::new();
    for (name, extra, body, want) in rows {
        // every row is a program the checker otherwise accepts, but an
        // Illegal one, which an existing rule refuses
        let prog = parse_source(&provenance_program(extra, body)).expect("parse failed");
        let other: Vec<String> = check_program(&prog)
            .into_iter()
            .filter(|d| d.is_error() && !d.message.contains("cross-pool"))
            .map(|d| d.message)
            .collect();
        if let Illegal(needle) = want {
            if !other.iter().any(|m| m.contains(needle)) || other.is_empty() {
                failures.push(format!("{name}: expected the existing refusal `{needle}`: {other:#?}"));
            }
            continue;
        }
        if !other.is_empty() {
            failures.push(format!("{name}: not otherwise clean: {other:#?}"));
            continue;
        }
        let got: Vec<String> = check(&provenance_program(extra, body)).into_iter().filter(|m| m.contains("cross-pool")).collect();
        let ok = match want {
            Refused(needle) => got.len() == 1 && got[0].contains(needle),
            Accepted => got.is_empty(),
            Illegal(_) => unreachable!("judged above"),
        };
        if !ok {
            failures.push(format!("{name}: {got:#?}"));
        }
    }
    assert!(failures.is_empty(), "{} rows disagree:\n{}", failures.len(), failures.join("\n"));
}

/// A form's synthesized ops that store an argument (a vec's `push` and
/// `set`, a map's `set` / `insert`, a ring buffer's or heap's `push`, an
/// LRU cache's `put`) are store effects of the provenance walk too; no
/// handle can reach one, because a form's cell can never be a locus.
#[test]
fn a_forms_cell_never_holds_a_locus_handle() {
    let src = r#"
locus W { params { name: String = ""; } }
@form(vec)
locus V { capacity { heap items of W; } }
fn main() { }
"#;
    assert!(check(src).iter().any(|m| m.contains("cell type cannot be a locus")), "{:?}", check(src));
}

/// An adapter binding is built by the program's prelude, before the
/// `main` locus that declares it, so its literal is checked as an
/// expression of a free fn is: no `self`, no enclosing locus. A read of
/// the main locus's params there passed the check and then failed in
/// codegen ("self.url read outside a locus method"), and so did every
/// statement that acts on an enclosing locus. Each is refused at check,
/// at the read or the statement, with the free fn's own diagnostic and
/// why it applies; the same literal with its value written in it checks.
fn adapter_literal(init: &str) -> String {
    format!(
        r#"
type Tick {{ n: Int = 0; }}
topic Ticks {{ payload: Tick; }}
locus Relay {{
    params {{ url: String = ""; }}
    fn send(subject: String, bytes: Bytes) {{ println(self.url); }}
}}
main locus App {{
    params {{ url: String = "nats://127.0.0.1:4222"; n: Int = 0; }}
    bindings {{ Ticks: Relay {{ url: {init} }}; }}
    bus {{ publish Ticks; }}
    run() {{ Ticks <- Tick {{ n: 1 }}; }}
}}
fn main() {{ App {{ }}; }}
"#
    )
}

const ADAPTER_PREFIX: &str =
    "adapter binding for topic `Ticks`: the `Relay` literal is built by the program's prelude, before `App`, as an expression of a free fn is: ";

#[test]
fn an_adapter_binding_literal_is_checked_as_a_free_fns_expression() {
    for (init, why) in [
        ("self.url", "`self` used outside a locus body"),
        ("\"x\" + self.url", "`self` used outside a locus body"),
        // the review's: an assignment target's index
        ("{ let mut a = [\"nats://h:4222\"]; a[self.n] = \"x\"; a[0] }", "`self` used outside a locus body"),
        // the review's: a statement that acts on the enclosing locus
        ("{ terminate; \"nats://h:4222\" }", "`terminate` is only valid inside a locus method"),
        ("{ violate nope; \"nats://h:4222\" }", "free fns can't use `violate`"),
        ("{ Ticks <- Tick { n: 2 }; \"nats://h:4222\" }", "bus send (`<-`) only valid inside a locus body"),
        ("{ restart(child); \"nats://h:4222\" }", "unknown identifier `child`"),
    ] {
        let src = adapter_literal(init);
        let errs = check(&src);
        assert!(!errs.is_empty(), "{init}: refused");
        assert!(errs.iter().all(|e| e.starts_with(ADAPTER_PREFIX)), "{init}: every refusal says why: {errs:?}");
        assert!(errs.iter().any(|e| e.contains(why)), "{init}: {errs:?}");
    }
    let src = adapter_literal("self.url");
    let prog = parse_source(&src).expect("parse");
    let diag = check_program(&prog).into_iter().find(|d| d.is_error()).expect("a diagnostic");
    assert_eq!(diag.span.start.0 as usize, src.find("self.url }").expect("the read"), "at the read");
    for init in ["\"nats://127.0.0.1:4222\"", "{ let mut a = [\"nats://h:4222\"]; a[0] = \"x\"; a[0] }"] {
        assert_eq!(check(&adapter_literal(init)), Vec::<String>::new(), "{init}");
    }
}
