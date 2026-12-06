# runtime/stdlib — where the stdlib lives (and where it doesn't)

The `.hl` files in this directory are the stdlib modules written
in Hale itself. **They are not the whole stdlib.** A number of
namespaces exist only as compiler builtins — rows of
`crates/hale-types/src/stdlib_surface.rs` with an intrinsic id,
lowered by the id's arm in `crates/hale-codegen/src/codegen.rs`
(`lower_std_intrinsic`) over C
primitives in `../lotus_arena.c` / `../lotus_tls.c` — and have
**no `.hl` file here**. Grepping this directory for them finds
nothing, which has repeatedly read as "doesn't exist" downstream
(Crumb batch-4 reported `std::crypto` missing this way; the same
wall was hit earlier for `std::str`).

Builtin-only namespaces (no `.hl` in this directory):

| namespace | what | implementation |
|---|---|---|
| `std::crypto` | sha1/sha256/sha512, hmac_sha256/384/512, keccak256, crc32, ecdsa_p256_sign/verify, rsa_pss_sha256_sign/verify, ed25519_sign/verify, secp256k1_verify (and `ed25519_keypair`, `secp256k1_public_key/sign/recover`, the fns in `crypto.hl`; spec/crypto.md's AEAD, BLAKE2b, HKDF, Argon2id and X25519 with their sealed keys in `crypto_monocypher.hl`, appended on demand); `std::crypto::mlkem` / `mldsa` and `Profile` (F.67: the fns, enums and sealed loci in `crypto_pqc.hl`, appended to a program that names one, over the `__mlkem_*` / `__mldsa_*` primitives); `std::crypto::slhdsa` (SLH-DSA: the fns, enum and sealed signing key in `crypto_slhdsa.hl`, appended to a program that names it, over the `__slhdsa_*` primitives) | C in `lotus_arena.c` (hashes, hand-rolled) + `lotus_tls.c` (ECDSA, RSA-PSS, secp256k1, OpenSSL) + `lotus_ed25519.c` (Ed25519) and `lotus_monocypher.c` (XChaCha20-Poly1305, BLAKE2b, Argon2id, X25519), over Monocypher in `third_party/monocypher`, + `lotus_pqc.c` (ML-KEM, ML-DSA, over PQClean in `third_party/pqclean`) + `lotus_slhdsa.c` (SLH-DSA, over slhdsa-c in `third_party/slhdsa`); lowering in `src/stdlib/crypto.rs` |
| `std::str` | index_of, substring, byte_at_unchecked, range_* family, parse_int/float, from_bytes, … (`cut`, `cut_last`, the `trim_*` affix and end trims, `last_index_of`, `eq_ignore_case` and `parse_bool` are `str_helpers.hl`'s bodies; the `ByteView` surface is `str_view.hl`'s) | C + codegen arms, Hale bodies |
| `std::math` | sqrt, pow, trig, floor/ceil/round, int↔float | libm + codegen arms |
| `std::time` | sleep, monotonic, monotonic_ns, now, current, iso8601, parse_time, … (the types are `time.hl`'s; `parse_rfc3339` is `time_rfc3339.hl`'s body over `parse_time`) | C + codegen (`src/stdlib/time.rs`) |
| `std::bytes` | from_string, read_*/append_* binary pack | C + codegen |
| `std::text::base64` | encode/decode (+ url variants) | C in `lotus_tls.c` |
| `std::rand` | random numbers | C + codegen |
| `std::env` / `std::os` / `std::diag` | args, env vars, platform, diag counters | C + codegen |
| `std::decimal` | Decimal helpers | codegen (i128 mantissa ops) |
| `std::compress` / `std::tar` | gzip/deflate, ustar | C (zlib) + codegen |
| `std::io::fs` / `std::io::stdin` / `std::io::stdout` | filesystem + stdio | C + codegen |
| `std::io::tls` | TLS client (connect/upgrade/send/recv; `Options` and the calls that take one or read the peer in `io_tls.hl`, appended on demand) and TLS server (`ServerOptions`, whose handshake the TCP substrate's consumer runs, `io_tcp_serve.hl`; `io_tls.hl` is appended with the substrate) | C in `lotus_tls.c` (a context per distinct options, a server's keyed `role=server`); `io_tls.hl`'s primitives lower through `src/stdlib/crypto.rs`'s Bytes-to-Bytes table |
| `std::ring` | SPSC ring primitive | C + codegen |

The authoritative name list for *every* namespace — `.hl`-backed
or builtin — is `crates/hale-types/src/stdlib_surface.rs`, and
`hale doc --stdlib` renders the whole surface with signatures.
The user-facing contract lives in `spec/stdlib.md`.

If you add a builtin-only namespace, add a row here.
