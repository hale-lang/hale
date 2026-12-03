//! GH #2256: a publish on a topic the main locus binds to an adapter
//! (`bindings { Pinged: Out { }; }`) is handed to the adapter's `send`,
//! which the runtime calls for every publish on the topic. A `forbid
//! reaches` walk takes the publish as a bus step onto that `send`, as it
//! does onto a subscriber's handler. The step used to be missing, so a
//! claim whose only path ran through the adapter held.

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

fn violation(ds: &[String], claim: &str) -> String {
    ds.iter()
        .find(|m| m.contains(&format!("claim `{claim}` violated")))
        .cloned()
        .unwrap_or_else(|| panic!("`{claim}` not violated: {ds:?}"))
}

fn claim_diags(ds: &[String]) -> Vec<&String> {
    ds.iter().filter(|m| m.contains("claim `")).collect()
}

/// An adapter whose `send` does what the claims forbid, a locus that
/// publishes on `Pinged`, and one that publishes on the unbound
/// `Ponged`. `BINDINGS` and `CLAIMS` are replaced per test.
const PROGRAM: &str = r#"
    fn forbidden() -> Int { return 1; }

    locus Out {
        fn send(subject: String, bytes: Bytes) { let n = forbidden(); }
    }

    type Ping { n: Int; }
    topic Pinged { payload: Ping; }
    topic Ponged { payload: Ping; }

    locus Pinger {
        bus { publish Pinged; }
        fn ping() { Pinged <- Ping { n: 1 }; }
    }

    locus Ponger {
        bus { publish Ponged; }
        fn pong() { Ponged <- Ping { n: 2 }; }
    }

    group bad = { forbidden };
    group adapter = { Out };
    group pinger = { Pinger };
    group ponger = { Ponger };

    main locus Main {
        params { p: Pinger = Pinger { }; q: Ponger = Ponger { }; }
        claims { c0: forbid reaches(ponger, bad); }
        bindings { Pinged: Out { }; }
    }

    fn main() {
        let m = Main { };
        m.p.ping();
        m.q.pong();
    }
"#;

const CLAIMS: &str = "c0: forbid reaches(ponger, bad);";
const BINDINGS: &str = "bindings { Pinged: Out { }; }";

/// The issue's shape: `ping` publishes on a topic bound to `Out`, whose
/// `send` calls `forbidden`. The claim used to hold.
#[test]
fn a_bound_publish_reaches_the_adapter_s_send() {
    let ds = diags(&PROGRAM.replace(CLAIMS, "c: forbid reaches(pinger, bad);"));
    let hit = violation(&ds, "c");
    assert!(hit.contains("`Pinger::ping` -(publishes \"Pinged\")-> `Out::send` -> `forbidden`"), "{hit}");
}

/// The step is a bus step: a walk over the bus alone lands on `send`.
#[test]
fn a_bus_only_walk_lands_on_the_send() {
    let ds = diags(&PROGRAM.replace(CLAIMS, "c: forbid reaches(pinger, adapter) via { bus };"));
    let hit = violation(&ds, "c");
    assert!(hit.contains("`Pinger::ping` -(publishes \"Pinged\")-> `Out::send`"), "{hit}");
}

/// A gate over the adapter masks the path, as it masks a handler.
#[test]
fn a_gate_over_the_adapter_masks_it() {
    let ds = diags(&PROGRAM.replace(CLAIMS, "c: forbid reaches(pinger, bad) avoiding adapter;"));
    assert!(claim_diags(&ds).is_empty(), "{ds:?}");
}

/// The controls: a publish on a topic no binding names reaches no
/// adapter, and with the binding gone `ping` reaches nothing either.
#[test]
fn an_unbound_publish_reaches_no_adapter() {
    let ds = diags(&PROGRAM.replace(CLAIMS, "c: forbid reaches(ponger, bad);"));
    assert!(claim_diags(&ds).is_empty(), "{ds:?}");
    let ds = diags(
        &PROGRAM
            .replace(CLAIMS, "c: forbid reaches(pinger, bad);")
            .replace(BINDINGS, ""),
    );
    assert!(claim_diags(&ds).is_empty(), "{ds:?}");
}

/// A user class carried once by the adapter's `send`, and a fn that
/// charges once and publishes on `TOPIC`; `Charged` is bound to the
/// adapter, `Quiet` is not.
fn bound_over(topic: &str) -> String {
    format!(
        r#"
        effect money;
        @effects(is: {{money}})
        fn charge(n: Int) -> Int {{ return n; }}

        locus Out {{
            fn send(subject: String, bytes: Bytes) {{ let n = charge(1); }}
        }}

        type Ping {{ n: Int; }}
        topic Charged {{ payload: Ping; }}
        topic Quiet {{ payload: Ping; }}

        locus Payer {{
            bus {{ publish Charged; publish Quiet; }}
            fn pay() -> Int {{ {topic} <- Ping {{ n: 1 }}; return charge(2); }}
        }}

        group payers = {{ Payer }};

        main locus App {{
            params {{ p: Payer = Payer {{ }}; }}
            claims {{ one_charge: bound money <= 1 on paths from payers; }}
            bindings {{ Charged: Out {{ }}; }}
        }}

        fn main() {{ let a = App {{ }}; println(a.p.pay()); }}
    "#
    )
}

/// `bound` counts what the bound adapter's `send` carries: `pay` charges
/// once and publishes once on the bound topic, so it carries 2.
#[test]
fn a_bound_counts_what_the_adapter_s_send_carries() {
    let ds = diags(&bound_over("Charged"));
    let hit = violation(&ds, "one_charge");
    assert!(hit.contains("carries 2"), "{hit}");
}

/// The control: a publish on the unbound topic adds nothing.
#[test]
fn a_bound_over_an_unbound_publish_holds() {
    let ds = diags(&bound_over("Quiet"));
    assert!(claim_diags(&ds).is_empty(), "{ds:?}");
}

/// `only edges pinger -> adapter`: the bound publish is an edge into the
/// adapter's locus, so it needs a grant. It used to pass ungranted.
#[test]
fn an_only_edges_law_sees_the_bound_publish() {
    let ds = diags(&PROGRAM.replace(CLAIMS, "c: only edges pinger -> adapter { };"));
    let hit = violation(&ds, "c");
    assert!(hit.contains("`Pinger::ping` -(publishes \"Pinged\")-> `Out::send`"), "{hit}");
}

/// Granting the subject admits the edge; the unbound topic's publisher
/// has no edge into the adapter at all.
#[test]
fn a_granted_bound_publish_holds() {
    let ds = diags(&PROGRAM.replace(CLAIMS, "c: only edges pinger -> adapter { publish Pinged; };"));
    assert!(claim_diags(&ds).is_empty(), "{ds:?}");
    let ds = diags(&PROGRAM.replace(CLAIMS, "c: only edges ponger -> adapter { };"));
    assert!(claim_diags(&ds).is_empty(), "{ds:?}");
}

/// A publish inside a stdlib body on a bound wire is handed to the
/// adapter too: `Logger.info` publishes `log.app`, which the main locus
/// binds to `Out`, so the runtime calls `Out::send` on every `info`.
#[test]
fn a_stdlib_body_s_publish_on_a_bound_wire_reaches_the_send() {
    let src = r#"
        fn forbidden() -> Int { return 1; }

        locus Out {
            fn send(subject: String, bytes: Bytes) { let n = forbidden(); }
        }

        topic AppLog { payload: std::log::LogEvent; subject: "log.app"; }

        locus Logs {
            fn log() { let l = std::log::Logger { name: "app" }; l.info("x"); }
        }

        group bad = { forbidden };
        group logs = { Logs };

        main locus Main {
            params { p: Logs = Logs { }; }
            claims { c: forbid reaches(logs, bad); }
            bindings { AppLog: Out { }; }
        }

        fn main() { let m = Main { }; m.p.log(); }
    "#;
    let ds = diags(src);
    let hit = violation(&ds, "c");
    assert!(hit.contains("`std::log::Logger::emit` -(publishes \"log.**\")-> `Out::send` -> `forbidden`"), "{hit}");
    // The control: unbound, the logger reaches no adapter.
    let ds = diags(&src.replace("bindings { AppLog: Out { }; }", ""));
    assert!(claim_diags(&ds).is_empty(), "{ds:?}");
}

/// A binding whose subject is a pattern takes no concrete publish: the
/// runtime hands the adapter a publish whose subject IS the bound one,
/// and `ping.app` is not `ping.**`.
#[test]
fn a_pattern_bound_subject_takes_no_concrete_publish() {
    let src = r#"
        fn forbidden() -> Int { return 1; }

        locus Out {
            fn send(subject: String, bytes: Bytes) { let n = forbidden(); }
        }

        type Ping { n: Int; }
        topic AppPing { payload: Ping; subject: "ping.app"; }
        topic AllPings { payload: Ping; subject: "ping.**"; }

        locus Pinger {
            bus { publish AppPing; }
            fn ping() { AppPing <- Ping { n: 1 }; }
        }

        group bad = { forbidden };
        group pingers = { Pinger };

        main locus Main {
            params { p: Pinger = Pinger { }; }
            claims { never: forbid reaches(pingers, bad); }
            bindings { AllPings: Out { }; }
        }

        fn main() { let m = Main { }; m.p.ping(); }
    "#;
    let ds = diags(src);
    assert!(claim_diags(&ds).is_empty(), "{ds:?}");
    // The control: bound to the concrete subject, the publish reaches it.
    let ds = diags(&src.replace("bindings { AllPings: Out { }; }", "bindings { AppPing: Out { }; }"));
    let hit = violation(&ds, "never");
    assert!(hit.contains("`Pinger::ping` -(publishes \"AppPing\")-> `Out::send` -> `forbidden`"), "{hit}");
}

/// `depends:` climbs through a bound adapter: every `Pinged` publish runs
/// `Out::send`, which publishes `Relayed` into `Downstream`, so `Pinged`
/// is one of `Downstream`'s upstreams, as it is when `Out` subscribes it.
#[test]
fn a_depends_set_climbs_through_the_adapter() {
    let src = r#"
        type Ping { n: Int; }
        topic Pinged { payload: Ping; }
        topic Relayed { payload: Ping; }

        locus Out {
            bus { publish Relayed; }
            fn send(subject: String, bytes: Bytes) { Relayed <- Ping { n: 2 }; }
        }

        locus Pinger {
            bus { publish Pinged; }
            fn ping() { Pinged <- Ping { n: 1 }; }
        }

        @effects(depends: { Relayed })
        locus Downstream {
            bus { subscribe Relayed as on_relayed; }
            fn on_relayed(p: Ping) { let n = p.n; }
        }

        main locus Main {
            params { p: Pinger = Pinger { }; d: Downstream = Downstream { }; }
            bindings { Pinged: Out { }; }
        }

        fn main() { let m = Main { }; m.p.ping(); }
    "#;
    let ds = diags(src);
    assert!(
        ds.iter().any(|m| m.contains("`Downstream` can transitively depend on `Pinged`")),
        "{ds:?}"
    );
    // The control: unbound, nothing publishes `Relayed` but `Out`, which
    // nothing runs, and the set holds.
    let ds = diags(&src.replace("bindings { Pinged: Out { }; }", ""));
    assert!(!ds.iter().any(|m| m.contains("transitively depend")), "{ds:?}");
}

/// A topic bound to a hub is a stream: an adapter binding whose adapter
/// is the hub's appended stream locus, so a publish on it reaches the
/// stream's `send`.
#[test]
fn a_hub_bound_publish_reaches_the_stream_s_send() {
    let src = r#"
type Shipment { order_id: Int; }
topic Shipments { payload: Shipment; subject: "shop.shipment"; }

role clerk;

locus Tokens {
    fn principal(token: String) -> std::api::Principal {
        return std::api::Principal { mode: "bearer", name: "" };
    }
    fn refused() -> String { return "no such token"; }
}

locus Shop {
    bus { publish Shipments; }
    fn ship() { Shipments <- Shipment { order_id: 1 }; }
}

group shops = { Shop };
group hubstream = { Tokens };

main locus App {
    params {
        shop: Shop = Shop { };
        tokens: Tokens = Tokens { };
        staff: std::api::StaticRoles = std::api::StaticRoles { known: "clerk" };
        hub: ws::Hub = ws::Hub {
            bind: "127.0.0.1:8796",
            principals: self.tokens,
            roles: self.staff,
            as: "shipments",
        };
    }
    claims {
        c: forbid reaches(shops, hubstream);
    }
    bindings {
        Shipments: self.hub requires: [clerk], bound: 64, on_full: drop_old;
    }
}

fn main() { let a = App { }; a.shop.ship(); }
"#;
    // The template names a program locus, so the corpus reads a program
    // that holds; the test names the hub's stream.
    let ds = diags(&src.replace("group hubstream = { Tokens };", "group hubstream = { __StdApiHubStream };"));
    let hit = violation(&ds, "c");
    assert!(hit.contains("`Shop::ship` -(publishes \"Shipments\")-> `std::api::ws::HubStream::send`"), "{hit}");
}

/// One adapter bound to two topics has two upstreams in a `depends:`
/// walk: naming one of them leaves the set violated by the other.
#[test]
fn a_depends_set_sees_both_subjects_one_adapter_is_bound_to() {
    let src = r#"
type Ping { n: Int; }
topic Pinged { payload: Ping; }
topic Other { payload: Ping; }
topic Relayed { payload: Ping; }

locus Out {
    bus { publish Relayed; }
    fn send(subject: String, bytes: Bytes) { Relayed <- Ping { n: 2 }; }
}

locus Pinger {
    bus { publish Pinged; publish Other; }
    fn ping() { Pinged <- Ping { n: 1 }; Other <- Ping { n: 3 }; }
}

@effects(depends: { Relayed, Pinged, Other })
locus Downstream {
    bus { subscribe Relayed as on_relayed; }
    fn on_relayed(p: Ping) { let n = p.n; }
}

main locus Main {
    params { p: Pinger = Pinger { }; d: Downstream = Downstream { }; }
    bindings { Pinged: Out { }; Other: Out { }; }
}

fn main() { let m = Main { }; m.p.ping(); }
"#;
    let ds = diags(&src.replace("Relayed, Pinged, Other", "Relayed, Pinged"));
    assert!(
        ds.iter().any(|m| m.contains("declared dependency set violated: `Downstream` can transitively depend on `Other`")),
        "{ds:?}"
    );
    let ds = diags(src);
    assert!(!ds.iter().any(|m| m.contains("declared dependency set violated")), "{ds:?}");
}
