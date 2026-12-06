# Hashing, encoding & randomness

Hale provides cryptographic digests, HMAC authentication, authenticated encryption (XChaCha20-Poly1305), key derivation (HKDF-SHA256, Argon2id), key agreement (X25519), digital signatures (ECDSA P-256, RSA-PSS, Ed25519 and secp256k1), hex and Base64 codecs, and random number generation across `std::crypto`, `std::hex`, `std::text::base64`, `std::os`, and `std::rand`. The contract for the keyed primitives, with the rule that every algorithm choice is named in data, is [spec/crypto.md](https://github.com/hale-lang/hale/blob/main/spec/crypto.md).

```hale
fn main() {
    let data = std::bytes::from_string("hello");
    let key  = std::bytes::from_string("secret");

    let digest = std::crypto::sha256(data);            // 32 Bytes
    let tag    = std::crypto::hmac_sha256(key, data);  // 32 Bytes

    println(std::hex::encode(digest));                 // 64 lowercase hex digits
    println(std::text::base64::encode(tag));           // padded Base64 string
}
```

---

## API Reference

| Function / Type | Signature | Description |
|---|---|---|
| `std::crypto::sha256` | `fn(Bytes) -> Bytes` | 32-byte SHA-256 digest (built-in, no OpenSSL dependency) |
| `std::crypto::Sha256` | `Sha256 { }`: `update(Bytes)`, `finish() -> Bytes` | SHA-256 fed in pieces: the same 32 bytes as `sha256` of the pieces joined, holding a fixed 112-byte state |
| `std::crypto::sha256_file` | `fn(String) -> Bytes fallible(IoError)` | 32-byte SHA-256 of a file, read 1 MiB at a time |
| `std::crypto::sha512` | `fn(Bytes) -> Bytes` | 64-byte SHA-512 digest (built-in, no OpenSSL dependency) |
| `std::crypto::sha1` | `fn(Bytes) -> Bytes` | 20-byte SHA-1 digest for legacy protocol interop (built-in) |
| `std::crypto::hmac_sha256` | `fn(Bytes, Bytes) -> Bytes` | 32-byte HMAC-SHA256 authentication tag (`(key, data)`) |
| `std::crypto::hmac_sha384` | `fn(Bytes, Bytes) -> Bytes` | 48-byte HMAC-SHA384 authentication tag (`(key, data)`) |
| `std::crypto::hmac_sha512` | `fn(Bytes, Bytes) -> Bytes` | 64-byte HMAC-SHA512 authentication tag (`(key, data)`) |
| `std::crypto::keccak256` | `fn(Bytes) -> Bytes` | 32-byte Keccak-256 digest, Ethereum's (Keccak padding, not SHA3-256) |
| `std::crypto::crc32` | `fn(Bytes) -> Int` | IEEE 802.3 / zlib CRC-32 checksum |
| `std::crypto::blake2b` | `fn(Bytes) -> Bytes` | 64-byte BLAKE2b-512 digest (RFC 7693) |
| `std::crypto::blake2b_keyed` | `fn(Bytes, Bytes, Int) -> Bytes fallible(CryptoError)` | `(key, message, size)`: keyed BLAKE2b of 1 to 64 bytes (an empty key is the plain hash) |
| `std::crypto::constant_time_eq` | `fn(Bytes, Bytes) -> Bool` | Equality whose time depends on the lengths alone (compare tags and MACs with it) |
| `std::crypto::hkdf_sha256` | `fn(Bytes, Bytes, Bytes, Int) -> Bytes fallible(CryptoError)` | `(salt, ikm, info, length)`: HKDF-SHA256 (RFC 5869); also `hkdf_sha256_extract` / `hkdf_sha256_expand` |
| `std::crypto::argon2id` | `fn(Bytes, Bytes) -> Bytes fallible(CryptoError)` | `(password, salt)`: 32-byte Argon2id tag at RFC 9106's second recommended option (64 MiB, 3 passes, 4 lanes) |
| `std::crypto::argon2id_with` | `fn(Bytes, Bytes, Bytes, Bytes, Int, Int, Int, Int) -> Bytes fallible(CryptoError)` | `(password, salt, key, ad, memory_kib, passes, lanes, size)`: Argon2id with every parameter named |
| `std::crypto::aead::xchacha20poly1305::seal` | `fn(Key, Bytes, Bytes, Bytes) -> Bytes fallible(CryptoError)` | `(key, nonce24, plaintext, ad)` -> ciphertext followed by a 16-byte tag |
| `std::crypto::aead::xchacha20poly1305::open` | `fn(Key, Bytes, Bytes, Bytes) -> Bytes fallible(CryptoError)` | `(key, nonce24, sealed, ad)` -> plaintext; any tampering is a `CryptoError` |
| `std::crypto::aead::xchacha20poly1305::keygen` / `derive_key` | `fn() -> Key` / `fn(SharedSecret, Bytes, Bytes) -> Key`, both `fallible(CryptoError)` | A sealed 32-byte key, drawn at random or derived from an agreement |
| `std::crypto::aead::xchacha20poly1305::credential_key` | `fn(std::secret::Credential, Bytes, Bytes) -> Key fallible(CryptoError)` | `(credential, salt, info)` -> a sealed key derived (HKDF-SHA256) from a secret the vault holds, which the program never sees |
| `std::crypto::x25519::keygen` | `fn() -> (Bytes, SecretKey) fallible(CryptoError)` | A fresh X25519 pair: the 32-byte public key and the sealed secret key (also `keygen_from_seed`) |
| `std::crypto::x25519::agree` | `fn(SecretKey, Bytes) -> SharedSecret fallible(CryptoError)` | The sealed secret shared with a peer's public key (small-order keys refused) |
| `std::crypto::SharedSecret` | sealed: `derive(salt, info, length) -> Bytes`, `matches`, `equals` | A shared secret that leaves only as HKDF-derived key material |
| `std::crypto::ecdsa_p256_sign` | `fn(Bytes, Bytes) -> Bytes fallible(CryptoError)` | Signs `(pem_key, message)` using ECDSA P-256 + SHA-256 (`ES256`, 64-byte `r \|\| s`, OpenSSL) |
| `std::crypto::ecdsa_p256_verify` | `fn(Bytes, Bytes, Bytes) -> Bool` | Verifies `(pem_pubkey, message, sig)` for a 64-byte `ES256` signature |
| `std::crypto::ed25519_keypair` | `fn(Bytes) -> (Bytes, Bytes) fallible(CryptoError)` | Derives `(public: 32B, secret: 64B)` from a 32-byte seed (Monocypher, `wasm32`-compatible) |
| `std::crypto::ed25519_sign` | `fn(Bytes, Bytes) -> Bytes fallible(CryptoError)` | Deterministically signs `(secret_or_seed, message)` -> 64-byte Ed25519 signature |
| `std::crypto::ed25519_verify` | `fn(Bytes, Bytes, Bytes) -> Bool` | Verifies `(public, message, sig)` for a 64-byte Ed25519 signature |
| `std::crypto::rsa_pss_sha256_sign` | `fn(Bytes, Bytes) -> Bytes fallible(CryptoError)` | Signs `(pem_key, message)` with RSA-PSS, SHA-256, MGF1-SHA256, 32-byte salt (`PS256`, OpenSSL) |
| `std::crypto::rsa_pss_sha256_verify` | `fn(Bytes, Bytes, Bytes) -> Bool` | Verifies `(pem_pubkey, message, sig)` for an `rsa_pss_sha256_sign` signature |
| `std::crypto::secp256k1_public_key` | `fn(Bytes) -> Bytes fallible(CryptoError)` | The 65-byte uncompressed public key of a 32-byte secret key |
| `std::crypto::secp256k1_sign` | `fn(Bytes, Bytes) -> (Bytes, Bytes, Int) fallible(CryptoError)` | Signs `(secret, digest32)` -> `(r, s, recovery_id)`: RFC 6979 nonce, low `s` |
| `std::crypto::secp256k1_verify` | `fn(Bytes, Bytes, Bytes) -> Bool` | Verifies `(public, digest32, r \|\| s)`; a high `s` is `false` |
| `std::crypto::secp256k1_recover` | `fn(Bytes, Bytes, Bytes, Int) -> Bytes fallible(CryptoError)` | The 65-byte public key that signed `(digest32, r, s, recovery_id)` (`ecrecover`) |
| `std::crypto::mlkem::keygen` | `fn(ParamSet) -> (Bytes, DecapsKey) fallible(CryptoError)` | ML-KEM (FIPS 203) key pair: the encapsulation key, and the decapsulation key sealed |
| `std::crypto::mlkem::encaps` | `fn(ParamSet, Bytes) -> (Bytes, SharedSecret) fallible(CryptoError)` | A ciphertext for an encapsulation key, and the shared secret it carries, sealed |
| `std::crypto::mlkem::decaps` | `fn(DecapsKey, Bytes) -> SharedSecret fallible(CryptoError)` | The shared secret a ciphertext carries for the key |
| `std::crypto::mldsa::keygen` | `fn(ParamSet) -> (Bytes, SigningKey) fallible(CryptoError)` | ML-DSA (FIPS 204) key pair: the public key, and the signing key sealed |
| `std::crypto::mldsa::sign` | `fn(SigningKey, Bytes, Bytes) -> Bytes fallible(CryptoError)` | Hedged signature of `(message, context)` |
| `std::crypto::mldsa::verify` | `fn(ParamSet, Bytes, Bytes, Bytes, Bytes) -> Bool` | Verifies `(pk, message, context, signature)` |
| `std::crypto::hybrid::x25519_mlkem768::keygen` | `fn() -> (Bytes, DecapsKey) fallible(CryptoError)` | RFC 10024 X25519MLKEM768 key pair: the 1216-byte encapsulation key, and the decapsulation key sealed |
| `std::crypto::hybrid::x25519_mlkem768::encaps` | `fn(Bytes) -> (Bytes, SharedSecret) fallible(CryptoError)` | A 1120-byte ciphertext, and the 64-byte secret it carries, sealed |
| `std::crypto::hybrid::x25519_mlkem768::decaps` | `fn(DecapsKey, Bytes) -> SharedSecret fallible(CryptoError)` | The secret a ciphertext carries for the key |
| `std::crypto::hybrid::ed25519_mldsa65::sign` | `fn(SigningKey, Bytes) -> String fallible(CryptoError)` | Composite signature `hybrid:<ed25519 hex>.<ml-dsa-65 hex>` |
| `std::crypto::hybrid::ed25519_mldsa65::verify` | `fn(String, Bytes, String) -> Bool` | Verifies `(pk, message, signature)`: both halves must verify |
| `std::crypto::lms::hss_verify` | `fn(Bytes, Bytes, Bytes) -> Bool` | Verifies an HSS signature `(pk, message, signature)` (RFC 8554, SP 800-208) |
| `std::crypto::Profile` | `enum { Nist, Cnsa2 }`, `Profile::default()` | The program's parameter sets: `Nist` (default) is ML-KEM-768 + ML-DSA-65, `Cnsa2` ML-KEM-1024 + ML-DSA-87 |
| `std::hex::encode` | `fn(Bytes) -> String` | Encodes bytes as lowercase hexadecimal (`2` chars per byte) |
| `std::hex::decode` | `fn(String) -> Bytes fallible(ParseError)` | Strictly decodes hex string (case-insensitive, no `0x` or whitespace) |
| `std::hex::digit` | `fn(Int) -> Int` | Converts an ASCII hex byte to `0..15`, or `-1` if not a hex digit |
| `std::text::base64::encode` | `fn(Bytes) -> String` | Standard RFC 4648 Base64 encoding (`+/` alphabet, `=` padding) |
| `std::text::base64::decode` | `fn(String) -> Bytes` | Decodes standard padded Base64 (skips whitespace; returns `b""` on invalid input) |
| `std::text::base64::url_encode` | `fn(Bytes) -> String` | RFC 4648 §5 URL-safe Base64 encoding (`-_` alphabet, unpadded) |
| `std::os::getrandom` | `fn(Int) -> Bytes fallible(IoError)` | Cryptographically secure random bytes (CSPRNG) from the OS kernel |
| `std::rand::next_int` | `fn(Int) -> Int` | Fast, non-cryptographic random integer in `[0, n)` |
| `std::rand::Rng` | `Rng { seed: Int }` | Deterministic, isolated SplitMix64 PRNG (`range`, `next_int`, `next_float`) |

---

## Hashes, HMACs & Checksums (`std::crypto`)

Digest and MAC functions take `Bytes` and return `Bytes` (or `Int` for `crc32`). All hash, HMAC, and CRC functions are self-contained in the runtime with no external library dependencies and cannot fail:

```hale,fragment
let data = std::bytes::from_string("hello");
let key  = std::bytes::from_string("secret");

let digest    = std::crypto::sha256(data);            // 32 bytes
let tag       = std::crypto::hmac_sha256(key, data);  // 32 bytes
let sum       = std::crypto::crc32(data);             // Int (IEEE 802.3 / zlib)

let digest512 = std::crypto::sha512(data);            // 64 bytes
let tag512    = std::crypto::hmac_sha512(key, data);  // 64 bytes
let tag384    = std::crypto::hmac_sha384(key, data);  // 48 bytes
let eth_hash  = std::crypto::keccak256(data);         // 32 bytes
```

Use `sha256` / `hmac_sha256` (or `sha512` / `hmac_sha512`, `hmac_sha384` for APIs requiring those tags) for new code. `std::crypto::sha1` (20 bytes) is provided for legacy protocol interoperability.

`keccak256` is the original Keccak-256, the hash Ethereum uses for transaction hashes, addresses and `eth_sign`. It is **not** SHA3-256: FIPS 202 changed the padding byte from `0x01` to `0x06`, so the two answer differently for every input (`keccak256(b"")` is `c5d24601…5d85a470`, SHA3-256's is `a7ffc6f8…80f8434a`).

### Hashing a stream or a large file

`sha256(b)` needs all of `b` in memory. To verify a download against a pinned digest as it arrives, or a file larger than memory, feed a `std::crypto::Sha256` the pieces instead, or hash the file by its path:

```hale,fragment
let h = std::crypto::Sha256 { };
h.update(b"hello, ");
h.update(b"world");
let digest = h.finish();               // == std::crypto::sha256(b"hello, world")

let on_disk = std::crypto::sha256_file("/models/weights.bin") or raise;
```

- `update(piece)` absorbs any number of bytes, an empty piece included; the digest does not depend on how the input was split.
- `finish()` answers the 32-byte digest of everything absorbed since the hasher was made or last finished, and starts it over, so one hasher can serve one input after another.
- The hasher holds a fixed 112-byte state whatever it has absorbed; `sha256_file` holds one 1 MiB read buffer. Hashing a 10 GiB file either way peaked at about 1 to 2 MB above a program that hashes nothing, as fast as `sha256sum`.
- `sha256_file` fails with `IoError` (`not_found`, `permission_denied`, …, the path in `err.path`) when the file cannot be opened or read.
- In a long-lived locus, each piece can be made in the loop body of `run()` itself: a loop iteration frees what it made when it ends, as long as it keeps nothing in a binding declared before the loop ([Memory & Lifetime](../systems/memory.md#per-iteration-loop-regions)).

On x86-64 CPUs with the SHA extensions, the compression runs on them. On aarch64 Linux and macOS (a Grace CPU, Apple Silicon), it runs on the ARMv8 SHA-256 instructions when the OS reports them. Everywhere else, wasm32 included, it runs the portable C rounds (about 350 MB/s on the x86-64 machine measured above). All four entry points (`sha256`, `hmac_sha256`, `Sha256`, `sha256_file`) share the one implementation.

---

## Encryption, key derivation & key agreement

These primitives come from Monocypher, compiled into the runtime (no system library, and supported on `--target wasm32`). Their code joins only a program that names one of them, so a program that uses none carries none of it. Every algorithm is in the name of the call and every cost is an argument, so changing one is changing a value, never a rebuild.

### Secret keys are sealed

A cipher key, an X25519 secret key and a shared secret are **sealed** values (`@sealed` loci, like `std::secret::Credential`): nothing outside them can read their bytes, and they have no `reveal`. They are made by free functions (`keygen`, `keygen_from_seed`, `agree`, `derive_key`) and used by passing them to `seal` / `open` / `agree` or through their methods. Public values (public keys, nonces, salts, ciphertexts) are plain `Bytes`. A literal such as `std::crypto::aead::xchacha20poly1305::Key { key: k }` imports a key the program already holds.

### Authenticated encryption (`std::crypto::aead::xchacha20poly1305`)

```hale,fragment
let key   = std::crypto::aead::xchacha20poly1305::keygen() or raise;   // sealed, 32 random bytes
let nonce = std::os::getrandom(24) or raise;                           // never reuse one under a key

let sealed = std::crypto::aead::xchacha20poly1305::seal(key, nonce, message, b"v1 header") or raise;
// send nonce + sealed; the additional data is authenticated, not encrypted

let plain = std::crypto::aead::xchacha20poly1305::open(key, nonce, sealed, b"v1 header") or raise;
```

- `seal` answers the ciphertext followed by its 16-byte tag. A 24-byte nonce drawn at random never repeats in practice.
- `open` **fails closed**: a changed byte, the wrong key, nonce or additional data, or a truncated message is one `CryptoError { kind: "xchacha20poly1305_open" }`, and no plaintext is released.

### Agreeing on a key (`std::crypto::x25519`)

```hale,fragment
let (my_public, me) = std::crypto::x25519::keygen() or raise;
// send my_public; receive their_public

let shared = std::crypto::x25519::agree(me, their_public) or raise;   // sealed SharedSecret
let salt   = std::bytes::concat(my_public, their_public);              // both ends in one order
let key    = std::crypto::aead::xchacha20poly1305::derive_key(shared, salt, b"chat v1") or raise;
```

The raw shared secret is never a key: `derive_key` runs HKDF-SHA256 over it with an `info` naming the use, and seals the result, so the key goes from the agreement to the cipher without the program holding it. A public key of small order (which would make the secret all zeros) is refused. `x25519::public_key(secret)` and `x25519::shared(secret, public)` are the raw `Bytes` forms for keys handed over as bytes and for test vectors.

A key kept in the vault reaches the cipher the same way, sealed:

```hale,fragment
let vaulted = std::crypto::aead::xchacha20poly1305::credential_key(
    std::secret::Credential { vault: "backup-key" }, b"", b"backups v1"
) or raise;
```

`credential_key` reads the vault entry (fresh, as every use of a `Credential` does) and derives the cipher key from it with HKDF-SHA256; `reveal` could not do this, since a revealed secret may only go to a wire or a comparison.

### Deriving keys (`hkdf_sha256`) and hashing passwords (`argon2id`)

```hale,fragment
let okm = std::crypto::hkdf_sha256(salt, input_key, b"api signing v2", 32) or raise;

let pw_salt = std::os::getrandom(16) or raise;
let tag     = std::crypto::argon2id(password, pw_salt) or raise;     // store pw_salt with tag
let again   = std::crypto::argon2id(attempt, pw_salt) or raise;
let ok      = std::crypto::constant_time_eq(tag, again);
```

- `hkdf_sha256(salt, ikm, info, length)` is RFC 5869 (`length` 1 to 8160; an empty salt means 32 zero bytes). Use one `info` per purpose, and derive a key rather than using a secret as one.
- `argon2id(password, salt)` uses RFC 9106's second recommended option: 64 MiB of memory, 3 passes, 4 lanes and a 32-byte tag. Store the parameters with the tag; `argon2id_with(password, salt, key, ad, memory_kib, passes, lanes, size)` names each one, for a heavier server setting or a lighter host.
- Compare tags and MACs with `constant_time_eq`, whose time does not depend on where the bytes differ.

### BLAKE2b

`std::crypto::blake2b(b)` is the 64-byte BLAKE2b-512. `blake2b_keyed(key, message, size)` is BLAKE2b of any size from 1 to 64 bytes, keyed with up to 64 bytes (a MAC), or unkeyed with an empty key.

---

## Hex & Base64 Encoding

### Hexadecimal (`std::hex`)

```hale,fragment
let text  = std::hex::encode(digest);                              // Bytes -> String (lowercase)
let back  = std::hex::decode(text) or raise;                       // String -> Bytes (either case)
let value = std::hex::digit(std::str::byte_at_unchecked("f", 0));  // 15
```

- `std::hex::decode` is strict: input must have an even number of hex digits with no whitespace and no `0x` prefix. Odd-length strings or non-hex bytes fail with `ParseError` (`kind == "hex"`, carrying the offending input).
- `std::hex::digit` returns the integer value (`0..15`) of a single ASCII byte, or `-1` if the byte is not a valid hexadecimal digit.

### Base64 (`std::text::base64`)

```hale,fragment
let enc = std::text::base64::encode(data);      // Bytes -> String (standard, padded)
let dec = std::text::base64::decode(enc);       // String -> Bytes
let url = std::text::base64::url_encode(data);  // Bytes -> String (URL-safe, unpadded)
```

- `encode` and `decode` use the standard RFC 4648 alphabet (`+/` with `=` padding). `decode` ignores ASCII whitespace and returns empty `Bytes` (`b""`) for any non-standard input (including `url_encode` output; there is no built-in URL-safe decoder).
- `url_encode` implements RFC 4648 §5 (`-_` alphabet with `=` padding stripped), matching the format required by JWTs, OAuth, and webhook signatures.

---

## Digital Signatures

### ECDSA P-256 / `ES256` (`std::crypto::ecdsa_p256_*`)

For JWT (`ES256`), COSE, and API request signing, `std::crypto` provides OpenSSL-backed ECDSA over NIST P-256 with SHA-256:

```hale,fragment
// key: PEM EC private key (SEC1 or PKCS#8); message: Bytes
let sig = std::crypto::ecdsa_p256_sign(key, message) or raise;

// pubkey: PEM SPKI; sig: raw r||s, 64 bytes (JWS/COSE format)
let ok = std::crypto::ecdsa_p256_verify(pubkey, message, sig);
```

`ecdsa_p256_sign` is `fallible(CryptoError)` and fails with a structured `CryptoError { kind, detail }` if the PEM key cannot be parsed or uses a curve other than P-256.

### RSA-PSS / `PS256` (`std::crypto::rsa_pss_sha256_*`)

Some HTTP APIs sign each request with an RSA private key in PSS mode. `rsa_pss_sha256_sign` is RSASSA-PSS over SHA-256 with MGF1-SHA256 and a 32-byte salt, the parameters of JWS `PS256` and of `openssl dgst -sha256 -sigopt rsa_padding_mode:pss -sigopt rsa_pss_saltlen:32`:

```hale,fragment
// key: PEM RSA private key, PKCS#8 ("BEGIN PRIVATE KEY") or PKCS#1 ("BEGIN RSA PRIVATE KEY")
let sig = std::crypto::rsa_pss_sha256_sign(key, message) or raise;   // as long as the modulus

// pubkey: PEM SPKI ("BEGIN PUBLIC KEY")
let ok = std::crypto::rsa_pss_sha256_verify(pubkey, message, sig);
```

- PSS draws a fresh salt for every signature, so signing the same message twice gives two different signatures, and both verify.
- Signing fails with `CryptoError { kind: "rsa_pss_sha256_sign" }` for a PEM it cannot read, an encrypted key (it never prompts for a passphrase), a key that is not RSA, or a modulus too small for the encoding. The detail never quotes the key.
- Verification demands the same parameters, the 32-byte salt included, and is `false` for anything it cannot read.

### Ed25519 (`std::crypto::ed25519_*`)

Ed25519 (RFC 8032) is used by NATS NKeys, SSH keys, and modern JWT/webhook schemes. The implementation uses Monocypher compiled directly into the runtime (no system library dependency, and supported on `--target wasm32`):

```hale,fragment
let seed = std::os::getrandom(32) or raise;                      // 32-byte seed
let (public, secret) = std::crypto::ed25519_keypair(seed) or raise;

let sig = std::crypto::ed25519_sign(secret, message) or raise;   // 64-byte signature
let ok  = std::crypto::ed25519_verify(public, message, sig);     // Bool
```

- **Key formats**: `public` is 32 bytes. `secret` is 64 bytes (`seed || public`), matching the key layout used by libsodium and Go's `crypto/ed25519`.
- **Signing**: `ed25519_sign` accepts either the 64-byte `secret` or the 32-byte `seed` directly, and is deterministic (the same key and message always produce the same 64-byte signature). Passing any other length—or a 64-byte key whose second half does not match the seed's derived public key—raises `CryptoError`.
- **Verification**: `ed25519_verify` returns `false` if the signature, message, public key, or byte lengths are invalid.

### secp256k1 (`std::crypto::secp256k1_*`)

secp256k1 ECDSA is what signs an EVM transaction or message. It signs a 32-byte **digest**, so hash first: an Ethereum transaction hashes its RLP signing payload with `keccak256`.

```hale,fragment
// secret: the 32-byte private key (big-endian), from the vault (std::secret)
let digest = std::crypto::keccak256(signing_payload);
let (r, s, recovery_id) = std::crypto::secp256k1_sign(secret, digest) or raise;

let public = std::crypto::secp256k1_public_key(secret) or raise;              // 65 bytes, 04 || X || Y
let ok     = std::crypto::secp256k1_verify(public, digest, std::bytes::concat(r, s));
let signer = std::crypto::secp256k1_recover(digest, r, s, recovery_id) or raise;  // == public

// An Ethereum address: the last 20 bytes of keccak256 of the key without its 04 byte.
let address = std::bytes::slice(std::crypto::keccak256(std::bytes::slice(public, 1, 65)), 12, 32);
```

- **Deterministic**: the nonce is RFC 6979's, so the same key and digest always give the same `(r, s)`; no entropy is read for it.
- **Low `s`**: `s` is always in the lower half of the curve order (EIP-2), and `recovery_id` (0 or 1) is flipped with it, so it always names the signer. Write `27 + recovery_id` for a legacy `v`, `chain_id * 2 + 35 + recovery_id` for an EIP-155 one, and the id itself as a typed transaction's `y_parity`.
- **Verification** takes the 65-byte uncompressed or 33-byte compressed public key and a 64-byte `r || s`, and returns `false` for a high `s` (its twin `(r, n - s)` signs the same digest, so accepting both makes signatures malleable).
- **Recovery** is Ethereum's `ecrecover`: it accepts ids 0 to 3 (subtract 27 from a legacy `v` first) and, like `ecrecover`, a high `s`.
- **Refusals**: a secret key that is not 32 bytes, is zero or is not below the curve order, a digest that is not 32 bytes, or an `r`, `s` or id that names no point is a `CryptoError` whose `kind` is the function's name. No error detail ever contains key material.

### Post-quantum: ML-KEM and ML-DSA (`std::crypto::mlkem`, `std::crypto::mldsa`)

ML-KEM (FIPS 203) establishes a shared key and ML-DSA (FIPS 204) signs; both resist a quantum computer, which Ed25519, ECDSA and RSA do not. They are part of the runtime (PQClean's C, no system library), on every native and cross target; a `wasm32` build that uses them is refused. The full contract is [`spec/crypto.md`](https://github.com/hale-lang/hale/blob/main/spec/crypto.md).

```hale,fragment
// The parameter set is a value: the program's profile picks it.
let kem = std::crypto::mlkem::for_profile(std::crypto::Profile::default());   // K768

// The receiver makes a key pair and publishes ek.
let (ek, dk) = std::crypto::mlkem::keygen(kem) or raise;

// The sender encapsulates to ek and sends ct.
let (ct, sent) = std::crypto::mlkem::encaps(kem, ek) or raise;

// The receiver decapsulates: both now hold one secret.
let got = std::crypto::mlkem::decaps(dk, ct) or raise;
let key = got.derive(b"", b"my-protocol v1 session", 32);   // HKDF-SHA256

// Signing, with a context string that binds the use.
let dsa = std::crypto::mldsa::for_profile(std::crypto::Profile::default());   // D65
let (pk, sk) = std::crypto::mldsa::keygen(dsa) or raise;
let sig = std::crypto::mldsa::sign(sk, message, b"release-v1") or raise;
let ok  = std::crypto::mldsa::verify(dsa, pk, message, b"release-v1", sig);
```

- **Parameter sets** are always named: `mlkem::ParamSet::{K512, K768, K1024}` and `mldsa::ParamSet::{D44, D65, D87}`. `std::crypto::Profile::Cnsa2` selects ML-KEM-1024 and ML-DSA-87 (CNSA 2.0); the default, `Nist`, ML-KEM-768 and ML-DSA-65. Store the set beside any key or signature you keep, so a later change of set is a value, not a rebuild.
- **Secrets stay sealed.** Public keys, ciphertexts and signatures are `Bytes`; `DecapsKey`, `SigningKey` and `SharedSecret` are `@sealed` loci, so a program cannot log or publish them. A shared secret leaves only as a key derived from it (`derive`, HKDF-SHA256) or as a constant-time comparison (`matches`, `equals`).
- **Keeping a key**: keep its seed and rebuild the pair with `keygen_from_seed` (64 bytes for ML-KEM, 32 for ML-DSA); the seed is the key.
- **Signing is hedged** (fresh randomness each time, so two signatures differ and both verify); `sign_from_seed(sk, message, context, rnd)` with 32 zero bytes is FIPS 204's deterministic variant. A context is at most 255 bytes, and a signature verifies only under its own context.
- **Tampering**: `decaps` of a changed or misdirected ciphertext still returns a secret, one the sender does not hold (FIPS 203's implicit rejection), so a protocol detects it when the two sides' keys disagree. Malformed keys and wrong lengths are `CryptoError`s whose detail never names key material.

### Hash-based signatures: SLH-DSA (`std::crypto::slhdsa`)

SLH-DSA (FIPS 205) signs with nothing but a hash function behind it, so its security does not depend on the lattice assumptions ML-DSA rests on. The price is size and time: signatures are 7856 to 29792 bytes, and signing takes a quarter to 0.4 of a second at the `s` sets. It is part of the runtime (slhdsa-c's C), on every native and cross target; a `wasm32` build that uses it is refused.

```hale,fragment
let set = std::crypto::slhdsa::ParamSet::Sha2_128s;   // or Sha2_128f, Sha2_256s
let (pk, sk) = std::crypto::slhdsa::keygen(set) or raise;
let sig = std::crypto::slhdsa::sign(sk, message, b"firmware-v1") or raise;
let ok  = std::crypto::slhdsa::verify(set, pk, message, b"firmware-v1", sig);
```

- **Pick the set by where you sign**: `Sha2_128s` (7856-byte signatures, about 250 ms to sign) for release artifacts and other offline signing, `Sha2_128f` (17088 bytes, about 12 ms) when signing is on a request path, `Sha2_256s` (29792 bytes, about 0.4 s) for NIST's category 5. Verification is under a millisecond at all three. There is no profile: the set is always named.
- **The signing key stays sealed** (`slhdsa::SigningKey`, with `param_set()`, `public_key()` and `matches()`); keep the 3n-byte seed (48 bytes, 96 at `Sha2_256s`) and rebuild the pair with `keygen_from_seed`.
- **Signing is hedged**; `sign_from_seed(sk, message, context, addrnd)` with the public key's first n bytes as `addrnd` (`std::bytes::slice(pk, 0, 16)` at the 128 sets) is FIPS 205's deterministic variant. A context is at most 255 bytes, and a signature verifies only under its own context.


### Hybrids: classical and post-quantum together (`std::crypto::hybrid`)

A hybrid holds while either of its algorithms does: a quantum computer that recovers the X25519 half still faces ML-KEM, and a flaw found in the newer algorithm still leaves the older one.

```hale,fragment
// key encapsulation: RFC 10024's X25519MLKEM768, the group TLS 1.3 negotiates
let (ek, dk) = std::crypto::hybrid::x25519_mlkem768::keygen() or raise;          // ek: 1216 bytes
let (ct, mine) = std::crypto::hybrid::x25519_mlkem768::encaps(ek) or raise;       // ct: 1120 bytes
let theirs = std::crypto::hybrid::x25519_mlkem768::decaps(dk, ct) or raise;
let agree = mine.equals(theirs);                                                  // true: one secret, both ends

// signing: Ed25519 and ML-DSA-65 over one message, both required
let (pk, sk) = std::crypto::hybrid::ed25519_mldsa65::keygen() or raise;          // pk: "hybrid:<hex>.<hex>"
let sig = std::crypto::hybrid::ed25519_mldsa65::sign(sk, message) or raise;
let ok = std::crypto::hybrid::ed25519_mldsa65::verify(pk, message, sig);
```

- **The layout is TLS's.** The encapsulation key, ciphertext and 64-byte secret are laid out as RFC 10024 lays out X25519MLKEM768 (ML-KEM first, then X25519). The secret is the same sealed `std::crypto::SharedSecret` that `x25519::agree` answers.
- **It is a primitive, not a protocol.** The KEM gives the two ends a secret; it does not say who the other end is, and RFC 10024's security argument holds inside TLS 1.3, whose handshake authenticates the peer and binds every message exchanged into the keys it derives. An application that exchanges `ek` and `ct` itself has none of that: an attacker in the middle can substitute its own. For traffic between programs, use TLS (`std::io::tls`, which negotiates this group where the linked OpenSSL has it). Build on the KEM directly only within a reviewed protocol that authenticates both ends and derives its keys over the whole exchange.
- **A composite signature is text**: `hybrid:<Ed25519 hex>.<ML-DSA-65 hex>`, for keys and signatures alike, because the rows a DNA record signs with it are text (an older record's `ed25519:<hex>` rows still verify). Each half signs under its own context, so neither half verifies as a plain signature of the message, and `verify` needs both.
- **A key the vault holds** signs without the program ever holding it: `std::secret::Credential { vault: "…" }.sign_hybrid(message)` and `.hybrid_public()` make both halves from the one credential, deterministically, and its Ed25519 half is the key `.ed25519_public()` answers.
- Neither is available on wasm32 yet.

### Verifying LMS and HSS signatures (`std::crypto::lms`)

Firmware and release signing often use LMS (RFC 8554, NIST SP 800-208): a stateful hash-based signature whose signer keeps its state in hardware. `std::crypto::lms` verifies them; it does not sign, since a signer that loses its state reuses a one-time key.

```hale,fragment
let ok = std::crypto::lms::hss_verify(pk, image, signature);   // an HSS key, `L || pub[0]`
let one = std::crypto::lms::verify(lms_pk, image, lms_sig);     // a single LMS tree
```

Every SHA-256 parameter set verifies, SP 800-208's SHA-256/192 included; a SHAKE256 set, or anything malformed, is `false`. It runs on every target.

---

## Random Number Generation

### Cryptographic Randomness (`std::os::getrandom`)

For security-sensitive values (cryptographic keys, nonces, salts, session IDs, and tokens), always use the operating system CSPRNG via `std::os::getrandom`:

```hale,fragment
let nonce = std::os::getrandom(16) or raise;   // 16 cryptographically random Bytes
```

What `getrandom` draws is never written to a recording (`LOTUS_OBS_RECORD`): the journal keeps the call and its length, so a recording never holds the keys its run made, and a replay draws fresh bytes.

### Non-Cryptographic PRNG (`std::rand`)

For jitter, sampling, shuffling, simulations, and property testing, `std::rand` provides a fast SplitMix64 pseudo-random generator:

```hale,fragment
// Global non-cryptographic PRNG
let roll = std::rand::next_int(6) + 1;   // integer in [1, 6]

// Isolated, reproducible PRNG instance
let rng  = std::rand::Rng { seed: 42 };
let die  = rng.range(1, 7);              // Int in [1, 7)
let pick = rng.next_int(10);             // Int in [0, 10)
let prob = rng.next_float();             // Float in [0.0, 1.0)
```

An `Rng` initialized with a given `seed` produces the exact same sequence across all runs and target architectures without sharing state with the global generator or other `Rng` instances.

> [!WARNING]
> Never use `std::rand::next_int` or `std::rand::Rng` to generate secrets, keys, or nonces; SplitMix64 is not cryptographically secure. Use `std::os::getrandom` instead.

Next: [Structured Logging](./logging.md).
