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

/// main holds an exposure whose receiver runs on a pool: the exposure runs
/// with its receiver, on the pool, so main's call is handed there and
/// answered there, and main waiting needs nothing main holds. Allowed.
#[test]
fn main_asking_an_exposure_whose_receiver_is_on_a_pool_is_allowed() {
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
    assert!(rings(&ds).is_empty() && !ds.iter().any(|m| m.contains("type error")), "{ds:?}");
}

/// An exposure the main locus holds runs on its receivers' thread, so its
/// receivers share one, and none is placed `pinned`, and a row of its own
/// that puts it elsewhere is refused.
#[test]
fn a_main_held_exposure_runs_on_its_receivers_thread() {
    let two = |placement: &str| {
        format!(
            r#"{SURFACE}
        locus Other {{ fn run_two(w: Work) -> Answer {{ return Answer {{ value: 2 }}; }} }}
        api Both {{ rpc Store::run_one; rpc Other::run_two; }}
        main locus App {{
            params {{
                store: Store = Store {{ }};
                other: Other = Other {{ }};
                api: api::Exposure = api::serve(Both, intra_process::Rpc {{ }}, as: "both", bound: 8, on_full: wait);
            }}
            placement {{ {placement} }}
        }}
        fn main() {{ App {{ }}; }}
    "#
        )
    };
    let ds = diags_for(&two("store: cooperative(pool = db) where async_io; other: cooperative(pool = io) where async_io;"));
    assert!(
        ds.iter().any(|m| m.contains("exposure `both` over `intra_process::Rpc` binds `store` on pool `db` and `other` on pool `io`: its calls run on one thread")),
        "{ds:?}"
    );
    let ds = diags_for(&two("store: pinned(core = 1); other: pinned(core = 1);"));
    assert!(ds.iter().any(|m| m.contains("`store` is placed `pinned`, on a thread of its own")), "{ds:?}");
    let ds = diags_for(&two(
        "store: cooperative(pool = db) where async_io; other: cooperative(pool = db) where async_io; api: cooperative(pool = io) where async_io;",
    ));
    assert!(
        ds.iter().any(|m| m.contains("placement entry `api`: exposure `both` over `intra_process::Rpc` runs with its receivers, on pool `db`; drop the row")),
        "{ds:?}"
    );
    let ds = diags_for(&two("store: cooperative(pool = db) where async_io; other: cooperative(pool = db) where async_io;"));
    assert!(!ds.iter().any(|m| m.contains("type error")), "receivers on one pool: {ds:?}");
    // a pool is told from a pinned thread by its row, not by its name
    let ds = diags_for(&two(
        "store: cooperative(pool = pinned_io) where async_io; other: cooperative(pool = pinned_io) where async_io;",
    ));
    assert!(!ds.iter().any(|m| m.contains("type error")), "a pool named `pinned_io`: {ds:?}");
}

/// The exposure asks its role source to admit each call on its own thread,
/// so a role source the main locus holds is placed with the receivers.
#[test]
fn a_main_held_exposures_role_source_runs_with_its_receivers() {
    let src = |placement: &str| {
        format!(
            r#"{SURFACE}
        api Guarded {{ rpc Store::run_one requires: [operator]; }}
        locus Anyone {{ fn holds(p: std::api::Principal, r: String) -> Bool {{ return true; }} }}
        main locus App {{
            params {{
                store: Store = Store {{ }};
                roles: Anyone = Anyone {{ }};
                api: api::Exposure = api::serve(Guarded, intra_process::Rpc {{ roles: self.roles }}, as: "guarded", bound: 8, on_full: wait);
            }}
            placement {{ {placement} }}
        }}
        fn main() {{ App {{ }}; }}
    "#
        )
    };
    let ds = diags_for(&src("store: cooperative(pool = db) where async_io;"));
    assert!(
        ds.iter().any(|m| m.contains("asks its role source `roles` to admit each call there, which runs on main; place `roles` with `store`")),
        "{ds:?}"
    );
    let ds = diags_for(&src("store: cooperative(pool = db) where async_io; roles: cooperative(pool = db) where async_io;"));
    assert!(!ds.iter().any(|m| m.contains("role source")), "{ds:?}");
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

/// An address a client asks by is followed through the literals that hand
/// it on, to the exposures it may be: the check sees the calls through it
/// as through a name, and refuses one it cannot follow.
#[test]
fn an_address_is_followed_to_its_exposures() {
    // two receivers on classic pools ask each other through addresses
    let ring = r#"
        type Work { key: Int; }
        type Answer { value: Int; }
        locus Orders {
            params {
                at: api::Address = api::Address { };
                stock: api::Client = api::client(Stocked, intra_process::Client { exposure: self.at });
            }
            fn place(w: Work) -> Answer {
                return match self.stock.stock_count(w) { StockedStockCountOutcome::Result(a) -> a, _ -> Answer { value: 0 } };
            }
        }
        locus Stock {
            params {
                at: api::Address = api::Address { };
                orders: api::Client = api::client(Ordered, intra_process::Client { exposure: self.at });
            }
            fn count(w: Work) -> Answer {
                return match self.orders.orders_place(w) { OrderedOrdersPlaceOutcome::Result(a) -> a, _ -> Answer { value: 0 } };
            }
        }
        api Ordered { rpc Orders::place; }
        api Stocked { rpc Stock::count; }
        locus OrderDesk {
            params {
                orders: Orders = Orders { at: self.at };
                at: api::Address = api::Address { };
                api: api::Exposure = api::serve(Ordered, intra_process::Rpc { }, as: "orders", bound: 8, on_full: wait);
            }
        }
        locus StockDesk {
            params {
                stock: Stock = Stock { at: self.at };
                at: api::Address = api::Address { };
                api: api::Exposure = api::serve(Stocked, intra_process::Rpc { }, as: "stock", bound: 8, on_full: wait);
            }
        }
        main locus App {
            params {
                o: OrderDesk = OrderDesk { at: self.s.api };
                s: StockDesk = StockDesk { at: self.o.api };
            }
            placement { o: cooperative(pool = a); s: cooperative(pool = b); }
        }
        fn main() { App { }; }
    "#;
    let ds = diags_for(ring);
    let r = rings(&ds);
    assert_eq!(r.len(), 1, "a ring through addresses is a ring: {ds:?}");
    // one it cannot follow: a value chosen as the program runs
    let src = format!(
        r#"{SURFACE}
        locus Asker {{
            params {{
                at: api::Address = api::Address {{ }};
                db: api::Client = api::client(Stored, intra_process::Client {{ exposure: self.at }});
            }}
            fn pick() -> std::api::Address {{ return std::api::Address {{ name: "stored" }}; }}
            run() {{ let r = Asker {{ at: self.pick() }}; }}
        }}
        main locus App {{
            params {{
                store: Store = Store {{ }};
                api: api::Exposure = api::serve(Stored, intra_process::Rpc {{ }}, as: "stored", bound: 8, on_full: wait);
                a: Asker = Asker {{ at: self.api }};
            }}
        }}
        fn main() {{ App {{ }}; }}
    "#
    );
    let ds = diags_for(&src);
    assert!(
        ds.iter().any(|m| m.contains("client `db`: `Asker.at` is given an address the check cannot follow")),
        "{ds:?}"
    );
    // (#2581 review) a literal in a free fn is one of them: an address it
    // takes as an argument is one the check cannot follow
    let free = src.replace("run() {{ let r = Asker {{ at: self.pick() }}; }}", "").replace(
        "fn main() { App { }; }",
        "fn ask_at(a: std::api::Address) { let r = Asker { at: a }; }\n        fn main() { App { }; }",
    );
    let free = free.replace("run() { let r = Asker { at: self.pick() }; }", "");
    let ds = diags_for(&free);
    assert!(
        ds.iter().any(|m| m.contains("client `db`: `Asker.at` is given an address the check cannot follow")),
        "a free fn's literal: {ds:?}"
    );
    // (#2581 review) a construction that leaves the address out, or hands
    // its own empty one on, names no exposure, whatever another gives
    let empty = src
        .replace("run() { let r = Asker { at: self.pick() }; }", "run() { let r = Asker { at: self.at }; }")
        .replace("a: Asker = Asker { at: self.api };", "a: Asker = Asker { }; b: Asker = Asker { at: self.api };");
    let ds = diags_for(&empty);
    assert!(
        ds.iter().any(|m| m.contains("`App` builds `Asker` without `at`, and its default names no exposure")),
        "an omitted address: {ds:?}"
    );
    // (#2581 review) an address is not written after its literal gives it
    let write = src.replace(
        "run() {{ let r = Asker {{ at: self.pick() }}; }}",
        "",
    ).replace("run() { let r = Asker { at: self.pick() }; }", "run() { self.at = self.pick(); }");
    let ds = diags_for(&write);
    assert!(ds.iter().any(|m| m.contains("`Asker.at` is an address: it is given in the literal that builds `Asker`")), "{ds:?}");
    // (#2581 review) nor by the locus that holds it, through the child
    let through = src.replace("run() { let r = Asker { at: self.pick() }; }", "").replace(
        "a: Asker = Asker { at: self.api };\n            }",
        "a: Asker = Asker { at: self.api };\n            }\n            run() { self.a.at = std::api::Address { name: \"stored\" }; self.a.at.name = \"stored\"; }",
    );
    let ds = diags_for(&through);
    assert_eq!(ds.iter().filter(|m| m.contains("`Asker.at` is an address")).count(), 2, "{ds:?}");
    // (#2581 review) nor through a local handle to the locus
    let local = src.replace("run() { let r = Asker { at: self.pick() }; }", "").replace(
        "a: Asker = Asker { at: self.api };\n            }",
        "a: Asker = Asker { at: self.api };\n            }\n            run() { let f = Asker { at: self.api }; f.at = std::api::Address { name: \"stored\" }; }",
    );
    let ds = diags_for(&local);
    assert!(ds.iter().any(|m| m.contains("`Asker.at` is an address")), "a local handle: {ds:?}");
    // (#2581 review) nor through an alias, nor in a free fn; and a field
    // of another type called `at` is no address
    let alias = local.replace("f.at = std::api::Address", "let other = f; other.at = std::api::Address");
    let ds = diags_for(&alias);
    assert!(ds.iter().any(|m| m.contains("`Asker.at` is an address")), "an alias: {ds:?}");
    let free = src.replace("run() { let r = Asker { at: self.pick() }; }", "").replace(
        "fn main() { App { }; }",
        "fn redirect(f: Asker) { f.at = std::api::Address { name: \"stored\" }; }\n        fn main() { App { }; }",
    );
    let ds = diags_for(&free);
    assert!(ds.iter().any(|m| m.contains("`Asker.at` is an address")), "a free fn: {ds:?}");
    let unrelated = src.replace("run() { let r = Asker { at: self.pick() }; }", "").replace(
        "fn main() { App { }; }",
        "type Point { at: Int; }\n        fn moved() { let mut p = Point { at: 0 }; p.at = 1; }\n        fn main() { App { }; }",
    );
    let ds = diags_for(&unrelated);
    assert!(!ds.iter().any(|m| m.contains("is an address")), "a record's field called `at`: {ds:?}");
    // (#2581 review) a type of the program's own called `Address` is no address
    let own = "type Address { unit: Int; }\nmain locus App {\n    params { home: Address = Address { unit: 1 }; }\n    run() { self.home = Address { unit: 2 }; }\n}\nfn main() { App { }; }\n";
    let ds = diags_for(own);
    assert!(!ds.iter().any(|m| m.contains("is an address")), "{ds:?}");
}

/// An in-process exposure is found by its name, which its serve site
/// writes, so a holder built twice would be two exposures of one name, each
/// taking the other's calls (it checked, and a call went unanswered).
#[test]
fn an_in_process_exposures_holder_is_built_once() {
    let src = |main: &str| {
        format!(
            r#"{SURFACE}
        locus Server {{
            params {{
                store: Store = Store {{ }};
                api: api::Exposure = api::serve(Stored, intra_process::Rpc {{ }}, as: "stored", bound: 8, on_full: wait);
            }}
        }}
        main locus App {{
            params {{ {main} }}
        }}
        fn main() {{ App {{ }}; }}
    "#
        )
    };
    // held twice by a locus below the main locus: two exposures of one name
    // (the main locus's own instances are named by their paths, below)
    let ds = diags_for(&src("pair: Pair = Pair { };").replace(
        "main locus App {",
        "locus Pair { params { a: Server = Server { }; b: Server = Server { }; } }\n        main locus App {",
    ));
    assert!(
        ds.iter().any(|m| m.contains("exposure `stored` over `intra_process::Rpc` is held by `Server`, and the program builds it 2 times (`pair.a`, `pair.b`)")),
        "{ds:?}"
    );
    let ds = diags_for(&src("live: Server = Server { };"));
    assert!(!ds.iter().any(|m| m.contains("is held by `Server`")), "built once: {ds:?}");
    // (#2583 review) a holder built by the defaults of a locus the program
    // builds as it runs, and two constructions in the entry
    let wrapped = src("live: Server = Server { };")
        .replace("main locus App {", "locus Wrapper { params { server: Server = Server { }; } }\n        main locus App {")
        .replace("params { live: Server = Server { }; }", "params { } run() { let a = Wrapper { }; let b = Wrapper { }; }");
    let ds = diags_for(&wrapped);
    assert!(ds.iter().any(|m| m.contains("is held by `Server`, and the program builds it as the program runs")), "{ds:?}");
    let entry = src("live: Server = Server { };")
        .replace("params { live: Server = Server { }; }", "params { }")
        .replace("fn main() { App { }; }", "fn main() { let a = Server { }; let b = Server { }; App { }; }");
    let ds = diags_for(&entry);
    assert!(ds.iter().any(|m| m.contains("is held by `Server`, and the program builds it 2 times")), "{ds:?}");
    // (#2583 review) a server handed into the root's field is built once
    let handed = src("live: Server = Server { };").replace("fn main() { App { }; }", "fn main() { let srv = Server { }; App { live: srv }; }");
    let ds = diags_for(&handed);
    assert!(!ds.iter().any(|m| m.contains("is held by `Server`")), "a handed-off server: {ds:?}");
    // (#2583 review) a composite default of a locus built as the program runs
    let arrayed = wrapped.replace("params { server: Server = Server { }; }", "params { servers: [Server; 2] = [Server { }, Server { }]; }");
    let ds = diags_for(&arrayed);
    assert!(ds.iter().any(|m| m.contains("is held by `Server`, and the program builds it as the program runs")), "{ds:?}");
    // (#2583 review) a root built by a factory called in a loop builds its
    // one default holder each time
    let factory = src("live: Server = Server { };").replace(
        "fn main() { App { }; }",
        "fn build() { App { }; }\n        fn main() { let mut i = 0; while i < 2 { build(); i = i + 1; } }",
    );
    let ds = diags_for(&factory);
    assert!(ds.iter().any(|m| m.contains("is held by `Server`, and the program builds it as the program runs")), "{ds:?}");
    // (#2583 review) the two branches of a choice hold one server, at
    // whatever depth each holds it
    let chosen = format!(
        r#"{SURFACE}
        interface Shape {{ fn size() -> Int; }}
        locus Server {{
            params {{
                store: Store = Store {{ }};
                api: api::Exposure = api::serve(Stored, intra_process::Rpc {{ }}, as: "stored", bound: 8, on_full: wait);
            }}
            fn size() -> Int {{ return 1; }}
        }}
        locus Wrapped {{
            params {{ inner: Server = Server {{ }}; }}
            fn size() -> Int {{ return 2; }}
        }}
        main locus App {{
            params {{ x: Shape = if std::env::var("WRAP") == "1" {{ Wrapped {{ }} }} else {{ Server {{ }} }}; }}
        }}
        fn main() {{ App {{ }}; }}
    "#
    );
    let ds = diags_for(&chosen);
    assert!(!ds.iter().any(|m| m.contains("type error")), "a choice of two holds one server: {ds:?}");
    // (#2583 review) but two in one alternative are two
    let two = chosen.replace("params { inner: Server = Server { }; }", "params { inner: Server = Server { }; spare: Server = Server { }; }");
    let ds = diags_for(&two);
    assert!(ds.iter().any(|m| m.contains("is held by `Server`, and the program builds it 2 times")), "{ds:?}");
}

/// A list of receivers of one type: over the in-process transport alone,
/// never empty, each listed once, and (held by the main locus) all on the
/// exposure's one thread.
#[test]
fn a_list_of_receivers_is_checked() {
    let site = |receivers: &str, transport: &str, placement: &str| {
        format!(
            r#"{SURFACE}
        main locus App {{
            params {{
                a: Store = Store {{ }};
                b: Store = Store {{ }};
                api: api::Exposure = api::serve(Stored, {transport}, as: "stored", receivers: {{ Store: {receivers} }}, bound: 8, on_full: refuse);
            }}
            placement {{ {placement} }}
        }}
        fn main() {{ App {{ }}; }}
    "#
        )
    };
    let intra = "intra_process::Rpc { }";
    let ds = diags_for(&site("[self.a, self.b]", intra, "a: cooperative(pool = db) where async_io; b: cooperative(pool = db) where async_io;"));
    assert!(!ds.iter().any(|m| m.contains("type error")), "a list on one pool: {ds:?}");
    let ds = diags_for(&site("[self.a, self.b]", "unix::Rpc { path: \"/tmp/hale-list.sock\" }", ""));
    assert!(
        ds.iter().any(|m| m.contains("`receivers:` binds a list of `Store`, and only an exposure over `intra_process::Rpc` hands calls to a list")),
        "{ds:?}"
    );
    let ds = diags_for(&site("[]", intra, ""));
    assert!(ds.iter().any(|m| m.contains("`receivers:` binds an empty list of `Store`")), "{ds:?}");
    let ds = diags_for(&site("[self.a, self.a]", intra, ""));
    assert!(ds.iter().any(|m| m.contains("`self.a` is listed twice among the receivers of `Store`")), "{ds:?}");
    let ds = diags_for(&site("[self.a, self.b]", intra, "a: cooperative(pool = db) where async_io; b: cooperative(pool = io) where async_io;"));
    assert!(ds.iter().any(|m| m.contains("binds `a` on pool `db` and `b` on pool `io`: its calls run on one thread")), "{ds:?}");
    // (#2582 review) a receiver of another row's type takes no slot of a list
    let mixed = format!(
        r#"{SURFACE}
        locus Other {{ fn run_two(w: Work) -> Answer {{ return Answer {{ value: 2 }}; }} }}
        api Both {{ rpc Store::run_one; rpc Other::run_two; }}
        main locus App {{
            params {{
                a: Store = Store {{ }};
                b: Other = Other {{ }};
                c: Other = Other {{ }};
                api: api::Exposure = api::serve(Both, intra_process::Rpc {{ }}, as: "both", receivers: {{ Store: [self.a, self.b], Other: self.c }}, bound: 8, on_full: wait);
            }}
        }}
        fn main() {{ App {{ }}; }}
    "#
    );
    let ds = diags_for(&mixed);
    assert!(ds.iter().any(|m| m.contains("`self.b` is a `Other`, and the list binds `Store`")), "{ds:?}");
    let ds = diags_for(&site("[self.a, self.b]", intra, "a: cooperative(pool = db) where async_io; b: cooperative(pool = io) where async_io;"));
    assert!(ds.iter().any(|m| m.contains("binds `a` on pool `db` and `b` on pool `io`: its calls run on one thread")), "{ds:?}");
}

/// A holder the main locus holds more than once, and builds nowhere else,
/// is its instances: each serves an exposure of its own, named by its path,
/// so it is not refused as built twice; a client names one by that path,
/// and the bare `as:` is refused as naming two.
#[test]
fn a_holder_held_by_the_main_locus_twice_serves_an_exposure_per_instance() {
    let src = |client: &str| {
        format!(
            r#"{SURFACE}
        locus Server {{
            params {{
                store: Store = Store {{ }};
                api: api::Exposure = api::serve(Stored, intra_process::Rpc {{ }}, as: "stored", bound: 8, on_full: wait);
            }}
        }}
        main locus App {{
            params {{
                live: Server = Server {{ }};
                admin: Server = Server {{ }};
                db: api::Client = api::client(Stored, intra_process::Client {{ exposure: "{client}" }});
            }}
        }}
        fn main() {{ App {{ }}; }}
    "#
        )
    };
    let ds = diags_for(&src("admin.stored"));
    assert!(!ds.iter().any(|m| m.contains("type error")), "an instance named by its path: {ds:?}");
    let ds = diags_for(&src("stored"));
    assert!(
        ds.iter().any(|m| m.contains("exposure `stored` is held by `Server`, which the main locus holds more than once, so each instance's is named by its path: `live.stored`, `admin.stored`")),
        "{ds:?}"
    );
    // (#2589 review) an `as:` that is an instance's path name is refused
    let clash = src("live.stored").replace(
        "main locus App {",
        "locus Lone { params { store: Store = Store { }; api: api::Exposure = api::serve(Stored, intra_process::Rpc { }, as: \"live.stored\", bound: 8, on_full: wait); } }\n        main locus App {",
    ).replace("admin: Server = Server { };", "admin: Server = Server { }; lone: Lone = Lone { };");
    let ds = diags_for(&clash);
    assert!(ds.iter().any(|m| m.contains("exposure `live.stored` over `intra_process::Rpc` is named as an instance's exposure is")), "{ds:?}");
    // built anywhere else as well, it is two exposures of one name again
    let ds = diags_for(&src("live.stored").replace("fn main() { App { }; }", "fn main() { let extra = Server { }; App { }; }"));
    assert!(ds.iter().any(|m| m.contains("is held by `Server`, and the program builds it 3 times")), "{ds:?}");
}
