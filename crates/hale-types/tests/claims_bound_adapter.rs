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
