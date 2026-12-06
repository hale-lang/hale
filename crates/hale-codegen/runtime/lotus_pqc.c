/* lotus_pqc.c — `std::crypto`'s post-quantum primitives (F.67): ML-KEM
 * (FIPS 203) at 512, 768 and 1024, and ML-DSA (FIPS 204) at 44, 65 and
 * 87, over PQClean's `clean` implementations (runtime/third_party/pqclean,
 * CC0; see its README).
 *
 * Sans-entropy: bytes in, bytes out. Every random input — ML-KEM's
 * 64-byte key-generation seed d||z and 32-byte encapsulation message m,
 * ML-DSA's 32-byte key-generation seed xi and 32-byte signing randomness
 * rnd — is drawn by the Hale caller (`std::os::getrandom`) and passed in,
 * so this file draws none and the deterministic forms (`keygen_from_seed`,
 * the known-answer tests) are the same code as the random ones. ML-KEM
 * has derandomized entry points; ML-DSA's key generation and signing call
 * `randombytes`, which this file defines as a read from the bytes the
 * call in progress fed it (thread-local, so concurrent calls on other
 * threads do not mix).
 *
 * Inputs are checked as FIPS 203 requires before use: an encapsulation
 * key's coefficients must all be below q (§7.2), and a decapsulation key
 * must carry the hash of its own encapsulation key (§7.3). A wrong length,
 * a failed check or an unknown parameter set answers an empty Bytes (or 0
 * for a verification), which the Hale side turns into a CryptoError.
 * Secret intermediates are wiped before return. Results land where every
 * runtime Bytes result does (`lotus_caller_or_global_bytes_create`). */
#include <stddef.h>
#include <stdint.h>
#include <stdlib.h>
#include "fips202.h"

int64_t lotus_bytes_len(const void *b);
void *lotus_bytes_data(void *b);
void *lotus_caller_or_global_bytes_create(int64_t len);

/* PQClean's entry points (their api.h / kem.h, declared here so no two
 * parameter sets' params.h meet in one unit). */
#define LOTUS_MLKEM_DECL(P) \
    int P##_crypto_kem_keypair_derand(uint8_t *pk, uint8_t *sk, const uint8_t *coins); \
    int P##_crypto_kem_enc_derand(uint8_t *ct, uint8_t *ss, const uint8_t *pk, const uint8_t *coins); \
    int P##_crypto_kem_dec(uint8_t *ss, const uint8_t *ct, const uint8_t *sk);
LOTUS_MLKEM_DECL(PQCLEAN_MLKEM512_CLEAN)
LOTUS_MLKEM_DECL(PQCLEAN_MLKEM768_CLEAN)
LOTUS_MLKEM_DECL(PQCLEAN_MLKEM1024_CLEAN)
#define LOTUS_MLDSA_DECL(P) \
    int P##_crypto_sign_keypair(uint8_t *pk, uint8_t *sk); \
    int P##_crypto_sign_signature_ctx(uint8_t *sig, size_t *siglen, const uint8_t *m, size_t mlen, \
                                      const uint8_t *ctx, size_t ctxlen, const uint8_t *sk); \
    int P##_crypto_sign_verify_ctx(const uint8_t *sig, size_t siglen, const uint8_t *m, size_t mlen, \
                                   const uint8_t *ctx, size_t ctxlen, const uint8_t *pk);
LOTUS_MLDSA_DECL(PQCLEAN_MLDSA44_CLEAN)
LOTUS_MLDSA_DECL(PQCLEAN_MLDSA65_CLEAN)
LOTUS_MLDSA_DECL(PQCLEAN_MLDSA87_CLEAN)

/* ---- the feed PQClean's randombytes reads ------------------------------ */

static _Thread_local const uint8_t *lotus_pqc_feed;
static _Thread_local size_t lotus_pqc_feed_len;

/* PQClean's `randombytes` (common/randombytes.h names it so): the bytes the
 * call in progress fed, in order. A call that fed too few is a bug in this
 * file, never an input, so it stops the program rather than sign with
 * zeros. */
int PQCLEAN_randombytes(uint8_t *out, size_t n) {
    if (lotus_pqc_feed == NULL || n > lotus_pqc_feed_len) abort();
    for (size_t i = 0; i < n; i++) out[i] = lotus_pqc_feed[i];
    lotus_pqc_feed += n;
    lotus_pqc_feed_len -= n;
    return 0;
}

static void lotus_pqc_fed(const uint8_t *bytes, size_t n) {
    lotus_pqc_feed = bytes;
    lotus_pqc_feed_len = n;
}

static void lotus_pqc_unfed(void) {
    lotus_pqc_feed = NULL;
    lotus_pqc_feed_len = 0;
}

/* ---- bytes ----------------------------------------------------------------- */

static const uint8_t *lotus_pqc_bytes(const void *b) {
    return b ? (const uint8_t *)b + sizeof(int64_t) : (const uint8_t *)"";
}

static int64_t lotus_pqc_len(const void *b) { return b ? lotus_bytes_len(b) : 0; }

static void lotus_pqc_wipe(void *p, size_t n) {
    volatile uint8_t *v = (volatile uint8_t *)p;
    for (size_t i = 0; i < n; i++) v[i] = 0;
}

static void *lotus_pqc_empty(void) { return lotus_caller_or_global_bytes_create(0); }

/* A Bytes of `n` bytes for the caller to fill, or NULL. */
static uint8_t *lotus_pqc_out(int64_t n, void **blob) {
    *blob = lotus_caller_or_global_bytes_create(n);
    return *blob ? (uint8_t *)lotus_bytes_data(*blob) : NULL;
}

/* The parameter set's number: one 64-bit little-endian integer (the Hale
 * side's `std::u64::to_le_bytes`), or -1 for anything else, which no
 * set's sizes accept. */
static int64_t lotus_pqc_set(const void *b) {
    if (lotus_pqc_len(b) != 8) return -1;
    const uint8_t *p = lotus_pqc_bytes(b);
    uint64_t v = 0;
    for (int k = 7; k >= 0; k--) v = (v << 8) | p[k];
    return v > 1024 ? -1 : (int64_t)v;
}

/* A one-byte answer: 1 or 0. */
static void *lotus_pqc_verdict(int yes) {
    void *blob;
    uint8_t *out = lotus_pqc_out(1, &blob);
    if (!out) return lotus_pqc_empty();
    out[0] = yes ? 1 : 0;
    return blob;
}

static int lotus_pqc_equal(const uint8_t *a, const uint8_t *b, size_t n) {
    uint8_t d = 0;
    for (size_t i = 0; i < n; i++) d |= (uint8_t)(a[i] ^ b[i]);
    return d == 0;
}

/* ---- ML-KEM ---------------------------------------------------------------- */

typedef struct {
    int64_t k;        /* module rank */
    int64_t ek, dk, ct;
} lotus_mlkem_set;

static int lotus_mlkem_sizes(int64_t set, lotus_mlkem_set *s) {
    switch (set) {
    case 512: *s = (lotus_mlkem_set){2, 800, 1632, 768}; return 1;
    case 768: *s = (lotus_mlkem_set){3, 1184, 2400, 1088}; return 1;
    case 1024: *s = (lotus_mlkem_set){4, 1568, 3168, 1568}; return 1;
    default: return 0;
    }
}

/* FIPS 203 §7.2: every 12-bit coefficient of the key's 384k encoded bytes
 * is below q = 3329 (ByteEncode12(ByteDecode12(ek)) == ek). */
static int lotus_mlkem_ek_ok(const uint8_t *ek, int64_t k) {
    for (int64_t i = 0; i < 384 * k; i += 3) {
        uint16_t a = (uint16_t)(ek[i] | ((uint16_t)(ek[i + 1] & 0x0f) << 8));
        uint16_t b = (uint16_t)((ek[i + 1] >> 4) | ((uint16_t)ek[i + 2] << 4));
        if (a >= 3329 || b >= 3329) return 0;
    }
    return 1;
}

/* FIPS 203 §7.3: the decapsulation key carries H(ek) of the encapsulation
 * key it holds (dk = dk_pke || ek || H(ek) || z). */
static int lotus_mlkem_dk_ok(const uint8_t *dk, const lotus_mlkem_set *s) {
    uint8_t h[32];
    const uint8_t *ek = dk + 384 * s->k;
    sha3_256(h, ek, (size_t)s->ek);
    int ok = lotus_pqc_equal(h, ek + s->ek, 32);
    lotus_pqc_wipe(h, sizeof h);
    return ok;
}

/* `__mlkem_keygen(set, seed)`: ek || dk of a 64-byte seed d || z
 * (FIPS 203 ML-KEM.KeyGen_internal), or empty. */
void *lotus_mlkem_keygen(const void *set_b, const void *seed_b) {
    int64_t set = lotus_pqc_set(set_b);
    lotus_mlkem_set s;
    if (!lotus_mlkem_sizes(set, &s) || lotus_pqc_len(seed_b) != 64) return lotus_pqc_empty();
    void *blob;
    uint8_t *out = lotus_pqc_out(s.ek + s.dk, &blob);
    if (!out) return lotus_pqc_empty();
    uint8_t seed[64];
    for (int i = 0; i < 64; i++) seed[i] = lotus_pqc_bytes(seed_b)[i];
    switch (set) {
    case 512: PQCLEAN_MLKEM512_CLEAN_crypto_kem_keypair_derand(out, out + s.ek, seed); break;
    case 768: PQCLEAN_MLKEM768_CLEAN_crypto_kem_keypair_derand(out, out + s.ek, seed); break;
    default: PQCLEAN_MLKEM1024_CLEAN_crypto_kem_keypair_derand(out, out + s.ek, seed); break;
    }
    lotus_pqc_wipe(seed, sizeof seed);
    return blob;
}

/* `__mlkem_encaps(set, ek, m)`: ct || ss of a 32-byte message m
 * (ML-KEM.Encaps_internal), or empty when ek fails §7.2. */
void *lotus_mlkem_encaps(const void *set_b, const void *ek_b, const void *m_b) {
    int64_t set = lotus_pqc_set(set_b);
    lotus_mlkem_set s;
    if (!lotus_mlkem_sizes(set, &s) || lotus_pqc_len(ek_b) != s.ek || lotus_pqc_len(m_b) != 32
        || !lotus_mlkem_ek_ok(lotus_pqc_bytes(ek_b), s.k)) {
        return lotus_pqc_empty();
    }
    void *blob;
    uint8_t *out = lotus_pqc_out(s.ct + 32, &blob);
    if (!out) return lotus_pqc_empty();
    uint8_t m[32];
    for (int i = 0; i < 32; i++) m[i] = lotus_pqc_bytes(m_b)[i];
    const uint8_t *ek = lotus_pqc_bytes(ek_b);
    switch (set) {
    case 512: PQCLEAN_MLKEM512_CLEAN_crypto_kem_enc_derand(out, out + s.ct, ek, m); break;
    case 768: PQCLEAN_MLKEM768_CLEAN_crypto_kem_enc_derand(out, out + s.ct, ek, m); break;
    default: PQCLEAN_MLKEM1024_CLEAN_crypto_kem_enc_derand(out, out + s.ct, ek, m); break;
    }
    lotus_pqc_wipe(m, sizeof m);
    return blob;
}

/* `__mlkem_decaps(set, dk, ct)`: the 32-byte shared secret (an implicit
 * rejection's, for a ciphertext that is not the key's), or empty when the
 * lengths are wrong or dk fails §7.3. */
void *lotus_mlkem_decaps(const void *set_b, const void *dk_b, const void *ct_b) {
    int64_t set = lotus_pqc_set(set_b);
    lotus_mlkem_set s;
    if (!lotus_mlkem_sizes(set, &s) || lotus_pqc_len(dk_b) != s.dk || lotus_pqc_len(ct_b) != s.ct
        || !lotus_mlkem_dk_ok(lotus_pqc_bytes(dk_b), &s)) {
        return lotus_pqc_empty();
    }
    void *blob;
    uint8_t *out = lotus_pqc_out(32, &blob);
    if (!out) return lotus_pqc_empty();
    const uint8_t *dk = lotus_pqc_bytes(dk_b), *ct = lotus_pqc_bytes(ct_b);
    switch (set) {
    case 512: PQCLEAN_MLKEM512_CLEAN_crypto_kem_dec(out, ct, dk); break;
    case 768: PQCLEAN_MLKEM768_CLEAN_crypto_kem_dec(out, ct, dk); break;
    default: PQCLEAN_MLKEM1024_CLEAN_crypto_kem_dec(out, ct, dk); break;
    }
    return blob;
}

/* ---- ML-DSA ---------------------------------------------------------------- */

typedef struct {
    int64_t pk, sk, sig;
} lotus_mldsa_set;

static int lotus_mldsa_sizes(int64_t set, lotus_mldsa_set *s) {
    switch (set) {
    case 44: *s = (lotus_mldsa_set){1312, 2560, 2420}; return 1;
    case 65: *s = (lotus_mldsa_set){1952, 4032, 3309}; return 1;
    case 87: *s = (lotus_mldsa_set){2592, 4896, 4627}; return 1;
    default: return 0;
    }
}

/* `__mldsa_keygen(set, seed)`: pk || sk of a 32-byte seed xi
 * (FIPS 204 ML-DSA.KeyGen_internal), or empty. */
void *lotus_mldsa_keygen(const void *set_b, const void *seed_b) {
    int64_t set = lotus_pqc_set(set_b);
    lotus_mldsa_set s;
    if (!lotus_mldsa_sizes(set, &s) || lotus_pqc_len(seed_b) != 32) return lotus_pqc_empty();
    void *blob;
    uint8_t *out = lotus_pqc_out(s.pk + s.sk, &blob);
    if (!out) return lotus_pqc_empty();
    uint8_t seed[32];
    for (int i = 0; i < 32; i++) seed[i] = lotus_pqc_bytes(seed_b)[i];
    lotus_pqc_fed(seed, sizeof seed);
    switch (set) {
    case 44: PQCLEAN_MLDSA44_CLEAN_crypto_sign_keypair(out, out + s.pk); break;
    case 65: PQCLEAN_MLDSA65_CLEAN_crypto_sign_keypair(out, out + s.pk); break;
    default: PQCLEAN_MLDSA87_CLEAN_crypto_sign_keypair(out, out + s.pk); break;
    }
    lotus_pqc_unfed();
    lotus_pqc_wipe(seed, sizeof seed);
    return blob;
}

/* `__mldsa_sign(set, sk, message, context, rnd)`: the signature of
 * ML-DSA.Sign (pure, with a context string of at most 255 bytes, FIPS 204
 * §5.2) over 32 bytes of signing randomness (all zero for the
 * deterministic variant), or empty. */
void *lotus_mldsa_sign(const void *set_b, const void *sk_b, const void *msg_b, const void *ctx_b,
                       const void *rnd_b) {
    int64_t set = lotus_pqc_set(set_b);
    lotus_mldsa_set s;
    if (!lotus_mldsa_sizes(set, &s) || lotus_pqc_len(sk_b) != s.sk || lotus_pqc_len(ctx_b) > 255
        || lotus_pqc_len(rnd_b) != 32) {
        return lotus_pqc_empty();
    }
    void *blob;
    uint8_t *out = lotus_pqc_out(s.sig, &blob);
    if (!out) return lotus_pqc_empty();
    uint8_t rnd[32];
    for (int i = 0; i < 32; i++) rnd[i] = lotus_pqc_bytes(rnd_b)[i];
    size_t siglen = 0;
    const uint8_t *sk = lotus_pqc_bytes(sk_b), *m = lotus_pqc_bytes(msg_b), *ctx = lotus_pqc_bytes(ctx_b);
    size_t mlen = (size_t)lotus_pqc_len(msg_b), ctxlen = (size_t)lotus_pqc_len(ctx_b);
    int rc;
    lotus_pqc_fed(rnd, sizeof rnd);
    switch (set) {
    case 44: rc = PQCLEAN_MLDSA44_CLEAN_crypto_sign_signature_ctx(out, &siglen, m, mlen, ctx, ctxlen, sk); break;
    case 65: rc = PQCLEAN_MLDSA65_CLEAN_crypto_sign_signature_ctx(out, &siglen, m, mlen, ctx, ctxlen, sk); break;
    default: rc = PQCLEAN_MLDSA87_CLEAN_crypto_sign_signature_ctx(out, &siglen, m, mlen, ctx, ctxlen, sk); break;
    }
    lotus_pqc_unfed();
    lotus_pqc_wipe(rnd, sizeof rnd);
    if (rc != 0 || (int64_t)siglen != s.sig) return lotus_pqc_empty();
    return blob;
}

/* `__mldsa_verify(set, pk, message, context, signature)`: one byte, 1
 * when the signature is the key's over the message and context, else 0
 * (an empty Bytes only when the answer cannot be allocated). */
void *lotus_mldsa_verify(const void *set_b, const void *pk_b, const void *msg_b, const void *ctx_b,
                         const void *sig_b) {
    int64_t set = lotus_pqc_set(set_b);
    lotus_mldsa_set s;
    if (!lotus_mldsa_sizes(set, &s) || lotus_pqc_len(pk_b) != s.pk || lotus_pqc_len(sig_b) != s.sig
        || lotus_pqc_len(ctx_b) > 255) {
        return lotus_pqc_verdict(0);
    }
    const uint8_t *pk = lotus_pqc_bytes(pk_b), *m = lotus_pqc_bytes(msg_b), *ctx = lotus_pqc_bytes(ctx_b),
                  *sig = lotus_pqc_bytes(sig_b);
    size_t mlen = (size_t)lotus_pqc_len(msg_b), ctxlen = (size_t)lotus_pqc_len(ctx_b);
    int rc;
    switch (set) {
    case 44: rc = PQCLEAN_MLDSA44_CLEAN_crypto_sign_verify_ctx(sig, (size_t)s.sig, m, mlen, ctx, ctxlen, pk); break;
    case 65: rc = PQCLEAN_MLDSA65_CLEAN_crypto_sign_verify_ctx(sig, (size_t)s.sig, m, mlen, ctx, ctxlen, pk); break;
    default: rc = PQCLEAN_MLDSA87_CLEAN_crypto_sign_verify_ctx(sig, (size_t)s.sig, m, mlen, ctx, ctxlen, pk); break;
    }
    return lotus_pqc_verdict(rc == 0);
}
