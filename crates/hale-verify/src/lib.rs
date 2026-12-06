//! Hale release signatures: ML-DSA-65 (FIPS 204, pure, hedged) over a
//! release artifact's exact bytes, under the context string
//! `hale release v1`.
//!
//! - Signature file: `<artifact>.sig` beside the artifact, one line,
//!   `mldsa65:<6618 hex>` (the 3309-byte signature) and a newline — the
//!   line a fleet signature is, under its own context. The prefix is the
//!   format's version; any other is a refusal.
//! - Public key: SPKI PEM (`PUBLIC KEY`), algorithm `id-ml-dsa-65`
//!   (2.16.840.1.101.3.4.3.18), the 1952-byte key as the BIT STRING:
//!   `release/pubkey` in the repository, published on the site at
//!   `https://hale-lang.org/release/pubkey` and as each release's
//!   `hale-release-pubkey.pem`.
//! - Private key (the `sign` feature): PKCS#8 PEM (`PRIVATE KEY`) holding
//!   the 32-byte seed ξ in RFC 9881's `seed` form — the files
//!   `hale fleet keygen` writes, so one key format runs through the
//!   toolchain. Only those exact DER shapes are read.
//! - Key id: the first 8 bytes of SHA-256 over the SPKI DER, hex.
//!
//! The ML-DSA-65 is PQClean's `clean` implementation the runtime's
//! `std::crypto::mldsa` links (build.rs), so a Hale program verifies a
//! release signature with
//! `std::crypto::mldsa::verify(ML-DSA-65, pk, bytes, "hale release v1", sig)`.

use std::fmt::Write as _;

/// The FIPS 204 § 5.2 context string every release signature is made and
/// verified under.
pub const CONTEXT: &[u8] = b"hale release v1";

/// A signature line's prefix: the algorithm, and the format's version.
pub const SIGNATURE_PREFIX: &str = "mldsa65:";

pub const PUBLIC_KEY_BYTES: usize = 1952;
pub const SIGNATURE_BYTES: usize = 3309;
pub const SEED_BYTES: usize = 32;
#[cfg(feature = "sign")]
const SECRET_KEY_BYTES: usize = 4032;

/// `id-ml-dsa-65`, 2.16.840.1.101.3.4.3.18, as a DER OBJECT IDENTIFIER.
#[cfg(feature = "sign")]
const OID: [u8; 11] = [
    0x06, 0x09, 0x60, 0x86, 0x48, 0x01, 0x65, 0x03, 0x04, 0x03, 0x12,
];

/// SubjectPublicKeyInfo up to the key: SEQUENCE (1970) { SEQUENCE (11)
/// { OID }, BIT STRING (1953) { 0 unused bits, … } }.
const SPKI_PREFIX: [u8; 22] = [
    0x30, 0x82, 0x07, 0xb2, 0x30, 0x0b, 0x06, 0x09, 0x60, 0x86, 0x48, 0x01, 0x65, 0x03, 0x04, 0x03,
    0x12, 0x03, 0x82, 0x07, 0xa1, 0x00,
];

/// OneAsymmetricKey up to the seed: SEQUENCE (52) { INTEGER 0,
/// SEQUENCE (11) { OID }, OCTET STRING (34) { [0] (32) seed } }.
#[cfg(feature = "sign")]
const PKCS8_PREFIX: [u8; 22] = [
    0x30, 0x34, 0x02, 0x01, 0x00, 0x30, 0x0b, 0x06, 0x09, 0x60, 0x86, 0x48, 0x01, 0x65, 0x03, 0x04,
    0x03, 0x12, 0x04, 0x22, 0x80, 0x20,
];

mod ffi {
    use std::os::raw::c_int;
    extern "C" {
        pub fn hale_verify_mldsa65_verify(
            sig: *const u8,
            siglen: usize,
            m: *const u8,
            mlen: usize,
            ctx: *const u8,
            ctxlen: usize,
            pk: *const u8,
        ) -> c_int;
        #[cfg(feature = "sign")]
        pub fn hale_verify_mldsa65_keypair(pk: *mut u8, sk: *mut u8, seed: *const u8) -> c_int;
        #[cfg(feature = "sign")]
        pub fn hale_verify_mldsa65_sign(
            sig: *mut u8,
            m: *const u8,
            mlen: usize,
            ctx: *const u8,
            ctxlen: usize,
            sk: *const u8,
            rnd: *const u8,
        ) -> c_int;
    }
}

/// ML-DSA.Verify (FIPS 204 § 5.3) of `sig` by the raw public key `pk` over
/// `m` under `ctx`: whether it holds. Wrong lengths, and a context over 255
/// bytes, do not.
pub fn verify_raw(pk: &[u8], m: &[u8], ctx: &[u8], sig: &[u8]) -> bool {
    if pk.len() != PUBLIC_KEY_BYTES || sig.len() != SIGNATURE_BYTES || ctx.len() > 255 {
        return false;
    }
    // SAFETY: the lengths are checked above and passed; the call only reads.
    unsafe {
        ffi::hale_verify_mldsa65_verify(
            sig.as_ptr(),
            sig.len(),
            m.as_ptr(),
            m.len(),
            ctx.as_ptr(),
            ctx.len(),
            pk.as_ptr(),
        ) == 0
    }
}

/// The release public key.
#[derive(Clone, PartialEq, Eq)]
pub struct PublicKey(Vec<u8>);

impl std::fmt::Debug for PublicKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "PublicKey({})", self.key_id())
    }
}

impl PublicKey {
    /// The key of an SPKI PEM (`-----BEGIN PUBLIC KEY-----`) holding an
    /// ML-DSA-65 public key, in exactly the shape the format writes.
    pub fn from_pem(text: &[u8]) -> Result<PublicKey, String> {
        let der = pem_der(text, "PUBLIC KEY").ok_or("not a PUBLIC KEY PEM")?;
        let raw = der
            .strip_prefix(&SPKI_PREFIX[..])
            .filter(|k| k.len() == PUBLIC_KEY_BYTES)
            .ok_or("a PUBLIC KEY PEM, but not an ML-DSA-65 SubjectPublicKeyInfo")?;
        Ok(PublicKey(raw.to_vec()))
    }

    /// The key of its raw 1952 bytes.
    pub fn from_raw(raw: &[u8]) -> Result<PublicKey, String> {
        if raw.len() != PUBLIC_KEY_BYTES {
            return Err(format!(
                "an ML-DSA-65 public key is {PUBLIC_KEY_BYTES} bytes, not {}",
                raw.len()
            ));
        }
        Ok(PublicKey(raw.to_vec()))
    }

    pub fn raw(&self) -> &[u8] {
        &self.0
    }

    /// The SubjectPublicKeyInfo DER.
    pub fn spki_der(&self) -> Vec<u8> {
        let mut der = SPKI_PREFIX.to_vec();
        der.extend_from_slice(&self.0);
        der
    }

    /// The SPKI PEM, as `release/pubkey` holds it.
    pub fn to_pem(&self) -> String {
        pem("PUBLIC KEY", &self.spki_der())
    }

    /// The first 8 bytes of SHA-256 over the SPKI DER, hex.
    pub fn key_id(&self) -> String {
        hex(&sha256(&self.spki_der())[..8])
    }

    /// Whether `sig_file` (a `.sig` file's contents) is this key's release
    /// signature over `bytes`: `Ok`, or why not.
    pub fn verify(&self, bytes: &[u8], sig_file: &[u8]) -> Result<(), String> {
        let sig = parse_signature(sig_file)?;
        if verify_raw(&self.0, bytes, CONTEXT, &sig) {
            Ok(())
        } else {
            Err(format!(
                "the signature does not verify: not made by the release key {} over these bytes under `{}`",
                self.key_id(),
                String::from_utf8_lossy(CONTEXT)
            ))
        }
    }
}

/// The signature bytes of a `.sig` file: one line, `mldsa65:<6618 hex>`,
/// a single trailing newline allowed (and a carriage return before it).
pub fn parse_signature(sig_file: &[u8]) -> Result<Vec<u8>, String> {
    let text = std::str::from_utf8(sig_file).map_err(|_| "the signature file is not text")?;
    let line = text.strip_suffix('\n').unwrap_or(text);
    let line = line.strip_suffix('\r').unwrap_or(line);
    if line.is_empty() {
        return Err("the signature file is empty".to_string());
    }
    if line.contains('\n') {
        return Err("the signature file is more than one line".to_string());
    }
    let Some(body) = line.strip_prefix(SIGNATURE_PREFIX) else {
        let shown: String = line.chars().take_while(|c| *c != ':').take(16).collect();
        return Err(if line.contains(':') {
            format!("a `{shown}:` signature, not `{SIGNATURE_PREFIX}`: a release signature is ML-DSA-65")
        } else {
            format!("not a signature line (`{SIGNATURE_PREFIX}<hex>`)")
        });
    };
    let sig = decode_hex(body).ok_or("the signature is not hex")?;
    if sig.len() != SIGNATURE_BYTES {
        return Err(format!(
            "an ML-DSA-65 signature is {SIGNATURE_BYTES} bytes, this one {}",
            sig.len()
        ));
    }
    Ok(sig)
}

/// A signature as its `.sig` file's line, newline included.
pub fn signature_line(sig: &[u8]) -> String {
    format!("{SIGNATURE_PREFIX}{}\n", hex(sig))
}

/// The DER inside a PEM block labelled `label`, or `None` when the text
/// holds no such block or its body is not base64.
fn pem_der(pem: &[u8], label: &str) -> Option<Vec<u8>> {
    let text = std::str::from_utf8(pem).ok()?;
    let begin = format!("-----BEGIN {label}-----");
    let end = format!("-----END {label}-----");
    let from = text.find(&begin)? + begin.len();
    let to = from + text[from..].find(&end)?;
    let body: String = text[from..to]
        .chars()
        .filter(|c| !c.is_ascii_whitespace())
        .collect();
    base64_decode(&body)
}

/// `der` as a PEM block: base64 in 64-column lines.
pub fn pem(label: &str, der: &[u8]) -> String {
    let b64 = base64_encode(der);
    let mut out = format!("-----BEGIN {label}-----\n");
    for chunk in b64.as_bytes().chunks(64) {
        out.push_str(std::str::from_utf8(chunk).expect("base64 is ASCII"));
        out.push('\n');
    }
    let _ = writeln!(out, "-----END {label}-----");
    out
}

const B64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

fn base64_encode(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b = [
            chunk[0],
            *chunk.get(1).unwrap_or(&0),
            *chunk.get(2).unwrap_or(&0),
        ];
        let n = (u32::from(b[0]) << 16) | (u32::from(b[1]) << 8) | u32::from(b[2]);
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(B64[((n >> (18 - 6 * i)) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

/// Standard base64 with padding; `None` for anything else.
fn base64_decode(s: &str) -> Option<Vec<u8>> {
    let s = s.as_bytes();
    if s.len() % 4 != 0 {
        return None;
    }
    let val = |c: u8| B64.iter().position(|&x| x == c).map(|p| p as u32);
    let mut out = Vec::with_capacity(s.len() / 4 * 3);
    for (i, quad) in s.chunks(4).enumerate() {
        let last = i == s.len() / 4 - 1;
        let pad = quad.iter().rev().take_while(|&&c| c == b'=').count();
        if pad > 2 || (pad > 0 && !last) {
            return None;
        }
        let mut n = 0u32;
        for &c in &quad[..4 - pad] {
            n = (n << 6) | val(c)?;
        }
        n <<= 6 * pad as u32;
        let bytes = [(n >> 16) as u8, (n >> 8) as u8, n as u8];
        out.extend_from_slice(&bytes[..3 - pad]);
    }
    Some(out)
}

pub fn hex(bytes: &[u8]) -> String {
    let mut s = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        let _ = write!(s, "{b:02x}");
    }
    s
}

pub fn decode_hex(s: &str) -> Option<Vec<u8>> {
    if s.len() % 2 != 0 || !s.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).ok())
        .collect()
}

/// SHA-256 (FIPS 180-4), for key ids and the `.sha256` files a release
/// carries; dependency-free, so the verifier stays a static binary of std.
pub fn sha256(data: &[u8]) -> [u8; 32] {
    const K: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4,
        0xab1c5ed5, 0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe,
        0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f,
        0x4a7484aa, 0x5cb0a9dc, 0x76f988da, 0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7,
        0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967, 0x27b70a85, 0x2e1b2138, 0x4d2c6dfc,
        0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85, 0xa2bfe8a1, 0xa81a664b,
        0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070, 0x19a4c116,
        0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
        0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7,
        0xc67178f2,
    ];
    let mut h: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
        0x5be0cd19,
    ];
    let bitlen = (data.len() as u64).wrapping_mul(8);
    let mut tail = data[data.len() - data.len() % 64..].to_vec();
    tail.push(0x80);
    while tail.len() % 64 != 56 {
        tail.push(0);
    }
    tail.extend_from_slice(&bitlen.to_be_bytes());
    let full = &data[..data.len() - data.len() % 64];
    for chunk in full.chunks(64).chain(tail.chunks(64)) {
        let mut w = [0u32; 64];
        for (i, word) in w.iter_mut().take(16).enumerate() {
            *word = u32::from_be_bytes(chunk[i * 4..i * 4 + 4].try_into().unwrap());
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }
        let (mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh) =
            (h[0], h[1], h[2], h[3], h[4], h[5], h[6], h[7]);
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let t1 = hh
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(K[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let t2 = s0.wrapping_add(maj);
            hh = g;
            g = f;
            f = e;
            e = d.wrapping_add(t1);
            d = c;
            c = b;
            b = a;
            a = t1.wrapping_add(t2);
        }
        for (x, y) in h.iter_mut().zip([a, b, c, d, e, f, g, hh]) {
            *x = x.wrapping_add(y);
        }
    }
    let mut out = [0u8; 32];
    for (i, word) in h.iter().enumerate() {
        out[i * 4..i * 4 + 4].copy_from_slice(&word.to_be_bytes());
    }
    out
}

/// Key generation and signing: CI's signer and the operator's key
/// generator (`hale-release-sign`), never the shipped verifier.
#[cfg(feature = "sign")]
pub mod sign {
    use super::*;

    /// A release signing key: its 32-byte seed ξ.
    pub struct SecretKey([u8; SEED_BYTES]);

    impl std::fmt::Debug for SecretKey {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            write!(f, "SecretKey(of {})", self.public_key().key_id())
        }
    }

    impl Drop for SecretKey {
        fn drop(&mut self) {
            wipe(&mut self.0);
        }
    }

    impl SecretKey {
        /// A fresh key, its seed from the operating system's generator.
        pub fn generate() -> Result<SecretKey, String> {
            let mut seed = [0u8; SEED_BYTES];
            os_random(&mut seed)?;
            Ok(SecretKey(seed))
        }

        pub fn from_seed(seed: [u8; SEED_BYTES]) -> SecretKey {
            SecretKey(seed)
        }

        /// The key of a PKCS#8 PEM in RFC 9881's 32-byte `seed` form
        /// (what `to_pem` and `hale fleet keygen` write).
        pub fn from_pem(text: &[u8]) -> Result<SecretKey, String> {
            let mut der = pem_der(text, "PRIVATE KEY").ok_or("not a PRIVATE KEY PEM")?;
            let ml = der[..der.len().min(32)]
                .windows(OID.len())
                .any(|w| w == OID);
            let seed = der
                .strip_prefix(&PKCS8_PREFIX[..])
                .filter(|s| s.len() == SEED_BYTES)
                .map(|s| {
                    let mut a = [0u8; SEED_BYTES];
                    a.copy_from_slice(s);
                    a
                });
            wipe(&mut der);
            match seed {
                Some(s) => Ok(SecretKey(s)),
                None if ml => Err(
                    "an ML-DSA-65 private key not in the 32-byte seed form (RFC 9881 `seed`)"
                        .to_string(),
                ),
                None => Err("not an ML-DSA-65 private key".to_string()),
            }
        }

        /// The PKCS#8 PEM, seed form.
        pub fn to_pem(&self) -> String {
            let mut der = PKCS8_PREFIX.to_vec();
            der.extend_from_slice(&self.0);
            let p = pem("PRIVATE KEY", &der);
            wipe(&mut der);
            p
        }

        fn expanded(&self) -> (Vec<u8>, Vec<u8>) {
            let mut pk = vec![0u8; PUBLIC_KEY_BYTES];
            let mut sk = vec![0u8; SECRET_KEY_BYTES];
            // SAFETY: the buffers are the set's sizes and the seed 32 bytes;
            // PQClean's keypair writes exactly pk and sk and reads 32 seed
            // bytes through the glue's randombytes.
            let rc = unsafe {
                ffi::hale_verify_mldsa65_keypair(pk.as_mut_ptr(), sk.as_mut_ptr(), self.0.as_ptr())
            };
            assert_eq!(rc, 0, "ML-DSA-65 key generation cannot fail");
            (pk, sk)
        }

        pub fn public_key(&self) -> PublicKey {
            let (pk, mut sk) = self.expanded();
            wipe(&mut sk);
            PublicKey(pk)
        }

        /// ML-DSA.Sign over `m` under `ctx` with the signing randomness
        /// `rnd` (32 zero bytes is the deterministic variant).
        pub fn sign_raw(&self, m: &[u8], ctx: &[u8], rnd: &[u8; 32]) -> Result<Vec<u8>, String> {
            if ctx.len() > 255 {
                return Err("a context string is at most 255 bytes".to_string());
            }
            let (_, mut sk) = self.expanded();
            let mut sig = vec![0u8; SIGNATURE_BYTES];
            // SAFETY: sig is the signature's size, sk the set's, rnd 32
            // bytes; every length is passed.
            let rc = unsafe {
                ffi::hale_verify_mldsa65_sign(
                    sig.as_mut_ptr(),
                    m.as_ptr(),
                    m.len(),
                    ctx.as_ptr(),
                    ctx.len(),
                    sk.as_ptr(),
                    rnd.as_ptr(),
                )
            };
            wipe(&mut sk);
            if rc != 0 {
                return Err("ML-DSA-65 signing failed".to_string());
            }
            Ok(sig)
        }

        /// The release signature over `bytes` as its `.sig` line: hedged
        /// (fresh randomness from the operating system), under `hale release v1`.
        pub fn sign_release(&self, bytes: &[u8]) -> Result<String, String> {
            let mut rnd = [0u8; 32];
            os_random(&mut rnd)?;
            let sig = self.sign_raw(bytes, CONTEXT, &rnd)?;
            Ok(signature_line(&sig))
        }
    }

    /// `n` bytes from the operating system's generator (`/dev/urandom`,
    /// Linux and macOS alike).
    fn os_random(out: &mut [u8]) -> Result<(), String> {
        use std::io::Read;
        std::fs::File::open("/dev/urandom")
            .and_then(|mut f| f.read_exact(out))
            .map_err(|e| format!("reading /dev/urandom: {e}"))
    }

    /// Zero secret bytes in a way the optimizer keeps.
    fn wipe(b: &mut [u8]) {
        for x in b.iter_mut() {
            // SAFETY: a valid, aligned &mut u8.
            unsafe { std::ptr::write_volatile(x, 0) };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn unhex(s: &str) -> Vec<u8> {
        decode_hex(s).expect("hex")
    }

    /// NIST ACVP `ML-DSA-sigVer-FIPS204`, vsId 42, ML-DSA-65, the external
    /// interface with no pre-hash: tcId 32 verifies, tcId 33 does not —
    /// the cases `tests/hale/crypto_mldsa_test.hl` holds the stdlib's
    /// `verify` to, so this build and the runtime's answer alike.
    #[test]
    fn verify_matches_the_nist_known_answers() {
        let text = include_str!("../testdata/acvp_mldsa65_sigver.txt");
        let mut seen = 0;
        for line in text
            .lines()
            .filter(|l| !l.starts_with('#') && !l.trim().is_empty())
        {
            let f: Vec<&str> = line.split_whitespace().collect();
            let (name, pk, msg, ctx, sig, passes) = (
                f[0],
                unhex(f[1]),
                unhex(f[2]),
                unhex(f[3]),
                unhex(f[4]),
                f[5] == "true",
            );
            assert_eq!(verify_raw(&pk, &msg, &ctx, &sig), passes, "{name}");
            seen += 1;
        }
        assert_eq!(seen, 2);
    }

    #[test]
    fn sha256_and_base64_are_the_standard_ones() {
        assert_eq!(
            hex(&sha256(b"")),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            hex(&sha256(b"abc")),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        let long = vec![b'a'; 1_000];
        assert_eq!(
            hex(&sha256(&long)),
            "41edece42d63e8d9bf515a9ba6932e1c20cbc9f5a5d134645adb5db1b9737ea3"
        );
        for s in [&b""[..], b"f", b"fo", b"foo", b"foob", b"fooba", b"foobar"] {
            assert_eq!(base64_decode(&base64_encode(s)).as_deref(), Some(s));
        }
        assert_eq!(base64_encode(b"foobar"), "Zm9vYmFy");
        assert_eq!(base64_encode(b"fo"), "Zm8=");
        assert!(base64_decode("Zm8=Zm8=").is_none());
        assert!(base64_decode("Zm8").is_none());
    }

    #[test]
    fn a_signature_line_is_mldsa65_hex_only() {
        let sig = vec![7u8; SIGNATURE_BYTES];
        let line = signature_line(&sig);
        assert_eq!(parse_signature(line.as_bytes()).unwrap(), sig);
        assert_eq!(parse_signature(line.trim_end().as_bytes()).unwrap(), sig);
        assert_eq!(
            parse_signature(format!("{}\r\n", line.trim_end()).as_bytes()).unwrap(),
            sig
        );
        assert!(parse_signature(b"").unwrap_err().contains("empty"));
        assert!(
            parse_signature(format!("es256:{}", hex(&[0u8; 64])).as_bytes())
                .unwrap_err()
                .contains("`es256:`")
        );
        assert!(parse_signature(b"just text")
            .unwrap_err()
            .contains("not a signature line"));
        assert!(parse_signature(b"mldsa65:zz")
            .unwrap_err()
            .contains("not hex"));
        assert!(parse_signature(b"mldsa65:0011")
            .unwrap_err()
            .contains("3309 bytes, this one 2"));
        assert!(parse_signature(format!("{line}{line}").as_bytes())
            .unwrap_err()
            .contains("more than one line"));
        assert!(parse_signature(&[0xff, 0xfe])
            .unwrap_err()
            .contains("not text"));
    }

    #[test]
    fn a_public_key_is_an_mldsa65_spki_pem() {
        let pk = PublicKey::from_raw(&[3u8; PUBLIC_KEY_BYTES]).unwrap();
        let pem = pk.to_pem();
        assert!(pem.starts_with("-----BEGIN PUBLIC KEY-----\n"));
        assert_eq!(PublicKey::from_pem(pem.as_bytes()).unwrap(), pk);
        assert_eq!(pk.spki_der().len(), 1974);
        assert_eq!(pk.key_id().len(), 16);
        // an EC P-256 SPKI is a PUBLIC KEY, but not this one
        let ec = "-----BEGIN PUBLIC KEY-----\nMFkwEwYHKoZIzj0CAQYIKoZIzj0DAQcDQgAEAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA\n-----END PUBLIC KEY-----\n";
        assert!(PublicKey::from_pem(ec.as_bytes())
            .unwrap_err()
            .contains("not an ML-DSA-65"));
        assert!(PublicKey::from_pem(b"hello")
            .unwrap_err()
            .contains("not a PUBLIC KEY PEM"));
        assert!(PublicKey::from_raw(&[0u8; 10]).is_err());
    }

    #[cfg(feature = "sign")]
    mod signing {
        use super::super::sign::SecretKey;
        use super::super::*;
        use super::unhex;

        /// NIST ACVP `ML-DSA-keyGen-FIPS204`, vsId 42, tcId 26 (ML-DSA-65):
        /// the public key of a seed, by the SHA-256 of NIST's expected value
        /// (the case the stdlib's and the fleet signer's tests hold).
        #[test]
        fn keygen_matches_the_nist_known_answer() {
            let mut seed = [0u8; 32];
            seed.copy_from_slice(&unhex(
                "89fa68c4fb91ef4b99881feec9c101b9b58387d20ac49067fcd0948ee63abdf7",
            ));
            let pk = SecretKey::from_seed(seed).public_key();
            assert_eq!(
                hex(&sha256(pk.raw())),
                "2e1ce7bf4fa9e8fe95222ee73e72656b3fda0c15b5f0fc0f5906f4a20254c9e7"
            );
        }

        #[test]
        fn a_release_signature_round_trips_and_refuses_tampering() {
            let key = SecretKey::generate().unwrap();
            let pk = key.public_key();
            let bytes = b"hale-v0.40.0-x86_64-unknown-linux-gnu.tar.gz bytes";
            let line = key.sign_release(bytes).unwrap();
            assert!(
                line.starts_with("mldsa65:") && line.ends_with('\n') && line.len() == 8 + 6618 + 1
            );
            pk.verify(bytes, line.as_bytes()).unwrap();
            // hedged: a second signature differs, and verifies too
            let again = key.sign_release(bytes).unwrap();
            assert_ne!(line, again);
            pk.verify(bytes, again.as_bytes()).unwrap();
            // a flipped byte of the artifact
            let mut other = bytes.to_vec();
            other[3] ^= 1;
            assert!(pk
                .verify(&other, line.as_bytes())
                .unwrap_err()
                .contains("does not verify"));
            // a flipped bit of the signature
            let mut sig = parse_signature(line.as_bytes()).unwrap();
            sig[100] ^= 1;
            assert!(pk.verify(bytes, signature_line(&sig).as_bytes()).is_err());
            // another key
            let stranger = SecretKey::generate().unwrap().public_key();
            assert!(stranger.verify(bytes, line.as_bytes()).is_err());
            // another context: the fleet's, or none
            for ctx in [&b"hale fleet v1"[..], b""] {
                let s = key.sign_raw(bytes, ctx, &[0u8; 32]).unwrap();
                assert!(
                    pk.verify(bytes, signature_line(&s).as_bytes()).is_err(),
                    "{ctx:?}"
                );
                assert!(verify_raw(pk.raw(), bytes, ctx, &s));
            }
            // a malformed line
            assert!(pk.verify(bytes, b"mldsa65:00").is_err());
        }

        /// The release signature `tests/hale/crypto_mldsa_test.hl` holds
        /// `std::crypto::mldsa::verify` to under `hale release v1` (and
        /// refuses under the fleet's context): this signer's output,
        /// deterministic (seed 0x42 x 32, rnd 32 zero bytes), so the Hale
        /// test pins exactly what the signer writes.
        #[test]
        fn the_hale_interop_vector_is_this_signers() {
            let key = SecretKey::from_seed([0x42; 32]);
            let message = b"hale-v0.0.0-interop.tar.gz";
            let sig = key.sign_raw(message, CONTEXT, &[0u8; 32]).unwrap();
            let pk = key.public_key();
            pk.verify(message, signature_line(&sig).as_bytes()).unwrap();
            let hl = include_str!("../../../tests/hale/crypto_mldsa_test.hl");
            if std::env::var_os("HALE_VERIFY_PRINT_INTEROP").is_some() {
                println!(
                    "pk {}\nmessage {}\ncontext {}\nsig {}",
                    hex(pk.raw()),
                    hex(message),
                    hex(CONTEXT),
                    hex(&sig)
                );
            }
            for (what, h) in [
                ("public key", hex(pk.raw())),
                ("message", hex(message)),
                ("context", hex(CONTEXT)),
                ("signature", hex(&sig)),
            ] {
                assert!(
                    hl.contains(&format!("\"{h}\"")),
                    "tests/hale/crypto_mldsa_test.hl lacks the interop {what}"
                );
            }
        }

        #[test]
        fn the_private_key_round_trips_through_its_seed_pem() {
            let key = SecretKey::from_seed([9u8; 32]);
            let text = key.to_pem();
            assert!(text.starts_with("-----BEGIN PRIVATE KEY-----\n"));
            let back = SecretKey::from_pem(text.as_bytes()).unwrap();
            assert_eq!(back.public_key(), key.public_key());
            assert!(SecretKey::from_pem(key.public_key().to_pem().as_bytes()).is_err());
            // an expanded-form (or both-form) ML-DSA-65 PKCS#8 is named, not misread
            let mut der = PKCS8_PREFIX.to_vec();
            der[1] = 0x35;
            der.extend_from_slice(&[0u8; 33]);
            let expanded = pem("PRIVATE KEY", &der);
            assert!(SecretKey::from_pem(expanded.as_bytes())
                .unwrap_err()
                .contains("seed form"));
        }
    }
}
