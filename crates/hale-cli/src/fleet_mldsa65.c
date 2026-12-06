/* fleet_mldsa65.c — ML-DSA-65 (FIPS 204) for `hale fleet keygen|sign`
 * and `--trust`, over the same vendored PQClean `clean` sources the
 * runtime's `std::crypto::mldsa` links
 * (crates/hale-codegen/runtime/third_party/pqclean), so a signature the
 * CLI writes is one `std::crypto::mldsa::verify` checks byte for byte.
 *
 * build.rs compiles this file with ml-dsa-65's units and the Keccak and
 * renames every external symbol of theirs into `hale_fleet_pqclean_*`
 * (`-D` defines), so nothing here meets another copy of PQClean or of
 * the Keccak in whatever else the CLI links. This file's own entry
 * points are `hale_fleet_mldsa65_*`.
 *
 * Sans-entropy, as the runtime's glue is: the 32-byte key-generation
 * seed xi and the 32-byte signing randomness rnd are passed in by the
 * caller (sign.rs draws them from the OS), and PQClean's `randombytes`
 * reads back exactly those bytes (thread-local, so concurrent calls on
 * other threads do not mix). */
#include <stddef.h>
#include <stdint.h>
#include <stdlib.h>
#include "api.h"
#include "randombytes.h"

static _Thread_local const uint8_t *hale_fleet_feed;
static _Thread_local size_t hale_fleet_feed_len;

/* The bytes the call in progress fed, in order. A call that fed too few
 * is a bug in this file, never an input, so it stops rather than sign
 * with zeros. */
int PQCLEAN_randombytes(uint8_t *out, size_t n) {
    if (hale_fleet_feed == NULL || n > hale_fleet_feed_len) abort();
    for (size_t i = 0; i < n; i++) out[i] = hale_fleet_feed[i];
    hale_fleet_feed += n;
    hale_fleet_feed_len -= n;
    return 0;
}

static void hale_fleet_fed(const uint8_t *bytes, size_t n) {
    hale_fleet_feed = bytes;
    hale_fleet_feed_len = n;
}

static void hale_fleet_unfed(void) {
    hale_fleet_feed = NULL;
    hale_fleet_feed_len = 0;
}

/* ML-DSA.KeyGen_internal(xi): pk (1952 bytes) and sk (4032 bytes) of a
 * 32-byte seed. */
int hale_fleet_mldsa65_keypair(uint8_t *pk, uint8_t *sk, const uint8_t seed[32]) {
    hale_fleet_fed(seed, 32);
    int rc = PQCLEAN_MLDSA65_CLEAN_crypto_sign_keypair(pk, sk);
    hale_fleet_unfed();
    return rc;
}

/* ML-DSA.Sign (pure, FIPS 204 § 5.2) under `ctx` with the 32 bytes of
 * signing randomness `rnd`: 0 and a 3309-byte signature, or nonzero. */
int hale_fleet_mldsa65_sign(uint8_t *sig, const uint8_t *m, size_t mlen, const uint8_t *ctx,
                            size_t ctxlen, const uint8_t *sk, const uint8_t rnd[32]) {
    size_t siglen = 0;
    hale_fleet_fed(rnd, 32);
    int rc = PQCLEAN_MLDSA65_CLEAN_crypto_sign_signature_ctx(sig, &siglen, m, mlen, ctx, ctxlen, sk);
    hale_fleet_unfed();
    if (rc == 0 && siglen != PQCLEAN_MLDSA65_CLEAN_CRYPTO_BYTES) return -1;
    return rc;
}

/* ML-DSA.Verify (§ 5.3): 0 for a signature by `pk` over `m` under
 * `ctx`, nonzero otherwise. */
int hale_fleet_mldsa65_verify(const uint8_t *sig, size_t siglen, const uint8_t *m, size_t mlen,
                              const uint8_t *ctx, size_t ctxlen, const uint8_t *pk) {
    return PQCLEAN_MLDSA65_CLEAN_crypto_sign_verify_ctx(sig, siglen, m, mlen, ctx, ctxlen, pk);
}
