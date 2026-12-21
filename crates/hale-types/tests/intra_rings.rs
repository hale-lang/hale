//! GH #2534: what `hale check` refuses of calls inside the program
//! (spec/api.md § The in-process transport, `intra_rings`).

#[path = "support/entries.rs"]
mod entries;

fn diags_for(src: &str) -> Vec<String> {
    let program = hale_syntax::parse_source(src).expect("parse");
    entries::check_program(&program).into_iter().map(|d| d.message).collect()
}

const SURFACE: &str = r#"
    type Work { key: Int; }
    type Answer { value: Int; }
    locus Store {
        fn run_one(w: Work) -> Answer { return Answer { value: w.key }; }
    }
    api Stored { rpc Store::run_one; }
    locus Audit {
        fn note(w: Work) -> Answer { return Answer { value: w.key }; }
    }
    api Audited { rpc Audit::note; }
"#;

fn rings(ds: &[String]) -> Vec<&String> {
    ds.iter().filter(|m| m.contains("in-process calls can wait for each other")).collect()
}

/// A caller on main asks an exposure on an `async_io` pool: allowed.
#[test]
fn main_asking_a_parking_pool_is_allowed() {
    let src = format!(
        r#"{SURFACE}
        locus Server {{
            params {{
                store: Store = Store {{ }};
                api: api::Exposure = api::serve(Stored, intra_process::Rpc {{ }}, as: "stored", bound: 8, on_full: wait);
            }}
        }}
        main locus App {{
            params {{
                server: Server = Server {{ }};
                db: api::Client = api::client(Stored, intra_process::Client {{ exposure: "stored" }});
            }}
            placement {{ server: cooperative(pool = db) where async_io; }}
            run() {{ let a = self.db.store_run_one(Work {{ key: 1 }}); }}
        }}
        fn main() {{ App {{ }}; }}
    "#
    );
    let ds = diags_for(&src);
    assert!(rings(&ds).is_empty() && !ds.iter().any(|m| m.contains("type error")), "{ds:?}");
}

/// main asks an exposure that runs on main, its receiver main's too: the
/// call runs inline on main's stack, to its answer, and needs no thread.
#[test]
fn main_asking_an_exposure_on_main_runs_inline() {
    let src = format!(
        r#"{SURFACE}
        main locus App {{
            params {{
                store: Store = Store {{ }};
                api: api::Exposure = api::serve(Stored, intra_process::Rpc {{ }}, as: "stored", bound: 8, on_full: wait);
                db: api::Client = api::client(Stored, intra_process::Client {{ exposure: "stored" }});
            }}
            run() {{ let a = self.db.store_run_one(Work {{ key: 1 }}); }}
        }}
        fn main() {{ App {{ }}; }}
    "#
    );
    let ds = diags_for(&src);
    assert!(rings(&ds).is_empty() && !ds.iter().any(|m| m.contains("type error")), "{ds:?}");
}

/// main asks an exposure that runs on main whose receiver runs on a pool:
/// the call is handed to the pool, and its answer comes back through
/// main's queue, which main, stopped, never runs. Refused.
#[test]
fn main_asking_an_exposure_on_main_with_a_receiver_elsewhere_is_refused() {
    let src = format!(
        r#"{SURFACE}
        main locus App {{
            params {{
                store: Store = Store {{ }};
                api: api::Exposure = api::serve(Stored, intra_process::Rpc {{ }}, as: "stored", bound: 8, on_full: wait);
                db: api::Client = api::client(Stored, intra_process::Client {{ exposure: "stored" }});
            }}
            placement {{ store: cooperative(pool = db) where async_io; }}
            run() {{ let a = self.db.store_run_one(Work {{ key: 1 }}); }}
        }}
        fn main() {{ App {{ }}; }}
    "#
    );
    let ds = diags_for(&src);
    let r = rings(&ds);
    assert_eq!(r.len(), 1, "{ds:?}");
    assert!(r[0].contains("`App::run` holds main while it asks `stored`, which needs main"), "{}", r[0]);
}

/// Two owners on classic pools ask each other: refused, whoever starts.
#[test]
fn two_owners_asking_each_other_are_refused() {
    let src = r#"
        type Work { key: Int; }
        type Answer { value: Int; }
        locus Store {
            params { audit: api::Client = api::client(Audited, intra_process::Client { exposure: "audited" }); }
            fn run_one(w: Work) -> Answer { let a = self.audit.audit_note(w); return Answer { value: w.key }; }
        }
        api Stored { rpc Store::run_one; }
        locus Audit {
            params { store: api::Client = api::client(Stored, intra_process::Client { exposure: "stored" }); }
            fn note(w: Work) -> Answer { let a = self.store.store_run_one(w); return Answer { value: w.key }; }
        }
        api Audited { rpc Audit::note; }
        locus S1 {
            params {
                store: Store = Store { };
                api: api::Exposure = api::serve(Stored, intra_process::Rpc { }, as: "stored", bound: 8, on_full: wait);
            }
        }
        locus S2 {
            params {
                audit: Audit = Audit { };
                api: api::Exposure = api::serve(Audited, intra_process::Rpc { }, as: "audited", bound: 8, on_full: wait);
            }
        }
        main locus App {
            params { s1: S1 = S1 { }; s2: S2 = S2 { }; }
            placement { s1: cooperative(pool = a) where async_io; s2: cooperative(pool = b) where async_io; }
        }
        fn main() { App { }; }
    "#;
    let ds = diags_for(src);
    let r = rings(&ds);
    assert_eq!(r.len(), 1, "{ds:?}");
    assert!(r[0].contains("exposure `stored`") && r[0].contains("exposure `audited`"), "{}", r[0]);
}

/// A failure handler makes no in-process call.
#[test]
fn an_on_failure_that_asks_is_refused() {
    let src = format!(
        r#"{SURFACE}
        locus Server {{
            params {{
                store: Store = Store {{ }};
                api: api::Exposure = api::serve(Stored, intra_process::Rpc {{ }}, as: "stored", bound: 8, on_full: wait);
            }}
        }}
        locus Kid {{ run() {{ }} }}
        locus Boss {{
            params {{
                kid: Kid = Kid {{ }};
                db: api::Client = api::client(Stored, intra_process::Client {{ exposure: "stored" }});
            }}
            on_failure(k: Kid, e: ClosureViolation) {{ let a = self.db.store_run_one(Work {{ key: 1 }}); }}
        }}
        main locus App {{
            params {{ server: Server = Server {{ }}; boss: Boss = Boss {{ }}; }}
            placement {{ server: cooperative(pool = db) where async_io; boss: cooperative(pool = b) where async_io; }}
        }}
        fn main() {{ App {{ }}; }}
    "#
    );
    let ds = diags_for(&src);
    assert!(
        ds.iter().any(|m| m.contains("`Boss::on_failure` is an `on_failure`, and it reaches a call of `Stored`")),
        "{ds:?}"
    );
}

/// A client names an exposure the program serves in process.
#[test]
fn a_client_of_no_exposure_is_refused() {
    let src = format!(
        r#"{SURFACE}
        main locus App {{
            params {{ db: api::Client = api::client(Stored, intra_process::Client {{ exposure: "nope" }}); }}
        }}
        fn main() {{ App {{ }}; }}
    "#
    );
    let ds = diags_for(&src);
    assert!(ds.iter().any(|m| m.contains("client of `Stored`: no exposure `nope` serves it over `intra_process::Rpc`")), "{ds:?}");
}

/// `on_full: wait` is the in-process transport's alone.
#[test]
fn on_full_wait_over_a_socket_is_refused() {
    let src = format!(
        r#"{SURFACE}
        main locus App {{
            params {{
                store: Store = Store {{ }};
                api: api::Exposure = api::serve(Stored, unix::Rpc {{ path: "/tmp/x.sock" }}, as: "stored", bound: 8, on_full: wait);
            }}
            placement {{ api: cooperative(pool = io) where async_io; }}
        }}
        fn main() {{ App {{ }}; }}
    "#
    );
    let ds = diags_for(&src);
    assert!(ds.iter().any(|m| m.contains("`on_full: wait` makes a caller wait for room")), "{ds:?}");
}

/// A handler on a classic pool asks an exposure that, with its receiver,
/// runs on that pool: the call runs inline on the handler's stack, to its
/// answer, and needs no thread.
#[test]
fn a_classic_pool_asking_its_own_pool_runs_inline() {
    let src = format!(
        r#"{SURFACE}
        topic Kick {{ payload: Work; subject: "kick"; }}
        locus Server {{
            params {{
                store: Store = Store {{ }};
                api: api::Exposure = api::serve(Stored, intra_process::Rpc {{ }}, as: "stored", bound: 8, on_full: wait);
            }}
        }}
        locus Worker {{
            params {{ db: api::Client = api::client(Stored, intra_process::Client {{ exposure: "stored" }}); }}
            bus {{ subscribe Kick as on_kick; }}
            fn on_kick(w: Work) {{ let a = self.db.store_run_one(w); }}
        }}
        main locus App {{
            params {{ server: Server = Server {{ }}; worker: Worker = Worker {{ }}; }}
            placement {{
                server: cooperative(pool = work);
                worker: cooperative(pool = work);
            }}
            bus {{ publish Kick; }}
            run() {{ Kick <- Work {{ key: 1 }}; }}
        }}
        fn main() {{ App {{ }}; }}
    "#
    );
    let ds = diags_for(&src);
    assert!(rings(&ds).is_empty() && !ds.iter().any(|m| m.contains("type error")), "{ds:?}");
}
