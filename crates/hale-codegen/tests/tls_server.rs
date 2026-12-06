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
//! the server's choice in its own order; a client that never finishes the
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
/// with the path it asked for.
const SERVER: &str = r#"
locus Hello {
    params { }
    fn handle(req: std::http::Request) -> std::http::Response {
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
    let server = Server::https(&pki, "", "http/1.1,h2", 10_000);
    let ca = pki.path("ca.pem");
    let chose = request(&server, [&ca, "", "", "h2,http/1.1"], "/alpn");
    assert_eq!(chose["outcome"], "ok", "{chose:?}");
    assert_eq!(chose["alpn"], "http/1.1", "the server's first that the client offered: {chose:?}");
    assert_eq!(chose["status"], "200", "{chose:?}");
    let none = request(&server, [&ca, "", "", "spdy/3"], "/none");
    assert_eq!(none["alpn"], "", "nothing in common, nothing chosen: {none:?}");
    assert_eq!(none["status"], "200", "and still served: {none:?}");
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
