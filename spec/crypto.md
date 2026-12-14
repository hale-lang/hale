# Cryptography (`std::crypto`)

This chapter is the contract for `std::crypto`'s keyed primitives. Its
first sections are shared by every algorithm in it: the agility rule,
how secret material is held, and where randomness comes from. The
algorithms follow, each family in its own part: authenticated
encryption (XChaCha20-Poly1305), hashing and key derivation (BLAKE2b,
HKDF-SHA256, Argon2id) and key agreement (X25519), decision F.68, and
the post-quantum part (ML-KEM, FIPS 203, and ML-DSA, FIPS 204, with the
profile that picks their parameter sets), decision F.67, both in
[decisions.md](decisions.md), and SLH-DSA (FIPS 205), the stateless
hash-based signature, beside them; then the hybrids, which use a
classical algorithm and a post-quantum one together, and the
verification of LMS and HSS signatures. The classical rows (the hashes, HMAC,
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
that is a named value (`argon2id`'s, below), not a build flag. A
post-quantum parameter set is an argument of every call that makes or
reads one (`std::crypto::mlkem::ParamSet::K768`,
`std::crypto::mldsa::ParamSet::D65`), a sealed key carries the set it
was made for (`DecapsKey.param_set()`, `SigningKey.param_set()`), and a
program's default is a value (`std::crypto::Profile`). Moving a program
from one algorithm, cost or set to another, or from NIST's sets to
CNSA 2.0's, changes a call or a value the program passes; nothing is
rebuilt with a different switch, and two choices are usable side by
side in one program. A format that stores or sends one of these values
(a record row, a token, a wire message) names the algorithm and its
parameters beside it, so the next change is a new value and not a
reinterpretation of old bytes: an Argon2id tag is stored with its salt,
memory, passes, lanes and size, a sealed message with the name of its
cipher and its nonce, a post-quantum key or signature with its set.

## Secret material

This rule is shared by every keyed algorithm in `std::crypto`. Public
values (a public key, an encapsulation key, a ciphertext, a signature,
a tag, a nonce, a salt) are `Bytes`. **A secret is a sealed value**: a
secret key or a shared secret is a `@sealed` locus
([semantics.md](semantics.md) § "`@sealed` and a revealed secret") whose
`params` are read only by its own methods, made by a free function and
used through its methods, and none has a `reveal`. They are the
XChaCha20-Poly1305 key `std::crypto::aead::xchacha20poly1305::Key`, the
X25519 secret key `std::crypto::x25519::SecretKey`, the shared secret
`std::crypto::SharedSecret`, and the post-quantum part's decapsulation
key `std::crypto::mlkem::DecapsKey`, signing key
`std::crypto::mldsa::SigningKey` and shared secret
`std::crypto::mlkem::SharedSecret`: no program reads `key.key`,
`sk.sk`, `key.dk` or
`ss.ss`.

What leaves, and how:

| Locus | Methods |
|---|---|
| `aead::xchacha20poly1305::Key { key }` | `ready() -> Bool` (the key is 32 bytes), `matches(candidate: Bytes) -> Bool` |
| `x25519::SecretKey { sk }` | `public_key() -> Bytes` (X25519(sk, 9); `b""` for a key that is not 32 bytes), `matches(candidate: Bytes) -> Bool` |
| `DecapsKey { set, dk }` | `param_set()`, `encaps_key() -> Bytes` (public: FIPS 203 keeps `ek` inside `dk`), `matches(candidate: Bytes) -> Bool` |
| `SigningKey { set, sk, pk }` | `param_set()`, `public_key() -> Bytes`, `matches(candidate: Bytes) -> Bool` |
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
  cipher without the program holding it; `credential_key` does the same
  for a key the vault holds.
- Privileged methods carry the `secret_use` effect class, so a claim
  such as `forbid reaches(plugins, effects(secret_use))` sees them.

**Why this shape.** The language confines a value, not a byte: what
`@sealed` gives is that nothing outside the locus names its state. A
locus method may not hand back a locus (the factory rule, semantics.md
§ "Locus method dispatch"), so the operations that produce a secret are
free functions that build the sealed value (`std::io::file::open` is
the precedent), and the operations over a secret are free functions
that take it (`seal`, `open`, `agree`) or its methods. A literal
`Key { key }`, `SecretKey { sk }`, `SharedSecret { ss }`,
`DecapsKey { set, dk }` or `SigningKey { set, sk, pk }` imports a
secret a program already holds, since `@sealed` leaves the write side
open (whoever writes the literal holds the bytes already). The
`__`-named methods (`Key.__seal`, `Key.__open`, `SecretKey.__agree`,
`DecapsKey.__decaps`, `SigningKey.__sign`) are the standard library's
own, as `Credential.__resolved` is: they are how `seal`, `open`,
`agree`, `decaps` and `sign` reach the key, are not part of the
surface, and a program's own call of one is refused at the check
([semantics.md](semantics.md) § "`@sealed` and a revealed secret"). No `reveal` is offered: the reveal rule admits a revealed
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
keeps the seed it passes to `keygen_from_seed` (32 bytes for X25519
and ML-DSA, 64 for ML-KEM)
the way it keeps any secret, for example in the vault behind
`std::secret::Credential`, or derives it again (`derive_key`).

**Wiping.** The runtime wipes its own copies of digests, shared secrets,
Argon2id's work area, seeds, signing randomness and the post-quantum
intermediate hashes before a call returns. The bytes a sealed locus
holds live in its arena until the locus dissolves, as `std::secret`'s
do; zeroization of arena memory is out of scope here as it is there.

## Randomness

The primitives draw no entropy of their own: the Hale bodies draw it
with `std::os::getrandom` (`getrandom(2)`, `/dev/urandom` when the call
is missing) and pass it in, so the seeded and the random forms are one
code path (`x25519::keygen` is `keygen_from_seed` of 32 drawn bytes).
A nonce or a salt is the caller's to draw: `std::os::getrandom(24)` for
an XChaCha20-Poly1305 nonce, `std::os::getrandom(16)` for an Argon2id
salt. Under recording, the observation journal records each
`getrandom` call by its identity and length and **never the bytes it
drew**, under every policy (LOTUS_OBS_RECORD_ENV=full included): a
recording would otherwise hold every key the run made. A replay of such
a run draws live and names the withheld read
([runtime.md](runtime.md) § Input journal).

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
derive_key_mlkem(secret: std::crypto::mlkem::SharedSecret, salt: Bytes, info: Bytes) -> Key fallible(CryptoError)
credential_key(credential: std::secret::Credential, salt: Bytes, info: Bytes) -> Key fallible(CryptoError)
seal(key: Key, nonce: Bytes, plaintext: Bytes, ad: Bytes) -> Bytes fallible(CryptoError)
open(key: Key, nonce: Bytes, sealed: Bytes, ad: Bytes) -> Bytes fallible(CryptoError)
```

- `keygen` draws 32 bytes from `std::os::getrandom`. `derive_key` is
  `secret.derive(salt, info, 32)`, sealed: the `info` names the use
  (a protocol, a version, a direction), so one agreement gives each use
  its own key.
- `credential_key` is the same derivation over what a
  `std::secret::Credential` resolves to (a vault entry is read fresh, as
  every privileged use of one is): HKDF-SHA256 under `salt` and `info`,
  its first 32 bytes, sealed. A key kept in the vault goes to the cipher
  without the program holding it, which a `reveal` could not do (a
  cipher is no consumer of a revealed secret). A credential that
  resolves to nothing is `CryptoError { kind:
  "xchacha20poly1305_credential_key" }`. It carries `secret_use`, and a
  credential's `env`, `syscall` and `block`. It is declared in a file of
  its own (`crypto_credential_key.hl`), appended only to a program that
  names it: such a program is refused under `--target wasm32`, which has
  no environment, file or vault to resolve a credential from, and a
  program that uses the rest of the cipher without it is as portable as
  before.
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

## Post-quantum: ML-KEM and ML-DSA

### Profiles and parameter sets

| `std::crypto::Profile` | ML-KEM | ML-DSA |
|---|---|---|
| `Nist` (the default: `Profile::default()`) | ML-KEM-768 (`K768`) | ML-DSA-65 (`D65`) |
| `Cnsa2` | ML-KEM-1024 (`K1024`) | ML-DSA-87 (`D87`) |

`std::crypto::mlkem::for_profile(p) -> mlkem::ParamSet` and
`std::crypto::mldsa::for_profile(p) -> mldsa::ParamSet` are the table.
ML-KEM-512 (`K512`) and ML-DSA-44 (`D44`) are available by name and in
no profile. A variant is a value by its path
(`std::crypto::Profile::Cnsa2`) and a pattern by its path, and a match
over a parameter set that names every variant is exhaustive.

Sizes, in bytes:

| Set | Public | Secret | Ciphertext / signature | Shared secret |
|---|---|---|---|---|
| ML-KEM-512 | ek 800 | dk 1632 | ct 768 | 32 |
| ML-KEM-768 | ek 1184 | dk 2400 | ct 1088 | 32 |
| ML-KEM-1024 | ek 1568 | dk 3168 | ct 1568 | 32 |
| ML-DSA-44 | pk 1312 | sk 2560 | sig 2420 | — |
| ML-DSA-65 | pk 1952 | sk 4032 | sig 3309 | — |
| ML-DSA-87 | pk 2592 | sk 4896 | sig 4627 | — |

Encodings are FIPS 203's and FIPS 204's own (ByteEncode of the key
vectors; the decapsulation key is `dk_PKE || ek || H(ek) || z`), with no
framing added.

### ML-KEM (`std::crypto::mlkem`)

```text
keygen(set: ParamSet) -> (Bytes, DecapsKey) fallible(CryptoError)
keygen_from_seed(set: ParamSet, seed: Bytes) -> (Bytes, DecapsKey) fallible(CryptoError)
encaps(set: ParamSet, ek: Bytes) -> (Bytes, SharedSecret) fallible(CryptoError)
encaps_from_seed(set: ParamSet, ek: Bytes, m: Bytes) -> (Bytes, SharedSecret) fallible(CryptoError)
decaps(dk: DecapsKey, ct: Bytes) -> SharedSecret fallible(CryptoError)
for_profile(p: Profile) -> ParamSet
```

- `keygen` draws a 64-byte seed `d || z` from `std::os::getrandom` and
  answers `(ek, dk)`: the encapsulation key as `Bytes` and the
  decapsulation key sealed. `keygen_from_seed` is FIPS 203's
  `ML-KEM.KeyGen_internal` of a given seed (the known-answer tests'
  form, and a key a program derives from a seed it keeps); a seed that
  is not 64 bytes is refused.
- `encaps` draws the 32-byte message `m` and answers `(ct, ss)`: the
  ciphertext as `Bytes` and the shared secret sealed.
  `encaps_from_seed` is `ML-KEM.Encaps_internal` of a given `m`, for
  known-answer tests only: `m` must be fresh randomness. An `ek` of the
  wrong length for `set`, or one with a coefficient at or above q (FIPS
  203 § 7.2's modulus check), is refused.
- `decaps` answers the shared secret `ct` carries for `dk`. A ciphertext
  not made for this key still yields a secret, one its sender does not
  share (FIPS 203's implicit rejection): a program detects a tampered or
  misdirected ciphertext by the secrets disagreeing, never by an error.
  A ciphertext of the wrong length, or a `dk` whose `H(ek)` is not its
  `ek`'s hash (§ 7.3's check), is refused.

Every refusal is `CryptoError { kind, detail }` with `kind` the
function's family (`mlkem_keygen`, `mlkem_encaps`, `mlkem_decaps`) and a
`detail` that names what was wrong and nothing of the key; no
randomness (`getrandom` failing) is a refusal too.

### ML-DSA (`std::crypto::mldsa`)

```text
keygen(set: ParamSet) -> (Bytes, SigningKey) fallible(CryptoError)
keygen_from_seed(set: ParamSet, seed: Bytes) -> (Bytes, SigningKey) fallible(CryptoError)
sign(sk: SigningKey, message: Bytes, context: Bytes) -> Bytes fallible(CryptoError)
sign_from_seed(sk: SigningKey, message: Bytes, context: Bytes, rnd: Bytes) -> Bytes fallible(CryptoError)
verify(set: ParamSet, pk: Bytes, message: Bytes, context: Bytes, signature: Bytes) -> Bool
for_profile(p: Profile) -> ParamSet
```

- `keygen` draws the 32-byte seed ξ and answers `(pk, sk)`: the public
  key as `Bytes` and the signing key sealed; `keygen_from_seed` is FIPS
  204's `ML-DSA.KeyGen_internal` of a given ξ (a seed that is not 32
  bytes is refused).
- `sign` is `ML-DSA.Sign` (FIPS 204 § 5.2), pure (no pre-hash), hedged:
  its 32 bytes of signing randomness come from `std::os::getrandom`, so
  two signatures of one message differ and both verify.
  `sign_from_seed` takes `rnd`: 32 zero bytes is FIPS 204's
  deterministic variant, and a given `rnd` is the known-answer tests'
  form. `context` is the § 5.2 context string, at most 255 bytes, `b""`
  for none; a signature verifies only under the context it was made
  with. A longer context, an `rnd` that is not 32 bytes, or a key that
  is not its set's length is `CryptoError { kind: "mldsa_sign", … }`.
- `verify` is `ML-DSA.Verify` (§ 5.3): `true` only for a signature by
  the key behind `pk` over `message` under `context`. Wrong lengths and
  a context past 255 bytes are `false`, never an error. The external
  interface with pre-hashing (HashML-DSA) is not offered.

### SLH-DSA (`std::crypto::slhdsa`)

SLH-DSA (FIPS 205) is the stateless hash-based signature: its security
rests on the hash function alone (here SHA-256 and SHA-512), not on a
lattice problem, so it is the conservative choice where a signature
must outlive a break of ML-DSA's assumptions, at the cost of large
signatures and slow signing. It is in no profile; a program names the
set. Three of FIPS 205's twelve sets are carried, the SHA2 ones a
deployment picks between: `slhdsa::ParamSet { Sha2_128s, Sha2_128f,
Sha2_256s }`, values and patterns by their paths as the other sets are.
`s` sets sign slowly with small signatures, `f` sets quickly with large
ones; 128 is NIST security category 1, 256 category 5.

| Set | n | Public key | Signing key | Signature |
|---|---|---|---|---|
| SLH-DSA-SHA2-128s | 16 | 32 | 64 | 7856 |
| SLH-DSA-SHA2-128f | 16 | 32 | 64 | 17088 |
| SLH-DSA-SHA2-256s | 32 | 64 | 128 | 29792 |

Encodings are FIPS 205's: the public key is `PK.seed || PK.root`, the
signing key `SK.seed || SK.prf || PK.seed || PK.root`, the signature `R
|| SIG_FORS || SIG_HT`, with no framing added.

```text
keygen(set: ParamSet) -> (Bytes, SigningKey) fallible(CryptoError)
keygen_from_seed(set: ParamSet, seed: Bytes) -> (Bytes, SigningKey) fallible(CryptoError)
sign(sk: SigningKey, message: Bytes, context: Bytes) -> Bytes fallible(CryptoError)
sign_from_seed(sk: SigningKey, message: Bytes, context: Bytes, addrnd: Bytes) -> Bytes fallible(CryptoError)
verify(set: ParamSet, pk: Bytes, message: Bytes, context: Bytes, signature: Bytes) -> Bool
```

- `keygen` draws the 3n-byte seed `SK.seed || SK.prf || PK.seed` from
  `std::os::getrandom` (FIPS 205 `slh_keygen`, Algorithm 21) and answers
  `(pk, sk)`: the public key as `Bytes` and the signing key sealed
  (`slhdsa::SigningKey`, with `param_set()`, `public_key()` and the
  constant-time `matches(candidate)`; it has no `reveal`).
  `keygen_from_seed` is `slh_keygen_internal` (Algorithm 18) of a given
  seed, the known-answer tests' form and a key a program derives from a
  seed it keeps; a seed that is not 3n bytes (48, or 96 at 256s) is
  refused.
- `sign` is `slh_sign` (§ 10.2.1, Algorithm 22), pure SLH-DSA (no
  pre-hash), **hedged**: its n bytes of additional randomness `addrnd`
  come from `std::os::getrandom`, so two signatures of one message
  differ and both verify. `sign_from_seed` takes `addrnd`: FIPS 205's
  **deterministic** variant is `addrnd = PK.seed`, the public key's
  first n bytes (`std::bytes::slice(sk.public_key(), 0, n)`), and a given
  `addrnd` is the known-answer tests' form. The hedged form is the
  default because the deterministic one makes a signature a function of
  the key and message alone, which a fault or side-channel attack can
  exploit. `context` is the context string, at most 255 bytes, `b""` for
  none; a signature verifies only under the context it was made with. A
  longer context, an `addrnd` that is not n bytes, or a key that is not
  its set's length is `CryptoError { kind: "slhdsa_sign", … }`; no
  randomness is a refusal too, and `keygen`'s are `slhdsa_keygen`.
- `verify` is `slh_verify` (§ 10.3, Algorithm 24): `true` only for a
  signature by the key behind `pk` over `message` under `context`.
  Wrong lengths and a context past 255 bytes are `false`, never an
  error. The pre-hash interface (HashSLH-DSA) and the internal
  functions are not offered.

SLH-DSA-SHA2-128s signs in about a quarter of a second and -256s in
about 0.4 s on a current x86-64 core, -128f in about 12 ms; key
generation takes about 30 ms at the `s` sets and under a millisecond at
-128f, and verification under a millisecond at every set. A program
that signs on a request path picks `Sha2_128f`, or signs off it.

## Hybrids (`std::crypto::hybrid`)

A hybrid uses a classical algorithm and a post-quantum one together, so
its result stands while either holds: a key that a quantum computer
recovers from its X25519 half is still protected by its ML-KEM half,
and one that a flaw in the newer algorithm exposes is still protected
by the older.

### X25519MLKEM768 (`std::crypto::hybrid::x25519_mlkem768`)

The key encapsulation of RFC 10024's `X25519MLKEM768`, the hybrid group
TLS 1.3 negotiates, so an application's exchange is the one its TLS
connection makes:

| | Layout | Bytes |
|---|---|---|
| Encapsulation key | ML-KEM-768's `ek` (1184), then the X25519 public key (32) | 1216 |
| Ciphertext | ML-KEM-768's `ct` (1088), then the X25519 ephemeral public key (32) | 1120 |
| Shared secret | ML-KEM-768's (32), then X25519's (32) | 64 |

```text
keygen() -> (Bytes, DecapsKey) fallible(CryptoError)
keygen_from_seed(seed: Bytes) -> (Bytes, DecapsKey) fallible(CryptoError)
encaps(ek: Bytes) -> (Bytes, std::crypto::SharedSecret) fallible(CryptoError)
encaps_from_seed(ek: Bytes, m: Bytes, eph: Bytes) -> (Bytes, std::crypto::SharedSecret) fallible(CryptoError)
decaps(dk: DecapsKey, ct: Bytes) -> std::crypto::SharedSecret fallible(CryptoError)
```

- `keygen_from_seed` takes 96 bytes: ML-KEM-768's `d || z` (64, FIPS
  203 `ML-KEM.KeyGen_internal`), then the X25519 secret key (32).
  `keygen` draws them. `DecapsKey { dk, sk, ek }` is sealed, with
  `encaps_key()` (public) and a constant-time `matches` of `dk || sk`.
- `encaps_from_seed` takes ML-KEM's 32-byte message `m` and the 32-byte
  X25519 ephemeral secret `eph`: the known-answer tests' form, which
  must otherwise be fresh randomness. `encaps` draws both.
- The secret is `std::crypto::SharedSecret`, the sealed secret X25519's
  `agree` answers. Its `derive` (HKDF-SHA256) and
  `aead::xchacha20poly1305::derive_key` key a cipher from it. The
  concatenation itself is no key: derive one, with an `info` that names
  the use.
- **What it provides.** A key encapsulation: the holder of `dk` and the
  sender of `ct` share a secret no one else can compute, as long as
  either ML-KEM-768 or X25519 holds. It does not authenticate either
  end, and binds nothing the two exchanged. RFC 10024's security
  analysis (§ 6) is of the group inside TLS 1.3, whose handshake
  authenticates the peer and derives the keys over its whole
  transcript. A program that sends `ek` and `ct` itself and keys a
  cipher from the secret has neither property, so an attacker who can
  replace either message can sit in the middle. For traffic, `std::io::tls`
  negotiates this group where the linked OpenSSL has it. The KEM's own
  uses are inside a protocol that authenticates both ends (a signature
  over the exchange, for instance) and binds the encapsulation key, the
  ciphertext and both identities into its key derivation.
- As with ML-KEM, a ciphertext not made for the key yields a secret its
  sender does not share, never an error. An X25519 public key of small
  order, which makes X25519's half all zeros, is refused on either side,
  as TLS 1.3 refuses it (RFC 8446 § 7.4.2). So is an encapsulation key
  that is not 1216 bytes or fails FIPS 203's modulus check, a
  ciphertext that is not 1120 bytes, a seed that is not 96 bytes, and
  randomness that is not 32: `CryptoError { kind: "hybrid_keygen" |
  "hybrid_encaps" | "hybrid_decaps" }`.

### Ed25519 + ML-DSA-65 (`std::crypto::hybrid::ed25519_mldsa65`)

A composite signature: Ed25519 and ML-DSA-65 sign one message, each
under a context of its own, and a signature verifies only when both
halves do.

```text
keygen() -> (String, SigningKey) fallible(CryptoError)
keygen_from_seed(seed: Bytes) -> (String, SigningKey) fallible(CryptoError)
sign(sk: SigningKey, message: Bytes) -> String fallible(CryptoError)
sign_from_seed(sk: SigningKey, message: Bytes, rnd: Bytes) -> String fallible(CryptoError)
verify(pk: String, message: Bytes, signature: String) -> Bool
```

- **The encoding.** A public key is
  `hybrid:<Ed25519 public key>.<ML-DSA-65 public key>` and a signature
  is `hybrid:<Ed25519 signature>.<ML-DSA-65 signature>`, each half in
  lowercase hex: 7 + 64 + 1 + 3904 characters for a key and
  7 + 128 + 1 + 6618 for a signature. Text, because the
  rows it signs in a Record are text: a DNA record signs its own rows,
  its card and its envelopes with it (spec/dna.md § The record), where
  an older record's rows were `ed25519:<hex>`, which still verify.
  `std::secret::Credential.sign_hybrid` signs with a key of this
  construction held in the vault (spec/stdlib.md § `std::secret`).
  `verify` accepts exactly that form: another prefix, uppercase or
  non-hex digits, a half of another length, or anything after it is
  `false`.
- **The contexts.** ML-DSA-65 signs the message under FIPS 204 § 5.2's
  context `"hale hybrid ed25519-mldsa65 v1: ml-dsa-65"`. Ed25519 (RFC
  8032, which has no context of its own) signs
  `0x00 || len(c) || c || message`, FIPS 204's framing, with
  `c = "hale hybrid ed25519-mldsa65 v1: ed25519"`. Neither half is
  therefore a plain signature of the message, nor the other half's, so
  a half taken out of a composite verifies nowhere else.
- `keygen_from_seed` takes 64 bytes: the Ed25519 seed (32), then
  ML-DSA-65's ξ (32). `sign` is hedged (ML-DSA's 32 bytes of randomness
  from `std::os::getrandom`); `sign_from_seed` takes them, 32 zero
  bytes being FIPS 204's deterministic variant. `SigningKey { ed, dsa,
  pk }` is sealed, with `public_key()` and a constant-time `matches` of
  the two secret keys. A seed, key or `rnd` of the wrong length is
  `CryptoError { kind: "hybrid_keygen" | "hybrid_sign" }`.

## LMS and HSS verification (`std::crypto::lms`)

```text
verify(pk: Bytes, message: Bytes, signature: Bytes) -> Bool
hss_verify(pk: Bytes, message: Bytes, signature: Bytes) -> Bool
```

The Leighton-Micali hash-based signatures of RFC 8554 and NIST SP
800-208, for signatures made elsewhere: firmware and release signing,
where a signer keeps its one-time-key state in hardware. Only
verification is offered. LMS signing is stateful, and a signer that
loses its state reuses a one-time key, which a library cannot prevent
for a program.

- `verify` is RFC 8554 § 5.4.2 (Algorithm 6a) over an LMS public key
  `type || otstype || I || T[1]`, and `hss_verify` is § 6.3 (Algorithm
  8) over `L || pub[0]`, with 1 through 8 levels, each level's key
  signed by the one above it.
- Every SHA-256 set is verified: RFC 8554's (n = m = 32) and SP
  800-208's SHA-256/192 (n = m = 24, SHA-256 truncated to 24 bytes), at
  every height (5, 10, 15, 20, 25) and Winternitz width (1, 2, 4, 8).
  The SHAKE256 sets are not. A key or signature naming one, or any
  typecode, length or level count that does not fit, is `false`, never
  an error. The root is compared in constant time.

## Implementation and targets

The classical primitives are **Monocypher 4.0.3**'s core (BSD-2-Clause or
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

The post-quantum primitives are PQClean's `clean` implementations of
`ml-kem-{512,768,1024}` and `ml-dsa-{44,65,87}` with its shared Keccak,
vendored unmodified under
`crates/hale-codegen/runtime/third_party/pqclean` (CC0 and public
domain; its README names the upstream commit). They are portable C99
with no assembly. `runtime/lotus_pqc.c` is the glue (`lotus_mlkem_*`,
`lotus_mldsa_*`): bytes in, bytes out, the FIPS 203 § 7 input checks,
constant-time comparison of `H(ek)`, and wiping of its secret
intermediates. The Hale half (the functions, the enums and the sealed loci) is
`crates/hale-stdlib/hl/crypto_pqc.hl`, appended only to a program that
names `std::crypto::mlkem`, `std::crypto::mldsa` or
`std::crypto::Profile`, since every declaration of the bundled standard
library is lowered into every program. The C units are compiled once
per flag set into the runtime's object cache and linked only into a
program that still calls `lotus_mlkem_*` / `lotus_mldsa_*` after
optimization, natively and in a
cross build (linux x86_64 and arm64, macOS arm64, the musl targets).

SLH-DSA is **slhdsa-c**, the pq-code-package project's portable C
implementation of FIPS 205 (Apache-2.0 OR ISC OR MIT), vendored
unmodified under `crates/hale-codegen/runtime/third_party/slhdsa` at
commit `dbfe42e6` (2026-12-01; the README there names the files): its
FIPS 205 core, its SHA2 instantiation and its own SHA-256 and SHA-512,
with no SHAKE, no pre-hash mode, no assembly and no allocation.
`runtime/lotus_slhdsa.c` is the glue (`lotus_slhdsa_keygen`,
`lotus_slhdsa_sign`, `lotus_slhdsa_verify`), in `lotus_pqc.c`'s
conventions: bytes in, bytes out, the parameter set as FIPS 205 Table
2's row among the SHA2 sets (1, 2 and 5), no entropy of its own, and its
copies of secret inputs wiped. The Hale half is
`crates/hale-stdlib/hl/crypto_slhdsa.hl`, appended only to a program
that names `std::crypto::slhdsa`; the C units are compiled once per flag
set into the runtime's object cache and linked only into a program that
still calls `lotus_slhdsa_*` after optimization, natively and in a cross
build, separately from PQClean's, so a program that uses one family
carries none of the other.

The hybrids and LMS verification are Hale bodies over primitives
already in the runtime: `crates/hale-stdlib/hl/crypto_hybrid.hl` over
`__mlkem_*`, `__mldsa_*`, `__x25519*` and `ed25519_*` (appended, with
`crypto_pqc.hl` and `crypto_monocypher.hl`, only to a program that
names `std::crypto::hybrid`; the composite signature's framing, its
contexts and text form, is the bundled `crypto.hl`'s, since
`std::secret::Credential.sign_hybrid` signs with it in any program), and
`crates/hale-stdlib/hl/crypto_lms.hl`
over `std::crypto::sha256` (appended only to a program that names
`std::crypto::lms`).

**wasm32: not available yet.** The post-quantum units are not built
or tested for wasm32, so a wasm32 program that names
`std::crypto::mlkem`, `std::crypto::mldsa`, `std::crypto::slhdsa` or a
hybrid is refused by the check (`target wasm`), and one that reaches
their primitives another way is refused at link time, with an error
that says so. `std::crypto::lms` needs nothing but SHA-256 and is
available on every target.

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

`tests/hale/crypto_mlkem_test.hl` and `tests/hale/crypto_mldsa_test.hl`
hold the primitives to NIST's ACVP vectors (FIPS 203 key generation,
encapsulation, decapsulation and both key checks; FIPS 204 key
generation, deterministic and hedged signing with a context, and
verification), naming each vector's vsId and tcId, and then to round
trips, tampering and the refusals above.

`tests/hale/crypto_slhdsa_test.hl` holds SLH-DSA to NIST's ACVP vectors
(vsId 53, `SLH-DSA-keyGen-FIPS205`, `SLH-DSA-sigGen-FIPS205` and
`SLH-DSA-sigVer-FIPS205`) at each of the three sets: key generation,
deterministic and hedged signing of the external pure interface with a
context (each signature compared by its SHA-256 and then verified), and
one signature that verifies and one over a modified message that does
not; then round trips, tampering of the message, context, randomizer,
hypertree signature and public key, a foreign key, and the refusals
above, naming each vector's tgId and tcId.

`tests/hale/crypto_hybrid_test.hl` holds X25519MLKEM768 to each half's
published vectors: NIST ACVP ML-KEM-768 key generation (vsId 42, tcId
26), encapsulation (tcId 26) and decapsulation (tcId 86) with RFC 7748
§ 6.1's exchange as the X25519 halves, checking each part of the key,
the ciphertext and the 64-byte secret in place. Then round trips, a
tampered ciphertext's disagreeing secret, a cipher keyed on both ends,
and the refusals above. The composite has no published vectors, being
this chapter's construction: its halves are held to plain Ed25519 over
the framed message and plain ML-DSA-65 under the context named above
(and to failing without them), one deterministic key and signature are
pinned by their SHA-256, and mixed halves, foreign keys and every
variation of the encoding are refused.

`tests/hale/crypto_lms_test.hl` holds LMS and HSS to RFC 8554 appendix
F's test cases 1 and 2 (two-level HSS at H5/W8 and H10+H5/W4+W8), and
SP 800-208's SHA-256/192 to NIST ACVP's `LMS-sigVer-1.0` (tcIds 3 to 7)
and `LMS-sigVer-SP800-208` (tcId 6), valid and tampered, each against
ACVP's verdict. Then a flipped byte across a whole signature, a
truncated or extended one, another level count and a SHAKE256 key.
