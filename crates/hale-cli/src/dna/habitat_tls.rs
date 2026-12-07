//! The habitat's own certificate authority (spec/habitat.md, "The
//! habitat's TLS"): one CA per habitat, made the first time anything asks
//! for it, and a leaf per server the habitat runs, each issued by that CA
//! for the names its clients dial.
//!
//! The CA lives in the habitat's directory, `<habitat>/tls/ca.pem` (its
//! certificate, the one file a person or a client trusts) and
//! `<habitat>/tls/ca.key` (its private key, mode 0600, never leaving the
//! directory), beside the habitat's other secrets' files. Its key is
//! ECDSA P-256 with SHA-256 signatures: what every client the habitat has
//! verifies, from an OpenSSL 3.0 on a host through Go's crypto/x509 to a
//! browser. Ed25519 certificates are refused by browsers, and ML-DSA ones by
//! Go and by Postgres's OpenSSL before 3.5; the post-quantum part of the
//! habitat's TLS is its key exchange (`X25519MLKEM768`), which every
//! server offers first, not its signatures.
//!
//! A leaf is written into the directory its server mounts: `cert.pem`,
//! `key.pem` (0600) and a copy of `ca.pem`, and `issued`, the line-per-field
//! state its issuer and the habitat's DNA code read to know when a leaf is
//! due (`renew_after=<unix seconds>`, `sans=<comma-separated, sorted>`,
//! `asked=<the names as they were asked for>`, `serial=<hex>`), and the
//! SHA-256 of the CA certificate that issued it and of the leaf's own
//! certificate and key (`ca=`, `cert=`, `key=`): a reader reuses the leaf
//! only while the habitat's CA file and the leaf's files still hash to
//! those, so a CA replaced or a key swapped sends it back to the issuer. A leaf is valid for a year and issued again when it
//! comes within thirty days of its end, when the names it is asked for
//! change, or when the CA that signed it is no longer the habitat's.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use openssl::asn1::{Asn1Integer, Asn1Time};
use openssl::bn::{BigNum, MsbOption};
use openssl::ec::{EcGroup, EcKey};
use openssl::hash::MessageDigest;
use openssl::nid::Nid;
use openssl::pkey::{PKey, Private};
use openssl::x509::extension::{AuthorityKeyIdentifier, BasicConstraints, ExtendedKeyUsage, KeyUsage, SubjectAlternativeName, SubjectKeyIdentifier};
use openssl::x509::{X509Builder, X509NameBuilder, X509};

/// How long the CA is valid: long-lived, ten years.
const CA_DAYS: i64 = 3650;
/// How long a leaf is valid.
const LEAF_DAYS: i64 = 365;
/// How close to its end a leaf is issued again.
const RENEW_DAYS: i64 = 30;
const DAY: i64 = 86_400;

/// The directory of the habitat's TLS: its CA, and the CA's hashed
/// directory (`ca.d`) a container's OpenSSL or Go reads through
/// `SSL_CERT_DIR`.
pub(crate) fn tls_dir(habitat: &Path) -> PathBuf {
    habitat.join("tls")
}

/// The habitat's CA certificate, the file a client trusts.
pub(crate) fn ca_path(habitat: &Path) -> PathBuf {
    tls_dir(habitat).join("ca.pem")
}

fn ca_key_path(habitat: &Path) -> PathBuf {
    tls_dir(habitat).join("ca.key")
}

fn es(e: openssl::error::ErrorStack) -> String {
    let s = e.to_string();
    if s.is_empty() { "an OpenSSL error".to_string() } else { s }
}

fn now_unix() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

/// `bytes` written to `path` through a temporary file beside it, created
/// with `mode`, and renamed over it: a reader never sees half a file, and a
/// key is never readable by anyone else, not even for a moment.
fn write_atomic(path: &Path, bytes: &[u8], mode: u32) -> Result<(), String> {
    use std::os::unix::fs::OpenOptionsExt;
    let tmp = path.with_extension(format!("tmp{}", std::process::id()));
    let _ = std::fs::remove_file(&tmp);
    let mut f = std::fs::OpenOptions::new().write(true).create_new(true).mode(mode).open(&tmp).map_err(|e| format!("write {}: {e}", tmp.display()))?;
    f.write_all(bytes).map_err(|e| format!("write {}: {e}", tmp.display()))?;
    f.sync_all().map_err(|e| format!("write {}: {e}", tmp.display()))?;
    drop(f);
    std::fs::rename(&tmp, path).map_err(|e| format!("write {}: {e}", path.display()))
}

fn make_dir(dir: &Path, mode: u32) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt;
    std::fs::create_dir_all(dir).map_err(|e| format!("create {}: {e}", dir.display()))?;
    std::fs::set_permissions(dir, std::fs::Permissions::from_mode(mode)).map_err(|e| format!("chmod {}: {e}", dir.display()))
}

fn p256_key() -> Result<PKey<Private>, String> {
    let group = EcGroup::from_curve_name(Nid::X9_62_PRIME256V1).map_err(es)?;
    PKey::from_ec_key(EcKey::generate(&group).map_err(es)?).map_err(es)
}

fn unix_time(t: i64) -> Result<Asn1Time, String> {
    Asn1Time::from_unix(t as libc::time_t).map_err(es)
}

fn random_serial() -> Result<Asn1Integer, String> {
    let mut bn = BigNum::new().map_err(es)?;
    // 127 random bits with the top one set: positive, 16 bytes, never 0
    bn.rand(127, MsbOption::ONE, false).map_err(es)?;
    bn.to_asn1_integer().map_err(es)
}

/// The habitat's CA: read from `<habitat>/tls`, or made there the first
/// time (`made` says which). `name` is the habitat's, in its subject.
pub(crate) fn ensure_ca(habitat: &Path, name: &str, now: i64) -> Result<(X509, PKey<Private>, bool), String> {
    let (cert_path, key_path) = (ca_path(habitat), ca_key_path(habitat));
    if cert_path.is_file() && key_path.is_file() {
        let cert = X509::from_pem(&std::fs::read(&cert_path).map_err(|e| format!("read {}: {e}", cert_path.display()))?).map_err(|e| format!("{}: {}", cert_path.display(), es(e)))?;
        let key = PKey::private_key_from_pem(&std::fs::read(&key_path).map_err(|e| format!("read {}: {e}", key_path.display()))?).map_err(|e| format!("{}: {}", key_path.display(), es(e)))?;
        if !cert.public_key().map_err(es)?.public_eq(&key) {
            return Err(format!("{} is not the key of {}: the habitat's CA is damaged (move both away and the next `hale habitat up` makes a new one)", key_path.display(), cert_path.display()));
        }
        // the trust copies follow the pair that is there: a CA restored
        // from a backup (only `ca.pem` and `ca.key` copied back), or a
        // first run stopped between the pair and its copies, leaves
        // `ca.d` missing or naming another CA, and containers would not
        // trust the servers this CA's leaves serve
        write_hashed(habitat, &cert)?;
        return Ok((cert, key, false));
    }
    if cert_path.exists() || key_path.exists() {
        return Err(format!("the habitat's CA is half there ({} without {}): move what is left away and the next `hale habitat up` makes a new one", if cert_path.exists() { cert_path.display() } else { key_path.display() }, if cert_path.exists() { key_path.display() } else { cert_path.display() }));
    }
    make_dir(&tls_dir(habitat), 0o700)?;
    let key = p256_key()?;
    let mut subject = X509NameBuilder::new().map_err(es)?;
    subject.append_entry_by_nid(Nid::ORGANIZATIONNAME, "Hale habitat").map_err(es)?;
    subject.append_entry_by_nid(Nid::COMMONNAME, &format!("Hale habitat {name} CA")).map_err(es)?;
    let subject = subject.build();
    let mut b = X509Builder::new().map_err(es)?;
    b.set_version(2).map_err(es)?;
    let serial = random_serial()?;
    b.set_serial_number(&serial).map_err(es)?;
    b.set_subject_name(&subject).map_err(es)?;
    b.set_issuer_name(&subject).map_err(es)?;
    b.set_pubkey(&key).map_err(es)?;
    let (from, to) = (unix_time(now - 3600)?, unix_time(now + CA_DAYS * DAY)?);
    b.set_not_before(&from).map_err(es)?;
    b.set_not_after(&to).map_err(es)?;
    b.append_extension(BasicConstraints::new().critical().ca().pathlen(0).build().map_err(es)?).map_err(es)?;
    b.append_extension(KeyUsage::new().critical().key_cert_sign().crl_sign().build().map_err(es)?).map_err(es)?;
    let ski = SubjectKeyIdentifier::new().build(&b.x509v3_context(None, None)).map_err(es)?;
    b.append_extension(ski).map_err(es)?;
    b.sign(&key, MessageDigest::sha256()).map_err(es)?;
    let cert = b.build();
    // the key first: a certificate without its key is the "half there" a
    // stopped run would otherwise leave
    write_atomic(&key_path, &key.private_key_to_pem_pkcs8().map_err(es)?, 0o600)?;
    write_atomic(&cert_path, &cert.to_pem().map_err(es)?, 0o644)?;
    write_hashed(habitat, &cert)?;
    Ok((cert, key, true))
}

/// The CA under its subject hash in `<habitat>/tls/ca.d` (`<hash>.0`, and
/// `ca.pem` beside it): the directory a container's OpenSSL (and Go) reads
/// as `SSL_CERT_DIR`, which adds the habitat's CA to the system's without
/// replacing the system's bundle.
///
/// Idempotent, and written only where it differs. A hash entry of any
/// other CA (one this habitat had before) is removed, so a container
/// trusts the habitat's current CA alone.
fn write_hashed(habitat: &Path, cert: &X509) -> Result<(), String> {
    let dir = tls_dir(habitat).join("ca.d");
    make_dir(&dir, 0o755)?;
    let pem = cert.to_pem().map_err(es)?;
    let hashed = format!("{:08x}.0", cert.subject_name_hash());
    for name in [hashed.as_str(), "ca.pem"] {
        let p = dir.join(name);
        if std::fs::read(&p).ok().as_deref() != Some(pem.as_slice()) {
            write_atomic(&p, &pem, 0o644)?;
        }
    }
    for e in std::fs::read_dir(&dir).map_err(|e| format!("read {}: {e}", dir.display()))?.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        if name != hashed && name.len() == 10 && name.ends_with(".0") && name[..8].bytes().all(|b| b.is_ascii_hexdigit()) {
            std::fs::remove_file(e.path()).map_err(|err| format!("remove {}: {err}", e.path().display()))?;
        }
    }
    Ok(())
}

/// What `issue` did: the leaf's serial (hex), when it falls due
/// (`renew_after`, unix seconds), and whether it was issued now.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Issued {
    pub serial: String,
    pub renew_after: i64,
    pub issued: bool,
}

/// The names asked for, in one order, each once, none empty.
fn normal_sans(sans: &[String]) -> Vec<String> {
    let mut v: Vec<String> = sans.iter().map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect();
    v.sort();
    v.dedup();
    v
}

/// The `issued` state file's `key=` value.
fn state_value<'a>(text: &'a str, key: &str) -> Option<&'a str> {
    text.lines().find_map(|l| l.strip_prefix(key).and_then(|r| r.strip_prefix('=')))
}

/// The leaf at `out` kept as it is, when it is whole, signed by `ca`, for
/// exactly `sans`, and not yet due at `now`.
fn kept_leaf(out: &Path, ca: &X509, sans: &[String], now: i64) -> Option<Issued> {
    let state = std::fs::read_to_string(out.join("issued")).ok()?;
    let renew_after: i64 = state_value(&state, "renew_after")?.parse().ok()?;
    if now >= renew_after || state_value(&state, "sans")? != sans.join(",") {
        return None;
    }
    let cert = X509::from_pem(&std::fs::read(out.join("cert.pem")).ok()?).ok()?;
    let key = PKey::private_key_from_pem(&std::fs::read(out.join("key.pem")).ok()?).ok()?;
    let ca_pub = ca.public_key().ok()?;
    if !cert.public_key().ok()?.public_eq(&key) || !cert.verify(&ca_pub).ok()? {
        return None;
    }
    // the CA the leaf's directory carries is the habitat's
    if std::fs::read(out.join("ca.pem")).ok()? != ca.to_pem().ok()? {
        return None;
    }
    Some(Issued { serial: state_value(&state, "serial")?.to_string(), renew_after, issued: false })
}

/// Lowercase hex of the SHA-256 of `bytes`: how `issued` names the files a
/// leaf was issued with, so a reader can tell, without parsing a
/// certificate, that they are still those (the habitat's DNA code reuses a
/// leaf on that alone: `dna::allocation_leaf`).
fn sha256_hex(bytes: &[u8]) -> String {
    openssl::sha::sha256(bytes).iter().map(|b| format!("{b:02x}")).collect()
}

/// The `issued` state of the leaf in `out`: when it falls due, the names it
/// carries (sorted) and was asked for (as given), its serial, and the
/// SHA-256 of the CA's certificate that issued it, of the leaf's
/// certificate and of its key, as the files hold them. A reader that finds
/// the CA's file, the certificate and the key hashing to these has the
/// files the issuer checked: the leaf chains to that CA and the key is the
/// certificate's.
fn state_text(out: &Path, renew_after: i64, sans: &[String], asked: &str, serial: &str, ca: &X509) -> Result<String, String> {
    let cert = std::fs::read(out.join("cert.pem")).map_err(|e| format!("read {}: {e}", out.join("cert.pem").display()))?;
    let key = std::fs::read(out.join("key.pem")).map_err(|e| format!("read {}: {e}", out.join("key.pem").display()))?;
    Ok(format!(
        "renew_after={renew_after}\nsans={}\nasked={asked}\nserial={serial}\nca={}\ncert={}\nkey={}\n",
        sans.join(","),
        sha256_hex(&ca.to_pem().map_err(es)?),
        sha256_hex(&cert),
        sha256_hex(&key)
    ))
}

/// A leaf for the server `cn`, valid for the names `sans` (a name that
/// parses as an IP address is an IP SAN, every other a DNS one), signed by
/// the habitat's CA (made when there is none) and written into `out`; kept
/// when the one there is still good (`kept_leaf`).
pub(crate) fn issue(habitat: &Path, habitat_name: &str, out: &Path, cn: &str, sans: &[String], now: i64) -> Result<Issued, String> {
    let asked = sans.iter().map(|s| s.trim()).filter(|s| !s.is_empty()).collect::<Vec<_>>().join(",");
    let sans = normal_sans(sans);
    if sans.is_empty() {
        return Err("a leaf needs at least one name".to_string());
    }
    if let Some(bad) = sans.iter().find(|s| s.contains([',', '\n', '\r', ' '])) {
        return Err(format!("`{bad}` is not a name a certificate carries"));
    }
    let (ca, ca_key, _) = ensure_ca(habitat, habitat_name, now)?;
    if let Some(kept) = kept_leaf(out, &ca, &sans, now) {
        // its state brought up to date (the names asked in another order,
        // or a state written before it named the files' hashes), so the
        // next reader reuses it without asking again
        let state = state_text(out, kept.renew_after, &sans, &asked, &kept.serial, &ca)?;
        if std::fs::read_to_string(out.join("issued")).ok().as_deref() != Some(state.as_str()) {
            write_atomic(&out.join("issued"), state.as_bytes(), 0o644)?;
        }
        return Ok(kept);
    }
    make_dir(out, 0o700)?;
    let key = p256_key()?;
    let mut subject = X509NameBuilder::new().map_err(es)?;
    subject.append_entry_by_nid(Nid::ORGANIZATIONNAME, "Hale habitat").map_err(es)?;
    subject.append_entry_by_nid(Nid::COMMONNAME, cn).map_err(es)?;
    let subject = subject.build();
    let serial = random_serial()?;
    let serial_hex = serial.to_bn().map_err(es)?.to_hex_str().map_err(es)?.to_lowercase();
    let mut b = X509Builder::new().map_err(es)?;
    b.set_version(2).map_err(es)?;
    b.set_serial_number(&serial).map_err(es)?;
    b.set_subject_name(&subject).map_err(es)?;
    b.set_issuer_name(ca.subject_name()).map_err(es)?;
    b.set_pubkey(&key).map_err(es)?;
    let not_after = now + LEAF_DAYS * DAY;
    let (from, to) = (unix_time(now - 3600)?, unix_time(not_after)?);
    b.set_not_before(&from).map_err(es)?;
    b.set_not_after(&to).map_err(es)?;
    b.append_extension(BasicConstraints::new().critical().build().map_err(es)?).map_err(es)?;
    b.append_extension(KeyUsage::new().critical().digital_signature().build().map_err(es)?).map_err(es)?;
    b.append_extension(ExtendedKeyUsage::new().server_auth().build().map_err(es)?).map_err(es)?;
    let mut san = SubjectAlternativeName::new();
    for s in &sans {
        if s.parse::<std::net::IpAddr>().is_ok() {
            san.ip(s);
        } else {
            san.dns(s);
        }
    }
    let san = san.build(&b.x509v3_context(Some(&ca), None)).map_err(es)?;
    b.append_extension(san).map_err(es)?;
    let ski = SubjectKeyIdentifier::new().build(&b.x509v3_context(Some(&ca), None)).map_err(es)?;
    b.append_extension(ski).map_err(es)?;
    let aki = AuthorityKeyIdentifier::new().keyid(false).build(&b.x509v3_context(Some(&ca), None)).map_err(es)?;
    b.append_extension(aki).map_err(es)?;
    b.sign(&ca_key, MessageDigest::sha256()).map_err(es)?;
    let cert = b.build();
    write_atomic(&out.join("key.pem"), &key.private_key_to_pem_pkcs8().map_err(es)?, 0o600)?;
    write_atomic(&out.join("cert.pem"), &cert.to_pem().map_err(es)?, 0o644)?;
    write_atomic(&out.join("ca.pem"), &ca.to_pem().map_err(es)?, 0o644)?;
    let renew_after = not_after - RENEW_DAYS * DAY;
    let state = state_text(out, renew_after, &sans, &asked, &serial_hex, &ca)?;
    write_atomic(&out.join("issued"), state.as_bytes(), 0o644)?;
    Ok(Issued { serial: serial_hex, renew_after, issued: true })
}

/// The SHA-256 of the habitat's CA certificate file, lowercase hex, when
/// it has one: what its long-lived services are told of the CA they trust.
pub(crate) fn ca_sha256(habitat: &Path) -> Option<String> {
    std::fs::read(ca_path(habitat)).ok().map(|b| sha256_hex(&b))
}

/// The loopback port the habitat's forge is published on, when it has one
/// (`<habitat>/forge/port`, chosen once by `dna::forgejo_port`).
pub(crate) fn forge_port(habitat: &Path) -> Option<u16> {
    std::fs::read_to_string(habitat.join("forge/port")).ok()?.trim().parse().ok().filter(|p| *p > 0)
}

/// The forge's port chosen now when the habitat has none yet (as
/// `dna::forgejo_port` would, and which reads it from here once it is
/// written): a free loopback port of 16000..16999, from a hash of the
/// habitat's compose project. `up` asks for it before anything it starts
/// runs git, so every process is handed git's configuration of the forge
/// (`forge_git_env`) from the habitat's first `up` on.
pub(crate) fn ensure_forge_port(habitat: &Path, project: &str) -> Result<u16, String> {
    if let Some(p) = forge_port(habitat) {
        return Ok(p);
    }
    let h = openssl::sha::sha256(format!("{project}/forge").as_bytes());
    let start = (u32::from(h[0]) * 256 + u32::from(h[1])) % 1000;
    let port = (0..1000u32)
        .map(|i| 16000 + ((start + i) % 1000) as u16)
        .find(|p| std::net::TcpListener::bind(("127.0.0.1", *p)).is_ok())
        .unwrap_or(16000 + start as u16);
    make_dir(&habitat.join("forge"), 0o700)?;
    write_atomic(&habitat.join("forge/port"), format!("{port}\n").as_bytes(), 0o644)?;
    Ok(port)
}

/// The hosts the habitat's forge is reached at on its machine: the
/// loopback's, and the host gateway's (a habitat service on macOS).
const FORGE_HOSTS: [&str; 3] = ["127.0.0.1", "localhost", "host.docker.internal"];

/// `address` as the habitat's forge is reached now (`dna::forgejo_address_now`):
/// one recorded before the forge spoke HTTPS (`http://` on the forge's port,
/// as a row keeps it) is its `https://` address; any other is as given.
pub(crate) fn forge_address_now(habitat: &Path, address: &str) -> String {
    let (Some(port), Some(rest)) = (forge_port(habitat), address.strip_prefix("http://")) else { return address.to_string() };
    let ours = FORGE_HOSTS.iter().any(|h| rest == format!("{h}:{port}") || rest.starts_with(&format!("{h}:{port}/")));
    if ours { format!("https://{rest}") } else { address.to_string() }
}

/// The habitat's CA, when `url` is its forge's over HTTPS: what a client of
/// that URL (curl, for a publish) verifies it against.
pub(crate) fn forge_ca_for(habitat: &Path, url: &str) -> Option<PathBuf> {
    let port = forge_port(habitat)?;
    let rest = url.strip_prefix("https://")?;
    let ours = FORGE_HOSTS.iter().any(|h| rest == format!("{h}:{port}") || rest.starts_with(&format!("{h}:{port}/")));
    let ca = ca_path(habitat);
    (ours && ca.is_file()).then_some(ca)
}

/// What git is told of the habitat's forge (`git -c` pairs, or
/// `GIT_CONFIG_KEY_n`/`_VALUE_n`): its HTTPS verified against the habitat's
/// CA (`http.<url>.sslCAInfo`, for that URL alone, so no other remote
/// trusts it), and a remote recorded before it spoke HTTPS read as its
/// `https://` address (`url.<https>.insteadOf <http>`). Nothing when the
/// habitat has no forge or no CA.
pub(crate) fn forge_git_config(habitat: &Path) -> Vec<(String, String)> {
    let (Some(port), true) = (forge_port(habitat), ca_path(habitat).is_file()) else { return Vec::new() };
    let ca = ca_path(habitat).display().to_string();
    let mut out = Vec::new();
    for h in FORGE_HOSTS {
        out.push((format!("http.https://{h}:{port}/.sslCAInfo"), ca.clone()));
        out.push((format!("url.https://{h}:{port}/.insteadOf"), format!("http://{h}:{port}/")));
    }
    out
}

/// `pairs` as the environment git reads configuration from
/// (`GIT_CONFIG_COUNT`, `GIT_CONFIG_KEY_<n>`, `GIT_CONFIG_VALUE_<n>`), after
/// the `existing` entries the environment already holds (its
/// `GIT_CONFIG_COUNT`), so a process's own are kept.
pub(crate) fn git_config_env(existing: usize, pairs: &[(String, String)]) -> Vec<(String, String)> {
    if pairs.is_empty() {
        return Vec::new();
    }
    let mut out = vec![("GIT_CONFIG_COUNT".to_string(), (existing + pairs.len()).to_string())];
    for (i, (k, v)) in pairs.iter().enumerate() {
        out.push((format!("GIT_CONFIG_KEY_{}", existing + i), k.clone()));
        out.push((format!("GIT_CONFIG_VALUE_{}", existing + i), v.clone()));
    }
    out
}

/// The habitat's forge's git configuration as this process's children are
/// handed it: after the `GIT_CONFIG_COUNT` entries this process already
/// holds.
pub(crate) fn forge_git_env(habitat: &Path) -> Vec<(String, String)> {
    let existing = std::env::var("GIT_CONFIG_COUNT").ok().and_then(|v| v.trim().parse().ok()).unwrap_or(0);
    git_config_env(existing, &forge_git_config(habitat))
}

/// The directory of the habitat's head leaf, `<habitat>/tls/head`: the
/// leaf every head the habitat runs (its own face, an organism's) serves
/// its face, its head and its identity's stub with.
pub(crate) fn head_dir(habitat: &Path) -> PathBuf {
    tls_dir(habitat).join("head")
}

/// The names the head leaf is issued for: the address the habitat is
/// recorded at (`address`, its face's and head's URLs), the address its
/// person-facing listeners bind (`listen`, which the face dials its head
/// at) unless that is every interface, the loopback's names, and the host
/// gateway's (a habitat service on macOS dials this machine's loopback
/// there). Never anything a process's environment moves, so every `up`
/// asks for the same leaf.
pub(crate) fn head_names(address: &str, listen: &str) -> Vec<String> {
    let mut names = vec![address.trim().to_string()];
    let listen = listen.trim();
    if !listen.is_empty() && listen != "0.0.0.0" && listen != "::" {
        names.push(listen.to_string());
    }
    names.extend(["localhost", "127.0.0.1", "::1", "host.docker.internal"].map(str::to_string));
    names.retain(|n| !n.is_empty());
    let mut seen = std::collections::BTreeSet::new();
    names.retain(|n| seen.insert(n.clone()));
    names
}

/// The head leaf, issued into `head_dir` the first time and again when due
/// or when the habitat's addresses change (kept otherwise): what `up` asks
/// for before anything it starts serves a head.
pub(crate) fn head_leaf(habitat: &Path, address: &str, listen: &str) -> Result<Issued, String> {
    issue(habitat, &habitat_name(habitat), &head_dir(habitat), "head", &head_names(address, listen), now_unix())
}

/// The environment a head's launch serves HTTPS with
/// (`HALE_DNA_TLS_CERT`, `HALE_DNA_TLS_KEY`): the head leaf's files, when
/// the habitat has issued it; nothing otherwise, and the head serves plain
/// HTTP.
pub(crate) fn head_tls_env(habitat: &Path) -> Vec<(String, String)> {
    let (cert, key) = (head_dir(habitat).join("cert.pem"), head_dir(habitat).join("key.pem"));
    if !cert.is_file() || !key.is_file() {
        return Vec::new();
    }
    vec![("HALE_DNA_TLS_CERT".to_string(), cert.display().to_string()), ("HALE_DNA_TLS_KEY".to_string(), key.display().to_string())]
}

/// The serial of the head leaf, when the habitat has issued it: what
/// labels a face service, so a leaf issued again recreates it.
pub(crate) fn head_serial(habitat: &Path) -> Option<String> {
    let state = std::fs::read_to_string(head_dir(habitat).join("issued")).ok()?;
    state_value(&state, "serial").map(str::to_string).filter(|s| !s.is_empty())
}

/// The scheme the habitat's heads serve at: https once it holds the head
/// leaf, which every head it runs serves with.
pub(crate) fn head_scheme(habitat: &Path) -> &'static str {
    if head_tls_env(habitat).is_empty() { "http" } else { "https" }
}

/// `url` as a head, face or identity of the habitat's is reached now: one
/// recorded before the habitat's heads spoke TLS (`http://` to this
/// machine's loopback, the host gateway, or `address`, where the habitat is
/// recorded) is its `https://` URL once the habitat holds the head leaf;
/// any other is as given.
pub(crate) fn head_url_now(habitat: &Path, address: &str, url: &str) -> String {
    let Some(rest) = url.strip_prefix("http://") else { return url.to_string() };
    if head_scheme(habitat) != "https" {
        return url.to_string();
    }
    let authority = rest.split(['/', '?']).next().unwrap_or("");
    let host = match authority.strip_prefix('[') {
        Some(v6) => v6.split(']').next().unwrap_or(""),
        None => authority.rsplit_once(':').map(|(h, _)| h).unwrap_or(authority),
    };
    let ours = ["127.0.0.1", "localhost", "::1", "host.docker.internal"].contains(&host) || (!address.trim().is_empty() && host == address.trim());
    if ours { format!("https://{rest}") } else { url.to_string() }
}

/// The host (lowercase, an IPv6 literal without its brackets) and port
/// (the scheme's when none is written) of `url`, `scheme://[user@]host[:port][/…]`;
/// `None` for a URL with no host.
fn host_port(url: &str) -> Option<(String, u16)> {
    let (scheme, rest) = url.split_once("://")?;
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    let authority = authority.rsplit_once('@').map(|(_, a)| a).unwrap_or(authority);
    let default = if scheme.eq_ignore_ascii_case("https") { 443 } else { 80 };
    let (host, port) = match authority.strip_prefix('[') {
        Some(v6) => {
            let (h, after) = v6.split_once(']')?;
            (h, after.strip_prefix(':'))
        }
        None => match authority.rsplit_once(':') {
            Some((h, p)) => (h, Some(p)),
            None => (authority, None),
        },
    };
    let port = match port {
        Some(p) => p.trim_end_matches('/').parse().ok()?,
        None => default,
    };
    (!host.is_empty()).then(|| (host.to_ascii_lowercase(), port))
}

/// The CA curl verifies `url` against when the toolchain calls a head
/// (`--cacert`), as the habitat's own code reads it (`dna::habitat_ca_for`):
/// for https alone, the copy a pointer to a habitat on another machine
/// keeps (`remote-ca.pem`) when `url` is that habitat's head or face (their
/// host and port as the pointer records them), else the habitat's own CA
/// when `url`'s host is the loopback's or the host gateway's (where every
/// head and the forge are recorded), or when `url` is one of the habitat's
/// HTTPS servers at its own head (`recorded`: the head the habitat names
/// when no caller does, `habitat::habitat_head` — its `head.url`, else its
/// profile row, else the genome's `dna.head.url`; written with the
/// habitat's address, which no environment moves): that head, the face
/// below it and the sign-in two above, by host and port (spec/habitat.md:
/// face base, head base + 1, stub base + 3). The habitat's address counts
/// by those ports alone, never by its host: another server of that machine
/// keeps the system's trust store (#2329 review).
/// `None` for any other URL, which the system's trust store verifies: a
/// head elsewhere is never verified against the habitat's CA.
pub(crate) fn curl_ca_for(habitat: &Path, recorded: Option<&str>, url: &str) -> Option<PathBuf> {
    if !url.starts_with("https://") {
        return None;
    }
    let at = host_port(url)?;
    let pointer = std::fs::read_to_string(habitat.join("remote.json")).ok().and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok());
    if let Some(p) = pointer {
        let ours = ["head", "face"].iter().filter_map(|k| p[*k].as_str()).filter_map(host_port).any(|hp| hp == at);
        let remote = habitat.join(REMOTE_CA);
        return (ours && remote.is_file()).then_some(remote);
    }
    let recorded = recorded.and_then(|u| host_port(u.trim()));
    let served = recorded.is_some_and(|(h, head)| h == at.0 && [head.checked_sub(1), Some(head), head.checked_add(2)].contains(&Some(at.1)));
    let ours = ["127.0.0.1", "localhost", "::1", "host.docker.internal"].contains(&at.0.as_str()) || served;
    let own = ca_path(habitat);
    (ours && own.is_file()).then_some(own)
}

/// The file a pointer keeps the CA of the habitat on another machine in.
pub(crate) const REMOTE_CA: &str = "remote-ca.pem";

/// The habitat's name, as it was born (its `name` file), else `local`.
fn habitat_name(habitat: &Path) -> String {
    std::fs::read_to_string(habitat.join("name")).ok().map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).unwrap_or_else(|| "local".to_string())
}

/// The lines `hale habitat up` and `hale habitat tls` print about the CA:
/// where it is, and how a person trusts it.
pub(crate) fn ca_lines(habitat: &Path, made: bool) -> Vec<String> {
    let ca = ca_path(habitat);
    vec![
        format!("{:<8}the habitat's certificate authority {} {} (its key beside it, 0600); its servers speak TLS 1.3 with certificates it issued", "tls", if made { "made at" } else { "at" }, ca.display()),
        format!("{:<8}a client verifies against it: psql \"…sslmode=verify-full sslrootcert={}\"; a browser trusts it when the CA file is imported as an authority (this machine's trust store is never touched)", "trust", ca.display()),
    ]
}

/// The CA, made when the habitat has none: what `up` does at its start.
pub(crate) fn ensure_for_up(habitat: &Path, name: &str) -> Result<Vec<String>, String> {
    let (_, _, made) = ensure_ca(habitat, name, now_unix())?;
    Ok(ca_lines(habitat, made))
}

/// `hale habitat tls`: where the CA is and how to trust it.
/// `hale habitat tls issue <dir> <name> <san>…`: a leaf for the server
/// `name`, issued into `dir` when the one there is missing or due (the
/// habitat's own code asks for its servers' leaves this way); prints
/// `issued <serial> <renew_after>` or `kept <serial> <renew_after>`.
pub(crate) fn cmd(habitat: &Path, args: &[String]) -> ExitCode {
    match args.first().map(String::as_str) {
        None => match ensure_for_up(habitat, &habitat_name(habitat)) {
            Ok(lines) => {
                lines.iter().for_each(|l| println!("{l}"));
                ExitCode::SUCCESS
            }
            Err(why) => {
                eprintln!("hale habitat tls: {why}");
                ExitCode::from(1)
            }
        },
        Some("issue") if args.len() >= 4 => match issue(habitat, &habitat_name(habitat), Path::new(&args[1]), &args[2], &args[3..], now_unix()) {
            Ok(i) => {
                println!("{} {} {}", if i.issued { "issued" } else { "kept" }, i.serial, i.renew_after);
                ExitCode::SUCCESS
            }
            Err(why) => {
                eprintln!("hale habitat tls issue: {why}");
                ExitCode::from(1)
            }
        },
        _ => {
            eprintln!("usage: hale habitat tls\n       hale habitat tls issue <dir> <name> <san>…");
            ExitCode::from(2)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use openssl::x509::store::X509StoreBuilder;
    use openssl::x509::{X509StoreContext, X509VerifyResult};
    use openssl::stack::Stack;

    /// A directory of this test's own: the pid and a process-local
    /// counter, so two tests of one process never share one.
    fn scratch(tag: &str) -> PathBuf {
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let d = std::env::temp_dir().join(format!("hale-habitat-tls-{tag}-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn mode(p: &Path) -> u32 {
        use std::os::unix::fs::PermissionsExt;
        std::fs::metadata(p).unwrap().permissions().mode() & 0o777
    }

    /// `curl_ca_for` with the head a test habitat recorded (`head.url`).
    fn ca_of(h: &Path, url: &str) -> Option<PathBuf> {
        let recorded = std::fs::read_to_string(h.join("head.url")).ok();
        curl_ca_for(h, recorded.as_deref(), url)
    }

    fn sans(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    /// A leaf's subject alternative names as text: a DNS name as written,
    /// an IP SAN as its address (`127.0.0.1`, `::1`).
    fn san_texts(leaf: &X509) -> Vec<String> {
        leaf.subject_alt_names().unwrap().iter().map(|n| n.dnsname().map(str::to_string).unwrap_or_else(|| {
            let ip = n.ipaddress().unwrap();
            match ip.len() {
                4 => std::net::Ipv4Addr::new(ip[0], ip[1], ip[2], ip[3]).to_string(),
                _ => std::net::Ipv6Addr::from(<[u8; 16]>::try_from(ip).unwrap()).to_string(),
            }
        })).collect()
    }

    /// Whether `leaf` chains to `ca` for `host` at `at` (unix seconds).
    fn verifies(ca: &X509, leaf: &X509, host: &str, at: i64) -> Result<(), X509VerifyResult> {
        let mut store = X509StoreBuilder::new().unwrap();
        store.add_cert(ca.clone()).unwrap();
        let mut param = openssl::x509::verify::X509VerifyParam::new().unwrap();
        if let Ok(ip) = host.parse::<std::net::IpAddr>() {
            param.set_ip(ip).unwrap();
        } else {
            param.set_host(host).unwrap();
        }
        param.set_time(at as _);
        store.set_param(&param).unwrap();
        let store = store.build();
        let mut ctx = X509StoreContext::new().unwrap();
        let chain = Stack::new().unwrap();
        let (ok, err) = ctx.init(&store, leaf, &chain, |c| Ok((c.verify_cert()?, c.error()))).unwrap();
        if ok { Ok(()) } else { Err(err) }
    }

    #[test]
    fn the_ca_is_made_once_its_key_private() {
        let h = scratch("ca");
        let now = 1_800_000_000;
        let (ca, _, made) = ensure_ca(&h, "lab", now).unwrap();
        assert!(made, "made the first time");
        assert_eq!(mode(&h.join("tls/ca.key")), 0o600, "the CA's key is the person's alone");
        assert_eq!(mode(&h.join("tls")), 0o700);
        assert_eq!(mode(&h.join("tls/ca.pem")), 0o644);
        let cn = ca.subject_name().entries_by_nid(Nid::COMMONNAME).next().unwrap().data().as_slice().to_vec();
        assert_eq!(String::from_utf8(cn).unwrap(), "Hale habitat lab CA");
        let days = unix_time(now).unwrap().diff(ca.not_after()).unwrap().days;
        assert!(days >= (CA_DAYS - 1) as i32, "long-lived: {days} days");
        let (again, _, made) = ensure_ca(&h, "lab", now + 10).unwrap();
        assert!(!made && again.to_pem().unwrap() == ca.to_pem().unwrap(), "read back, never made again");
        // its hashed directory, for a container's SSL_CERT_DIR
        let hashed = h.join(format!("tls/ca.d/{:08x}.0", ca.subject_name_hash()));
        assert_eq!(std::fs::read(hashed).unwrap(), ca.to_pem().unwrap());
        assert!(ca.signature_algorithm().object().nid() == Nid::ECDSA_WITH_SHA256);
        let _ = std::fs::remove_dir_all(&h);
    }

    /// A CA restored from a backup (the pair alone), or a first run that
    /// stopped before its trust copies, gets them back from the pair; a
    /// hash entry of a CA the habitat had before is removed (#2323 review).
    #[test]
    fn the_trust_copies_follow_the_ca_pair() {
        let first = scratch("restore-a");
        let (ca, _, _) = ensure_ca(&first, "lab", 1_800_000_000).unwrap();
        let pem = ca.to_pem().unwrap();
        let hashed = format!("tls/ca.d/{:08x}.0", ca.subject_name_hash());
        // a second habitat restores only the pair
        let restored = scratch("restore-b");
        std::fs::create_dir_all(restored.join("tls")).unwrap();
        std::fs::copy(first.join("tls/ca.pem"), restored.join("tls/ca.pem")).unwrap();
        std::fs::copy(first.join("tls/ca.key"), restored.join("tls/ca.key")).unwrap();
        // and holds an entry of another CA it once had
        std::fs::create_dir_all(restored.join("tls/ca.d")).unwrap();
        std::fs::write(restored.join("tls/ca.d/0badc0de.0"), "another CA").unwrap();
        for _ in 0..2 {
            let (again, _, made) = ensure_ca(&restored, "lab", 1_800_000_100).unwrap();
            assert!(!made && again.to_pem().unwrap() == pem, "the restored CA is kept");
            assert_eq!(std::fs::read(restored.join("tls/ca.d/ca.pem")).unwrap(), pem);
            assert_eq!(std::fs::read(restored.join(&hashed)).unwrap(), pem);
            assert!(!restored.join("tls/ca.d/0badc0de.0").exists(), "another CA's entry is not trusted");
        }
        let _ = std::fs::remove_dir_all(&first);
        let _ = std::fs::remove_dir_all(&restored);
    }

    #[test]
    fn a_half_made_ca_is_refused_never_replaced() {
        let h = scratch("half");
        std::fs::create_dir_all(h.join("tls")).unwrap();
        std::fs::write(h.join("tls/ca.pem"), "x").unwrap();
        let why = ensure_ca(&h, "lab", 1_800_000_000).unwrap_err();
        assert!(why.contains("half there"), "{why}");
        assert_eq!(std::fs::read_to_string(h.join("tls/ca.pem")).unwrap(), "x", "left as it was");
        let _ = std::fs::remove_dir_all(&h);
    }

    #[test]
    fn a_leaf_carries_its_names_and_chains_to_the_ca() {
        let h = scratch("leaf");
        let out = h.join("alloc/tls/memory");
        let now = 1_800_000_000;
        let i = issue(&h, "lab", &out, "memory-0123456789ab", &sans(&["memory-0123456789ab", "localhost", "127.0.0.1", "::1", "hale-database", "localhost"]), now).unwrap();
        assert!(i.issued);
        assert_eq!(mode(&out.join("key.pem")), 0o600, "the leaf's key is private");
        let leaf = X509::from_pem(&std::fs::read(out.join("cert.pem")).unwrap()).unwrap();
        let ca = X509::from_pem(&std::fs::read(h.join("tls/ca.pem")).unwrap()).unwrap();
        assert_eq!(std::fs::read(out.join("ca.pem")).unwrap(), ca.to_pem().unwrap(), "the CA travels with the leaf");
        let names = san_texts(&leaf);
        assert_eq!(names, sans(&["127.0.0.1", "::1", "hale-database", "localhost", "memory-0123456789ab"]), "each name once, an address an IP SAN");
        for host in ["127.0.0.1", "::1", "localhost", "memory-0123456789ab", "hale-database"] {
            assert_eq!(verifies(&ca, &leaf, host, now), Ok(()), "verifies for {host}");
        }
        assert!(verifies(&ca, &leaf, "elsewhere.example", now).is_err(), "and for no other name");
        assert!(verifies(&ca, &leaf, "10.0.0.9", now).is_err(), "nor another address");
        // valid a year
        assert!(verifies(&ca, &leaf, "localhost", now + (LEAF_DAYS - 1) * DAY).is_ok());
        assert!(verifies(&ca, &leaf, "localhost", now + (LEAF_DAYS + 1) * DAY).is_err(), "expired after a year");
        // a server's leaf, not a CA
        issue(&h, "lab", &h.join("x"), "x", &sans(&["x"]), now).unwrap();
        let other = X509::from_pem(&std::fs::read(h.join("x/cert.pem")).unwrap()).unwrap();
        let mut store = X509StoreBuilder::new().unwrap();
        store.add_cert(leaf.clone()).unwrap();
        let store = store.build();
        let mut ctx = X509StoreContext::new().unwrap();
        let ok = ctx.init(&store, &other, &Stack::new().unwrap(), |c| c.verify_cert()).unwrap();
        assert!(!ok, "a leaf signs nothing");
        let _ = std::fs::remove_dir_all(&h);
    }

    #[test]
    fn a_leaf_is_kept_until_due_then_issued_again() {
        let h = scratch("renew");
        let out = h.join("leaf");
        let now = 1_800_000_000;
        let names = sans(&["localhost", "127.0.0.1"]);
        let first = issue(&h, "lab", &out, "nerves", &names, now).unwrap();
        assert!(first.issued);
        assert_eq!(first.renew_after, now + (LEAF_DAYS - RENEW_DAYS) * DAY, "due thirty days before its end");
        let state = std::fs::read_to_string(out.join("issued")).unwrap();
        let ca = X509::from_pem(&std::fs::read(h.join("tls/ca.pem")).unwrap()).unwrap();
        assert_eq!(
            state,
            format!(
                "renew_after={}\nsans=127.0.0.1,localhost\nasked=localhost,127.0.0.1\nserial={}\nca={}\ncert={}\nkey={}\n",
                first.renew_after,
                first.serial,
                sha256_hex(&ca.to_pem().unwrap()),
                sha256_hex(&std::fs::read(out.join("cert.pem")).unwrap()),
                sha256_hex(&std::fs::read(out.join("key.pem")).unwrap())
            ),
            "the state names the CA and the leaf's files by their hashes"
        );
        assert_eq!(state_value(&state, "ca").unwrap(), sha256_hex(&std::fs::read(h.join("tls/ca.pem")).unwrap()), "the CA's hash is its file's");
        // a day later, and the names in another order: kept, its state
        // naming the order asked now
        let kept = issue(&h, "lab", &out, "nerves", &sans(&["127.0.0.1", "localhost"]), now + DAY).unwrap();
        assert_eq!(kept, Issued { issued: false, ..first.clone() });
        assert_eq!(state_value(&std::fs::read_to_string(out.join("issued")).unwrap(), "asked"), Some("127.0.0.1,localhost"));
        // a state written without the hashes is brought up to date when kept
        std::fs::write(out.join("issued"), format!("renew_after={}\nsans=127.0.0.1,localhost\nasked=x\nserial={}\n", first.renew_after, first.serial)).unwrap();
        let again = issue(&h, "lab", &out, "nerves", &sans(&["127.0.0.1", "localhost"]), now + DAY).unwrap();
        assert!(!again.issued && std::fs::read_to_string(out.join("issued")).unwrap().contains("\nca="), "kept, and its state names the CA again");
        // within thirty days of its end: issued again
        let due = issue(&h, "lab", &out, "nerves", &names, first.renew_after).unwrap();
        assert!(due.issued && due.serial != first.serial, "renewed when due");
        // asked for another name: issued again
        let more = issue(&h, "lab", &out, "nerves", &sans(&["localhost", "127.0.0.1", "hale-broker"]), first.renew_after + 1).unwrap();
        assert!(more.issued && more.serial != due.serial, "renewed when its names change");
        // a CA made again (the old one moved away) issues it again
        std::fs::rename(h.join("tls"), h.join("tls.old")).unwrap();
        let fresh = issue(&h, "lab", &out, "nerves", &sans(&["localhost", "127.0.0.1", "hale-broker"]), first.renew_after + 2).unwrap();
        assert!(fresh.issued, "a leaf of another CA is issued again");
        // a damaged leaf: issued again
        std::fs::write(out.join("cert.pem"), "not a certificate").unwrap();
        let healed = issue(&h, "lab", &out, "nerves", &sans(&["localhost", "127.0.0.1", "hale-broker"]), first.renew_after + 3).unwrap();
        assert!(healed.issued);
        let _ = std::fs::remove_dir_all(&h);
    }

    #[test]
    fn the_head_leaf_names_the_habitat_and_its_urls_move_to_https() {
        let h = scratch("head");
        assert!(head_tls_env(&h).is_empty(), "no leaf, plain HTTP");
        assert_eq!(head_scheme(&h), "http");
        assert_eq!(head_url_now(&h, "127.0.0.1", "http://127.0.0.1:8801"), "http://127.0.0.1:8801", "no leaf, as recorded");
        // the names: the recorded address, the listen address unless every
        // interface, the loopback's and the host gateway's, each once
        assert_eq!(head_names("127.0.0.1", "127.0.0.1"), sans(&["127.0.0.1", "localhost", "::1", "host.docker.internal"]));
        assert_eq!(head_names("rack-a.lan", "192.0.2.7"), sans(&["rack-a.lan", "192.0.2.7", "localhost", "127.0.0.1", "::1", "host.docker.internal"]));
        assert_eq!(head_names("rack-a.lan", "0.0.0.0"), sans(&["rack-a.lan", "localhost", "127.0.0.1", "::1", "host.docker.internal"]));
        let first = head_leaf(&h, "rack-a.lan", "192.0.2.7").unwrap();
        assert!(first.issued);
        assert!(!head_leaf(&h, "rack-a.lan", "192.0.2.7").unwrap().issued, "kept while its names stand");
        assert!(head_leaf(&h, "rack-b.lan", "192.0.2.7").unwrap().issued, "issued again for another address");
        let leaf = X509::from_pem(&std::fs::read(head_dir(&h).join("cert.pem")).unwrap()).unwrap();
        let ca = X509::from_pem(&std::fs::read(ca_path(&h)).unwrap()).unwrap();
        assert!(leaf.verify(&ca.public_key().unwrap()).unwrap(), "a leaf of the habitat's CA");
        let names = san_texts(&leaf);
        for name in ["rack-b.lan", "192.0.2.7", "localhost", "127.0.0.1", "::1", "host.docker.internal"] {
            assert!(names.iter().any(|n| n == name), "{name} is one of the leaf's names: {names:?}");
        }
        assert_eq!(mode(&head_dir(&h).join("key.pem")), 0o600);
        let env = head_tls_env(&h);
        assert_eq!(env, vec![("HALE_DNA_TLS_CERT".to_string(), head_dir(&h).join("cert.pem").display().to_string()), ("HALE_DNA_TLS_KEY".to_string(), head_dir(&h).join("key.pem").display().to_string())]);
        assert_eq!(head_scheme(&h), "https");
        assert!(head_serial(&h).is_some_and(|s| !s.is_empty()));
        // a URL recorded before: the habitat's own hosts move, any other is as given
        assert_eq!(head_url_now(&h, "rack-b.lan", "http://127.0.0.1:8801"), "https://127.0.0.1:8801");
        assert_eq!(head_url_now(&h, "rack-b.lan", "http://localhost:8801/"), "https://localhost:8801/");
        assert_eq!(head_url_now(&h, "rack-b.lan", "http://rack-b.lan:8800"), "https://rack-b.lan:8800");
        assert_eq!(head_url_now(&h, "rack-b.lan", "http://host.docker.internal:8803/x"), "https://host.docker.internal:8803/x");
        assert_eq!(head_url_now(&h, "rack-b.lan", "https://rack-b.lan:8800"), "https://rack-b.lan:8800");
        assert_eq!(head_url_now(&h, "rack-b.lan", "http://example.com:8800"), "http://example.com:8800", "another host is not the habitat's");
        assert_eq!(head_url_now(&h, "rack-b.lan", "http://rack-b.lan.example.com:8800"), "http://rack-b.lan.example.com:8800");
        let _ = std::fs::remove_dir_all(&h);
    }

    #[test]
    fn curl_trusts_the_habitats_ca_for_its_own_heads_alone() {
        let h = scratch("curl-ca");
        let own = ca_path(&h);
        assert_eq!(ca_of(&h, "https://127.0.0.1:8801/call/x"), None, "no CA yet: the system's");
        ensure_ca(&h, "lab", 1_800_000_000).unwrap();
        // the habitat's own heads, on this machine's names for it
        assert_eq!(ca_of(&h, "https://127.0.0.1:8801/call/x"), Some(own.clone()));
        assert_eq!(ca_of(&h, "https://localhost:8809"), Some(own.clone()));
        assert_eq!(ca_of(&h, "https://[::1]:8801/"), Some(own.clone()));
        assert_eq!(ca_of(&h, "https://rack-b.lan:8801/"), None, "the habitat's address by its host alone: not before a head is recorded there");
        // an explicit https head elsewhere keeps the system's trust store
        assert_eq!(ca_of(&h, "https://head.example.com/call/x"), None, "an unrelated host gets no --cacert");
        assert_eq!(ca_of(&h, "https://u@127.0.0.1.example.com:8801/"), None);
        assert_eq!(ca_of(&h, "http://127.0.0.1:8801/call/x"), None, "plain http has no CA");
        // the head the habitat recorded, with no address in the environment
        // (#2329 review): it, the face below it and the sign-in two above
        assert_eq!(ca_of(&h, "https://habitat.example.test:8801/call/Commands::nurseries"), None, "not recorded yet");
        std::fs::write(h.join("head.url"), "https://habitat.example.test:8801\n").unwrap();
        assert_eq!(ca_of(&h, "https://habitat.example.test:8801/call/Commands::nurseries"), Some(own.clone()), "the recorded head");
        assert_eq!(ca_of(&h, "https://HABITAT.example.test:8800/"), Some(own.clone()), "its face, below it");
        assert_eq!(ca_of(&h, "https://habitat.example.test:8803/authorize"), Some(own.clone()), "its sign-in");
        assert_eq!(ca_of(&h, "https://habitat.example.test:9443/"), None, "another server of that host");
        assert_eq!(ca_of(&h, "https://habitat.example.test:8802/"), None, "its API child is not a TLS server");
        assert_eq!(ca_of(&h, "https://other.example.test:8801/"), None, "another host");
        // the normal deployment: the head recorded at the habitat's address
        // (what HALE_DNA_HABITAT_ADDRESS names); only its servers' ports
        std::fs::write(h.join("head.url"), "https://rack-b.lan:8801\n").unwrap();
        assert_eq!(ca_of(&h, "https://RACK-B.lan:8801/"), Some(own.clone()), "the head at the habitat's address");
        assert_eq!(ca_of(&h, "https://rack-b.lan:8803/"), Some(own.clone()), "its sign-in");
        assert_eq!(ca_of(&h, "https://rack-b.lan:9443/"), None, "an issuer of its own on that machine keeps the system's trust store");
        // the head the habitat names without a head.url (its profile row,
        // the genome's dna.head.url): the same servers (#2329 review)
        std::fs::remove_file(h.join("head.url")).unwrap();
        assert_eq!(curl_ca_for(&h, Some("https://rack-b.lan:8801"), "https://rack-b.lan:8801/call/Commands::nurseries"), Some(own.clone()), "a head resolved from the record");
        assert_eq!(curl_ca_for(&h, Some("https://rack-b.lan:8801"), "https://rack-b.lan:9443/"), None, "and still no other server");
        assert_eq!(curl_ca_for(&h, None, "https://rack-b.lan:8801/"), None, "no head at all: the address by its host alone is not the habitat's");
        // a pointer to a habitat on another machine: its head and face, by
        // host and port, are verified against the pointer's copy alone
        let p = scratch("curl-ca-pointer");
        std::fs::write(p.join("remote.json"), r#"{"name":"home","host":"rack-a.lan","head":"https://rack-a.lan:8801","face":"https://rack-a.lan:8800"}"#).unwrap();
        assert_eq!(ca_of(&p, "https://rack-a.lan:8801/call/x"), None, "no copy kept: the system's");
        std::fs::write(p.join(REMOTE_CA), "pem").unwrap();
        assert_eq!(ca_of(&p, "https://rack-a.lan:8801/call/Commands::hosts"), Some(p.join(REMOTE_CA)), "the pointer's head");
        assert_eq!(ca_of(&p, "https://rack-a.lan:8800/"), Some(p.join(REMOTE_CA)), "and its face");
        assert_eq!(ca_of(&p, "https://rack-a.lan:9443/"), None, "another port of that host");
        assert_eq!(ca_of(&p, "https://head.example.com/"), None, "an unrelated host");
        assert_eq!(ca_of(&p, "https://127.0.0.1:8801/"), None, "a pointer machine holds no habitat of its own");
        let _ = std::fs::remove_dir_all(&h);
        let _ = std::fs::remove_dir_all(&p);
    }

    #[test]
    fn the_forge_is_reached_over_https_and_git_trusts_it_there_alone() {
        let h = scratch("forge");
        assert_eq!(forge_address_now(&h, "http://127.0.0.1:16001"), "http://127.0.0.1:16001", "no forge here, as given");
        assert!(forge_git_config(&h).is_empty());
        std::fs::create_dir_all(h.join("forge")).unwrap();
        std::fs::write(h.join("forge/port"), "16001\n").unwrap();
        assert!(forge_git_config(&h).is_empty(), "no CA, nothing for git");
        ensure_ca(&h, "lab", 1_800_000_000).unwrap();
        assert_eq!(forge_address_now(&h, "http://127.0.0.1:16001"), "https://127.0.0.1:16001");
        assert_eq!(forge_address_now(&h, "http://host.docker.internal:16001/o/r.git"), "https://host.docker.internal:16001/o/r.git");
        assert_eq!(forge_address_now(&h, "https://127.0.0.1:16001"), "https://127.0.0.1:16001");
        assert_eq!(forge_address_now(&h, "http://127.0.0.1:16002"), "http://127.0.0.1:16002", "another port is no forge of ours");
        assert_eq!(forge_address_now(&h, "http://example.com:16001"), "http://example.com:16001");
        let ca = h.join("tls/ca.pem").display().to_string();
        let git = forge_git_config(&h);
        assert!(git.contains(&("http.https://127.0.0.1:16001/.sslCAInfo".to_string(), ca)), "{git:?}");
        assert!(git.contains(&("url.https://127.0.0.1:16001/.insteadOf".to_string(), "http://127.0.0.1:16001/".to_string())));
        let env = git_config_env(2, &git);
        assert_eq!(env[0], ("GIT_CONFIG_COUNT".to_string(), (2 + git.len()).to_string()), "after the two the process holds");
        assert_eq!(env[1].0, "GIT_CONFIG_KEY_2");
        assert!(git_config_env(0, &[]).is_empty());
        let _ = std::fs::remove_dir_all(&h);
    }

    #[test]
    fn names_a_certificate_cannot_carry_are_refused() {
        let h = scratch("bad");
        assert!(issue(&h, "lab", &h.join("l"), "x", &sans(&["a,b"]), 1_800_000_000).is_err());
        assert!(issue(&h, "lab", &h.join("l"), "x", &sans(&["", " "]), 1_800_000_000).is_err());
        assert!(!h.join("l").exists(), "nothing written");
        let _ = std::fs::remove_dir_all(&h);
    }
}
