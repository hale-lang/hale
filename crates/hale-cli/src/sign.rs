//! GH #408 Phase 7 — signed fleet components.
//!
//! A signature makes the certificate portable: `hale fleet check`
//! proves a composed world against artifacts it can read, and the
//! signature proves those artifacts are the ones some key-holder
//! meant. It certifies PROVENANCE AND INTEGRITY, never behavior —
//! the artifact never claims a message will arrive, and the
//! signature never claims the code is good.
//!
//! Two schemes, each one the stdlib also speaks, so a Hale program — a
//! supervisor, a deploy gate — verifies the same sidecar with the
//! language's own `std::crypto`:
//!
//! - **ML-DSA-65** (FIPS 204, pure, hedged), the default for a new key:
//!   `std::crypto::mldsa::verify(ParamSet::D65, pk, rows, context, sig)`
//!   with the context [`MLDSA65_CONTEXT`]. The CLI compiles the same
//!   vendored PQClean sources the runtime links (`build.rs`,
//!   `src/fleet_mldsa65.c`), not OpenSSL's, which the toolchain's
//!   supported OpenSSL (3.0) does not carry.
//! - **ES256** (ECDSA P-256 over SHA-256), through OpenSSL:
//!   `std::crypto::ecdsa_p256_verify`, raw `r‖s` 64-byte signatures.
//!   Kept for the keys and signatures that exist; `hale fleet keygen
//!   --alg es256` still makes one.
//!
//! A signature covers a fleet's `deployment` rows: the EXACT BYTES
//! `hale fleet export <seed>` writes (its instances, their seeds,
//! hosts and component shape hashes, the derived routes, the claims).
//! That is sound because the rows re-derive byte for byte from the same
//! source, and a changed component moves its shape hash. Nothing here
//! signs a digest.
//!
//! Signature format: `fleet.sig` in the fleet seed's directory, one
//! line, `mldsa65:<6618 hex>` (the 3309-byte signature) or
//! `es256:<128 hex>`. The prefix is the format's version and names the
//! algorithm; a signature is checked only against trusted keys of its
//! own algorithm, and an unknown prefix is a refusal, not a skip.
//!
//! Key files are the standard ones, so other tools read them:
//!
//! - ML-DSA-65 private key: PKCS#8 PEM (`PRIVATE KEY`) holding the
//!   32-byte seed ξ in RFC 9881's `seed` form, algorithm
//!   `id-ml-dsa-65` (2.16.840.1.101.3.4.3.18), no parameters;
//!   public key: SPKI PEM (`PUBLIC KEY`), the same algorithm, the
//!   1952-byte key as the BIT STRING. Both are written as fixed DER
//!   prefixes (`MLDSA65_PKCS8_PREFIX`, `MLDSA65_SPKI_PREFIX`), and
//!   only those exact shapes are read.
//! - ES256: PKCS#8 / SEC1 private PEM and SPKI public PEM, OpenSSL's.
//!
//! A key_id is the first 8 bytes of SHA-256 over the SPKI DER, hex,
//! for either kind.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use openssl::bn::BigNum;
use openssl::ec::{EcGroup, EcKey};
use openssl::ecdsa::EcdsaSig;
use openssl::nid::Nid;
use openssl::pkey::{PKey, Public};
use openssl::sha::sha256;

const ES256_PREFIX: &str = "es256:";
const MLDSA65_PREFIX: &str = "mldsa65:";

/// The FIPS 204 § 5.2 context string every fleet ML-DSA-65 signature is
/// made and verified under. A Hale verifier passes the same bytes:
/// `std::bytes::from_string("hale fleet v1")`.
pub const MLDSA65_CONTEXT: &[u8] = b"hale fleet v1";

const MLDSA65_PK: usize = 1952;
const MLDSA65_SK: usize = 4032;
const MLDSA65_SIG: usize = 3309;
const MLDSA65_SEED: usize = 32;

/// `id-ml-dsa-65`, 2.16.840.1.101.3.4.3.18, as a DER OBJECT IDENTIFIER.
const MLDSA65_OID: [u8; 11] =
    [0x06, 0x09, 0x60, 0x86, 0x48, 0x01, 0x65, 0x03, 0x04, 0x03, 0x12];

/// SubjectPublicKeyInfo up to the key: SEQUENCE (1970) { SEQUENCE (11)
/// { OID }, BIT STRING (1953) { 0 unused bits, … } }.
const MLDSA65_SPKI_PREFIX: [u8; 22] = [
    0x30, 0x82, 0x07, 0xb2, 0x30, 0x0b, 0x06, 0x09, 0x60, 0x86, 0x48, 0x01, 0x65, 0x03, 0x04,
    0x03, 0x12, 0x03, 0x82, 0x07, 0xa1, 0x00,
];

/// OneAsymmetricKey up to the seed: SEQUENCE (52) { INTEGER 0,
/// SEQUENCE (11) { OID }, OCTET STRING (34) { [0] (32) seed } }.
const MLDSA65_PKCS8_PREFIX: [u8; 22] = [
    0x30, 0x34, 0x02, 0x01, 0x00, 0x30, 0x0b, 0x06, 0x09, 0x60, 0x86, 0x48, 0x01, 0x65, 0x03,
    0x04, 0x03, 0x12, 0x04, 0x22, 0x80, 0x20,
];

/// A fleet key's algorithm: what `hale fleet keygen --alg` names and
/// what a signature's prefix spells.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Alg {
    MlDsa65,
    Es256,
}

impl Alg {
    /// `mldsa65` or `es256`, the spelling `--alg` takes and the prefix
    /// a signature line carries.
    pub fn name(self) -> &'static str {
        match self {
            Alg::MlDsa65 => "mldsa65",
            Alg::Es256 => "es256",
        }
    }

    pub fn parse(s: &str) -> Option<Alg> {
        match s {
            "mldsa65" => Some(Alg::MlDsa65),
            "es256" => Some(Alg::Es256),
            _ => None,
        }
    }
}

/// One trusted public key, of either algorithm.
pub enum TrustedKey {
    Es256(EcKey<Public>),
    /// The raw 1952-byte ML-DSA-65 public key.
    MlDsa65(Vec<u8>),
}

impl TrustedKey {
    pub fn alg(&self) -> Alg {
        match self {
            TrustedKey::Es256(_) => Alg::Es256,
            TrustedKey::MlDsa65(_) => Alg::MlDsa65,
        }
    }
}

/// The trust roots one composition verifies against. Loaded once,
/// up front, so a bad key file is its own error at the boundary
/// rather than surfacing as a spurious per-component refusal.
pub struct Trust {
    /// `(key_id, key)` — key_id is the first 8 bytes of
    /// SHA-256(SPKI DER), hex. Identity of the KEY, so a rotated
    /// key changes the id even when the file path stays put.
    pub keys: Vec<(String, TrustedKey)>,
}

impl Trust {
    pub fn is_empty(&self) -> bool {
        self.keys.is_empty()
    }

    /// Load trusted public keys (SPKI PEM, ML-DSA-65 or EC P-256).
    /// Every path must load — a trust root that fails to parse is a
    /// configuration error, and skipping it would silently narrow the
    /// trusted set.
    pub fn load(paths: &[PathBuf]) -> Result<Trust, String> {
        let mut keys = Vec::new();
        for p in paths {
            let pem = std::fs::read(p)
                .map_err(|e| format!("trust key {}: {}", p.display(), e))?;
            if let Some(der) = pem_der(&pem, "PUBLIC KEY") {
                if let Some(pk) = der.strip_prefix(&MLDSA65_SPKI_PREFIX[..]) {
                    if pk.len() != MLDSA65_PK {
                        return Err(format!(
                            "trust key {}: an ML-DSA-65 public key is {} bytes, this one {}",
                            p.display(),
                            MLDSA65_PK,
                            pk.len()
                        ));
                    }
                    keys.push((hex(&sha256(&der)[..8]), TrustedKey::MlDsa65(pk.to_vec())));
                    continue;
                }
            }
            let pkey = PKey::public_key_from_pem(&pem).map_err(|e| {
                format!(
                    "trust key {}: not an ML-DSA-65 or EC P-256 public key PEM: {}",
                    p.display(),
                    e
                )
            })?;
            let ec = pkey.ec_key().map_err(|_| {
                format!(
                    "trust key {}: neither an ML-DSA-65 nor an EC key — fleet \
                     signatures are ML-DSA-65 or ES256 (P-256), matching std::crypto",
                    p.display()
                )
            })?;
            p256(&ec, &format!("trust key {}", p.display()))?;
            keys.push((key_id(&pkey)?, TrustedKey::Es256(ec)));
        }
        Ok(Trust { keys })
    }

    /// Verify `bytes` against the sidecar signature at `sig_path`.
    /// Returns the key_id that verified. Every failure names what
    /// was checked — absence, format, and mismatch are three
    /// different repairs.
    pub fn verify(
        &self,
        bytes: &[u8],
        sig_path: &Path,
    ) -> Result<String, String> {
        let raw = std::fs::read_to_string(sig_path).map_err(|_| {
            format!(
                "no signature at {} — trust roots are declared, so \
                 unsigned rows are not admissible (`hale fleet sign <seed> \
                 --key <priv.pem>`)",
                sig_path.display()
            )
        })?;
        let line = raw.trim();
        let (alg, hex) = if let Some(h) = line.strip_prefix(MLDSA65_PREFIX) {
            (Alg::MlDsa65, h)
        } else if let Some(h) = line.strip_prefix(ES256_PREFIX) {
            (Alg::Es256, h)
        } else {
            return Err(format!(
                "{}: unrecognized signature format (expected \
                 `{}<hex>` or `{}<hex>`)",
                sig_path.display(),
                MLDSA65_PREFIX,
                ES256_PREFIX
            ));
        };
        let sig = decode_hex(hex).ok_or_else(|| {
            format!("{}: signature is not valid hex", sig_path.display())
        })?;
        let want = match alg {
            Alg::MlDsa65 => MLDSA65_SIG,
            Alg::Es256 => 64,
        };
        if sig.len() != want {
            return Err(format!(
                "{}: signature is {} bytes, {} is {}",
                sig_path.display(),
                sig.len(),
                match alg {
                    Alg::MlDsa65 => "an ML-DSA-65 signature",
                    Alg::Es256 => "ES256 raw r‖s",
                },
                want
            ));
        }
        let of_alg = self.keys.iter().filter(|(_, k)| k.alg() == alg).count();
        if of_alg == 0 {
            return Err(format!(
                "{}: an {} signature does not verify under any of the {} \
                 trusted key(s): none of them is an {} key, and a signature \
                 is checked only against keys of its own algorithm",
                sig_path.display(),
                alg.name(),
                self.keys.len(),
                alg.name()
            ));
        }
        let verified = match alg {
            Alg::MlDsa65 => self.keys.iter().find(|(_, k)| match k {
                TrustedKey::MlDsa65(pk) => mldsa65::verify(pk, bytes, &sig),
                TrustedKey::Es256(_) => false,
            }),
            Alg::Es256 => {
                let digest = sha256(bytes);
                let r = BigNum::from_slice(&sig[..32]).map_err(es)?;
                let s = BigNum::from_slice(&sig[32..]).map_err(es)?;
                let esig = EcdsaSig::from_private_components(r, s).map_err(es)?;
                self.keys.iter().find(|(_, k)| match k {
                    TrustedKey::Es256(key) => esig.verify(&digest, key).unwrap_or(false),
                    TrustedKey::MlDsa65(_) => false,
                })
            }
        };
        if let Some((id, _)) = verified {
            return Ok(id.clone());
        }
        Err(format!(
            "{}: signature does not verify under any of the {} trusted \
             {} key(s) — either the rows changed after signing (a \
             component, a route, a claim) or the signer is not in the \
             trust set",
            sig_path.display(),
            of_alg,
            alg.name()
        ))
    }
}

/// `hale fleet keygen <prefix> [--alg mldsa65|es256]` — write
/// `<prefix>.pem` (PKCS#8 private, 0600) and `<prefix>.pub.pem` (SPKI
/// public). Returns the key_id for the operator to record.
pub fn keygen(prefix: &Path, alg: Alg) -> Result<String, String> {
    let priv_path = with_ext(prefix, "pem");
    let pub_path = with_ext(prefix, "pub.pem");
    match alg {
        Alg::MlDsa65 => {
            let mut seed = [0u8; MLDSA65_SEED];
            openssl::rand::rand_bytes(&mut seed).map_err(es)?;
            let pk = mldsa65::public_key(&seed);
            let mut pkcs8 = MLDSA65_PKCS8_PREFIX.to_vec();
            pkcs8.extend_from_slice(&seed);
            wipe(&mut seed);
            let pem = pem("PRIVATE KEY", &pkcs8);
            wipe(&mut pkcs8);
            write_private(&priv_path, pem.as_bytes())?;
            let spki = mldsa65_spki(&pk);
            std::fs::write(&pub_path, self::pem("PUBLIC KEY", &spki))
                .map_err(|e| format!("write {}: {}", pub_path.display(), e))?;
            Ok(hex(&sha256(&spki)[..8]))
        }
        Alg::Es256 => {
            let group =
                EcGroup::from_curve_name(Nid::X9_62_PRIME256V1).map_err(es)?;
            let ec = EcKey::generate(&group).map_err(es)?;
            let pkey = PKey::from_ec_key(ec).map_err(es)?;
            write_private(&priv_path, &pkey.private_key_to_pem_pkcs8().map_err(es)?)?;
            std::fs::write(&pub_path, pkey.public_key_to_pem().map_err(es)?)
                .map_err(|e| format!("write {}: {}", pub_path.display(), e))?;
            key_id(&pkey)
        }
    }
}

/// `hale fleet sign <fleet seed> --key <priv.pem>` — a detached
/// signature at `sig_path` over `bytes`, the fleet's `deployment` rows
/// as `hale fleet export` writes them. The key file names the
/// algorithm; the answer is it and the key_id.
pub fn sign(bytes: &[u8], sig_path: &Path, key_path: &Path) -> Result<(Alg, String), String> {
    let pem = std::fs::read(key_path)
        .map_err(|e| format!("read key {}: {}", key_path.display(), e))?;
    let (raw, alg, id) = if let Some(mut der) = pem_der(&pem, "PRIVATE KEY")
        .filter(|der| {
            // the algorithm identifier sits in the first few dozen bytes
            // of every PKCS#8 shape (seed, expanded key, both)
            der[..der.len().min(32)].windows(MLDSA65_OID.len()).any(|w| w == MLDSA65_OID)
        })
    {
        // an ML-DSA-65 PKCS#8: only the seed form keygen writes
        let Some(seed) = der
            .strip_prefix(&MLDSA65_PKCS8_PREFIX[..])
            .filter(|s| s.len() == MLDSA65_SEED)
        else {
            wipe(&mut der);
            return Err(format!(
                "{}: an ML-DSA-65 private key not in the 32-byte seed form \
                 (RFC 9881 `seed`), which is the one fleet signing reads",
                key_path.display()
            ));
        };
        let mut seed_arr = [0u8; MLDSA65_SEED];
        seed_arr.copy_from_slice(seed);
        wipe(&mut der);
        let mut rnd = [0u8; 32];
        openssl::rand::rand_bytes(&mut rnd).map_err(es)?;
        let (sig, pk) = mldsa65::sign(&seed_arr, bytes, &rnd)?;
        wipe(&mut seed_arr);
        (sig, Alg::MlDsa65, hex(&sha256(&mldsa65_spki(&pk))[..8]))
    } else {
        // PKCS#8 first (what keygen writes), SEC1 as the fallback —
        // both spellings are in spec/stdlib.md for std::crypto.
        let pkey = PKey::private_key_from_pem(&pem).map_err(|e| {
            format!("{}: not a private key PEM: {}", key_path.display(), e)
        })?;
        let ec = pkey.ec_key().map_err(|_| {
            format!(
                "{}: neither an ML-DSA-65 nor an EC key — fleet signatures \
                 are ML-DSA-65 or ES256 (P-256)",
                key_path.display()
            )
        })?;
        p256(&ec, &key_path.display().to_string())?;
        let digest = sha256(bytes);
        let esig = EcdsaSig::sign(&digest, &ec).map_err(es)?;
        let mut raw = vec![0u8; 64];
        let (r, s) = (esig.r().to_vec(), esig.s().to_vec());
        raw[32 - r.len()..32].copy_from_slice(&r);
        raw[64 - s.len()..].copy_from_slice(&s);
        (raw, Alg::Es256, key_id(&pkey)?)
    };

    let prefix = match alg {
        Alg::MlDsa65 => MLDSA65_PREFIX,
        Alg::Es256 => ES256_PREFIX,
    };
    let mut line = String::with_capacity(prefix.len() + raw.len() * 2 + 1);
    line.push_str(prefix);
    line.push_str(&hex(&raw));
    line.push('\n');
    std::fs::write(sig_path, line)
        .map_err(|e| format!("write {}: {}", sig_path.display(), e))?;
    Ok((alg, id))
}

/// ML-DSA-65 over the vendored PQClean `clean` sources (`build.rs` and
/// `src/fleet_mldsa65.c`), the same code `std::crypto::mldsa` links.
mod mldsa65 {
    use super::{wipe, MLDSA65_CONTEXT, MLDSA65_PK, MLDSA65_SEED, MLDSA65_SIG, MLDSA65_SK};
    use std::os::raw::c_int;

    extern "C" {
        fn hale_fleet_mldsa65_keypair(pk: *mut u8, sk: *mut u8, seed: *const u8) -> c_int;
        fn hale_fleet_mldsa65_sign(
            sig: *mut u8,
            m: *const u8,
            mlen: usize,
            ctx: *const u8,
            ctxlen: usize,
            sk: *const u8,
            rnd: *const u8,
        ) -> c_int;
        fn hale_fleet_mldsa65_verify(
            sig: *const u8,
            siglen: usize,
            m: *const u8,
            mlen: usize,
            ctx: *const u8,
            ctxlen: usize,
            pk: *const u8,
        ) -> c_int;
    }

    /// `ML-DSA.KeyGen_internal(ξ)`: the public key and the expanded
    /// signing key of a 32-byte seed.
    pub(super) fn keypair(seed: &[u8; MLDSA65_SEED]) -> (Vec<u8>, Vec<u8>) {
        let mut pk = vec![0u8; MLDSA65_PK];
        let mut sk = vec![0u8; MLDSA65_SK];
        // SAFETY: the buffers are the set's sizes and the seed 32 bytes;
        // PQClean's keypair writes exactly pk and sk and reads 32 seed
        // bytes through the glue's randombytes.
        let rc = unsafe { hale_fleet_mldsa65_keypair(pk.as_mut_ptr(), sk.as_mut_ptr(), seed.as_ptr()) };
        assert_eq!(rc, 0, "ML-DSA-65 key generation cannot fail");
        (pk, sk)
    }

    pub(super) fn public_key(seed: &[u8; MLDSA65_SEED]) -> Vec<u8> {
        let (pk, mut sk) = keypair(seed);
        wipe(&mut sk);
        pk
    }

    /// The hedged signature over `m` under the fleet context, and the
    /// signer's public key.
    pub(super) fn sign(
        seed: &[u8; MLDSA65_SEED],
        m: &[u8],
        rnd: &[u8; 32],
    ) -> Result<(Vec<u8>, Vec<u8>), String> {
        let (pk, mut sk) = keypair(seed);
        let mut sig = vec![0u8; MLDSA65_SIG];
        // SAFETY: sig is the signature's size, sk the set's, the context
        // under 255 bytes, rnd 32 bytes; every length is passed.
        let rc = unsafe {
            hale_fleet_mldsa65_sign(
                sig.as_mut_ptr(),
                m.as_ptr(),
                m.len(),
                MLDSA65_CONTEXT.as_ptr(),
                MLDSA65_CONTEXT.len(),
                sk.as_ptr(),
                rnd.as_ptr(),
            )
        };
        wipe(&mut sk);
        if rc != 0 {
            return Err("ML-DSA-65 signing failed".to_string());
        }
        Ok((sig, pk))
    }

    pub(super) fn verify(pk: &[u8], m: &[u8], sig: &[u8]) -> bool {
        if pk.len() != MLDSA65_PK || sig.len() != MLDSA65_SIG {
            return false;
        }
        // SAFETY: lengths checked above and passed; the call only reads.
        unsafe {
            hale_fleet_mldsa65_verify(
                sig.as_ptr(),
                sig.len(),
                m.as_ptr(),
                m.len(),
                MLDSA65_CONTEXT.as_ptr(),
                MLDSA65_CONTEXT.len(),
                pk.as_ptr(),
            ) == 0
        }
    }
}

/// The SPKI DER of a raw ML-DSA-65 public key.
fn mldsa65_spki(pk: &[u8]) -> Vec<u8> {
    let mut der = MLDSA65_SPKI_PREFIX.to_vec();
    der.extend_from_slice(pk);
    der
}

/// The DER inside a PEM block labelled `label`, or `None` when the text
/// holds no such block or its body is not base64.
fn pem_der(pem: &[u8], label: &str) -> Option<Vec<u8>> {
    let text = std::str::from_utf8(pem).ok()?;
    let begin = format!("-----BEGIN {label}-----");
    let end = format!("-----END {label}-----");
    let from = text.find(&begin)? + begin.len();
    let to = from + text[from..].find(&end)?;
    let body: String = text[from..to].chars().filter(|c| !c.is_ascii_whitespace()).collect();
    openssl::base64::decode_block(&body).ok()
}

/// `der` as a PEM block: base64 in 64-column lines.
fn pem(label: &str, der: &[u8]) -> String {
    let b64 = openssl::base64::encode_block(der);
    let mut out = format!("-----BEGIN {label}-----\n");
    for chunk in b64.as_bytes().chunks(64) {
        out.push_str(std::str::from_utf8(chunk).expect("base64 is ASCII"));
        out.push('\n');
    }
    let _ = writeln!(out, "-----END {label}-----");
    out
}

/// Zero secret bytes in a way the optimizer keeps.
fn wipe(b: &mut [u8]) {
    for x in b.iter_mut() {
        // SAFETY: a valid, aligned &mut u8.
        unsafe { std::ptr::write_volatile(x, 0) };
    }
}

/// First 8 bytes of SHA-256 over the SPKI DER, hex. Key identity,
/// not file identity: rotating the key changes the id even if the
/// path stays put.
fn key_id<T: openssl::pkey::HasPublic>(
    pkey: &PKey<T>,
) -> Result<String, String> {
    let der = pkey.public_key_to_der().map_err(es)?;
    Ok(hex(&sha256(&der)[..8]))
}

fn with_ext(prefix: &Path, ext: &str) -> PathBuf {
    let mut s = prefix.as_os_str().to_os_string();
    s.push(".");
    s.push(ext);
    PathBuf::from(s)
}

#[cfg(unix)]
fn write_private(path: &Path, pem: &[u8]) -> Result<(), String> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    let mut f = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)
        .map_err(|e| format!("write {}: {}", path.display(), e))?;
    f.write_all(pem)
        .map_err(|e| format!("write {}: {}", path.display(), e))
}

#[cfg(not(unix))]
fn write_private(path: &Path, pem: &[u8]) -> Result<(), String> {
    std::fs::write(path, pem)
        .map_err(|e| format!("write {}: {}", path.display(), e))
}

/// ES256 is ECDSA over P-256 alone: an EC key on any other curve
/// (secp256k1, P-384, ...) is refused rather than classified as ES256,
/// where it would verify under its own curve while the sidecar says
/// P-256, and where a wider curve's scalars do not fit the 64-byte
/// `r || s` the format writes.
fn p256<T: openssl::pkey::HasParams>(ec: &EcKey<T>, what: &str) -> Result<(), String> {
    match ec.group().curve_name() {
        Some(Nid::X9_62_PRIME256V1) => Ok(()),
        other => Err(format!(
            "{what}: an EC key on {}, not P-256 — ES256 is ECDSA over P-256 alone",
            other.and_then(|n| n.short_name().ok()).unwrap_or("an unnamed curve")
        )),
    }
}

fn hex(bytes: &[u8]) -> String {
    let mut s = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        let _ = write!(s, "{:02x}", b);
    }
    s
}

fn decode_hex(s: &str) -> Option<Vec<u8>> {
    if s.len() % 2 != 0 || !s.is_ascii() {
        return None;
    }
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).ok())
        .collect()
}

fn es(e: openssl::error::ErrorStack) -> String {
    format!("openssl: {}", e)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn unhex(s: &str) -> Vec<u8> {
        decode_hex(s).expect("hex")
    }

    /// NIST ACVP `ML-DSA-keyGen-FIPS204`, vsId 42, ML-DSA-65 — the same
    /// case `tests/hale/crypto_mldsa_test.hl` holds the stdlib's
    /// `keygen_from_seed` to, so the CLI's PQClean build and the
    /// runtime's answer one public key for one seed.
    #[test]
    fn mldsa65_keygen_matches_the_nist_known_answer() {
        // tcId 26: (seed ξ, SHA-256 of the expected public key)
        let (seed, pk_sha256) = (
            "89fa68c4fb91ef4b99881feec9c101b9b58387d20ac49067fcd0948ee63abdf7",
            "2e1ce7bf4fa9e8fe95222ee73e72656b3fda0c15b5f0fc0f5906f4a20254c9e7",
        );
        let mut s = [0u8; 32];
        s.copy_from_slice(&unhex(seed));
        let pk = mldsa65::public_key(&s);
        assert_eq!(pk.len(), MLDSA65_PK);
        assert_eq!(hex(&sha256(&pk)), pk_sha256);
    }

    #[test]
    fn mldsa65_signs_and_verifies_under_the_fleet_context_only() {
        let seed = [7u8; 32];
        let (sig, pk) = mldsa65::sign(&seed, b"rows", &[0u8; 32]).expect("sign");
        assert_eq!(sig.len(), MLDSA65_SIG);
        assert!(mldsa65::verify(&pk, b"rows", &sig));
        assert!(!mldsa65::verify(&pk, b"rowz", &sig));
        let mut bad = sig.clone();
        bad[100] ^= 1;
        assert!(!mldsa65::verify(&pk, b"rows", &bad));
    }

    #[test]
    fn the_key_files_round_trip_through_pem() {
        let pk = mldsa65::public_key(&[1u8; 32]);
        let spki = mldsa65_spki(&pk);
        assert_eq!(spki.len(), 1974);
        let text = pem("PUBLIC KEY", &spki);
        assert_eq!(pem_der(text.as_bytes(), "PUBLIC KEY").as_deref(), Some(&spki[..]));
        assert!(pem_der(text.as_bytes(), "PRIVATE KEY").is_none());
        let mut pkcs8 = MLDSA65_PKCS8_PREFIX.to_vec();
        pkcs8.extend_from_slice(&[1u8; 32]);
        assert_eq!(pkcs8.len(), 2 + 0x34);
    }
}

