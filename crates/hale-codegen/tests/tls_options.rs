//! `std::io::tls::Options` against a real TLS server: OpenSSL's own
//! `s_server`, on a certificate authority, a server certificate and a
//! client certificate made here with `openssl req` / `openssl x509`.
//!
//! The server binds `127.0.0.1:0` and the test reads its port back from
//! the kernel (`child::tcp_port`); the guard (`child::Reaped`) kills it by
//! its pid however the test ends. One program is built for the file and
//! run once per case: what it dials with comes from its arguments, so no
//! `groups` it uses is a literal the build check would refuse.
//!
//! What is held, on the OpenSSL this host links (3.0 on CI): the defaults
//! handshake (X25519, the ML-KEM hybrid dropped before 3.5) through
//! `connect` and `connect_with`; `ca_file` is the trust store, and without
//! it a self-signed server is refused; `peer_cert_sha256` is the SHA-256 of
//! the certificate's DER as `openssl x509 -outform DER` writes it; an
//! explicit `X25519MLKEM768` is refused before 3.5 naming the group and the
//! OpenSSL (and connects from 3.5); `Options`' TLS 1.3 default minimum refuses
//! a TLS 1.2-only server that `min_version: "1.2"` and plain `connect`
//! (TLS 1.2 as before) reach; ALPN is
//! negotiated; a client certificate is presented to a server that demands
//! one; `upgrade_with` wraps a dialed fd. And, only where the `openssl`
//! binary and the linked library are both 3.5 or later, a server that
//! offers nothing but `X25519MLKEM768` is reached with the defaults;
//! elsewhere that test says why it did not run.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::OnceLock;

#[path = "support/harness.rs"]
mod harness;
#[path = "support/build.rs"]
mod build_opts;
#[path = "support/child.rs"]
mod child;

/// The program: `<mode> <port> [a] [b] [c]`, one line of `key=value`s per
/// outcome (`ok handle=… sha256=… alpn=… reply=…` or `err kind=…
/// detail=…`).
const PROGRAM: &str = r#"
fn report(h: Int) {
    let sha = std::hex::encode(std::io::tls::peer_cert_sha256(h));
    let alpn = std::io::tls::alpn_selected(h);
    let _ = std::io::tls::send_bytes(h, b"GET / HTTP/1.0\r\n\r\n");
    let r = std::io::tls::recv_bytes(h, 64);
    let mut reply = "none";
    if std::str::contains(std::str::from_bytes(r), " 200 ") {
        reply = "200";
    }
    println(f"ok handle={h} sha256={sha} alpn={alpn} reply={reply}");
    std::io::tls::close(h);
}

fn main() {
    let mode = std::env::arg(1);
    let port = std::str::parse_int(std::env::arg(2)) or 0;
    let a = std::env::arg(3);
    let b = std::env::arg(4);
    let c = std::env::arg(5);
    if mode == "plain" {
        let h = std::io::tls::connect("localhost", port) or {
            println(f"err kind={err.kind} detail={err.detail}");
            return;
        };
        report(h);
        return;
    }
    if mode == "http" {
        // std::http over https, its server verified against `a` (the
        // request's `ca_file`; "" is the system's store)
        let u = std::http::parse_url(f"https://localhost:{port}/") or {
            println(f"err kind={err.kind} detail={err.detail}");
            return;
        };
        let r = std::http::request(
            std::http::ClientRequest { method: "GET", url: u, body: b"", ca_file: a },
        ) or {
            println(f"err kind={err.kind} detail={err.detail}");
            return;
        };
        println(f"ok status={r.status}");
        return;
    }
    let mut o = std::io::tls::Options { ca_file: a };
    if mode == "groups" {
        o = std::io::tls::Options { ca_file: a, groups: b };
    }
    if mode == "min" {
        o = std::io::tls::Options { ca_file: a, min_version: b };
    }
    if mode == "alpn" {
        o = std::io::tls::Options { ca_file: a, alpn: b };
    }
    if mode == "client" {
        o = std::io::tls::Options { ca_file: a, client_cert: b, client_key: c };
    }
    if mode == "upgrade_nohost" {
        // a verified upgrade with no host is refused before anything is
        // sent, and the fd stays the caller's: the same connection then
        // upgrades with its host
        let fd = std::io::tcp::connect("localhost", port) or {
            println(f"err kind={err.kind} detail={err.detail}");
            return;
        };
        let h = std::io::tls::upgrade_with(fd, "", true, o) or {
            let kind = err.kind;
            let detail = err.detail;
            let again = std::io::tls::upgrade_with(fd, "localhost", true, o) or {
                println(f"err kind={kind} retry={err.kind} detail={detail}");
                return;
            };
            std::io::tls::close(again);
            println(f"err kind={kind} retry=ok detail={detail}");
            return;
        };
        report(h);
        return;
    }
    if mode == "upgrade" {
        let fd = std::io::tcp::connect("localhost", port) or {
            println(f"err kind={err.kind} detail={err.detail}");
            return;
        };
        let h = std::io::tls::upgrade_with(fd, "localhost", true, o) or {
            println(f"err kind={err.kind} detail={err.detail}");
            return;
        };
        report(h);
        return;
    }
    let h = std::io::tls::connect_within_with("localhost", port, 20s, o) or {
        println(f"err kind={err.kind} detail={err.detail}");
        return;
    };
    report(h);
}
"#;

fn program() -> &'static Path {
    static BIN: OnceLock<PathBuf> = OnceLock::new();
    BIN.get_or_init(|| {
        let bin = harness::unique_bin("tls_options");
        build_opts::build_source(PROGRAM, &bin, &build_opts::options()).expect("build");
        bin
    })
}

/// `OPENSSL_VERSION_NUMBER`'s encoding of a `major.minor.patch`.
fn number(major: u64, minor: u64, patch: u64) -> u64 {
    (major << 28) | (minor << 20) | (patch << 4)
}

/// The `openssl` binary's version, when it is OpenSSL (not LibreSSL) at
/// 1.1.1 or later: what makes the certificates and runs the server.
fn openssl_cli() -> Option<u64> {
    let out = Command::new("openssl").arg("version").output().ok()?;
    let text = String::from_utf8_lossy(&out.stdout).to_string();
    let v = text.strip_prefix("OpenSSL ")?.split_whitespace().next()?;
    let mut it = v.split(|c: char| !c.is_ascii_digit()).filter(|s| !s.is_empty());
    let (major, minor, patch) = (it.next()?.parse().ok()?, it.next()?.parse().ok()?, it.next()?.parse().ok()?);
    let n = number(major, minor, patch);
    (n >= number(1, 1, 1)).then_some(n)
}

/// The OpenSSL the program links.
fn linked() -> hale_codegen::openssl_probe::LinkedOpenSsl {
    hale_codegen::openssl_probe::linked_openssl(&build_opts::options()).expect("the linked OpenSSL answers the probe")
}

/// Run `openssl args…` in `dir`; it must succeed.
fn openssl(dir: &Path, args: &[&str]) {
    let out = Command::new("openssl").args(args).current_dir(dir).output().expect("run openssl");
    assert!(out.status.success(), "openssl {args:?}: {}", String::from_utf8_lossy(&out.stderr));
}

/// A CA, a self-signed server certificate for `localhost`, and a client
/// certificate the CA signed, P-256 keys, valid for a day.
struct Pki {
    dir: PathBuf,
}

impl Pki {
    fn make() -> Pki {
        let dir = harness::unique_dir("tls_options_pki");
        let ec = ["-newkey", "ec", "-pkeyopt", "ec_paramgen_curve:P-256", "-nodes", "-days", "1"];
        let mut ca = vec!["req", "-x509"];
        ca.extend(ec);
        ca.extend(["-keyout", "ca.key", "-out", "ca.pem", "-subj", "/CN=tls-options-test-ca"]);
        openssl(&dir, &ca);
        let mut server = vec!["req", "-x509"];
        server.extend(ec);
        server.extend([
            "-keyout",
            "server.key",
            "-out",
            "server.pem",
            "-subj",
            "/CN=localhost",
            "-addext",
            "subjectAltName=DNS:localhost",
        ]);
        openssl(&dir, &server);
        let mut client = vec!["req"];
        client.extend(ec);
        client.extend(["-keyout", "client.key", "-out", "client.csr", "-subj", "/CN=tls-options-client"]);
        openssl(&dir, &client);
        openssl(
            &dir,
            &[
                "x509", "-req", "-in", "client.csr", "-CA", "ca.pem", "-CAkey", "ca.key", "-CAcreateserial",
                "-out", "client.pem", "-days", "1",
            ],
        );
        Pki { dir }
    }

    fn path(&self, name: &str) -> String {
        self.dir.join(name).display().to_string()
    }

    /// SHA-256 of the server certificate's DER, as `openssl x509
    /// -outform DER` writes it, in hex.
    fn server_der_sha256(&self) -> String {
        openssl(&self.dir, &["x509", "-in", "server.pem", "-outform", "DER", "-out", "server.der"]);
        let der = std::fs::read(self.dir.join("server.der")).expect("read the DER");
        openssl::sha::sha256(&der).iter().map(|b| format!("{b:02x}")).collect()
    }
}

/// An `openssl s_server` on 127.0.0.1, the kernel's port, answering
/// `GET` with its status page; killed by its pid when dropped.
struct Server {
    _child: child::Reaped,
    port: u16,
}

impl Server {
    fn start(pki: &Pki, extra: &[&str]) -> Server {
        let mut c = Command::new("openssl");
        c.args(["s_server", "-accept", "127.0.0.1:0", "-www", "-cert"])
            .arg(pki.path("server.pem"))
            .arg("-key")
            .arg(pki.path("server.key"))
            .args(extra)
            .current_dir(&pki.dir)
            // held open: a closed stdin can end an s_server
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        let mut child = child::Reaped::new(c.spawn().expect("start openssl s_server"));
        let port = child::tcp_port_within(&mut child, std::time::Duration::from_secs(30));
        Server { _child: child, port }
    }
}

/// Run the program in `mode` against `server` with `args`; its line, as
/// `key → value`. `ssl_cert_file` is the trust store of the defaults
/// (OpenSSL's own `SSL_CERT_FILE`, read by the system store's paths).
fn run(mode: &str, server: &Server, args: &[&str], ssl_cert_file: Option<&str>) -> std::collections::BTreeMap<String, String> {
    let mut c = Command::new("timeout");
    c.arg("60").arg(program()).arg(mode).arg(server.port.to_string()).args(args);
    match ssl_cert_file {
        Some(f) => c.env("SSL_CERT_FILE", f),
        // a store with nothing in it: the defaults verify against nothing
        None => c.env("SSL_CERT_FILE", "/nonexistent/tls-options-no-store.pem"),
    };
    let out = c.output().expect("run the program");
    let stdout = String::from_utf8_lossy(&out.stdout).to_string();
    assert!(out.status.success(), "{mode}: {:?}; stdout: {stdout}; stderr: {}", out.status, String::from_utf8_lossy(&out.stderr));
    let line = stdout.lines().find(|l| l.starts_with("ok ") || l.starts_with("err ")).unwrap_or_else(|| panic!("{mode}: no outcome in {stdout}"));
    let mut fields = std::collections::BTreeMap::new();
    let (head, rest) = line.split_once(' ').unwrap_or((line, ""));
    fields.insert("outcome".to_string(), head.to_string());
    // `detail` runs to the end of the line
    let (rest, detail) = match rest.split_once(" detail=") {
        Some((r, d)) => (r.to_string(), Some(d.to_string())),
        None => (rest.to_string(), None),
    };
    for kv in rest.split(' ') {
        if let Some((k, v)) = kv.split_once('=') {
            fields.insert(k.to_string(), v.to_string());
        }
    }
    if let Some(d) = detail {
        fields.insert("detail".to_string(), d);
    }
    fields
}

/// The `openssl` binary this file needs, or the reason it cannot run.
fn need_openssl() -> bool {
    if openssl_cli().is_none() {
        eprintln!("skipped: no `openssl` binary of OpenSSL 1.1.1 or later on PATH to make certificates and run s_server");
        return false;
    }
    true
}

#[test]
fn the_defaults_handshake_through_connect_and_connect_with() {
    if !need_openssl() {
        return;
    }
    let pki = Pki::make();
    let server = Server::start(&pki, &[]);
    let store = pki.path("server.pem");
    let plain = run("plain", &server, &[], Some(&store));
    assert_eq!(plain["outcome"], "ok", "{plain:?}");
    assert_eq!(plain["reply"], "200", "{plain:?}");
    let with = run("ca", &server, &[""], Some(&store));
    assert_eq!(with["outcome"], "ok", "{with:?}");
    // the same certificate whichever way it was reached
    assert_eq!(with["sha256"], plain["sha256"]);
}

#[test]
fn ca_file_is_the_trust_store_and_the_peer_hash_is_the_ders() {
    if !need_openssl() {
        return;
    }
    let pki = Pki::make();
    let server = Server::start(&pki, &[]);
    let with = run("ca", &server, &[&pki.path("server.pem")], None);
    assert_eq!(with["outcome"], "ok", "{with:?}");
    assert_eq!(with["sha256"], pki.server_der_sha256(), "{with:?}");
    assert_eq!(with["sha256"].len(), 64);
    // no ca_file and an empty system store: the self-signed server is refused
    let without = run("ca", &server, &[""], None);
    assert_eq!(without["outcome"], "err", "{without:?}");
    assert_eq!(without["kind"], "connection_refused", "{without:?}");
    assert!(without["detail"].contains("certificate verify failed"), "{without:?}");
}

/// `std::http::ClientRequest { ca_file }`: an https request verifies its
/// server against that file in place of the system's store, and without it
/// a server the store does not trust is refused.
#[test]
fn an_https_request_is_verified_against_its_ca_file() {
    if !need_openssl() {
        return;
    }
    let pki = Pki::make();
    let server = Server::start(&pki, &[]);
    let with = run("http", &server, &[&pki.path("server.pem")], None);
    assert_eq!(with["outcome"], "ok", "{with:?}");
    assert_eq!(with["status"], "200", "{with:?}");
    let without = run("http", &server, &[""], None);
    assert_eq!(without["outcome"], "err", "{without:?}");
    assert_eq!(without["kind"], "connect_failed", "{without:?}");
    // another CA's file is no trust in this server either
    let other = run("http", &server, &[&pki.path("ca.pem")], None);
    assert_eq!(other["outcome"], "err", "{other:?}");
}

#[test]
fn an_explicit_ml_kem_group_needs_openssl_3_5() {
    if !need_openssl() {
        return;
    }
    let pki = Pki::make();
    let server = Server::start(&pki, &[]);
    let ca = pki.path("server.pem");
    let linked = linked();
    let explicit = run("groups", &server, &[&ca, "X25519MLKEM768:X25519"], None);
    if linked.has_mlkem() {
        assert_eq!(explicit["outcome"], "ok", "{explicit:?}");
    } else {
        assert_eq!(explicit["outcome"], "err", "{explicit:?}");
        assert_eq!(explicit["kind"], "unsupported", "{explicit:?}");
        let detail = &explicit["detail"];
        assert!(detail.contains("`X25519MLKEM768`"), "{detail}");
        assert!(detail.contains(&linked.text), "names the linked OpenSSL ({}): {detail}", linked.text);
        assert!(detail.contains("3.5"), "{detail}");
    }
    // written `?`, it is offered only where it exists
    let optional = run("groups", &server, &[&ca, "?X25519MLKEM768:X25519"], None);
    assert_eq!(optional["outcome"], "ok", "{optional:?}");
    // a group no OpenSSL has, and options no OpenSSL reads, are refused
    // before anything is dialed
    let unknown = run("groups", &server, &[&ca, "X25519:NoSuchGroup"], None);
    assert_eq!((unknown["outcome"].as_str(), unknown["kind"].as_str()), ("err", "unsupported"), "{unknown:?}");
    assert!(unknown["detail"].contains("`NoSuchGroup`"), "{unknown:?}");
    let version = run("min", &server, &[&ca, "1.1"], None);
    assert_eq!((version["outcome"].as_str(), version["kind"].as_str()), ("err", "invalid"), "{version:?}");
    let key_alone = run("client", &server, &[&ca, "", &pki.path("client.key")], None);
    assert_eq!((key_alone["outcome"].as_str(), key_alone["kind"].as_str()), ("err", "invalid"), "{key_alone:?}");
    let missing = run("ca", &server, &[&pki.path("no-such.pem")], None);
    assert_eq!((missing["outcome"].as_str(), missing["kind"].as_str()), ("err", "not_found"), "{missing:?}");
}

#[test]
fn tls_1_3_is_the_default_minimum() {
    if !need_openssl() {
        return;
    }
    let pki = Pki::make();
    let server = Server::start(&pki, &["-tls1_2"]);
    let ca = pki.path("server.pem");
    let refused = run("ca", &server, &[&ca], None);
    assert_eq!(refused["outcome"], "err", "{refused:?}");
    assert_eq!(refused["kind"], "connection_refused", "{refused:?}");
    assert!(refused["detail"].contains("protocol version"), "{refused:?}");
    // `connect` (and `std::http` through it) keeps TLS 1.2 as its minimum:
    // only `Options` defaults to 1.3
    let plain = run("plain", &server, &[], Some(&ca));
    assert_eq!(plain["outcome"], "ok", "connect still reaches a TLS 1.2 server: {plain:?}");
    let twelve = run("min", &server, &[&ca, "1.2"], None);
    assert_eq!(twelve["outcome"], "ok", "{twelve:?}");
    assert_eq!(twelve["reply"], "200", "{twelve:?}");
}

#[test]
fn alpn_is_offered_and_the_choice_read_back() {
    if !need_openssl() {
        return;
    }
    let pki = Pki::make();
    let server = Server::start(&pki, &["-alpn", "h2"]);
    let ca = pki.path("server.pem");
    let chose = run("alpn", &server, &[&ca, "h2, http/1.1"], None);
    assert_eq!(chose["outcome"], "ok", "{chose:?}");
    assert_eq!(chose["alpn"], "h2", "{chose:?}");
    let none = run("ca", &server, &[&ca], None);
    assert_eq!(none["outcome"], "ok", "{none:?}");
    assert_eq!(none["alpn"], "", "nothing offered, nothing chosen: {none:?}");
}

#[test]
fn a_client_certificate_is_presented_when_the_server_demands_one() {
    if !need_openssl() {
        return;
    }
    let pki = Pki::make();
    let ca_pem = pki.path("ca.pem");
    let server = Server::start(&pki, &["-Verify", "1", "-verify_return_error", "-CAfile", &ca_pem]);
    let trust = pki.path("server.pem");
    let presented = run("client", &server, &[&trust, &pki.path("client.pem"), &pki.path("client.key")], None);
    assert_eq!(presented["outcome"], "ok", "{presented:?}");
    assert_eq!(presented["reply"], "200", "the server took the certificate: {presented:?}");
    // without one the server ends the connection (under TLS 1.3 after the
    // client's handshake, so the request is what goes unanswered)
    let absent = run("ca", &server, &[&trust], None);
    assert_ne!(absent.get("reply").map(String::as_str), Some("200"), "{absent:?}");
}

#[test]
fn upgrade_with_wraps_a_dialed_fd() {
    if !need_openssl() {
        return;
    }
    let pki = Pki::make();
    let server = Server::start(&pki, &[]);
    let up = run("upgrade", &server, &[&pki.path("server.pem")], None);
    assert_eq!(up["outcome"], "ok", "{up:?}");
    assert_eq!(up["reply"], "200", "{up:?}");
}

/// #2310 review: a verified upgrade with no host name would check the
/// chain and not whose certificate it is, so it is refused before the
/// handshake, and the caller keeps the fd: the same connection upgrades
/// with its host afterwards.
#[test]
fn a_verified_upgrade_needs_a_host_and_leaves_the_fd() {
    if !need_openssl() {
        return;
    }
    let pki = Pki::make();
    let server = Server::start(&pki, &[]);
    let up = run("upgrade_nohost", &server, &[&pki.path("server.pem")], None);
    assert_eq!(up["outcome"], "err", "{up:?}");
    assert_eq!(up["kind"], "invalid", "{up:?}");
    assert!(up["detail"].contains("host name"), "{up:?}");
    assert_eq!(up["retry"], "ok", "the fd is still the caller's: {up:?}");
}

/// A server that offers nothing but the hybrid post-quantum group: the
/// defaults reach it, which only an OpenSSL with ML-KEM can. Run where
/// the `openssl` binary and the linked library are both 3.5 or later.
#[test]
fn the_defaults_reach_a_server_that_offers_only_x25519mlkem768() {
    let cli = openssl_cli();
    let linked = linked();
    let Some(cli) = cli.filter(|n| *n >= number(3, 5, 0)) else {
        eprintln!("skipped: the `openssl` binary is not OpenSSL 3.5 or later, so it cannot serve X25519MLKEM768 alone");
        return;
    };
    if !linked.has_mlkem() {
        eprintln!("skipped: the linked {} has no ML-KEM (OpenSSL 3.5 or later has)", linked.text);
        return;
    }
    let _ = cli;
    let pki = Pki::make();
    let server = Server::start(&pki, &["-groups", "X25519MLKEM768", "-tls1_3"]);
    let ca = pki.path("server.pem");
    let reached = run("ca", &server, &[&ca], None);
    assert_eq!(reached["outcome"], "ok", "{reached:?}");
    assert_eq!(reached["reply"], "200", "{reached:?}");
    // a client that offers no ML-KEM is refused by it
    let classic = run("groups", &server, &[&ca, "X25519:P-256"], None);
    assert_eq!(classic["outcome"], "err", "{classic:?}");
}
