//! GH #408 Phase 7, phase 4: a signed fleet.
//!
//! A signature makes the certificate portable — it proves the rows a
//! composition read are the ones a key-holder meant, never that the
//! code behaves. It covers the fleet's `deployment` rows, the EXACT
//! BYTES `hale fleet export <seed>` writes (each instance's seed, host
//! and component shape hash, the derived routes, the claims), which the
//! same source derives the same every time; it lives in `fleet.sig`
//! beside the fleet seed.
//!
//! Trust is strict when declared: passing `--trust` (or listing
//! `[fleet_trust]` keys) makes unsigned or unverifiable rows a refusal.
//! Declaring a trust set and then quietly admitting unsigned rows would
//! be law that looks bound and binds nothing — so these tests care as
//! much about what is REFUSED as what verifies.

#[path = "support/fleet_seed.rs"]
mod fleet_seed;

use fleet_seed::{fleet, hale_in, root, write};
use std::path::{Path, PathBuf};

const TOPICS: &str = r#"
type Tick { n: Int; }
topic Ticks { payload: Tick; subject: "svc.ticks"; }
"#;

const SRC: &str = r#"
import "../lib" as t;
locus Clock {
    params { n: Int = 0; }
    bus { publish t::Ticks; }
    fn tick() { let x = t::Tick { n: 1 }; t::Ticks <- x; }
}
main locus ClockApp { params { c: Clock = Clock { }; } }
fn main() { ClockApp { }; }
"#;

const DST: &str = r#"
import "../lib" as t;
locus Counter {
    params { seen: Int = 0; }
    bus { subscribe t::Ticks as on_tick; }
    fn on_tick(x: t::Tick) { self.seen = self.seen + x.n; }
}
main locus CounterApp { params { c: Counter = Counter { }; } }
fn main() { CounterApp { }; }
"#;

/// Two seeds, a fleet seed `prod/` wiring them, and three keypairs: `ops`
/// (trusted) and `rogue` (not), made by the default `keygen` (ML-DSA-65),
/// and `ec`, made with `--alg es256`.
fn workspace(tag: &str) -> PathBuf {
    let r = root(&format!("sign_{tag}"));
    write(&r, "lib/topics.hl", TOPICS);
    write(&r, "src/main.hl", SRC);
    write(&r, "dst/main.hl", DST);
    write(&r, "hale.toml", "[deps]\n");
    write(
        &r,
        "prod/fleet.hl",
        &fleet(
            &[("sa", "../src"), ("da", "../dst"), ("t", "../lib")],
            &["clock: sa::ClockApp;", "counter: da::CounterApp;"],
            &[],
            &["t::Ticks: unix(\"/tmp/hale-fleet-sign.sock\");"],
            &[],
        ),
    );
    for k in ["ops", "rogue"] {
        let (out, code) = hale_in(&r, &["fleet", "keygen", k]);
        assert_eq!(code, 0, "keygen {k}: {out}");
        assert!(out.contains("mldsa65 key_id "), "a new key is ML-DSA-65 by default: {out}");
        std::fs::write(r.join(format!("{k}.id")), key_id_of(&out)).expect("write id");
    }
    let (out, code) = hale_in(&r, &["fleet", "keygen", "ec", "--alg", "es256"]);
    assert_eq!(code, 0, "keygen ec: {out}");
    assert!(out.contains("es256 key_id "), "{out}");
    std::fs::write(r.join("ec.id"), key_id_of(&out)).expect("write id");
    r
}

/// The key_id a `keygen` or `sign` line ends with.
fn key_id_of(out: &str) -> String {
    out.split("key_id ").nth(1).unwrap_or("").trim().to_string()
}

/// The key_id `keygen` printed for key `k`.
fn id(r: &Path, k: &str) -> String {
    std::fs::read_to_string(r.join(format!("{k}.id"))).expect("key id")
}

fn sig_line(r: &Path) -> String {
    std::fs::read_to_string(r.join("prod/fleet.sig")).expect("fleet.sig")
}

fn p(r: &Path, rel: &str) -> String {
    r.join(rel).to_string_lossy().into_owned()
}

#[test]
fn signed_rows_verify_and_the_artifact_records_the_key() {
    let r = workspace("ok");
    let (out, code) = hale_in(&r, &["fleet", "sign", "prod", "--key", "ops.pem"]);
    assert_eq!(code, 0, "{out}");
    assert!(
        r.join("prod/fleet.sig").is_file(),
        "the signature lives beside the fleet seed"
    );
    let key_id = key_id_of(&out);
    assert!(!key_id.is_empty(), "{out}");
    assert_eq!(key_id, id(&r, "ops"), "sign names the key keygen made: {out}");
    let line = sig_line(&r);
    assert!(line.starts_with("mldsa65:"), "{line}");
    assert_eq!(line.trim_end().len(), "mldsa65:".len() + 2 * 3309, "{line}");
    let ops_pem = std::fs::read_to_string(r.join("ops.pem")).expect("ops.pem");
    assert!(ops_pem.starts_with("-----BEGIN PRIVATE KEY-----"), "PKCS#8: {ops_pem}");
    let ops_pub = std::fs::read_to_string(r.join("ops.pub.pem")).expect("ops.pub.pem");
    assert!(ops_pub.starts_with("-----BEGIN PUBLIC KEY-----"), "SPKI: {ops_pub}");
    let (out, code) = hale_in(&r, &["fleet", "check", "prod", "--trust", "ops.pub.pem"]);
    assert_eq!(code, 0, "{out}");
    let (out, code) = hale_in(&r, &["fleet", "dump", "prod", "--trust", "ops.pub.pem"]);
    assert_eq!(code, 0, "{out}");
    let v: serde_json::Value = serde_json::from_str(&out).expect("fleet artifact");
    for c in v["components"].as_array().expect("components") {
        assert_eq!(
            c["signed_by"].as_str(),
            Some(key_id.as_str()),
            "each component is admitted under the rows' key: {c}"
        );
    }
    // without trust roots the same composition records none
    let (out, _) = hale_in(&r, &["fleet", "dump", "prod"]);
    let v: serde_json::Value = serde_json::from_str(&out).expect("fleet artifact");
    assert!(v["components"][0]["signed_by"].is_null(), "{out}");
    let _ = std::fs::remove_dir_all(&r);
}

/// A component whose model changes after signing changes the rows: the
/// signature no longer verifies.
#[test]
fn a_changed_component_is_refused_after_signing() {
    let r = workspace("changed");
    let (_, code) = hale_in(&r, &["fleet", "sign", "prod", "--key", "ops.pem"]);
    assert_eq!(code, 0);
    write(&r, "dst/main.hl", &DST.replace("fn on_tick(x: t::Tick) { self.seen = self.seen + x.n; }", "fn on_tick(x: t::Tick) { self.seen = self.seen + x.n; }\n    fn reset() { self.seen = 0; }"));
    let (out, code) = hale_in(&r, &["fleet", "check", "prod", "--trust", "ops.pub.pem"]);
    let _ = std::fs::remove_dir_all(&r);
    assert_eq!(code, 1, "{out}");
    assert!(
        out.contains("does not verify") && out.contains("rows changed after signing"),
        "{out}"
    );
}

#[test]
fn unsigned_rows_are_refused_when_trust_is_declared() {
    let r = workspace("unsigned");
    let (out, code) = hale_in(&r, &["fleet", "check", "prod", "--trust", "ops.pub.pem"]);
    let _ = std::fs::remove_dir_all(&r);
    assert_eq!(code, 1, "{out}");
    assert!(
        out.contains("no signature at") && out.contains("unsigned rows are not admissible"),
        "{out}"
    );
}

#[test]
fn a_signature_from_an_untrusted_key_is_refused() {
    let r = workspace("rogue");
    let (_, code) = hale_in(&r, &["fleet", "sign", "prod", "--key", "rogue.pem"]);
    assert_eq!(code, 0);
    let (out, code) = hale_in(&r, &["fleet", "check", "prod", "--trust", "ops.pub.pem"]);
    let _ = std::fs::remove_dir_all(&r);
    assert_eq!(code, 1, "{out}");
    assert!(out.contains("does not verify"), "{out}");
}

/// `[fleet_trust]` in the manifest binds the all-fleets form the same
/// way `--trust` binds a named seed.
#[test]
fn fleet_trust_in_the_manifest_binds_every_declared_fleet() {
    let r = workspace("manifest");
    write(
        &r,
        "hale.toml",
        "[deps]\n\n[fleets]\nsigned = \"prod\"\n\n[fleet_trust]\nkeys = [\"ops.pub.pem\"]\n",
    );
    let (out, code) = hale_in(&r, &["fleet", "check"]);
    assert_eq!(code, 1, "manifest trust must refuse unsigned: {out}");
    assert!(out.contains("no signature at"), "{out}");
    let (_, code) = hale_in(
        &r,
        &["fleet", "sign", &p(&r, "prod"), "--key", &p(&r, "ops.pem")],
    );
    assert_eq!(code, 0);
    let (out, code) = hale_in(&r, &["fleet", "check"]);
    let _ = std::fs::remove_dir_all(&r);
    assert_eq!(code, 0, "signed fleet passes under manifest trust: {out}");
}

/// One flipped byte of an `mldsa65:` signature, and it verifies under no
/// key.
#[test]
fn a_flipped_signature_byte_is_refused() {
    let r = workspace("flipped");
    let (_, code) = hale_in(&r, &["fleet", "sign", "prod", "--key", "ops.pem"]);
    assert_eq!(code, 0);
    let line = sig_line(&r);
    let at = "mldsa65:".len() + 200;
    let flipped = if &line[at..at + 1] == "0" { "1" } else { "0" };
    write(&r, "prod/fleet.sig", &format!("{}{}{}", &line[..at], flipped, &line[at + 1..]));
    let (out, code) = hale_in(&r, &["fleet", "check", "prod", "--trust", "ops.pub.pem"]);
    let _ = std::fs::remove_dir_all(&r);
    assert_eq!(code, 1, "{out}");
    assert!(out.contains("does not verify"), "{out}");
}

/// A signature is checked only against trusted keys of its own
/// algorithm: an ES256 key never admits an `mldsa65:` signature, nor an
/// ML-DSA-65 key an `es256:` one.
#[test]
fn a_signature_verifies_only_under_keys_of_its_own_algorithm() {
    let r = workspace("crossalg");
    let (_, code) = hale_in(&r, &["fleet", "sign", "prod", "--key", "ops.pem"]);
    assert_eq!(code, 0);
    let (out, code) = hale_in(&r, &["fleet", "check", "prod", "--trust", "ec.pub.pem"]);
    assert_eq!(code, 1, "{out}");
    assert!(
        out.contains("an mldsa65 signature does not verify")
            && out.contains("none of them is an mldsa65 key"),
        "{out}"
    );
    let (_, code) = hale_in(&r, &["fleet", "sign", "prod", "--key", "ec.pem"]);
    assert_eq!(code, 0);
    let (out, code) = hale_in(&r, &["fleet", "check", "prod", "--trust", "ops.pub.pem"]);
    let _ = std::fs::remove_dir_all(&r);
    assert_eq!(code, 1, "{out}");
    assert!(out.contains("none of them is an es256 key"), "{out}");
}

/// An `es256:` signature made with an explicit ES256 key still verifies,
/// and a trust set may hold both kinds: each signature finds the key of
/// its own algorithm, and the artifact records that key.
#[test]
fn es256_still_verifies_and_mixed_trust_roots_admit_either() {
    let r = workspace("mixed");
    let (out, code) = hale_in(&r, &["fleet", "sign", "prod", "--key", "ec.pem"]);
    assert_eq!(code, 0, "{out}");
    assert!(out.contains("es256 key_id "), "{out}");
    let line = sig_line(&r);
    assert!(line.starts_with("es256:") && line.trim_end().len() == 6 + 128, "{line}");
    let (out, code) = hale_in(&r, &["fleet", "check", "prod", "--trust", "ec.pub.pem"]);
    assert_eq!(code, 0, "{out}");
    let trust_both = [
        "fleet", "dump", "prod", "--trust", "rogue.pub.pem", "--trust", "ops.pub.pem", "--trust",
        "ec.pub.pem",
    ];
    let (out, code) = hale_in(&r, &trust_both);
    assert_eq!(code, 0, "{out}");
    let v: serde_json::Value = serde_json::from_str(&out).expect("fleet artifact");
    assert_eq!(v["components"][0]["signed_by"].as_str(), Some(id(&r, "ec").as_str()), "{out}");
    let (_, code) = hale_in(&r, &["fleet", "sign", "prod", "--key", "ops.pem"]);
    assert_eq!(code, 0);
    let (out, code) = hale_in(&r, &trust_both);
    let ops = id(&r, "ops");
    let _ = std::fs::remove_dir_all(&r);
    assert_eq!(code, 0, "{out}");
    let v: serde_json::Value = serde_json::from_str(&out).expect("fleet artifact");
    assert_eq!(v["components"][0]["signed_by"].as_str(), Some(ops.as_str()), "{out}");
}

/// ES256 is P-256 alone: an EC key on another curve is neither a trust
/// root nor a signing key (#2316 review), where it would otherwise verify
/// under its own curve while the sidecar says ES256.
#[test]
fn an_ec_key_on_another_curve_is_not_es256() {
    let r = workspace("curves");
    write(&r, "secp256k1.pem", "-----BEGIN PRIVATE KEY-----
MIGEAgEAMBAGByqGSM49AgEGBSuBBAAKBG0wawIBAQQgCkub/p4ajLAuAyrVsmyJ
btZ+ukNxmSl7YrlgsoN5y8ShRANCAAQ6xYJFXrNlMn3LaR+FGMLTGV1msHFmJxan
JS2L2rRd/3NT6xp8VmxQ0UDjVwZ/tB3IP+KIOZmzj6brMDqxV1Yd
-----END PRIVATE KEY-----\n");
    write(&r, "secp256k1.pub.pem", "-----BEGIN PUBLIC KEY-----
MFYwEAYHKoZIzj0CAQYFK4EEAAoDQgAEOsWCRV6zZTJ9y2kfhRjC0xldZrBxZicW
pyUti9q0Xf9zU+safFZsUNFA41cGf7QdyD/iiDmZs4+m6zA6sVdWHQ==
-----END PUBLIC KEY-----\n");
    write(&r, "secp384r1.pem", "-----BEGIN PRIVATE KEY-----
MIG2AgEAMBAGByqGSM49AgEGBSuBBAAiBIGeMIGbAgEBBDAsErvP3Mf4yMhbnPkv
AAfKPWyoOyDX7Q3+pKsczrX7kmVXR4UBF6aiMzTDHTPsEPuhZANiAAQCBf+evmB+
uclXx98g22zKotJSGI+DuzkXOfesBFxS9A5tdaAYBZOFaz2+D+eBKYtswQmJLLRr
kH9SjNphiaqX5+BZi3pAKWE+385vd4JkhlYAhcvWgfcRyLyGk1XvR1U=
-----END PRIVATE KEY-----\n");
    write(&r, "secp384r1.pub.pem", "-----BEGIN PUBLIC KEY-----
MHYwEAYHKoZIzj0CAQYFK4EEACIDYgAEAgX/nr5gfrnJV8ffINtsyqLSUhiPg7s5
Fzn3rARcUvQObXWgGAWThWs9vg/ngSmLbMEJiSy0a5B/UozaYYmql+fgWYt6QClh
Pt/Ob3eCZIZWAIXL1oH3Eci8hpNV70dV
-----END PUBLIC KEY-----\n");
    let mut outs = Vec::new();
    for c in ["secp256k1", "secp384r1"] {
        let key = format!("{c}.pem");
        outs.push(hale_in(&r, &["fleet", "sign", "prod", "--key", key.as_str()]));
        let trust = format!("{c}.pub.pem");
        outs.push(hale_in(&r, &["fleet", "check", "prod", "--trust", trust.as_str()]));
    }
    let _ = std::fs::remove_dir_all(&r);
    for (out, code) in outs {
        assert_ne!(code, 0, "{out}");
        assert!(out.contains("not P-256 — ES256 is ECDSA over P-256 alone"), "{out}");
    }
}

#[test]
fn an_unknown_signature_prefix_is_a_refusal() {
    let r = workspace("prefix");
    write(&r, "prod/fleet.sig", "ed25519:00ff\n");
    let (out, code) = hale_in(&r, &["fleet", "check", "prod", "--trust", "ops.pub.pem"]);
    let _ = std::fs::remove_dir_all(&r);
    assert_eq!(code, 1, "{out}");
    assert!(
        out.contains("unrecognized signature format")
            && out.contains("`mldsa65:<hex>`")
            && out.contains("`es256:<hex>`"),
        "{out}"
    );
}

#[test]
fn keygen_refuses_an_unknown_algorithm() {
    let r = root("sign_alg");
    let (out, code) = hale_in(&r, &["fleet", "keygen", "k", "--alg", "rsa"]);
    let _ = std::fs::remove_dir_all(&r);
    assert_eq!(code, 2, "{out}");
    assert!(out.contains("--alg takes mldsa65 or es256"), "{out}");
}

/// The interop the scheme was chosen for: a Hale program verifies the
/// CLI's `mldsa65:` sidecar with `std::crypto::mldsa::verify`, reading
/// the raw key out of the SPKI PEM `keygen` wrote, over the bytes `hale
/// fleet export` writes, under the context `hale fleet v1` — and the
/// same signature under another context or over changed rows does not.
#[test]
fn a_hale_program_verifies_the_cli_signature_with_the_stdlib() {
    let r = workspace("interop");
    let (out, code) = hale_in(&r, &["fleet", "sign", "prod", "--key", "ops.pem"]);
    assert_eq!(code, 0, "{out}");
    let rows = fleet_seed::stdout_in(&r, &["fleet", "export", "prod"]);
    assert!(!rows.is_empty());
    write(&r, "rows.txt", &rows);
    let program = VERIFY_HL
        .replace("@PUB@", &p(&r, "ops.pub.pem"))
        .replace("@SIG@", &p(&r, "prod/fleet.sig"))
        .replace("@ROWS@", &p(&r, "rows.txt"));
    write(&r, "verify/verify_test.hl", &program);
    let (out, code) = hale_in(&r, &["test", &p(&r, "verify/verify_test.hl")]);
    let _ = std::fs::remove_dir_all(&r);
    assert_eq!(code, 0, "{out}");
}

const VERIFY_HL: &str = r#"
// A fleet signature the CLI wrote, verified by the stdlib.

fn text(path: String) -> String {
    return std::io::fs::read_file(path) or "";
}

// The DER of a one-block PEM: the base64 lines between BEGIN and END.
fn pem_der(pem: String) -> Bytes {
    let begin = std::str::index_of_from(pem, "-----\n", 0) + 6;
    let end = std::str::index_of_from(pem, "\n-----END", begin);
    let mut b64 = "";
    let mut i = begin;
    while i < end {
        let mut stop = std::str::index_of_from(pem, "\n", i);
        if stop < 0 || stop > end {
            stop = end;
        }
        b64 = b64 + pem[i..stop];
        i = stop + 1;
    }
    return std::text::base64::decode(b64);
}

fn main() {
    let spki = pem_der(text("@PUB@"));
    std::test::assert_eq_int(len(spki), 1974, "an ML-DSA-65 SPKI");
    // the 22-byte SPKI head, then the raw key
    let pk = std::bytes::slice(spki, 22, 1974);
    let line = std::str::trim(text("@SIG@"));
    std::test::assert(std::str::starts_with(line, "mldsa65:"), "the sidecar's prefix");
    let sig = std::hex::decode(line[8..len(line)]) or b"";
    std::test::assert_eq_int(len(sig), 3309, "an ML-DSA-65 signature");
    let rows = std::bytes::from_string(text("@ROWS@"));
    let ctx = std::bytes::from_string("hale fleet v1");
    let set = std::crypto::mldsa::ParamSet::D65;
    std::test::assert(std::crypto::mldsa::verify(set, pk, rows, ctx, sig), "the CLI's signature verifies");
    std::test::assert(
        !std::crypto::mldsa::verify(set, pk, rows, std::bytes::from_string(""), sig),
        "not under another context",
    );
    let changed = std::bytes::concat(rows, std::bytes::from_string(" "));
    std::test::assert(!std::crypto::mldsa::verify(set, pk, changed, ctx, sig), "not over changed rows");
}
"#;
