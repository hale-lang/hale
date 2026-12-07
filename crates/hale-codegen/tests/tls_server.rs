//! A TLS server as an option of the TCP connection substrate
//! (`std::io::tls::ServerOptions`): `std::http::Server { tls }` serving
//! HTTPS to another Hale program, and `std::io::tcp::Listener { tls }`
//! handing its callback a Stream that reads and writes through the
//! session.
//!
//! The certificates are made here with `openssl req` / `openssl x509`: a
//! CA, a server certificate it signed for `127.0.0.1` and `localhost`, a
//! client certificate it signed, and a second CA with a client certificate
//! of its own. The servers bind `127.0.0.1:0` and the test reads the port
//! back from the kernel (`child::tcp_port_within`); each is killed by its
//! pid however the test ends (`child::Reaped`).
//!
//! What is held: the HTTPS round trip (through `std::io::tls::connect_with`
//! with the CA as `ca_file`, and through `std::http::get` with the CA as the
//! system store); a client that trusts another CA refuses the server; with
//! `client_ca_file` a client certificate is required and verified (none,
//! or one another CA issued, goes unserved; the CA's is served); ALPN is
//! the server's choice in its own order; a raw takeover writes and closes
//! the session (`Request.conn_tls`); a client that never finishes the
//! handshake is dropped at `handshake_timeout` while the server goes on
//! serving others; options that cannot make a server are the Server's
//! `tls_failed` violation at birth; and a `Listener`'s callback Stream
//! speaks TLS, its session reading the certificate the client presented.

#![cfg(target_os = "linux")]

use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

#[path = "support/harness.rs"]
mod harness;
#[path = "support/build.rs"]
mod build_opts;
#[path = "support/child.rs"]
mod child;

/// The HTTPS server: `<cert> <key> <client_ca> <alpn> <handshake ms>`, on
/// an async_io pool, serving until it is killed. It answers every request
/// with the path it asked for; `/raw` it takes over (`takeover_raw`) and
/// answers through the session itself, saying the `conn_fd` and whether a
/// `conn_tls` was handed it.
const SERVER: &str = r#"
locus Hello {
    params { }
    fn handle(req: std::http::Request) -> std::http::Response {
        if req.path == "/raw" {
            let s = std::io::tcp::Stream { conn_fd: req.conn_fd, tls: req.conn_tls, owns_fd: false };
            let said = "taken over: conn_fd=" + to_string(req.conn_fd) + " tls=" + (if req.conn_tls >= 0 { "yes" } else { "no" });
            s.send("HTTP/1.1 202 Accepted\r\nContent-Length: " + to_string(len(said)) + "\r\nConnection: close\r\n\r\n" + said) or discard;
            std::io::tls::close(req.conn_tls);
            return std::http::Response { status: 200, body: "", takeover_raw: true };
        }
        return std::http::Response { status: 200, body: "hello over tls " + req.path };
    }
}

main locus App {
    params {
        cert: String = std::env::arg(1);
        key: String = std::env::arg(2);
        client_ca: String = std::env::arg(3);
        alpn: String = std::env::arg(4);
        handshake_ms: Int = std::str::parse_int(std::env::arg(5)) or 10000;
        web: std::http::Server = std::http::Server {
            host: "127.0.0.1",
            port: 0,
            handler: Hello { },
            ready_signal: "ready",
            tls: std::io::tls::ServerOptions {
                cert_file: self.cert,
                key_file: self.key,
                client_ca_file: self.client_ca,
                alpn: self.alpn,
                handshake_timeout: self.handshake_ms * 1ms
            }
        };
    }
    placement { web: cooperative(pool = web) where async_io; }
    run() {
        while !self.draining { std::time::sleep(20ms); }
    }
}

fn main() { App { }; }
"#;

/// A `Listener` whose callback echoes one read back over TLS, with the
/// SHA-256 of the certificate the client presented: `<cert> <key>
/// <client_ca>`, one connection, then it ends.
const LISTENER: &str = r#"
fn echo(s: std::io::tcp::Stream) {
    let got = s.recv(1024) or "";
    let peer = std::hex::encode(std::io::tls::peer_cert_sha256(s.tls));
    s.send("echo " + got + " peer=" + peer) or discard;
}

main locus App {
    params {
        l: std::io::tcp::Listener = std::io::tcp::Listener {
            port: 0,
            max_accepts: 1,
            on_connection: echo,
            tls: std::io::tls::ServerOptions {
                cert_file: std::env::arg(1),
                key_file: std::env::arg(2),
                client_ca_file: std::env::arg(3)
            }
        };
    }
}

fn main() { App { }; }
"#;

/// The client: `<mode> <port> …`, one line per outcome (`ok status=…
/// alpn=… body=…` or `err kind=… detail=…`).
///
/// - `tls <port> <ca_file> <client_cert> <client_key> <alpn> <path>`: a
///   request over `std::io::tls::connect_within_with`.
/// - `get <port> <path>`: `std::http::get` of `https://127.0.0.1:<port>`,
///   verified against the system store (`SSL_CERT_FILE`).
/// - `echo <port> <ca_file>`: one line to the Listener, its answer read.
const CLIENT: &str = r#"
fn read_all(h: Int) -> String {
    let mut all = "";
    let mut n = 0;
    while n < 1000 {
        let r = std::io::tls::recv_bytes(h, 4096);
        if len(r) == 0 {
            break;
        }
        all = all + std::str::from_bytes(r);
        n = n + 1;
    }
    return all;
}

fn main() {
    let mode = std::env::arg(1);
    let port = std::str::parse_int(std::env::arg(2)) or 0;
    if mode == "get" {
        let url = "https://127.0.0.1:" + to_string(port) + std::env::arg(3);
        let r = std::http::get(url) or {
            println(f"err kind={err.kind} detail={err.detail}");
            return;
        };
        let body = std::str::from_bytes(r.body);
        println(f"ok status={r.status} alpn= body={body}");
        return;
    }
    let o = std::io::tls::Options {
        ca_file: std::env::arg(3),
        client_cert: std::env::arg(4),
        client_key: std::env::arg(5),
        alpn: std::env::arg(6)
    };
    let h = std::io::tls::connect_within_with("127.0.0.1", port, 20s, o) or {
        println(f"err kind={err.kind} detail={err.detail}");
        return;
    };
    let alpn = std::io::tls::alpn_selected(h);
    if mode == "echo" {
        let _ = std::io::tls::send_bytes(h, b"ping");
        let reply = read_all(h);
        std::io::tls::close(h);
        println(f"ok status=none alpn={alpn} body={reply}");
        return;
    }
    let req = "GET " + std::env::arg(7) + " HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n";
    let _ = std::io::tls::send_bytes(h, std::bytes::from_string(req));
    let all = read_all(h);
    std::io::tls::close(h);
    let mut status = "none";
    if std::str::starts_with(all, "HTTP/1.1 ") && len(all) >= 12 {
        status = all[9..12];
    }
    let at = std::str::index_of(all, "\r\n\r\n");
    let mut body = "";
    if at >= 0 {
        body = all[(at + 4)..len(all)];
    }
    println(f"ok status={status} alpn={alpn} body={body}");
}
"#;

fn built(name: &str, source: &str, cell: &'static OnceLock<PathBuf>) -> &'static Path {
    cell.get_or_init(|| {
        let bin = harness::unique_bin(name);
        build_opts::build_source(source, &bin, &build_opts::options()).expect("build");
        bin
    })
}

fn server_bin() -> &'static Path {
    static BIN: OnceLock<PathBuf> = OnceLock::new();
    built("tls_server_https", SERVER, &BIN)
}

fn listener_bin() -> &'static Path {
    static BIN: OnceLock<PathBuf> = OnceLock::new();
    built("tls_server_listener", LISTENER, &BIN)
}

fn client_bin() -> &'static Path {
    static BIN: OnceLock<PathBuf> = OnceLock::new();
    built("tls_server_client", CLIENT, &BIN)
}

/// Run `openssl args…` in `dir`; it must succeed.
fn openssl(dir: &Path, args: &[&str]) {
    let out = Command::new("openssl").args(args).current_dir(dir).output().expect("run openssl");
    assert!(out.status.success(), "openssl {args:?}: {}", String::from_utf8_lossy(&out.stderr));
}

/// The certificates, P-256 keys, valid for a day.
struct Pki {
    dir: PathBuf,
}

impl Pki {
    fn make() -> Pki {
        let dir = harness::unique_dir("tls_server_pki");
        let ec = ["-newkey", "ec", "-pkeyopt", "ec_paramgen_curve:P-256", "-nodes", "-days", "1"];
        for (key, cert, cn) in [("ca.key", "ca.pem", "/CN=tls-server-test-ca"), ("other.key", "other.pem", "/CN=tls-server-other-ca")] {
            let mut a = vec!["req", "-x509"];
            a.extend(ec);
            a.extend(["-keyout", key, "-out", cert, "-subj", cn]);
            openssl(&dir, &a);
        }
        std::fs::write(dir.join("san.ext"), "subjectAltName=DNS:localhost,IP:127.0.0.1\n").expect("write san.ext");
        // (leaf, its CA, the CA's key, its extensions)
        for (leaf, ca, ca_key, ext) in [
            ("server", "ca.pem", "ca.key", Some("san.ext")),
            ("client", "ca.pem", "ca.key", None),
            ("stranger", "other.pem", "other.key", None),
        ] {
            let (key, csr, pem) = (format!("{leaf}.key"), format!("{leaf}.csr"), format!("{leaf}.pem"));
            let mut a = vec!["req"];
            a.extend(ec);
            a.extend(["-keyout", &key, "-out", &csr, "-subj", "/CN=tls-server-leaf"]);
            openssl(&dir, &a);
            let mut x = vec![
                "x509", "-req", "-in", &csr, "-CA", ca, "-CAkey", ca_key, "-CAcreateserial", "-out", &pem, "-days", "1",
            ];
            if let Some(e) = ext {
                x.extend(["-extfile", e]);
            }
            openssl(&dir, &x);
        }
        Pki { dir }
    }

    fn path(&self, name: &str) -> String {
        self.dir.join(name).display().to_string()
    }
}

impl Drop for Pki {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// A server program running, killed by its pid when dropped.
struct Server {
    child: child::Reaped,
    port: u16,
}

impl Server {
    fn start(bin: &Path, args: &[&str]) -> Server {
        let mut c = Command::new(bin);
        c.args(args).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::piped());
        let mut child = child::Reaped::new(c.spawn().expect("start the server"));
        let port = child::tcp_port_within(&mut child, Duration::from_secs(30));
        Server { child, port }
    }

    fn https(pki: &Pki, client_ca: &str, alpn: &str, handshake_ms: u64) -> Server {
        let ms = handshake_ms.to_string();
        Server::start(server_bin(), &[&pki.path("server.pem"), &pki.path("server.key"), client_ca, alpn, &ms])
    }
}

/// The client's line, as `key → value` (`body` runs to the end of it).
fn run(args: &[&str], ssl_cert_file: &str) -> std::collections::BTreeMap<String, String> {
    let mut c = Command::new(client_bin());
    c.args(args).env("SSL_CERT_FILE", ssl_cert_file);
    let out = harness::output_within(&mut c, Duration::from_secs(60));
    let stdout = String::from_utf8_lossy(&out.stdout).to_string();
    assert!(
        out.status.success(),
        "{args:?}: {:?}; stdout: {stdout}; stderr: {}",
        out.status,
        String::from_utf8_lossy(&out.stderr)
    );
    let line = stdout
        .lines()
        .find(|l| l.starts_with("ok ") || l.starts_with("err "))
        .unwrap_or_else(|| panic!("{args:?}: no outcome in {stdout}"));
    let mut fields = std::collections::BTreeMap::new();
    let (head, rest) = line.split_once(' ').unwrap_or((line, ""));
    fields.insert("outcome".to_string(), head.to_string());
    let tail_key = if head == "ok" { " body=" } else { " detail=" };
    let (rest, tail) = match format!(" {rest}").split_once(tail_key) {
        Some((r, t)) => (r.to_string(), Some(t.to_string())),
        None => (rest.to_string(), None),
    };
    for kv in rest.split(' ') {
        if let Some((k, v)) = kv.split_once('=') {
            fields.insert(k.to_string(), v.to_string());
        }
    }
    if let Some(t) = tail {
        fields.insert(tail_key.trim().trim_end_matches('=').to_string(), t);
    }
    fields
}

/// A request through `connect_with`: `[ca_file, client_cert, client_key,
/// alpn]` and the path.
fn request(server: &Server, opts: [&str; 4], path: &str) -> std::collections::BTreeMap<String, String> {
    let port = server.port.to_string();
    run(&["tls", &port, opts[0], opts[1], opts[2], opts[3], path], "/nonexistent/tls-server-no-store.pem")
}

fn need_openssl() -> bool {
    let ok = Command::new("openssl").arg("version").output().map(|o| o.status.success()).unwrap_or(false);
    if !ok {
        eprintln!("skipped: no `openssl` binary on PATH to make the certificates");
    }
    ok
}

#[test]
fn an_https_round_trip_between_two_hale_programs() {
    if !need_openssl() {
        return;
    }
    let pki = Pki::make();
    let server = Server::https(&pki, "", "", 10_000);
    let ca = pki.path("ca.pem");
    let got = request(&server, [&ca, "", "", ""], "/round-trip");
    assert_eq!(got["outcome"], "ok", "{got:?}");
    assert_eq!(got["status"], "200", "{got:?}");
    assert_eq!(got["body"], "hello over tls /round-trip", "{got:?}");
    // the stdlib's own HTTP client, verifying against the CA as the
    // system's store
    let port = server.port.to_string();
    let via = run(&["get", &port, "/via-client"], &ca);
    assert_eq!(via["outcome"], "ok", "{via:?}");
    assert_eq!(via["status"], "200", "{via:?}");
    assert_eq!(via["body"], "hello over tls /via-client", "{via:?}");
}

#[test]
fn a_takeover_over_tls_writes_and_closes_the_session() {
    if !need_openssl() {
        return;
    }
    let pki = Pki::make();
    let server = Server::https(&pki, "", "", 10_000);
    let ca = pki.path("ca.pem");
    let got = request(&server, [&ca, "", "", ""], "/raw");
    assert_eq!(got["outcome"], "ok", "{got:?}");
    assert_eq!(got["status"], "202", "the handler's own answer, through the session: {got:?}");
    assert_eq!(got["body"], "taken over: conn_fd=-1 tls=yes", "the fd is never the handler's to write: {got:?}");
    // and the server goes on serving
    let after = request(&server, [&ca, "", "", ""], "/after");
    assert_eq!(after["body"], "hello over tls /after", "{after:?}");
}

#[test]
fn a_client_that_trusts_another_ca_refuses_the_server() {
    if !need_openssl() {
        return;
    }
    let pki = Pki::make();
    let server = Server::https(&pki, "", "", 10_000);
    let refused = request(&server, [&pki.path("other.pem"), "", "", ""], "/");
    assert_eq!(refused["outcome"], "err", "{refused:?}");
    assert_eq!(refused["kind"], "connection_refused", "{refused:?}");
    assert!(refused["detail"].contains("certificate verify failed"), "{refused:?}");
    // the server is still serving
    let ok = request(&server, [&pki.path("ca.pem"), "", "", ""], "/after");
    assert_eq!(ok["status"], "200", "{ok:?}");
}

#[test]
fn a_client_certificate_is_required_and_verified() {
    if !need_openssl() {
        return;
    }
    let pki = Pki::make();
    let server = Server::https(&pki, &pki.path("ca.pem"), "", 10_000);
    let ca = pki.path("ca.pem");
    // none: under TLS 1.3 the client's handshake ends before the server
    // reads its (missing) certificate, so the request is what goes
    // unanswered
    let none = request(&server, [&ca, "", "", ""], "/none");
    assert_ne!(none.get("status").map(String::as_str), Some("200"), "{none:?}");
    // one another CA issued
    let stranger = request(&server, [&ca, &pki.path("stranger.pem"), &pki.path("stranger.key"), ""], "/stranger");
    assert_ne!(stranger.get("status").map(String::as_str), Some("200"), "{stranger:?}");
    // the CA's own
    let served = request(&server, [&ca, &pki.path("client.pem"), &pki.path("client.key"), ""], "/mutual");
    assert_eq!(served["outcome"], "ok", "{served:?}");
    assert_eq!(served["status"], "200", "{served:?}");
    assert_eq!(served["body"], "hello over tls /mutual", "{served:?}");
}

#[test]
fn alpn_is_the_servers_choice_in_its_own_order() {
    if !need_openssl() {
        return;
    }
    let pki = Pki::make();
    let server = Server::https(&pki, "", "http/1.1,http/1.0", 10_000);
    let ca = pki.path("ca.pem");
    let chose = request(&server, [&ca, "", "", "http/1.0,http/1.1"], "/alpn");
    assert_eq!(chose["outcome"], "ok", "{chose:?}");
    assert_eq!(chose["alpn"], "http/1.1", "the server's first that the client offered: {chose:?}");
    assert_eq!(chose["status"], "200", "{chose:?}");
    // #2312 review: a client offering only h2 is never handed h2 by a
    // server that reads HTTP/1
    let h2 = request(&server, [&ca, "", "", "h2"], "/h2");
    assert_eq!(h2["outcome"], "ok", "{h2:?}");
    assert_eq!(h2["alpn"], "", "nothing in common, nothing chosen: {h2:?}");
    assert_eq!(h2["status"], "200", "and served as HTTP/1.1: {h2:?}");
}

/// #2312 review: `std::http::Server` speaks HTTP/1.x only, so an `alpn`
/// naming another protocol is refused at birth rather than negotiated and
/// then read as HTTP/1.
#[test]
fn a_servers_alpn_naming_a_protocol_it_does_not_speak_fails_at_birth() {
    if !need_openssl() {
        return;
    }
    let pki = Pki::make();
    let mut c = Command::new(server_bin());
    c.args([&pki.path("server.pem"), &pki.path("server.key"), "", "http/1.1,h2", "1000"]);
    let out = harness::output_within(&mut c, Duration::from_secs(60));
    let stderr = String::from_utf8_lossy(&out.stderr).to_string();
    assert!(!out.status.success(), "{stderr}");
    assert!(stderr.contains("tls_failed"), "{stderr}");
    assert!(stderr.contains("`h2`") && stderr.contains("http/1.1"), "says which and why: {stderr}");
}

/// #2312 review: no (slot, generation) pair is given twice. Sessions with
/// no socket under them are opened and closed one after another, which
/// gives one slot again and again, across the 2048 generations a slot
/// has: every handle is distinct, and a long-closed handle closed again
/// leaves the open session alone (with a generation that wrapped, the
/// 2049th session in the slot was handle 0 again, and the stale close shut
/// it down).
#[test]
fn a_tls_handle_is_never_given_twice() {
    let src = "@ffi(\"c\") fn lotus_tls_handle_reuse_test(n: Int) -> Int;\n\
               fn main() {\n    println(to_string(lotus_tls_handle_reuse_test(2048)));\n    \
               println(to_string(lotus_tls_handle_reuse_test(5000)));\n}\n";
    let bin = harness::unique_bin("tls_server_handle_reuse");
    build_opts::build_source(src, &bin, &build_opts::options()).expect("build");
    let out = harness::output_within(&mut Command::new(&bin), Duration::from_secs(60));
    let _ = std::fs::remove_file(&bin);
    let stdout = String::from_utf8_lossy(&out.stdout).to_string();
    assert!(out.status.success(), "{stdout} {}", String::from_utf8_lossy(&out.stderr));
    // 0: all distinct and the stale close a no-op; -1 a handle given
    // twice; -2 the stale close reached the open session
    assert_eq!(stdout.lines().collect::<Vec<_>>(), ["0", "0"], "{stdout}");
}

#[test]
fn a_stalled_handshake_is_dropped_and_never_holds_the_server() {
    if !need_openssl() {
        return;
    }
    let pki = Pki::make();
    let server = Server::https(&pki, "", "", 400);
    // built before the clock starts
    let _ = client_bin();
    // a client that connects and never says a word
    let mut stalled = std::net::TcpStream::connect(("127.0.0.1", server.port)).expect("connect");
    stalled.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
    let start = Instant::now();
    // meanwhile another client is served
    let ok = request(&server, [&pki.path("ca.pem"), "", "", ""], "/meanwhile");
    assert_eq!(ok["status"], "200", "{ok:?}");
    // and the stalled one is closed once its handshake's time is up
    let mut buf = [0u8; 64];
    let n = stalled.read(&mut buf);
    let waited = start.elapsed();
    assert!(waited < Duration::from_secs(10), "dropped at the handshake timeout, not later: {n:?} after {waited:?}");
    assert!(
        matches!(n, Ok(0)) || matches!(&n, Err(e) if e.kind() == std::io::ErrorKind::ConnectionReset),
        "closed unserved: {n:?}"
    );
}

#[test]
fn options_that_cannot_make_a_server_fail_at_birth() {
    if !need_openssl() {
        return;
    }
    let pki = Pki::make();
    let mut c = Command::new(server_bin());
    c.args([&pki.path("no-such.pem"), "", "", "", "1000"]);
    let out = harness::output_within(&mut c, Duration::from_secs(60));
    let stderr = String::from_utf8_lossy(&out.stderr).to_string();
    assert!(!out.status.success(), "a server that cannot serve TLS does not run: {stderr}");
    assert!(stderr.contains("tls_failed"), "{stderr}");
    assert!(stderr.contains("cert_file") && stderr.contains("no-such.pem"), "says why: {stderr}");
    // a key that is not the certificate's
    let mut c = Command::new(server_bin());
    c.args([&pki.path("server.pem"), &pki.path("client.key"), "", "", "1000"]);
    let out = harness::output_within(&mut c, Duration::from_secs(60));
    let stderr = String::from_utf8_lossy(&out.stderr).to_string();
    assert!(!out.status.success(), "{stderr}");
    assert!(stderr.contains("tls_failed") && stderr.contains("key_file"), "{stderr}");
}

#[test]
fn a_listeners_callback_stream_speaks_tls() {
    if !need_openssl() {
        return;
    }
    let pki = Pki::make();
    let ca = pki.path("ca.pem");
    let mut server = Server::start(listener_bin(), &[&pki.path("server.pem"), &pki.path("server.key"), &ca]);
    let port = server.port.to_string();
    let got = run(
        &["echo", &port, &ca, &pki.path("client.pem"), &pki.path("client.key"), ""],
        "/nonexistent/tls-server-no-store.pem",
    );
    assert_eq!(got["outcome"], "ok", "{got:?}");
    // the server reads the certificate the client presented
    openssl(&pki.dir, &["x509", "-in", "client.pem", "-outform", "DER", "-out", "client.der"]);
    let der = std::fs::read(pki.dir.join("client.der")).expect("read the DER");
    let sha: String = openssl::sha::sha256(&der).iter().map(|b| format!("{b:02x}")).collect();
    assert_eq!(got["body"], format!("echo ping peer={sha}"), "{got:?}");
    // one connection, then the Listener ends
    let deadline = Instant::now() + Duration::from_secs(20);
    while !child::exited(server.child.id()) && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(20));
    }
    let _ = server.child.try_wait();
}

/// A `Listener` that reads each TLS connection to its end through its
/// Stream and says how it ended: `<cert> <key>`, three connections.
const DRAIN: &str = r#"
fn drain(s: std::io::tcp::Stream) {
    let mut total = 0;
    let mut n = 0;
    while n < 100000 {
        let b = s.recv_bytes(4096) or {
            println(f"failed kind={err.kind} after={total} detail={err.detail}");
            return;
        };
        if len(b) == 0 {
            println(f"end after={total}");
            return;
        }
        total = total + len(b);
        n = n + 1;
    }
}

main locus App {
    params {
        l: std::io::tcp::Listener = std::io::tcp::Listener {
            port: 0,
            max_accepts: 3,
            on_connection: drain,
            tls: std::io::tls::ServerOptions { cert_file: std::env::arg(1), key_file: std::env::arg(2) }
        };
    }
}

fn main() { App { }; }
"#;

fn drain_bin() -> &'static Path {
    static BIN: OnceLock<PathBuf> = OnceLock::new();
    built("tls_server_drain", DRAIN, &BIN)
}

/// A TLS client of the test's own (OpenSSL through the `openssl` crate),
/// trusting nothing: what it sends and how it ends is the test's.
fn raw_tls_client(port: u16) -> openssl::ssl::SslStream<std::net::TcpStream> {
    use openssl::ssl::{SslConnector, SslMethod, SslVerifyMode};
    let mut b = SslConnector::builder(SslMethod::tls()).expect("connector");
    b.set_verify(SslVerifyMode::NONE);
    let tcp = std::net::TcpStream::connect(("127.0.0.1", port)).expect("connect");
    b.build().configure().expect("configure").verify_hostname(false).connect("localhost", tcp).expect("handshake")
}

/// #2312 review: a TLS Stream's read tells a clean end from a cut one. A
/// close_notify is the empty read it always was; a corrupt record, or a
/// connection cut with no close_notify, is an IoError, so a callback that
/// reads `or raise` never takes a truncated transfer for a whole one.
#[test]
fn a_tls_streams_read_fails_on_a_cut_and_ends_on_a_close_notify() {
    use std::io::{BufRead, BufReader, Write};
    if !need_openssl() {
        return;
    }
    let pki = Pki::make();
    let mut c = Command::new(drain_bin());
    c.args([&pki.path("server.pem"), &pki.path("server.key")])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    let mut child = child::Reaped::new(c.spawn().expect("start the listener"));
    let stdout = child.stdout.take().expect("stdout");
    let (tx, lines) = std::sync::mpsc::channel::<String>();
    std::thread::spawn(move || {
        for l in BufReader::new(stdout).lines().map_while(Result::ok) {
            if l.starts_with("end ") || l.starts_with("failed ") {
                let _ = tx.send(l);
            }
        }
    });
    let port = child::tcp_port_within(&mut child, Duration::from_secs(30));
    let next = || lines.recv_timeout(Duration::from_secs(20)).expect("the listener says how the read ended");
    let payload = vec![b'x'; 10_000];

    // a close_notify: the end
    let mut clean = raw_tls_client(port);
    clean.write_all(&payload).unwrap();
    clean.shutdown().expect("close_notify");
    assert_eq!(next(), "end after=10000");
    drop(clean);

    // a record that is no record of this session's: a read error
    let mut corrupt = raw_tls_client(port);
    corrupt.write_all(&payload).unwrap();
    let mut junk = vec![0x17u8, 0x03, 0x03, 0x00, 0x40];
    junk.extend([0x5au8; 0x40]);
    corrupt.get_mut().write_all(&junk).unwrap();
    let got = next();
    assert!(got.starts_with("failed kind="), "{got}");
    assert!(got.contains("after=10000"), "what came before is read: {got}");
    drop(corrupt);

    // the socket's write side shut with no close_notify: a cut, not an end
    let mut cut = raw_tls_client(port);
    cut.write_all(&payload).unwrap();
    cut.get_ref().shutdown(std::net::Shutdown::Write).unwrap();
    let got = next();
    assert!(got.starts_with("failed kind="), "{got}");
    drop(cut);
}

/// Five TLS clients on one `async_io` worker, each a coroutine of its own
/// (`<ca_file> <hold> <corrupt> <close> <silent> <untrusted>` ports):
/// three read through a `Stream` over their session, two dial a peer that
/// never finishes or fails the handshake. One line per job.
const OVERLAP: &str = r#"
type Go { kind: Int; port: Int; ca: String; }

locus Job {
    params { kind: Int = 0; port: Int = 0; ca: String = ""; }
    run() {
        let o = std::io::tls::Options { ca_file: self.ca };
        if self.kind == 3 {
            let h = std::io::tls::connect_within_with("127.0.0.1", self.port, 800ms, o) or {
                println(f"deadline kind={err.kind} detail={err.detail}");
                return;
            };
            std::io::tls::close(h);
            println("deadline connected");
            return;
        }
        if self.kind == 4 {
            let h = std::io::tls::connect_within_with("127.0.0.1", self.port, 5s, o) or {
                println(f"untrusted kind={err.kind} detail={err.detail}");
                return;
            };
            std::io::tls::close(h);
            println("untrusted connected");
            return;
        }
        let h = std::io::tls::connect_within_with("127.0.0.1", self.port, 5s, o) or {
            println(f"read{self.kind} dial kind={err.kind} detail={err.detail}");
            return;
        };
        std::io::tls::set_recv_timeout(h, 800ms) or discard;
        let s = std::io::tcp::Stream { conn_fd: -1, tls: h };
        let b = s.recv_bytes(100) or {
            println(f"read{self.kind} failed kind={err.kind} detail={err.detail}");
            return;
        };
        println(f"read{self.kind} ok len={len(b)}");
    }
}

locus Host {
    params { }
    bus { subscribe "go" as on_go of type Go; }
    accept(c: Job) { }
    fn on_go(g: Go) {
        Job { kind: g.kind, port: g.port, ca: g.ca };
    }
}

main locus App {
    params {
        host: Host = Host { };
    }
    placement {
        host: cooperative(pool = io) where async_io;
    }
    bus { publish "go" of type Go; }
    run() {
        let ca = std::env::arg(1);
        let mut k = 0;
        while k < 5 {
            let port = std::str::parse_int(std::env::arg(k + 2)) or 0;
            "go" <- Go { kind: k, port: port, ca: ca };
            k = k + 1;
        }
        std::time::sleep(3s);
    }
}

fn main() {
    App { };
    return 0;
}
"#;

fn overlap_bin() -> &'static Path {
    static BIN: OnceLock<PathBuf> = OnceLock::new();
    built("tls_server_overlap", OVERLAP, &BIN)
}

/// A one-connection peer on the loopback, run on a thread of the test's
/// own: `act` takes the accepted TCP stream. The kernel picks the port.
fn one_peer(act: impl FnOnce(std::net::TcpStream) + Send + 'static) -> u16 {
    let l = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
    let port = l.local_addr().unwrap().port();
    std::thread::spawn(move || {
        if let Ok((tcp, _)) = l.accept() {
            act(tcp);
        }
    });
    port
}

fn acceptor(pki: &Pki, cert: &str, key: &str) -> std::sync::Arc<openssl::ssl::SslAcceptor> {
    use openssl::ssl::{SslAcceptor, SslFiletype, SslMethod};
    let mut a = SslAcceptor::mozilla_intermediate_v5(SslMethod::tls()).unwrap();
    a.set_private_key_file(pki.path(key), SslFiletype::PEM).unwrap();
    a.set_certificate_chain_file(pki.path(cert)).unwrap();
    std::sync::Arc::new(a.build())
}

/// #2312 review: a failure's status and detail belong to the read or the
/// handshake that failed, never to a thread-local a parked sibling reads
/// back. On one async_io worker, while one read parks on its recv timeout
/// and another on a peer that will send close_notify, a third connection
/// gets a corrupt record: the first still ends at its timeout and the
/// second at the clean end, neither with the third's IoError. While one
/// handshake parks on a silent peer, another fails certificate
/// verification: the first fails at its deadline with kind `timeout` and
/// no detail of the other's.
#[test]
fn a_parked_read_or_handshake_never_reports_a_siblings_failure() {
    use std::io::Write;
    if !need_openssl() {
        return;
    }
    let pki = Pki::make();
    let ours = acceptor(&pki, "server.pem", "server.key");
    let stranger = acceptor(&pki, "other.pem", "other.key");
    let pause = Duration::from_millis(300);
    let a = ours.clone();
    let hold = one_peer(move |tcp| {
        if let Ok(_s) = a.accept(tcp) {
            std::thread::sleep(Duration::from_secs(3));
        }
    });
    let a = ours.clone();
    let corrupt = one_peer(move |tcp| {
        if let Ok(mut s) = a.accept(tcp) {
            std::thread::sleep(pause);
            let mut junk = vec![0x17u8, 0x03, 0x03, 0x00, 0x40];
            junk.extend([0x5au8; 0x40]);
            let _ = s.get_mut().write_all(&junk);
            std::thread::sleep(Duration::from_secs(3));
        }
    });
    let a = ours.clone();
    let close = one_peer(move |tcp| {
        if let Ok(mut s) = a.accept(tcp) {
            std::thread::sleep(Duration::from_millis(500));
            let _ = s.shutdown();
            std::thread::sleep(Duration::from_secs(3));
        }
    });
    let silent = one_peer(|tcp| {
        std::thread::sleep(Duration::from_secs(3));
        drop(tcp);
    });
    let untrusted = one_peer(move |tcp| {
        std::thread::sleep(pause);
        let _ = stranger.accept(tcp);
    });
    let ca = pki.path("ca.pem");
    let ports: Vec<String> = [hold, corrupt, close, silent, untrusted].iter().map(|p| p.to_string()).collect();
    let mut c = Command::new(overlap_bin());
    c.arg(&ca).args(&ports);
    let out = harness::output_within(&mut c, Duration::from_secs(60));
    let stdout = String::from_utf8_lossy(&out.stdout).to_string();
    assert!(out.status.success(), "{stdout} {}", String::from_utf8_lossy(&out.stderr));
    let line = |tag: &str| {
        stdout.lines().find(|l| l.starts_with(tag)).unwrap_or_else(|| panic!("no `{tag}` line: {stdout}")).to_string()
    };
    // the corrupt record is the third connection's failure, and its alone
    assert!(line("read1 ").starts_with("read1 failed kind="), "{stdout}");
    assert_eq!(line("read0 "), "read0 ok len=0", "the held read ends at its own timeout: {stdout}");
    assert_eq!(line("read2 "), "read2 ok len=0", "the closed read ends cleanly: {stdout}");
    assert!(line("untrusted ").contains("certificate verify failed"), "{stdout}");
    let deadline = line("deadline ");
    assert!(deadline.starts_with("deadline kind=timeout"), "{stdout}");
    assert!(!deadline.contains("certificate"), "no detail of the sibling's: {deadline}");
}
