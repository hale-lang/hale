//! GH #1417 (R5): the stream half of the witness, over real sockets.
//!
//! `WITNESS` is the witness's hub half (`tests/api-contract/program.hl`): the
//! types `Fill`, `Money` and `OrderId`, the topic `Fills`, a bearer source
//! (`Tokens`: dave, bob, erin, and `t-soon`, whose credential expires), a role
//! source (`Grants`: dave and erin hold `operator`, and a revision is
//! announced when a grant is revoked) and a `ws::Hub` named `fills` that binds
//! `Fills` (`requires: [operator], bound: 64, on_full: drop_old`). The program
//! is driven by files (`support/ws_hub.rs`): it publishes, revokes and stops
//! when told to, and writes what a test may wait for.
//!
//! The rows are spec/api.md § Streams: a subscription is admitted against
//! the row's `requires` and answered `subscribed` or `refusal`; every event
//! offered takes the next `seq`; a subscription ends, with one
//! `unauthorized` frame and nothing delivered after, at the credential's
//! expiry and at a revision its `requires` no longer holds under;
//! `stop()` sends `closed`; and a connection that ends without `closed` is
//! the transport failure.

use std::path::PathBuf;
use std::sync::OnceLock;
use std::time::{Duration, Instant};

#[path = "support/harness.rs"]
mod harness;
#[path = "support/build.rs"]
mod build_opts;
#[path = "support/ws_hub.rs"]
mod ws_hub;
#[path = "support/ws_client.rs"]
mod ws_client;
#[path = "support/hub_witness.rs"]
mod hub_witness;

use hub_witness::WITNESS;
use ws_client::*;
use ws_hub::*;


fn build() -> PathBuf {
    static BIN: OnceLock<PathBuf> = OnceLock::new();
    BIN.get_or_init(|| {
        let bin = harness::unique_bin("api_hub_streams");
        build_opts::build_source(WITNESS, &bin, &build_opts::options()).expect("build the witness's hub half");
        bin
    })
    .clone()
}

fn start() -> Server {
    Server::start(&build(), &[])
}

fn event(seq: i64, n: i64) -> String {
    format!("{{\"type\":\"event\",\"topic\":\"Fills\",\"seq\":{seq},\"payload\":{{\"order\":{n},\"qty\":{n},\"price\":{}}}}}", n * 10)
}

fn subscribed() -> String {
    "{\"type\":\"subscribed\",\"topic\":\"Fills\"}".to_string()
}

fn unauthorized(reason: &str) -> String {
    format!("{{\"type\":\"unauthorized\",\"topic\":\"Fills\",\"reason\":\"{reason}\"}}")
}

/// Connect as `token`, subscribe to `Fills`, and expect to be admitted.
fn admitted(server: &Server, token: &str) -> Ws {
    let mut ws = Ws::connect(server.port, Some(token));
    ws.subscribe("Fills");
    assert_eq!(ws.text(), subscribed());
    ws
}

#[test]
fn the_handshake_answers_with_the_key_the_rfc_derives() {
    let server = start();
    let ws = Ws::connect(server.port, Some("t-dave"));
    assert_eq!(ws.accept_key(), RFC_ACCEPT, "{}", ws.head);
    assert!(ws.head.contains("Upgrade: websocket"), "{}", ws.head);
    let done = server.finish();
    assert!(done.status.success(), "{}{}", done.stdout, done.stderr);
}

#[test]
fn an_operator_subscribes_and_receives_the_events_in_order_with_increasing_seq() {
    let server = start();
    let mut dave = admitted(&server, "t-dave");
    server.await_stat("subs", 1);
    server.command("fill 5");
    for n in 1..=5 {
        assert_eq!(dave.text(), event(n, n), "event {n}");
    }
    // the sequence continues across publishes
    server.command("fill 2");
    assert_eq!(dave.text(), event(6, 1));
    assert_eq!(dave.text(), event(7, 2));
    dave.silence(150);
    assert_eq!(server.stat("events"), Some(7));
    let done = server.finish();
    assert!(done.status.success(), "{}{}", done.stdout, done.stderr);
}

#[test]
fn a_credential_presented_as_a_query_parameter_is_the_same_credential() {
    let server = start();
    let mut ws = Ws::connect_with_query(server.port, "t-dave");
    ws.subscribe("Fills");
    assert_eq!(ws.text(), subscribed());
    server.await_stat("subs", 1);
    server.command("fill 1");
    assert_eq!(ws.text(), event(1, 1));
    server.finish();
}

#[test]
fn a_subscriber_who_may_not_read_a_stream_is_refused_and_buffers_nothing() {
    let server = start();
    let mut bob = Ws::connect(server.port, Some("t-bob"));
    bob.subscribe("Fills");
    assert_eq!(
        bob.text(),
        "{\"type\":\"refusal\",\"topic\":\"Fills\",\"refusal\":{\"kind\":\"unauthorized\",\"reason\":\"Fills requires operator\",\"requires\":[\"operator\"]}}"
    );
    server.command("fill 3");
    server.await_stat("made", 3);
    // nothing is admitted, so nothing is queued or delivered
    assert_eq!(server.stat("subs"), Some(0));
    bob.silence(300);
    // the refusal did not end the connection: it may ask again, and be refused again
    bob.subscribe("Fills");
    assert!(bob.text().contains("\"kind\":\"unauthorized\""));
    let done = server.finish();
    assert!(done.status.success(), "{}{}", done.stdout, done.stderr);
}

#[test]
fn the_other_refusals_are_the_contracts() {
    let server = start();
    // a topic the hub binds no stream for
    let mut dave = Ws::connect(server.port, Some("t-dave"));
    dave.subscribe("Nothing");
    assert_eq!(
        dave.text(),
        "{\"type\":\"refusal\",\"topic\":\"Nothing\",\"refusal\":{\"kind\":\"malformed\",\"reason\":\"unknown_topic: Nothing\"}}"
    );
    // not a frame
    dave.send_text("not json");
    assert_eq!(
        dave.text(),
        "{\"type\":\"refusal\",\"topic\":null,\"refusal\":{\"kind\":\"malformed\",\"reason\":\"a frame is one JSON object\"}}"
    );
    dave.send_text("{\"type\":\"launch\"}");
    assert!(dave.text().contains("unknown frame type: launch"));
    dave.send_text("{\"type\":\"subscribe\"}");
    assert!(dave.text().contains("a subscribe frame names its topic"));
    // and the connection serves on
    dave.subscribe("Fills");
    assert_eq!(dave.text(), subscribed());
    // nobody named at connect
    let mut anon = Ws::connect(server.port, None);
    anon.subscribe("Fills");
    assert_eq!(
        anon.text(),
        "{\"type\":\"refusal\",\"topic\":\"Fills\",\"refusal\":{\"kind\":\"unauthenticated\",\"reason\":\"no credential was presented\"}}"
    );
    let mut ghost = Ws::connect(server.port, Some("t-ghost"));
    ghost.subscribe("Fills");
    assert_eq!(
        ghost.text(),
        "{\"type\":\"refusal\",\"topic\":\"Fills\",\"refusal\":{\"kind\":\"unauthenticated\",\"reason\":\"the bearer token is refused: no such token\"}}"
    );
    server.finish();
}

#[test]
fn a_ping_is_answered_and_a_client_close_ends_the_connection() {
    let server = start();
    let mut ws = admitted(&server, "t-dave");
    ws.send_ping(b"are you there");
    assert_eq!(ws.recv_within(5000), Frame::Pong(b"are you there".to_vec()));
    ws.send_close();
    assert!(matches!(ws.recv_within(5000), Frame::Close(_)));
    assert_eq!(ws.recv_within(5000), Frame::Eof);
    server.await_stat("subs", 0);
    server.finish();
}

#[test]
fn a_revoked_grant_ends_the_subscription_with_one_frame_and_delivers_nothing_published_after() {
    let server = start();
    let mut dave = admitted(&server, "t-dave");
    let mut erin = admitted(&server, "t-erin");
    server.await_stat("subs", 2);
    server.command("fill 2");
    assert_eq!(dave.text(), event(1, 1));
    assert_eq!(dave.text(), event(2, 2));
    assert_eq!(erin.text(), event(1, 1));
    assert_eq!(erin.text(), event(2, 2));
    // the revision and the next publishes follow each other as closely as the
    // program can make them: none of the three may reach dave
    server.command("revoke dave; fill 3");
    assert_eq!(dave.text(), unauthorized("revoked"));
    // erin still holds `operator`: her stream goes on, her seq continues
    assert_eq!(erin.text(), event(3, 1));
    assert_eq!(erin.text(), event(4, 2));
    assert_eq!(erin.text(), event(5, 3));
    dave.silence(300);
    erin.silence(100);
    server.await_stat("subs", 1);
    // dave's connection is open and he may not subscribe again
    dave.subscribe("Fills");
    assert!(dave.text().contains("\"kind\":\"unauthorized\""));
    server.command("fill 1");
    assert_eq!(erin.text(), event(6, 1));
    dave.silence(200);
    let done = server.finish();
    assert!(done.status.success(), "{}{}", done.stdout, done.stderr);
}

#[test]
fn a_revision_that_changes_nothing_for_a_subscriber_interrupts_nothing() {
    let server = start();
    let mut erin = admitted(&server, "t-erin");
    server.await_stat("subs", 1);
    // the hub is told grants changed; they did not, for erin
    server.command("announce; fill 2; announce; fill 1");
    assert_eq!(erin.text(), event(1, 1));
    assert_eq!(erin.text(), event(2, 2));
    assert_eq!(erin.text(), event(3, 1));
    erin.silence(150);
    assert_eq!(server.stat("subs"), Some(1));
    server.finish();
}

#[test]
fn an_expired_credential_ends_the_subscription_at_its_instant() {
    let server = start();
    let t0 = Instant::now();
    let mut soon = admitted(&server, "t-soon");
    server.await_stat("subs", 1);
    server.command("fill 1");
    assert_eq!(soon.text(), event(1, 1));
    // one `unauthorized` frame at the credential's expiry, with no event or
    // request to wake the connection
    assert_eq!(soon.text(), unauthorized("expired"));
    let at = t0.elapsed();
    assert!(at >= Duration::from_millis(1200) && at < Duration::from_millis(8000), "expired after {at:?}");
    server.await_stat("subs", 0);
    // nothing published after is delivered, and the spent credential admits nothing new
    server.command("fill 3");
    server.await_stat("made", 4);
    soon.silence(300);
    soon.subscribe("Fills");
    let refusal = soon.text();
    assert!(refusal.contains("\"kind\":\"unauthenticated\"") && refusal.contains("expired"), "{refusal}");
    server.finish();
}

#[test]
fn stop_sends_closed_to_every_subscriber_and_releases_the_address() {
    let server = start();
    let port = server.port;
    let mut dave = admitted(&server, "t-dave");
    let mut erin = admitted(&server, "t-erin");
    server.await_stat("subs", 2);
    server.command("fill 2");
    assert_eq!(dave.text(), event(1, 1));
    assert_eq!(dave.text(), event(2, 2));
    let done = server.finish();
    assert!(done.status.success(), "{}{}", done.stdout, done.stderr);
    // what was published before stop() arrives before `closed`, then the close
    assert_eq!(erin.text(), event(1, 1));
    assert_eq!(erin.text(), event(2, 2));
    for ws in [&mut dave, &mut erin] {
        assert_eq!(ws.text(), "{\"type\":\"closed\",\"reason\":\"shutting_down\"}");
        assert!(matches!(ws.recv_within(5000), Frame::Close(_)));
        assert_eq!(ws.recv_within(5000), Frame::Eof);
    }
    assert!(std::net::TcpStream::connect(("127.0.0.1", port)).is_err(), "the address is released");
}

#[test]
fn a_program_that_ends_without_stop_ends_its_connections_with_no_closed_frame() {
    let server = Server::start(&build(), &[("MODE", "scope_exit")]);
    let mut dave = admitted(&server, "t-dave");
    server.await_stat("subs", 1);
    let done = server.finish();
    assert!(done.status.success(), "{}{}", done.stdout, done.stderr);
    // the transport failure: the connection ends and no `closed` frame came
    loop {
        match dave.recv_within(5000) {
            Frame::Eof => break,
            Frame::Text(t) => assert!(!t.contains("closed"), "{t}"),
            Frame::Close(_) => {}
            other => panic!("{other:?}"),
        }
    }
}

#[test]
fn a_connection_that_breaks_is_forgotten_and_the_others_are_served() {
    let server = start();
    let dave = admitted(&server, "t-dave");
    let mut erin = admitted(&server, "t-erin");
    server.await_stat("subs", 2);
    server.await_stat("conns", 2);
    // no closing handshake
    dave.abandon();
    server.await_stat("subs", 1);
    server.await_stat("conns", 1);
    server.command("fill 2");
    assert_eq!(erin.text(), event(1, 1));
    assert_eq!(erin.text(), event(2, 2));
    // a half-open handshake and a connection that sends garbage do not trouble it either
    {
        use std::io::Write;
        let mut raw = std::net::TcpStream::connect(("127.0.0.1", server.port)).expect("connect");
        raw.write_all(b"GET / HTTP/1.1\r\nHost: x\r\n").expect("half a request");
    }
    {
        use std::io::Write;
        let mut raw = std::net::TcpStream::connect(("127.0.0.1", server.port)).expect("connect");
        raw.write_all(b"\x00\x01\x02 not http\r\n\r\n").expect("garbage");
    }
    server.command("fill 1");
    assert_eq!(erin.text(), event(3, 1));
    let done = server.finish();
    assert!(done.status.success(), "{}{}", done.stdout, done.stderr);
}

/// The fixture documents beside the witness program, as values.
fn fixture(name: &str) -> serde_json::Value {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/api-contract").join(name);
    serde_json::from_str(&std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))).expect("json")
}

#[test]
fn the_description_from_the_hubs_listener_is_the_fixture_for_the_caller() {
    // the witness's own address is in its fixtures; the program is built for
    // port 0 (a port drawn here could be another test's by the time the
    // program binds it), and the description states the port it was given
    let bind = "127.0.0.1:0";
    let src = WITNESS.replace("std::env::var(\"BIND\")", &format!("\"{bind}\""));
    let bin = harness::unique_bin("api_hub_streams_desc");
    build_opts::build_source(&src, &bin, &build_opts::options()).expect("build");
    let server = Server::start(&bin, &[]);
    let port = server.port;
    for (token, name) in [("t-dave", "fills.dave.description.json"), ("t-bob", "fills.bob.description.json")] {
        let (status, body) = get_description(port, Some(token));
        assert_eq!(status, 200, "{body}");
        let got: serde_json::Value = serde_json::from_str(&body).unwrap_or_else(|e| panic!("{e}: {body}"));
        let mut want = fixture(name);
        // (the listener's address is the one the program was bound to)
        want["listener"]["address"] = serde_json::Value::String(format!("127.0.0.1:{port}"));
        assert_eq!(got, want, "the description for {token}");
        // served as the compact document, keys in the schema's order
        assert!(body.starts_with("{\"description\":1,\"exposure\":\"hub@fnv1a64:26970854397ab154/fills\""), "{body}");
        assert!(!body.contains('\n'));
    }
    // a caller the sources name nobody for has no description
    let (status, body) = get_description(port, None);
    assert_eq!(status, 401, "{body}");
    assert!(body.contains("\"kind\":\"unauthenticated\""), "{body}");
    let (status, _) = get_description(port, Some("t-ghost"));
    assert_eq!(status, 401);
    // (the stream digest the description names is the one the compiler derives:
    // `digest.md`'s, which the fixtures carry)
    let done = server.finish();
    assert!(done.status.success(), "{}{}", done.stdout, done.stderr);
}

/// GH #2227: an IPv6 bind is read at its LAST colon, so the hub binds
/// `::1`, not `[` (which it did when it split at the first colon, and
/// never listened). The udp hub reads its bind through the same fn.
#[test]
fn an_ipv6_loopback_bind_is_read_whole_and_listened_on() {
    let server = Server::start_v6_loopback(&build(), &[]);
    assert!(server.port > 0, "the hub listens on [::1] at the port the kernel gave it");
    let done = server.finish();
    assert!(done.status.success(), "{}{}", done.stdout, done.stderr);
}

/// GH #2227: a bind with no host before its port, `:0`, is the loopback to
/// the hub as it is to the model's reading (`bind_host`), never the
/// wildcard an empty host means to a socket: the certified interface is the
/// one bound.
#[test]
fn a_bind_with_no_host_is_the_loopback() {
    let server = Server::start_with_bind(&build(), &[], ":0");
    assert!(server.port > 0, "the hub listens on 127.0.0.1 at the port the kernel gave it");
    let done = server.finish();
    assert!(done.status.success(), "{}{}", done.stdout, done.stderr);
}

/// The same scenarios under AddressSanitizer (with the arena's chunk recycling
/// off, so a use after free reads what the sanitizer can see): a revocation
/// with events behind it, an expiry, a connection that breaks, and a stop.
#[test]
fn the_revocation_and_expiry_program_runs_clean_under_asan() {
    let bin = harness::unique_bin("api_hub_streams_asan");
    harness::build_source_asan(WITNESS, &bin);
    // (a sanitized program is slower: its credential has longer to live)
    let server = Server::start(&bin, &[("EXPIRY_MS", "4000")]);
    let mut dave = admitted(&server, "t-dave");
    let mut erin = admitted(&server, "t-erin");
    let broken = admitted(&server, "t-erin");
    let mut soon = admitted(&server, "t-soon");
    server.await_stat("subs", 4);
    server.command("fill 3");
    for ws in [&mut dave, &mut erin, &mut soon] {
        assert_eq!(ws.text(), event(1, 1));
        assert_eq!(ws.text(), event(2, 2));
        assert_eq!(ws.text(), event(3, 3));
    }
    broken.abandon();
    server.command("revoke dave; fill 4");
    assert_eq!(dave.text(), unauthorized("revoked"));
    for n in 1..=4 {
        assert_eq!(erin.text(), event(3 + n, n));
    }
    // the credential that expires ends its subscription, with the events published before it delivered
    let mut seen = Vec::new();
    loop {
        let t = soon.text();
        if t == unauthorized("expired") {
            break;
        }
        seen.push(t);
    }
    assert_eq!(seen.len(), 4, "{seen:?}");
    dave.silence(200);
    let done = server.finish();
    assert!(done.status.success(), "{}{}", done.stdout, done.stderr);
    assert_eq!(erin.text(), "{\"type\":\"closed\",\"reason\":\"shutting_down\"}");
}

/// Two libraries and a program over both: `a` declares `Quotes` and `Ticks`,
/// `b` a `Ticks` of its own, and so does the program. Its hub takes its
/// bearer source as a literal written in place.
const A: &str = "role reader;\ntype Quote { n: Int; }\ntype Tick { a: Int; }\n\
                 topic Quotes { payload: Quote; }\ntopic Ticks { payload: Tick; }\n";
const B: &str = "type Tick { b: Int; }\ntopic Ticks { payload: Tick; }\n";
const OVER_BOTH: &str = r#"
import "../a" as a;
import "../b" as b;
type Tick { own: Int; }
topic Ticks { payload: Tick; }
locus Tokens {
    params { who: String = ""; }
    fn principal(token: String) -> std::api::Principal {
        return std::api::Principal { mode: "bearer", name: if token == "t-dave" { self.who } else { "" } };
    }
    fn refused() -> String { return "no such token"; }
}
locus Grants { fn holds(p: std::api::Principal, r: String) -> Bool { return r == "reader" && p.name == "dave"; } }
locus Maker {
    bus { publish Ticks; publish a::Quotes; publish a::Ticks; publish b::Ticks; }
    fn make(n: Int) {
        Ticks <- Tick { own: n };
        a::Quotes <- a::Quote { n: n };
        a::Ticks <- a::Tick { a: n };
        b::Ticks <- b::Tick { b: n };
    }
}
main locus Desk {
    params {
        grants: Grants = Grants { };
        hub: ws::Hub = ws::Hub { bind: std::env::var("BIND"), principals: Tokens { who: "dave" }, roles: self.grants, as: "both" };
        maker: Maker = Maker { };
    }
    bindings {
        Ticks: self.hub requires: [], bound: 8, on_full: drop_old;
        a::Quotes: self.hub requires: [a::reader], bound: 8, on_full: drop_old;
    }
    bindings {
        a::Ticks: self.hub requires: [], bound: 8, on_full: drop_old;
        b::Ticks: self.hub requires: [], bound: 8, on_full: drop_old;
    }
    run() {
        let ctl = std::env::var("CTL");
        let mut done = false;
        while !done && !self.draining {
            let cmd = std::str::trim(std::io::fs::read_file(ctl + "/cmd") or "");
            if len(cmd) > 0 {
                std::io::fs::unlink(ctl + "/cmd") or discard;
                if cmd == "stop" { done = true; } else { self.maker.make(7); }
            }
            std::time::sleep(5ms);
        }
        self.hub.stop();
    }
}
fn main() { Desk { }; }
"#;

/// An imported topic is named on the wire as its library declares it, and by
/// its importer's path only where two of the hub's topics share that name
/// (spec/api.md § Streams). It was named by the cross-seed merged name
/// (`__lib_…__Quotes`), which embeds where the library lives, in the frames,
/// the description and the digest (downstream handoff).
#[test]
fn an_imported_topic_is_named_as_declared_on_the_wire() {
    let dir = harness::unique_dir("api_hub_names");
    for (name, text) in [("a/a.hl", A), ("b/b.hl", B), ("app/main.hl", OVER_BOTH)] {
        let path = dir.join(name);
        std::fs::create_dir_all(path.parent().unwrap()).expect("mkdir");
        std::fs::write(path, text).expect("write");
    }
    let bin = harness::unique_bin("api_hub_names");
    build_opts::build_seed_dir(&dir.join("app/main.hl"), &bin, &build_opts::options()).expect("build");
    let server = Server::start(&bin, &[]);

    let mut ws = Ws::connect(server.port, Some("t-dave"));
    for topic in ["Ticks", "Quotes", "a.Ticks", "b.Ticks"] {
        ws.subscribe(topic);
        assert_eq!(ws.text(), format!("{{\"type\":\"subscribed\",\"topic\":\"{topic}\"}}"));
    }
    ws.subscribe("__lib_x2e_x2e__a__a__Quotes");
    assert!(ws.text().contains("unknown_topic"), "the merged name is no topic's");
    server.command("make");
    let mut events: Vec<String> = (0..4).map(|_| ws.text()).collect();
    events.sort();
    let event = |topic: &str, payload: &str| format!("{{\"type\":\"event\",\"topic\":\"{topic}\",\"seq\":1,\"payload\":{payload}}}");
    assert_eq!(
        events,
        [
            event("Quotes", "{\"n\":7}"),
            event("Ticks", "{\"own\":7}"),
            event("a.Ticks", "{\"a\":7}"),
            event("b.Ticks", "{\"b\":7}"),
        ]
    );
    let (status, description) = get_description(server.port, Some("t-dave"));
    assert_eq!(status, 200, "{description}");
    assert!(!description.contains("__lib_"), "{description}");
    assert!(description.contains("\"topic\":\"Quotes\",\"subject\":\"Quotes\""), "{description}");
    server.finish();
}
