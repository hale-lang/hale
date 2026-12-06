/* lotus_slhdsa.c — `std::crypto::slhdsa`'s primitives: SLH-DSA (FIPS 205,
 * the stateless hash-based signature) at SLH-DSA-SHA2-128s,
 * SLH-DSA-SHA2-128f and SLH-DSA-SHA2-256s, over slhdsa-c
 * (runtime/third_party/slhdsa, Apache-2.0 OR ISC OR MIT; see its README).
 *
 * The conventions are `lotus_pqc.c`'s. Sans-entropy: bytes in, bytes out.
 * Every random input — key generation's SK.seed || SK.prf || PK.seed (3n
 * bytes) and signing's addrnd (n bytes) — is drawn by the Hale caller
 * (`std::os::getrandom`) and passed in, so this file draws none and the
 * deterministic forms (`keygen_from_seed`, `sign_from_seed`, the
 * known-answer tests) are the same code as the random ones. slhdsa-c
 * takes both as arguments (`slh_keygen_internal`, `slh_sign`), so nothing
 * here stands in for a random-bytes source.
 *
 * The parameter set crosses as one 64-bit little-endian integer, FIPS 205
 * Table 2's row among its SHA2 sets: 1 SLH-DSA-SHA2-128s, 2 -128f and 5
 * -256s (3, 4 and 6, the 192-bit sets and -256f, are not built in). A
 * wrong length, a context past 255 bytes or an unknown parameter set
 * answers an empty Bytes (one 0 byte for a verification), which the Hale
 * side turns into a CryptoError. The copies of secret inputs this file
 * makes are wiped before return. Results land where every runtime Bytes
 * result does (`lotus_caller_or_global_bytes_create`). */
#include <stddef.h>
#include <stdint.h>
#include "slh_dsa.h"

int64_t lotus_bytes_len(const void *b);
void *lotus_bytes_data(void *b);
void *lotus_caller_or_global_bytes_create(int64_t len);

/* ---- bytes ----------------------------------------------------------------- */

static const uint8_t *lotus_slhdsa_bytes(const void *b) {
    return b ? (const uint8_t *)b + sizeof(int64_t) : (const uint8_t *)"";
}

static int64_t lotus_slhdsa_len(const void *b) { return b ? lotus_bytes_len(b) : 0; }

static void lotus_slhdsa_wipe(void *p, size_t n) {
    volatile uint8_t *v = (volatile uint8_t *)p;
    for (size_t i = 0; i < n; i++) v[i] = 0;
}

static void *lotus_slhdsa_empty(void) { return lotus_caller_or_global_bytes_create(0); }

/* A Bytes of `n` bytes for the caller to fill, or NULL. */
static uint8_t *lotus_slhdsa_out(int64_t n, void **blob) {
    *blob = lotus_caller_or_global_bytes_create(n);
    return *blob ? (uint8_t *)lotus_bytes_data(*blob) : NULL;
}

/* A one-byte answer: 1 or 0. */
static void *lotus_slhdsa_verdict(int yes) {
    void *blob;
    uint8_t *out = lotus_slhdsa_out(1, &blob);
    if (!out) return lotus_slhdsa_empty();
    out[0] = yes ? 1 : 0;
    return blob;
}

/* The parameter set a 64-bit little-endian number names (decoded as
 * `lotus_pqc_set` decodes), or NULL for any other number or length. */
static const slh_param_t *lotus_slhdsa_set(const void *b) {
    if (lotus_slhdsa_len(b) != 8) return NULL;
    const uint8_t *p = lotus_slhdsa_bytes(b);
    uint64_t v = 0;
    for (int k = 7; k >= 0; k--) v = (v << 8) | p[k];
    switch (v) {
    case 1: return &slh_dsa_sha2_128s;
    case 2: return &slh_dsa_sha2_128f;
    case 5: return &slh_dsa_sha2_256s;
    default: return NULL;
    }
}

/* n, the set's security parameter in bytes (16 or 32): a public key is
 * 2n bytes, a secret key 4n. */
static int64_t lotus_slhdsa_n(const slh_param_t *prm) { return (int64_t)slh_pk_sz(prm) / 2; }

/* ---- SLH-DSA --------------------------------------------------------------- */

/* `__slhdsa_keygen(set, seed)`: pk || sk of a 3n-byte seed SK.seed ||
 * SK.prf || PK.seed (FIPS 205 slh_keygen_internal, Algorithm 18), or
 * empty. pk is PK.seed || PK.root (2n), sk SK.seed || SK.prf || PK.seed
 * || PK.root (4n). */
void *lotus_slhdsa_keygen(const void *set_b, const void *seed_b) {
    const slh_param_t *prm = lotus_slhdsa_set(set_b);
    if (!prm) return lotus_slhdsa_empty();
    int64_t n = lotus_slhdsa_n(prm);
    if (lotus_slhdsa_len(seed_b) != 3 * n) return lotus_slhdsa_empty();
    void *blob;
    uint8_t *out = lotus_slhdsa_out(6 * n, &blob);
    if (!out) return lotus_slhdsa_empty();
    uint8_t seed[96];
    for (int64_t i = 0; i < 3 * n; i++) seed[i] = lotus_slhdsa_bytes(seed_b)[i];
    slh_keygen_internal(out + 2 * n, out, seed, seed + n, seed + 2 * n, prm);
    lotus_slhdsa_wipe(seed, sizeof seed);
    return blob;
}

/* `__slhdsa_sign(set, sk, message, context, addrnd)`: the signature of
 * slh_sign (pure SLH-DSA, FIPS 205 § 10.2.1, Algorithm 22, with a context
 * string of at most 255 bytes) over n bytes of additional randomness
 * addrnd — PK.seed for the deterministic variant — or empty. */
void *lotus_slhdsa_sign(const void *set_b, const void *sk_b, const void *msg_b, const void *ctx_b,
                        const void *addrnd_b) {
    const slh_param_t *prm = lotus_slhdsa_set(set_b);
    if (!prm) return lotus_slhdsa_empty();
    int64_t n = lotus_slhdsa_n(prm);
    if (lotus_slhdsa_len(sk_b) != 4 * n || lotus_slhdsa_len(ctx_b) > 255 || lotus_slhdsa_len(addrnd_b) != n) {
        return lotus_slhdsa_empty();
    }
    int64_t sig_len = (int64_t)slh_sig_sz(prm);
    void *blob;
    uint8_t *out = lotus_slhdsa_out(sig_len, &blob);
    if (!out) return lotus_slhdsa_empty();
    uint8_t sk[128], addrnd[32];
    for (int64_t i = 0; i < 4 * n; i++) sk[i] = lotus_slhdsa_bytes(sk_b)[i];
    for (int64_t i = 0; i < n; i++) addrnd[i] = lotus_slhdsa_bytes(addrnd_b)[i];
    const uint8_t *m = lotus_slhdsa_bytes(msg_b), *ctx = lotus_slhdsa_bytes(ctx_b);
    size_t mlen = (size_t)lotus_slhdsa_len(msg_b), ctxlen = (size_t)lotus_slhdsa_len(ctx_b);
    size_t got = slh_sign(out, m, mlen, ctx, ctxlen, sk, addrnd, prm);
    lotus_slhdsa_wipe(sk, sizeof sk);
    lotus_slhdsa_wipe(addrnd, sizeof addrnd);
    if ((int64_t)got != sig_len) return lotus_slhdsa_empty();
    return blob;
}

/* `__slhdsa_verify(set, pk, message, context, signature)`: one byte, 1
 * when the signature is the key's over the message and context (pure
 * SLH-DSA, FIPS 205 § 10.3, Algorithm 24), else 0 (an empty Bytes only
 * when the answer cannot be allocated). */
void *lotus_slhdsa_verify(const void *set_b, const void *pk_b, const void *msg_b, const void *ctx_b,
                          const void *sig_b) {
    const slh_param_t *prm = lotus_slhdsa_set(set_b);
    if (!prm) return lotus_slhdsa_verdict(0);
    if (lotus_slhdsa_len(pk_b) != (int64_t)slh_pk_sz(prm) || lotus_slhdsa_len(sig_b) != (int64_t)slh_sig_sz(prm)
        || lotus_slhdsa_len(ctx_b) > 255) {
        return lotus_slhdsa_verdict(0);
    }
    const uint8_t *pk = lotus_slhdsa_bytes(pk_b), *m = lotus_slhdsa_bytes(msg_b), *ctx = lotus_slhdsa_bytes(ctx_b),
                  *sig = lotus_slhdsa_bytes(sig_b);
    size_t mlen = (size_t)lotus_slhdsa_len(msg_b), ctxlen = (size_t)lotus_slhdsa_len(ctx_b),
           siglen = (size_t)lotus_slhdsa_len(sig_b);
    return lotus_slhdsa_verdict(slh_verify(m, mlen, sig, siglen, ctx, ctxlen, pk, prm) == 1);
}
