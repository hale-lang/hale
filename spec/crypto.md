# Cryptography (`std::crypto`)

This chapter is the contract for `std::crypto`'s keyed primitives. Its
first sections are shared by every algorithm in it: the agility rule,
how secret material is held, and where randomness comes from. The
algorithms follow, each family in its own part; the post-quantum part
(ML-KEM, FIPS 203, and ML-DSA, FIPS 204, with the profile that picks
their parameter sets) is decision F.67 in [decisions.md](decisions.md).
The classical rows (the hashes, HMAC, ECDSA P-256, RSA-PSS, Ed25519,
secp256k1) are listed in [stdlib.md](stdlib.md) § `std::crypto`.

## The agility rule

**Every algorithm choice is named in data.** A key, a ciphertext or a
signature never stands for "whatever the program was built with": the
parameter set is an argument of every call that makes or reads one
(`std::crypto::mlkem::ParamSet::K768`, `std::crypto::mldsa::ParamSet::D65`),
a sealed key carries the set it was made for (`DecapsKey.param_set()`,
`SigningKey.param_set()`), and a program's default is a value
(`std::crypto::Profile`), not a build flag. Moving a program from one
set to another, or from NIST's sets to CNSA 2.0's, changes a value the
program passes; nothing is rebuilt with a different switch, and two sets
are usable side by side in one program. A format that stores or sends
one of these values (a record row, a token, a wire message) names the
algorithm and set beside it, so the next change is a new value and not a
reinterpretation of old bytes.

## Secret material

This rule is shared by every keyed algorithm in `std::crypto`. Public
values (an encapsulation key, a ciphertext, a public key, a signature,
a nonce) are `Bytes`. **A secret is a sealed value**: a secret key or a
shared secret is a `@sealed` locus ([semantics.md](semantics.md) §
"`@sealed` and a revealed secret") whose `params` are read only by its
own methods, made by a free function and used through its methods, and
none has a `reveal`. The post-quantum part's are the decapsulation key
`std::crypto::mlkem::DecapsKey`, the signing key
`std::crypto::mldsa::SigningKey` and the shared secret
`std::crypto::mlkem::SharedSecret`: no program reads `key.dk` or
`ss.ss`.

What leaves, and how:

| Locus | Methods |
|---|---|
| `DecapsKey { set, dk }` | `param_set()`, `encaps_key() -> Bytes` (public: FIPS 203 keeps `ek` inside `dk`), `matches(candidate: Bytes) -> Bool` |
| `SigningKey { set, sk, pk }` | `param_set()`, `public_key() -> Bytes`, `matches(candidate: Bytes) -> Bool` |
| `SharedSecret { ss }` | `matches(candidate: Bytes) -> Bool`, `equals(other: SharedSecret) -> Bool`, `derive(salt: Bytes, info: Bytes, length: Int) -> Bytes` |

- `matches` and `equals` compare in constant time (the time depends on
  the lengths alone). They answer a yes or no about the whole value,
  which is how a known-answer test checks a secret it was given and how
  the two ends of an exchange confirm they agree.
- `derive` is HKDF-SHA256 (RFC 5869) with the shared secret as the
  input keying material: `length` bytes (1 through 8160) bound to `salt`
  (empty means 32 zero bytes) and `info`. It is the one way key material
  leaves a `SharedSecret`, and what it returns is derived, not the
  secret, and is not tracked, as `std::secret::Signer.sign`'s MAC is
  not.
- Privileged methods carry the `secret_use` effect class, so a claim
  such as `forbid reaches(plugins, effects(secret_use))` sees them.

**Why this shape.** The language confines a value, not a byte: what
`@sealed` gives is that nothing outside the locus names its state. A
locus method may not hand back a locus (the factory rule, semantics.md
§ "Locus method dispatch"), so the operations that produce a
secret are free functions that build the sealed value
(`std::io::file::open` is the precedent), and the operations over a
secret are its methods. A literal `DecapsKey { set, dk }` or
`SigningKey { set, sk, pk }` imports a key a program already holds,
since `@sealed` leaves the write side open (whoever writes the literal
holds the bytes already); a `SharedSecret { ss }` literal likewise. The
`__`-named methods (`DecapsKey.__decaps`, `SigningKey.__sign`) are the
standard library's own, as `Credential.__resolved` is: they are how
`decaps` and `sign` reach the key, and are not part of the surface.

**The seed is the key.** A key made by `keygen` lives as long as its
locus and is not written anywhere; to keep a key across runs, a program
keeps the seed it passes to `keygen_from_seed` (64 bytes for ML-KEM, 32
for ML-DSA) the way it keeps any secret, for example in the vault
behind `std::secret::Credential`.

**Wiping.** The runtime wipes its own copies of seeds, signing
randomness and intermediate hashes before a call returns. The bytes a
sealed locus holds live in its arena until the locus dissolves, as
`std::secret`'s do; zeroization of arena memory is out of scope here
as it is there.

## Randomness

The primitives draw no entropy of their own: the Hale bodies draw it
with `std::os::getrandom` (`getrandom(2)`, `/dev/urandom` when the call
is missing) and pass it in, so the seeded and the random forms are one
code path. Under recording, the observation journal records each
`getrandom` call by its identity and length and **never the bytes it
drew**, under every policy (LOTUS_OBS_RECORD_ENV=full included): a
recording would otherwise hold every key the run made. A replay of such
a run draws live and names the withheld read
([runtime.md](runtime.md) § Input journal).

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

### Implementation and targets

The primitives are PQClean's `clean` implementations of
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

**wasm32: not available.** PQClean's incremental SHAKE allocates its
state with `malloc`, which the freestanding wasm runtime does not
provide, so a wasm32 build of a program that reaches
`std::crypto::mlkem` or `std::crypto::mldsa` is refused at link time
with an error that says so.

### Known-answer tests

`tests/hale/crypto_mlkem_test.hl` and `tests/hale/crypto_mldsa_test.hl`
hold the primitives to NIST's ACVP vectors (FIPS 203 key generation,
encapsulation, decapsulation and both key checks; FIPS 204 key
generation, deterministic and hedged signing with a context, and
verification), naming each vector's vsId and tcId, and then to round
trips, tampering and the refusals above.
