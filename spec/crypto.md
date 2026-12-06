# Cryptography (`std::crypto`)

This chapter is the contract for `std::crypto`'s keyed primitives. Its
first sections are shared by every algorithm in it: the agility rule,
how secret material is held, and where randomness comes from. The
algorithms follow, each family in its own part: authenticated
encryption (XChaCha20-Poly1305), hashing and key derivation (BLAKE2b,
HKDF-SHA256, Argon2id) and key agreement (X25519), decision F.68 in
[decisions.md](decisions.md). The classical rows (the hashes, HMAC,
ECDSA P-256, RSA-PSS, Ed25519, secp256k1) are listed in
[stdlib.md](stdlib.md) § `std::crypto`.

## The agility rule

**Every algorithm choice is named in data.** A key, a ciphertext or a
signature never stands for "whatever the program was built with": the
algorithm is in the name of every call that makes or reads one
(`std::crypto::aead::xchacha20poly1305::seal`, `std::crypto::x25519::agree`),
a sealed key is a type of its algorithm (`aead::xchacha20poly1305::Key`,
`x25519::SecretKey`), and every cost or size an algorithm takes is an
argument (`argon2id_with`'s memory, passes, lanes and tag size,
`blake2b_keyed`'s digest size, `hkdf_sha256`'s length), with a default
that is a named value (`argon2id`'s, below), not a build flag. Moving a
program from one algorithm or cost to another changes a call or a value
the program passes; nothing is rebuilt with a different switch, and two
choices are usable side by side in one program. A format that stores or
sends one of these values (a record row, a token, a wire message) names
the algorithm and its parameters beside it, so the next change is a new
value and not a reinterpretation of old bytes: an Argon2id tag is
stored with its salt, memory, passes, lanes and size, a sealed message
with the name of its cipher and its nonce.

## Secret material

This rule is shared by every keyed algorithm in `std::crypto`. Public
values (a public key, a ciphertext, a tag, a nonce, a salt) are `Bytes`.
**A secret is a sealed value**: a secret key or a shared secret is a
`@sealed` locus ([semantics.md](semantics.md) § "`@sealed` and a
revealed secret") whose `params` are read only by its own methods, made
by a free function and used through its methods, and none has a
`reveal`. This part's are the XChaCha20-Poly1305 key
`std::crypto::aead::xchacha20poly1305::Key`, the X25519 secret key
`std::crypto::x25519::SecretKey` and the shared secret
`std::crypto::SharedSecret`: no program reads `key.key`, `sk.sk` or
`ss.ss`.

What leaves, and how:

| Locus | Methods |
|---|---|
| `aead::xchacha20poly1305::Key { key }` | `ready() -> Bool` (the key is 32 bytes), `matches(candidate: Bytes) -> Bool` |
| `x25519::SecretKey { sk }` | `public_key() -> Bytes` (X25519(sk, 9); `b""` for a key that is not 32 bytes), `matches(candidate: Bytes) -> Bool` |
| `SharedSecret { ss }` | `matches(candidate: Bytes) -> Bool`, `equals(other: SharedSecret) -> Bool`, `derive(salt: Bytes, info: Bytes, length: Int) -> Bytes` |

- `matches` and `equals` compare in constant time (the time depends on
  the lengths alone). They answer a yes or no about the whole value,
  which is how a known-answer test checks a secret it was given and how
  the two ends of an exchange confirm they agree.
- `derive` is HKDF-SHA256 (RFC 5869, `std::crypto::hkdf_sha256`) with
  the shared secret as the input keying material: `length` bytes (1
  through 8160) bound to `salt` (empty means 32 zero bytes) and `info`,
  and `b""` for a length outside that range or an empty secret. It is
  the one way key material leaves a `SharedSecret`, and what it returns
  is derived, not the secret, and is not tracked, as
  `std::secret::Signer.sign`'s MAC is not.
  `aead::xchacha20poly1305::derive_key` is the same derivation sealed
  at once into a cipher key, so a key can go from an agreement to the
  cipher without the program holding it.
- Privileged methods carry the `secret_use` effect class, so a claim
  such as `forbid reaches(plugins, effects(secret_use))` sees them.

**Why this shape.** The language confines a value, not a byte: what
`@sealed` gives is that nothing outside the locus names its state. A
locus method may not hand back a locus (the factory rule, semantics.md
§ "Locus method dispatch"), so the operations that produce a secret are
free functions that build the sealed value (`std::io::file::open` is
the precedent), and the operations over a secret are free functions
that take it (`seal`, `open`, `agree`) or its methods. A literal
`Key { key }`, `SecretKey { sk }` or `SharedSecret { ss }` imports a
secret a program already holds, since `@sealed` leaves the write side
open (whoever writes the literal holds the bytes already). The
`__`-named methods (`Key.__seal`, `Key.__open`, `SecretKey.__agree`)
are the standard library's own, as `Credential.__resolved` is: they are
how `seal`, `open` and `agree` reach the key, and are not part of the
surface. No `reveal` is offered: the reveal rule admits a revealed
secret only into a wire write, a whole-value comparison or a `@secret`
parameter, and the use of a key is a derivation or a cipher, which is
none of those; the derivation and the cipher run on the sealed side
instead.

**Raw forms.** Beside the sealed forms each algorithm keeps the form a
test vector or another implementation speaks, over plain `Bytes`:
`x25519::public_key(secret)` and `x25519::shared(secret, public)`, and
the hashes and key derivations, whose inputs and outputs are the
caller's (`blake2b_keyed`, `hkdf_sha256`, `argon2id`). A program that
holds its keys sealed never needs them; one that interoperates with a
key it was handed, or checks a published vector, does.

**The seed is the key.** A key made by `keygen` lives as long as its
locus and is not written anywhere; to keep a key across runs, a program
keeps the seed it passes to `keygen_from_seed` (32 bytes for X25519)
the way it keeps any secret, for example in the vault behind
`std::secret::Credential`, or derives it again (`derive_key`).

**Wiping.** The runtime wipes its own copies of digests, shared secrets
and Argon2id's work area before a call returns. The bytes a sealed locus
holds live in its arena until the locus dissolves, as `std::secret`'s
do; zeroization of arena memory is out of scope here as it is there.

## Randomness

The primitives draw no entropy of their own: the Hale bodies draw it
with `std::os::getrandom` (`getrandom(2)`, `/dev/urandom` when the call
is missing) and pass it in, so the seeded and the random forms are one
code path (`x25519::keygen` is `keygen_from_seed` of 32 drawn bytes).
A nonce or a salt is the caller's to draw: `std::os::getrandom(24)` for
an XChaCha20-Poly1305 nonce, `std::os::getrandom(16)` for an Argon2id
salt. `std::os::getrandom` is an interposed input of the observation
journal ([runtime.md](runtime.md) § Input journal), so a recording of a
run that generates keys holds the bytes it drew: keep such a recording
as you keep the keys.

## Authenticated encryption: XChaCha20-Poly1305

`std::crypto::aead::xchacha20poly1305` is the AEAD of
draft-irtf-cfrg-xchacha-03 (§ 2.3: HChaCha20 of the key and the nonce's
first 16 bytes, then the ChaCha20-Poly1305 of RFC 8439 under that
subkey and the nonce's last 8): a 32-byte key, a 24-byte nonce, a
16-byte tag, and additional data that is authenticated and not
encrypted. It is libsodium's `crypto_aead_xchacha20poly1305_ietf`.

```text
keygen() -> Key fallible(CryptoError)
derive_key(secret: std::crypto::SharedSecret, salt: Bytes, info: Bytes) -> Key fallible(CryptoError)
seal(key: Key, nonce: Bytes, plaintext: Bytes, ad: Bytes) -> Bytes fallible(CryptoError)
open(key: Key, nonce: Bytes, sealed: Bytes, ad: Bytes) -> Bytes fallible(CryptoError)
```

- `keygen` draws 32 bytes from `std::os::getrandom`. `derive_key` is
  `secret.derive(salt, info, 32)`, sealed: the `info` names the use
  (a protocol, a version, a direction), so one agreement gives each use
  its own key.
- `seal` answers the ciphertext followed by the 16-byte tag (the draft's
  and libsodium's combined layout), `len(plaintext) + 16` bytes. The
  nonce must never repeat under one key: 24 random bytes never will in
  practice, which is why this AEAD and not the 12-byte-nonce one is
  offered. The caller sends the nonce beside the message.
- `open` answers the plaintext when the tag is the key's over the
  nonce, the additional data and the ciphertext, compared in constant
  time, and otherwise **fails closed**: one `CryptoError { kind:
  "xchacha20poly1305_open" }` for a changed byte anywhere, the wrong
  key, nonce or additional data, or a message shorter than a tag, and
  no plaintext — the cipher runs only once the tag matches.
- A key that is not 32 bytes (a literal `Key { key }` of another
  length; `ready()` says) or a nonce that is not 24 is
  `CryptoError { kind: "xchacha20poly1305_seal" }` /
  `"xchacha20poly1305_open"`. Every `detail` names what was wrong and
  nothing of the key.

## Hashing and key derivation

### BLAKE2b

```text
blake2b(message: Bytes) -> Bytes
blake2b_keyed(key: Bytes, message: Bytes, size: Int) -> Bytes fallible(CryptoError)
```

- `blake2b` is BLAKE2b-512 (RFC 7693): 64 bytes.
- `blake2b_keyed` is the `size`-byte BLAKE2b (1 through 64) keyed with
  `key` (0 through 64 bytes; RFC 7693 § 2.5's MAC mode). An empty key is
  the plain hash of that size; the size is a parameter of the hash, so
  BLAKE2b-256 is not the first half of BLAKE2b-512. Anything else is
  `CryptoError { kind: "blake2b" }`.

### HKDF-SHA256

```text
hkdf_sha256(salt: Bytes, ikm: Bytes, info: Bytes, length: Int) -> Bytes fallible(CryptoError)
hkdf_sha256_extract(salt: Bytes, ikm: Bytes) -> Bytes
hkdf_sha256_expand(prk: Bytes, info: Bytes, length: Int) -> Bytes fallible(CryptoError)
```

RFC 5869 over `std::crypto::hmac_sha256`. `extract` is the 32-byte
pseudorandom key (an empty salt is the RFC's "not provided", 32 zero
bytes, which HMAC pads to the same key); `expand` is `length` bytes
bound to `info`; `hkdf_sha256` is both. A `length` outside 1 through
8160 (255 blocks) or a pseudorandom key shorter than 32 bytes is
`CryptoError { kind: "hkdf_sha256" }`. A key is derived, never used raw:
an agreement's secret, a password's Argon2id tag or a key from a vault
goes through HKDF with an `info` naming the use before it keys a cipher
or a MAC.

### Argon2id

```text
argon2id(password: Bytes, salt: Bytes) -> Bytes fallible(CryptoError)
argon2id_with(password: Bytes, salt: Bytes, key: Bytes, ad: Bytes,
              memory_kib: Int, passes: Int, lanes: Int, size: Int) -> Bytes fallible(CryptoError)
```

Argon2id, RFC 9106 (version 0x13), the password hash and password-based
key derivation.

- **Defaults.** `argon2id` is **RFC 9106 § 4's second recommended
  option**: 64 MiB of memory (`memory_kib = 65536`), 3 passes, 4 lanes,
  a 32-byte tag, no secret and no associated data, with the salt the
  caller's: 16 random bytes (`std::os::getrandom(16)`) stored beside
  the tag. It is `argon2id_with(password, salt, b"", b"", 65536, 3, 4,
  32)`. (The first recommended option, 2 GiB, is a server's to choose
  with `argon2id_with`; OWASP's 19 MiB, 2 passes, 1 lane is a lighter
  choice for a host that cannot spare 64 MiB a call.)
- `argon2id_with` names every parameter: the secret `key` and
  associated data `ad` (RFC 9106's K and X, `b""` for none), memory in
  KiB, passes, lanes and the tag size. Lanes are computed one after
  another (the runtime starts no thread for them), so `lanes` changes
  the result and the memory layout, not the wall time.
- A salt shorter than 8 bytes, `lanes` outside 1 through 2^24 - 1,
  memory below 8 KiB per lane or not below 2^32 KiB, `passes` outside 1
  through 2^32 - 1, a tag size outside 4 through 1024, or a work area
  the process cannot allocate is `CryptoError { kind: "argon2id" }`.
- The work area (`memory_kib` KiB) is allocated for the call and wiped
  and freed before it returns. On wasm32 it comes from the bundled
  libc's allocator, whose `free` returns nothing to the module, so each
  call grows the module's memory by its work area.
- Verifying a password is computing the tag again with the stored salt
  and parameters and comparing the two tags whole, in constant time:
  `std::crypto::constant_time_eq(a: Bytes, b: Bytes) -> Bool`, whose time
  depends on the lengths alone, never on where the bytes first differ.

## Key agreement: X25519

`std::crypto::x25519` is RFC 7748's X25519: 32-byte secret keys,
32-byte public keys (the u-coordinate, little-endian), and a 32-byte
raw shared secret. It is the classical half the hybrid key agreement
(X25519 with ML-KEM-768, RFC #2298) will combine.

```text
keygen() -> (Bytes, SecretKey) fallible(CryptoError)
keygen_from_seed(seed: Bytes) -> (Bytes, SecretKey) fallible(CryptoError)
agree(sk: SecretKey, peer: Bytes) -> std::crypto::SharedSecret fallible(CryptoError)
public_key(secret: Bytes) -> Bytes fallible(CryptoError)
shared(secret: Bytes, public: Bytes) -> Bytes fallible(CryptoError)
```

- `keygen` draws a 32-byte seed and answers `(public, sk)`;
  `keygen_from_seed` takes the seed (its bytes are the secret key,
  clamped as RFC 7748 § 5 says when used; another length is
  `CryptoError { kind: "x25519_keygen" }`).
- `agree` answers the secret `sk` shares with the holder of `peer`,
  sealed. RFC 7748's output is not uniformly random: derive keys from it
  (`derive`, `aead::xchacha20poly1305::derive_key`), binding both public
  keys in the salt or the info, never use it as one.
- **Small-order points are refused.** A public key of small order
  makes the shared secret all zeros whatever the secret key (RFC 7748
  § 6.1, which lets a party check); `agree` and `shared` refuse it
  (`CryptoError { kind: "x25519_agree" }` / `"x25519"`), and the check
  ORs every byte, so its time does not depend on the secret. The
  u-coordinate's top bit is masked, as § 5 says.
- `public_key` and `shared` are the raw forms over `Bytes` (RFC 7748's
  function itself, for its vectors and for keys handed over as bytes);
  wrong lengths are `CryptoError { kind: "x25519" }`.

## Implementation and targets

The primitives are **Monocypher 4.0.3**'s core (BSD-2-Clause or
CC0-1.0, vendored unmodified under
`crates/hale-codegen/runtime/third_party/monocypher`, as Ed25519 uses
it): `crypto_aead_lock` / `crypto_aead_unlock`, `crypto_blake2b_keyed`,
`crypto_argon2` and `crypto_x25519`. `runtime/lotus_monocypher.c` is the
glue (`lotus_aead_xchacha20poly1305_seal` / `_open`, `lotus_blake2b`,
`lotus_argon2id`, `lotus_x25519` / `_public_key`): bytes in, bytes out,
an empty result for any input it will not compute, its secret
intermediates wiped with `crypto_wipe`. The surface is the Hale bodies
in `crates/hale-stdlib/hl/crypto_monocypher.hl` over the `__`-named
primitives, which check every input first and name each refusal;
HKDF-SHA256 is Hale over the runtime's HMAC-SHA256. That file is not
part of the bundled standard library: it is appended only to a program
that names one of its paths (`std::crypto::aead::…`,
`std::crypto::x25519::…`, or `blake2b`, `blake2b_keyed`, `argon2id`,
`argon2id_with`, `hkdf_sha256`, `hkdf_sha256_extract`,
`hkdf_sha256_expand`, `constant_time_eq` or `SharedSecret` under
`std::crypto`), so a program that uses none of them carries none of its
code, as `std::crypto::Sha256`'s file is. Monocypher's tag comparisons and its
X25519 ladder are constant time; the Hale comparisons of secrets
(`matches`, `equals`) accumulate the difference over every byte.

The units are compiled once per flag set into the runtime's object
cache and linked only into a program that still calls one of these
symbols (or `lotus_ed25519_*`) after optimization, natively, in a cross
build and for wasm32: Monocypher calls no libc, and the glue's only
libc call is Argon2id's `malloc` / `free`, which the wasm32 runtime's
bundled libc provides.

## Known-answer tests

`tests/hale/crypto_xchacha20poly1305_test.hl`,
`tests/hale/crypto_kdf_test.hl` and `tests/hale/crypto_x25519_test.hl`
hold the primitives to their published vectors:
draft-irtf-cfrg-xchacha-03 § A.3.1 (XChaCha20-Poly1305); RFC 7693
appendix A and the BLAKE2 reference's keyed `blake2b-kat.txt` entries
(BLAKE2b); RFC 5869 appendix A.1 to A.3 (HKDF-SHA256, the PRK and the
OKM); RFC 9106 § 5.3 (Argon2id); RFC 7748 § 5.2's two vectors and its
iterated test to 1,000 iterations, and § 6.1's exchange (X25519). Then
to round trips, `open` failing closed for a flipped ciphertext or tag
bit, other additional data, another nonce, another key and a truncated
message, the small-order refusals, and every other refusal above.
`crates/hale-codegen/tests/portable_subset.rs` holds the wasm32 build to
the native one's output.
