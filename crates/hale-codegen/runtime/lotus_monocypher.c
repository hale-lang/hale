/* lotus_monocypher.c — `std::crypto`'s symmetric primitives and X25519,
 * over Monocypher's core (runtime/third_party/monocypher, BSD-2 or CC0):
 * XChaCha20-Poly1305 (`crypto_aead_lock` / `crypto_aead_unlock`, the
 * construction of draft-irtf-cfrg-xchacha), BLAKE2b (RFC 7693, plain and
 * keyed), Argon2id (RFC 9106) and X25519 (RFC 7748). spec/crypto.md is
 * the contract; the Hale bodies in `crates/hale-stdlib/hl/crypto_monocypher.hl`
 * check every length and parameter and turn a refusal into a
 * CryptoError, so these functions answer an empty Bytes for anything
 * they will not compute and never say why.
 *
 * Sans-I/O: bytes in, bytes out. No thread, syscall, clock or entropy
 * (the Hale bodies draw randomness and pass it in). The results land
 * where every runtime Bytes result does
 * (`lotus_caller_or_global_bytes_create`). Argon2id's work area is the
 * one other allocation: `malloc`, wiped and freed before return. On
 * wasm32 `malloc` is the bundled libc's (`runtime/wasm/lotus_wasm_libc.c`,
 * whose `free` is a no-op); nothing else here calls libc, and copies are
 * loops, so the unit builds freestanding as Monocypher does. Secret
 * intermediates are wiped with `crypto_wipe`. */
#include <stddef.h>
#include <stdint.h>
#include "monocypher.h"

int64_t lotus_bytes_len(const void *b);
void *lotus_bytes_data(void *b);
void *lotus_caller_or_global_bytes_create(int64_t len);
void *malloc(size_t n);
void free(void *p);

static const uint8_t *lotus_mono_bytes(const void *b) {
    return b ? (const uint8_t *)b + sizeof(int64_t) : (const uint8_t *)"";
}

static int64_t lotus_mono_len(const void *b) {
    return b ? lotus_bytes_len(b) : 0;
}

static void lotus_mono_copy(uint8_t *dst, const uint8_t *src, size_t n) {
    for (size_t i = 0; i < n; i++) dst[i] = src[i];
}

static void *lotus_mono_empty(void) {
    return lotus_caller_or_global_bytes_create(0);
}

static void *lotus_mono_blob(const uint8_t *src, int64_t n) {
    void *out = lotus_caller_or_global_bytes_create(n);
    if (!out) return NULL;
    lotus_mono_copy((uint8_t *)lotus_bytes_data(out), src, (size_t)n);
    return out;
}

/* ---- XChaCha20-Poly1305 ------------------------------------------------ */

/* `std::crypto::__xchacha20poly1305_seal(key, nonce, plaintext, ad)`: the
 * ciphertext followed by its 16-byte Poly1305 tag (the draft's and
 * libsodium's combined layout), or an empty Bytes when the key is not 32
 * bytes or the nonce not 24. */
void *lotus_aead_xchacha20poly1305_seal(const void *key_b, const void *nonce_b, const void *text_b,
                                        const void *ad_b) {
    if (lotus_mono_len(key_b) != 32 || lotus_mono_len(nonce_b) != 24) return lotus_mono_empty();
    int64_t n = lotus_mono_len(text_b);
    void *out = lotus_caller_or_global_bytes_create(n + 16);
    if (!out) return NULL;
    uint8_t *dst = (uint8_t *)lotus_bytes_data(out);
    crypto_aead_lock(dst, dst + n, lotus_mono_bytes(key_b), lotus_mono_bytes(nonce_b), lotus_mono_bytes(ad_b),
                     (size_t)lotus_mono_len(ad_b), lotus_mono_bytes(text_b), (size_t)n);
    return out;
}

/* `std::crypto::__xchacha20poly1305_open(key, nonce, sealed, ad)`: one
 * status byte, then the plaintext. The status is 1 when the tag is the
 * key's over the nonce, the additional data and the ciphertext, and 0
 * (with nothing after it) otherwise — a forged or altered message, the
 * wrong key, nonce or additional data, a `sealed` shorter than a tag, a
 * key that is not 32 bytes or a nonce that is not 24. Monocypher compares
 * the tag in constant time and decrypts only once it matches, so a
 * failed open releases no plaintext. */
void *lotus_aead_xchacha20poly1305_open(const void *key_b, const void *nonce_b, const void *sealed_b,
                                        const void *ad_b) {
    static const uint8_t refused = 0;
    int64_t n = lotus_mono_len(sealed_b) - 16;
    if (lotus_mono_len(key_b) != 32 || lotus_mono_len(nonce_b) != 24 || n < 0) return lotus_mono_blob(&refused, 1);
    void *out = lotus_caller_or_global_bytes_create(n + 1);
    if (!out) return NULL;
    uint8_t *dst = (uint8_t *)lotus_bytes_data(out);
    const uint8_t *sealed = lotus_mono_bytes(sealed_b);
    if (crypto_aead_unlock(dst + 1, sealed + n, lotus_mono_bytes(key_b), lotus_mono_bytes(nonce_b),
                           lotus_mono_bytes(ad_b), (size_t)lotus_mono_len(ad_b), sealed, (size_t)n) != 0) {
        return lotus_mono_blob(&refused, 1);
    }
    dst[0] = 1;
    return out;
}

/* The `i`th of the little-endian 64-bit integers `b` carries (every
 * integer parameter crosses as Bytes, so the lowering is the Bytes-in,
 * Bytes-out one every std::crypto primitive shares), or -1 when `b` holds
 * fewer. */
static int64_t lotus_mono_int(const void *b, int64_t i) {
    if (lotus_mono_len(b) < 8 * (i + 1)) return -1;
    const uint8_t *p = lotus_mono_bytes(b) + 8 * i;
    uint64_t v = 0;
    for (int k = 7; k >= 0; k--) v = (v << 8) | p[k];
    return (int64_t)v;
}

/* ---- BLAKE2b ----------------------------------------------------------- */

/* `std::crypto::__blake2b(key, message, size)` (`size` one 64-bit
 * little-endian integer): the `size`-byte BLAKE2b
 * of `message` keyed with `key` (RFC 7693; an empty key is the plain
 * hash), or an empty Bytes when `size` is not 1..64 or the key is longer
 * than 64 bytes. */
void *lotus_blake2b(const void *key_b, const void *msg_b, const void *size_b) {
    int64_t size = lotus_mono_int(size_b, 0);
    if (size < 1 || size > 64 || lotus_mono_len(key_b) > 64) return lotus_mono_empty();
    uint8_t hash[64];
    crypto_blake2b_keyed(hash, (size_t)size, lotus_mono_bytes(key_b), (size_t)lotus_mono_len(key_b),
                         lotus_mono_bytes(msg_b), (size_t)lotus_mono_len(msg_b));
    void *out = lotus_mono_blob(hash, size);
    crypto_wipe(hash, sizeof hash);
    return out;
}

/* ---- Argon2id ---------------------------------------------------------- */

/* `std::crypto::__argon2id(password, salt, key, ad, memory_kib, passes,
 * lanes, size)`: the `size`-byte Argon2id tag (RFC 9106, version 0x13)
 * with the secret `key` and associated data `ad` (each may be empty), or
 * an empty Bytes when a parameter is outside what `crypto_monocypher.hl` admits
 * (lanes 1..2^24-1, memory at least 8 KiB per lane and below 2^32 KiB,
 * passes 1..2^32-1, size 4..1024, a salt of at least 8 bytes, every
 * length below 2^32) or the work area (`memory_kib` KiB) cannot be
 * allocated. */
/* Argon2id's work area. On wasm32 the bundled libc's `free` reclaims
 * nothing (a bump allocator), so a fresh area per call would grow the
 * module's memory by `memory_kib` KiB on every password check; there the
 * one area is kept and reused while it is large enough (the module is
 * single-threaded), wiped after each use. Natively each call takes its own
 * area and frees it. */
#if defined(__wasm__)
static void *lotus_argon2_area;
static size_t lotus_argon2_area_size;
static void *lotus_argon2_work(size_t n) {
    if (n > lotus_argon2_area_size) {
        /* a larger area, or this call refused: the one already held stays
         * for the calls that fit it */
        void *grown = malloc(n);
        if (!grown) return NULL;
        lotus_argon2_area = grown;
        lotus_argon2_area_size = n;
    }
    return lotus_argon2_area;
}
static void lotus_argon2_done(void *work, size_t n) { crypto_wipe(work, n); }
#else
static void *lotus_argon2_work(size_t n) { return malloc(n); }
static void lotus_argon2_done(void *work, size_t n) {
    crypto_wipe(work, n);
    free(work);
}
#endif

void *lotus_argon2id(const void *pass_b, const void *salt_b, const void *key_b, const void *ad_b,
                     const void *params_b) {
    /* `params`: memory_kib, passes, lanes and size, 64-bit little-endian */
    int64_t memory_kib = lotus_mono_int(params_b, 0), passes = lotus_mono_int(params_b, 1);
    int64_t lanes = lotus_mono_int(params_b, 2), size = lotus_mono_int(params_b, 3);
    const int64_t u32max = 0xffffffffLL;
    if (lanes < 1 || lanes > 0xffffffLL || memory_kib < 8 * lanes || memory_kib > u32max || passes < 1 ||
        passes > u32max || size < 4 || size > 1024 || lotus_mono_len(salt_b) < 8 ||
        lotus_mono_len(salt_b) > u32max || lotus_mono_len(pass_b) > u32max || lotus_mono_len(key_b) > u32max ||
        lotus_mono_len(ad_b) > u32max) {
        return lotus_mono_empty();
    }
    if ((uint64_t)memory_kib > (uint64_t)SIZE_MAX / 1024u) return lotus_mono_empty();
    size_t work_bytes = (size_t)memory_kib * 1024u;
    void *work = lotus_argon2_work(work_bytes);
    if (!work) return lotus_mono_empty();
    uint8_t tag[1024];
    crypto_argon2_config config = {
        .algorithm = CRYPTO_ARGON2_ID,
        .nb_blocks = (uint32_t)memory_kib,
        .nb_passes = (uint32_t)passes,
        .nb_lanes = (uint32_t)lanes,
    };
    crypto_argon2_inputs inputs = {
        .pass = lotus_mono_bytes(pass_b),
        .salt = lotus_mono_bytes(salt_b),
        .pass_size = (uint32_t)lotus_mono_len(pass_b),
        .salt_size = (uint32_t)lotus_mono_len(salt_b),
    };
    crypto_argon2_extras extras = {
        .key = lotus_mono_len(key_b) ? lotus_mono_bytes(key_b) : NULL,
        .ad = lotus_mono_len(ad_b) ? lotus_mono_bytes(ad_b) : NULL,
        .key_size = (uint32_t)lotus_mono_len(key_b),
        .ad_size = (uint32_t)lotus_mono_len(ad_b),
    };
    crypto_argon2(tag, (uint32_t)size, work, config, inputs, extras);
    lotus_argon2_done(work, work_bytes);
    void *out = lotus_mono_blob(tag, size);
    crypto_wipe(tag, sizeof tag);
    return out;
}

/* ---- X25519 ------------------------------------------------------------ */

/* `std::crypto::x25519::__public_key(secret)`: X25519(secret, 9), the
 * 32-byte public key of a 32-byte secret (RFC 7748 § 6.1), or an empty
 * Bytes when the secret is any other length. */
void *lotus_x25519_public_key(const void *secret_b) {
    if (lotus_mono_len(secret_b) != 32) return lotus_mono_empty();
    uint8_t pk[32];
    crypto_x25519_public_key(pk, lotus_mono_bytes(secret_b));
    return lotus_mono_blob(pk, 32);
}

/* `std::crypto::x25519::__shared(secret, public)`: X25519(secret, public),
 * the 32-byte raw shared secret (RFC 7748 § 5; the u-coordinate's top bit
 * is masked, as § 5 says), or an empty Bytes when either input is not 32
 * bytes or the result is all zeros — a public key of small order, which
 * § 6.1 lets a party refuse. The zero check ORs every byte, so its time
 * does not depend on the secret. */
void *lotus_x25519(const void *secret_b, const void *public_b) {
    if (lotus_mono_len(secret_b) != 32 || lotus_mono_len(public_b) != 32) return lotus_mono_empty();
    uint8_t shared[32];
    crypto_x25519(shared, lotus_mono_bytes(secret_b), lotus_mono_bytes(public_b));
    uint8_t any = 0;
    for (int i = 0; i < 32; i++) any |= shared[i];
    void *out = any ? lotus_mono_blob(shared, 32) : lotus_mono_empty();
    crypto_wipe(shared, sizeof shared);
    return out;
}
