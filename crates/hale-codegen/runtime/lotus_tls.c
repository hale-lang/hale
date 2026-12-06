/*
 * Hale TLS substrate — `std::io::tls::*`.
 *
 * Lives in its own translation unit so helper test binaries (the
 * ones that include `lotus_arena.c` directly to exercise pieces
 * of the C runtime in isolation) don't pick up an unconditional
 * libssl/libcrypto dependency. The main `hale build` link line
 * compiles both `lotus_arena.c` and `lotus_tls.c` and adds
 * `-lssl -lcrypto`.
 *
 * The client calls, and the server's handshake:
 *   - lotus_tls_accept_opts(fd, timeout, options) -> answer  (the server
 *       side of an accepted fd, from a `role=server` options' context:
 *       `std::http::Server { tls }`, `std::io::tcp::Connections { tls }`;
 *       its handle is a client handle's in every call below)
 *   - lotus_tls_connect(host, port) -> int handle
 *   - lotus_tls_connect_within(host, port, timeout_ns) -> int handle
 *       (the dial and the handshake bounded by one deadline)
 *   - lotus_tls_upgrade(fd, host, verify) -> int handle  (wrap an
 *       already-connected fd; STARTTLS-style. Does NOT own/close the
 *       fd on failure — see the fn header for the ownership contract.)
 *   - lotus_tls_send_bytes(handle, bytes) -> int 0/-1
 *   - lotus_tls_recv_bytes(handle, max_bytes) -> Bytes
 *   - lotus_tls_recv_status(handle, max) -> answer  (a read that says
 *       how it ended: the bytes, the end, the timeout, or the failure;
 *       `std::io::tcp::Stream` over a TLS session)
 *   - lotus_tls_close(handle) -> int 0/-1
 *
 * Handle semantics mirror lotus_tcp's raw fd shape: a small
 * non-negative integer that the Hale caller threads through
 * each call until close. Internally a process-global table maps
 * handle -> (SSL*, raw_fd). A closed slot is given again to a later
 * session under a new generation, so a stale handle names nothing
 * (lotus_tls__register, lotus_tls__entry).
 *
 * Verification: SSL_VERIFY_PEER + system default trust store +
 * SNI hostname matching via SSL_set1_host. Any handshake failure is a
 * `lotus.tls` diagnostic record and returns -1; the Hale surface wraps
 * these as IoError via std::io::tls path-call routing.
 *
 * Every connection is made from a client context built for its options
 * (`std::io::tls::Options`, spec/stdlib.md § std::io::tls): the key
 * exchange groups, the minimum version, the trust roots, a client
 * certificate and ALPN. One context per distinct options, built once and
 * kept for the life of the process (lotus_tls__ctx_for); `connect`,
 * `connect_within` and `upgrade` use the defaults' context: groups
 * X25519MLKEM768:X25519:P-256 (the hybrid post-quantum group first,
 * dropped where the linked OpenSSL lacks it, before 3.5), TLS 1.2 at
 * least (as they always took it; an `Options` asks for 1.3), the system
 * trust store, no client certificate, no ALPN.
 */

#include <openssl/ssl.h>
#include <openssl/err.h>
#include <openssl/evp.h>
#include <openssl/pem.h>
#include <openssl/ec.h>
#include <openssl/ecdsa.h>
#include <openssl/bn.h>
#include <openssl/bio.h>
#include <openssl/hmac.h>
#include <openssl/rsa.h>
#include <openssl/rand.h>
#include <openssl/obj_mac.h>

#include <pthread.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <errno.h>
#include <unistd.h>
#include <stdint.h>
#include <stdarg.h>
#include <strings.h>      /* strncasecmp */
#include <limits.h>
#include <sys/socket.h>   /* recvmsg, send, setsockopt, SO_TIMESTAMPNS, cmsg */
#include <sys/uio.h>      /* struct iovec */
#include <time.h>         /* clock_gettime, struct timespec */
#include <fcntl.h>        /* fcntl: the handshake's non-blocking window */

/* macOS portability (Phase 1): MSG_NOSIGNAL is a Linux extension. macOS
 * suppresses SIGPIPE on a socket via the SO_NOSIGPIPE setsockopt instead.
 * Define the flag to 0 so the send() call site compiles; on macOS a write
 * to a peer-closed TLS socket may raise SIGPIPE unless the process ignores
 * it. TODO(macos): set SO_NOSIGPIPE at socket-create time (lotus_arena.c)
 * or install a process-wide SIG_IGN for SIGPIPE. */
#ifndef MSG_NOSIGNAL
#define MSG_NOSIGNAL 0
#endif

/* Forward decls — bodies live in lotus_arena.c. */
const char *lotus_io_error_kind(int32_t errno_val);
int   lotus_tcp_connect(const char *host, uint16_t port);
int   lotus_tcp_connect_within(const char *host, uint16_t port,
                               int64_t timeout_ns);
int   lotus_tcp_set_nodelay(int fd, int on);
int64_t lotus_bytes_len(const void *b);
void *lotus_bytes_data(void *b);
/* Phase 1: builder-reserve helpers for recv_into. Keep the
 * lotus_bytes_builder_t layout opaque in this TU; let
 * lotus_arena.c manage the growth + len bump. */
void *lotus_bytes_builder_reserve(void *handle, int64_t n);
void  lotus_bytes_builder_advance(void *handle, int64_t n);

/* lotus_arena.c builds a Bytes blob in the caller arena the call
 * site published (the payload arena when none was), as the plain-tcp
 * recv_bytes does: the returned Bytes outlive the call frame and die
 * with the caller's. */
typedef struct lotus_arena lotus_arena_t;
void *lotus_caller_or_global_bytes_create(int64_t len);
void          *lotus_bytes_create(lotus_arena_t *a, int64_t len);

/* downstream handoff 2026-07-14 (finding 1): async_io timed park, shared
 * with the plain-tcp recv family in lotus_arena.c. On an async_io
 * pool an SSL_ERROR_WANT_READ must park the coro on the raw fd
 * (deadline = the socket's SO_RCVTIMEO) instead of surfacing -2
 * instantly. On non-async paths (and non-Linux, where the park
 * stub returns -1) behavior is unchanged. */
int     lotus_io_on_async_io_pool(void);
void    lotus_io_set_nonblock(int fd);
int64_t lotus_sock_get_recv_timeout_ns(int fd);
int64_t lotus_sock_get_send_timeout_ns(int fd);
/* Wait for readiness until an absolute CLOCK_MONOTONIC deadline (0 =
 * none): a park on an async_io pool's coroutine, poll(2) elsewhere.
 * 0 = ready, 1 = deadline passed, -1 = the wait failed. Every blocking
 * point of this file waits through it, so the handshake, the reads and the
 * writes park on an async_io pool the way the plain-tcp primitives do. */
int     lotus_io_wait_fd(int fd, uint32_t events, int64_t deadline_ns);
/* GH #1858: the drain's stop (lotus_arena.c): whether one is up, and the
 * registration a blocking read takes around its syscall so a stop's wake
 * signal interrupts it (enter: 1 the stop already ended the wait). */
int     lotus_drain_stop_up(void);
int     lotus_kwait_enter(int fd);
void    lotus_kwait_leave(void);
int     lotus_kwait_ended(int fd);
/* Level-triggered epoll event bits; values mirror sys/epoll.h
 * (fallbacks match lotus_arena.c's non-Linux inert defines). */
#ifndef EPOLLIN
#define EPOLLIN  0x001
#endif
#ifndef EPOLLOUT
#define EPOLLOUT 0x004
#endif

static int64_t lotus_tls__now_ns(void) {
    struct timespec ts;
    clock_gettime(CLOCK_MONOTONIC, &ts);
    return (int64_t)ts.tv_sec * 1000000000LL + (int64_t)ts.tv_nsec;
}

/* GH #1592 S2: a TLS diagnostic as a runtime record (`lotus_diag`,
 * logger `lotus.tls`): the message, any fields, and OpenSSL's error
 * queue, drained into one `ssl_error` field, where it used to be
 * printed line by line by ERR_print_errors_fp. */
void lotus_diag(int level, const char *logger, const char *msg, const char *fields);
void lotus_diag_field(char *buf, size_t cap, const char *key, const char *value);
static void lotus_tls__diag(int level, const char *msg, const char *fields) {
    char f[1024];
    snprintf(f, sizeof f, "%s", fields ? fields : "");
    char queue[512];
    size_t used = 0;
    queue[0] = '\0';
    unsigned long e;
    int full = 0;
    /* The whole queue is drained, whatever the field holds: an entry
     * left behind is the thread's next SSL_get_error's, which would read
     * a retryable call on another connection as a fatal one. Once the
     * text is full, the rest are consumed unrendered. */
    while ((e = ERR_get_error()) != 0) {
        if (full) continue;
        char one[256];
        ERR_error_string_n(e, one, sizeof one);
        int w = snprintf(queue + used, sizeof queue - used, "%s%s", used ? "; " : "", one);
        if (w < 0 || (size_t)w >= sizeof queue - used) {
            used = strlen(queue);
            full = 1;
            continue;
        }
        used += (size_t)w;
    }
    if (used) lotus_diag_field(f, sizeof f, "ssl_error", queue);
    lotus_diag(level, "lotus.tls", msg, f);
}

/* The record's test surface, reachable by `@ffi("c")`: raise `n`
 * errors on this thread's OpenSSL queue, write the diagnostic, and
 * answer how many the queue still holds (then clear it). */
int64_t lotus_tls_diag_queue_test(int64_t n) {
    ERR_clear_error();
    for (int64_t i = 0; i < n; i++) {
#if OPENSSL_VERSION_NUMBER >= 0x30000000L
        ERR_raise(ERR_LIB_SSL, SSL_R_BAD_LENGTH);
#else
        ERR_put_error(ERR_LIB_SSL, 0, SSL_R_BAD_LENGTH, __FILE__, __LINE__);
#endif
    }
    lotus_tls__diag(3, "queue test", "");
    int64_t left = 0;
    while (ERR_get_error() != 0) left++;
    return left;
}

/* Local equivalent of lotus_arena.c's static lotus_bytes_empty_global:
 * the canonical "empty Bytes" return for error / EOF paths. Inline
 * here because the original is `static` in its TU. */
static void *lotus_tls__bytes_empty(void) {
    return lotus_caller_or_global_bytes_create(0);
}

typedef struct lotus_tls_entry {
    SSL *ssl;
    int  raw_fd;
    int  gen;    /* the slot's generation: bumped as it closes */
} lotus_tls_entry_t;

/* A handle is its slot and the slot's generation (`gen << 20 | slot`), so
 * a handle closed and then closed or used again is no handle once its slot
 * holds a later connection's session, never that connection: a slot is
 * given again (a server makes a session per connection), and a stale
 * handle must not reach the session given after it. No (slot, generation)
 * pair is ever given twice in the process's life: a slot whose 2048th
 * session closes is retired (its generation set past every handle's, and
 * never back on the free list), and the next session takes a fresh slot.
 * So the process has 2^20 slots × 2048 generations = 2^31 handles, every
 * non-negative `int` once — the same bound a table that only grew had —
 * and a session past them is refused (ENOMEM). A slot's first handle is
 * its index, as handles always were. */
#define LOTUS_TLS_SLOT_BITS 20
#define LOTUS_TLS_SLOT_MASK ((1 << LOTUS_TLS_SLOT_BITS) - 1)
#define LOTUS_TLS_GEN_MASK  0x7ff
/* a retired slot's generation: no handle's (they are at most GEN_MASK) */
#define LOTUS_TLS_GEN_RETIRED (LOTUS_TLS_GEN_MASK + 1)

static lotus_tls_entry_t *g_tls_entries = NULL;
static size_t            g_tls_count    = 0;
static size_t            g_tls_cap      = 0;
static pthread_mutex_t   g_tls_mutex    = PTHREAD_MUTEX_INITIALIZER;
/* ----------------------------------------------------------------
 * The client contexts, one per options (`std::io::tls::Options`).
 *
 * The options cross from Hale as text, one `key=value` line each
 * (`io_tls.hl`, `__std_io_tls_options_text`): `groups`, `min_version`,
 * `ca_file`, `client_cert`, `client_key`, `alpn`. A key left out is its
 * default; an empty text is the defaults (what `connect`, `connect_within`
 * and `upgrade` use). The parsed options are written back in one canonical
 * text, which keys the cache, so two spellings of one configuration share
 * one context. An options' outcome is cached whole: the context, or the
 * refusal (a group this OpenSSL lacks, a file it cannot read), so a
 * refused configuration is refused again without being rebuilt. Entries
 * are never freed: a program has as many as the distinct options it
 * connects with.
 * ---------------------------------------------------------------- */

/* The default key exchange groups: the hybrid post-quantum X25519MLKEM768
 * (OpenSSL 3.5+) first, then X25519 and P-256. This exact list degrades
 * silently to the groups the linked OpenSSL has; any other list is held
 * to every name it gives (a `?` before a name makes that one optional). */
#define LOTUS_TLS_DEFAULT_GROUPS "X25519MLKEM768:X25519:P-256"

typedef struct lotus_tls_opts {
    int   server;        /* `role=server`: a server context */
    char *groups;
    int   min_version;   /* TLS1_2_VERSION or TLS1_3_VERSION */
    char *ca_file;       /* "": the system trust store */
    char *client_cert;   /* "": none */
    char *client_key;    /* "": client_cert's file */
    char *alpn;          /* "": none offered (a server: none selected) */
    char *cert_file;     /* a server's certificate chain (PEM) */
    char *key_file;      /* "": cert_file's file */
    char *client_ca_file;/* "": no client certificate asked for */
} lotus_tls_opts_t;

/* Why an options' context could not be made: an IoError's kind, errno
 * and detail. */
typedef struct lotus_tls_refusal {
    char kind[32];
    int  err_no;
    char detail[512];
} lotus_tls_refusal_t;

typedef struct lotus_tls_ctx_entry {
    char *key;                     /* the canonical options text */
    SSL_CTX *ctx;                  /* NULL: refused */
    lotus_tls_refusal_t refusal;
    struct lotus_tls_ctx_entry *next;
} lotus_tls_ctx_entry_t;

static lotus_tls_ctx_entry_t *g_tls_ctxs = NULL;

static void lotus_tls__refuse(lotus_tls_refusal_t *r, const char *kind, int err_no,
                              const char *fmt, ...) __attribute__((format(printf, 4, 5)));
static void lotus_tls__refuse(lotus_tls_refusal_t *r, const char *kind, int err_no,
                              const char *fmt, ...) {
    snprintf(r->kind, sizeof r->kind, "%s", kind);
    r->err_no = err_no;
    va_list ap;
    va_start(ap, fmt);
    vsnprintf(r->detail, sizeof r->detail, fmt, ap);
    va_end(ap);
}

/* OpenSSL's reason for the last failure on this thread, and the queue
 * cleared: a refusal's detail, never printed. */
static void lotus_tls__ssl_reason(char *buf, size_t cap) {
    unsigned long e = ERR_peek_last_error();
    const char *why = e ? ERR_reason_error_string(e) : NULL;
    snprintf(buf, cap, "%s", why ? why : "no reason given");
    ERR_clear_error();
}

/* A PEM passphrase callback that supplies none, so an encrypted client
 * key fails to load instead of OpenSSL prompting on the terminal. */
static int lotus_tls__no_passphrase(char *buf, int size, int rwflag, void *u) {
    (void)buf; (void)size; (void)rwflag; (void)u;
    return 0;
}

static void lotus_tls__opts_free(lotus_tls_opts_t *o) {
    free(o->groups);
    free(o->ca_file);
    free(o->client_cert);
    free(o->client_key);
    free(o->alpn);
    free(o->cert_file);
    free(o->key_file);
    free(o->client_ca_file);
    memset(o, 0, sizeof *o);
}

static char *lotus_tls__dup(const char *p, size_t n) {
    char *s = (char *)malloc(n + 1);
    if (!s) return NULL;
    memcpy(s, p, n);
    s[n] = '\0';
    return s;
}

/* Parse the options text (`n` bytes, no NUL needed) into `o`, every
 * field set (a key not given is its default). 0, or -1 with `r` saying
 * why: an unknown key, a key given twice, a line with no `=` (a value
 * that held a line break), a NUL, a minimum version other than 1.2 or
 * 1.3, a role other than client or server, or a key of the other role's
 * set. A `role=server` line makes the options a server's (`cert_file`,
 * `key_file`, `client_ca_file`; `std::io::tls::ServerOptions`); without
 * one they are a client's (`ca_file`, `client_cert`, `client_key`).
 * `groups`, `min_version` and `alpn` are both roles'. */
static int lotus_tls__opts_parse(const char *text, size_t n, lotus_tls_opts_t *o,
                                 lotus_tls_refusal_t *r) {
    memset(o, 0, sizeof *o);
    /* A minimum not given is TLS 1.2: the empty text `connect`,
     * `connect_within` and `upgrade` (and `std::http` through them) pass,
     * so those keep reaching the TLS 1.2 servers they always reached.
     * `Options` and `ServerOptions` write their own, TLS 1.3 unless the
     * program says 1.2. */
    o->min_version = TLS1_2_VERSION;
    if (memchr(text, '\0', n)) {
        lotus_tls__refuse(r, "invalid", 0, "the TLS options hold a NUL byte");
        return -1;
    }
    static const char *const keys[] = {"role", "groups", "min_version", "ca_file", "client_cert",
                                       "client_key", "alpn", "cert_file", "key_file", "client_ca_file"};
    unsigned seen = 0;
    size_t at = 0;
    while (at < n) {
        const char *line = text + at;
        const char *nl = (const char *)memchr(line, '\n', n - at);
        size_t len = nl ? (size_t)(nl - line) : n - at;
        at += len + (nl ? 1 : 0);
        if (len == 0) continue;
        const char *eq = (const char *)memchr(line, '=', len);
        if (!eq) {
            lotus_tls__refuse(r, "invalid", 0,
                              "a TLS option holds a line break (`%.*s` is no `key=value` line)", (int)len, line);
            goto bad;
        }
        size_t klen = (size_t)(eq - line);
        const char *v = eq + 1;
        size_t vlen = len - klen - 1;
        int which = -1;
        for (int i = 0; i < (int)(sizeof keys / sizeof keys[0]); i++) {
            if (strlen(keys[i]) == klen && memcmp(line, keys[i], klen) == 0) which = i;
        }
        if (which < 0) {
            lotus_tls__refuse(r, "invalid", 0, "`%.*s` is no TLS option", (int)klen, line);
            goto bad;
        }
        if (seen & (1u << which)) {
            /* only a value with a line break in it writes a key twice */
            lotus_tls__refuse(r, "invalid", 0, "a TLS option holds a line break (`%s` is given twice)", keys[which]);
            goto bad;
        }
        seen |= 1u << which;
        char **slot = NULL;
        switch (which) {
        case 0:
            if (vlen == 6 && memcmp(v, "server", 6) == 0) o->server = 1;
            else if (vlen == 6 && memcmp(v, "client", 6) == 0) o->server = 0;
            else {
                lotus_tls__refuse(r, "invalid", 0, "role `%.*s` is not \"client\" or \"server\"", (int)vlen, v);
                goto bad;
            }
            continue;
        case 1: slot = &o->groups; break;
        case 2:
            if (vlen == 3 && memcmp(v, "1.3", 3) == 0) o->min_version = TLS1_3_VERSION;
            else if (vlen == 3 && memcmp(v, "1.2", 3) == 0) o->min_version = TLS1_2_VERSION;
            else {
                lotus_tls__refuse(r, "invalid", 0,
                                  "min_version `%.*s` is not \"1.2\" or \"1.3\"", (int)vlen, v);
                goto bad;
            }
            continue;
        case 3: slot = &o->ca_file; break;
        case 4: slot = &o->client_cert; break;
        case 5: slot = &o->client_key; break;
        case 6: slot = &o->alpn; break;
        case 7: slot = &o->cert_file; break;
        case 8: slot = &o->key_file; break;
        default: slot = &o->client_ca_file; break;
        }
        *slot = lotus_tls__dup(v, vlen);
        if (!*slot) {
            lotus_tls__refuse(r, "io", ENOMEM, "the TLS options could not be allocated");
            goto bad;
        }
    }
    char **fields[] = {&o->ca_file, &o->client_cert, &o->client_key, &o->alpn,
                       &o->cert_file, &o->key_file, &o->client_ca_file};
    if (!o->groups) o->groups = lotus_tls__dup(LOTUS_TLS_DEFAULT_GROUPS, strlen(LOTUS_TLS_DEFAULT_GROUPS));
    if (!o->groups) {
        lotus_tls__refuse(r, "io", ENOMEM, "the TLS options could not be allocated");
        goto bad;
    }
    for (size_t i = 0; i < sizeof fields / sizeof fields[0]; i++) {
        if (!*fields[i]) *fields[i] = lotus_tls__dup("", 0);
        if (!*fields[i]) {
            lotus_tls__refuse(r, "io", ENOMEM, "the TLS options could not be allocated");
            goto bad;
        }
    }
    /* each role's own keys: a server's options name no trust store of its
     * peer's and no client certificate, a client's no server certificate */
    if (o->server && (o->ca_file[0] || o->client_cert[0] || o->client_key[0])) {
        lotus_tls__refuse(r, "invalid", 0, "ca_file, client_cert and client_key are a TLS client's options");
        goto bad;
    }
    if (!o->server && (o->cert_file[0] || o->key_file[0] || o->client_ca_file[0])) {
        lotus_tls__refuse(r, "invalid", 0, "cert_file, key_file and client_ca_file are a TLS server's options");
        goto bad;
    }
    return 0;
bad:
    lotus_tls__opts_free(o);
    return -1;
}

/* The canonical text of parsed options: the cache key. A server's
 * starts `role=server`, so no server's options key a client's context.
 * NULL when it cannot be allocated. */
static char *lotus_tls__opts_key(const lotus_tls_opts_t *o) {
    size_t n = strlen(o->groups) + strlen(o->ca_file) + strlen(o->client_cert)
             + strlen(o->client_key) + strlen(o->alpn) + strlen(o->cert_file)
             + strlen(o->key_file) + strlen(o->client_ca_file) + 128;
    char *k = (char *)malloc(n);
    if (!k) return NULL;
    const char *min = o->min_version == TLS1_2_VERSION ? "1.2" : "1.3";
    if (o->server) {
        snprintf(k, n, "role=server\ngroups=%s\nmin_version=%s\ncert_file=%s\nkey_file=%s\nclient_ca_file=%s\nalpn=%s\n",
                 o->groups, min, o->cert_file, o->key_file, o->client_ca_file, o->alpn);
    } else {
        snprintf(k, n, "groups=%s\nmin_version=%s\nca_file=%s\nclient_cert=%s\nclient_key=%s\nalpn=%s\n",
                 o->groups, min, o->ca_file, o->client_cert, o->client_key, o->alpn);
    }
    return k;
}

/* Whether `path` (named by option `what`) can be read; when not, `r`
 * says so with the errno's kind. */
static int lotus_tls__readable(const char *path, const char *what, lotus_tls_refusal_t *r) {
    if (access(path, R_OK) == 0) return 1;
    int e = errno;
    lotus_tls__refuse(r, lotus_io_error_kind((int32_t)e), e, "%s `%s`: %s", what, path, strerror(e));
    return 0;
}

/* Whether `name` is an ML-KEM group (pure or hybrid). */
static int lotus_tls__is_mlkem(const char *name) {
    for (const char *p = name; *p; p++) {
        if (strncasecmp(p, "mlkem", 5) == 0) return 1;
    }
    return 0;
}

/* Set the key exchange groups of `ctx` to `groups`. The whole list is
 * tried first; when OpenSSL refuses it (before 3.5 an unknown name fails
 * the whole list), each name is tried alone and the list rebuilt from the
 * ones it has. A name it lacks is dropped when the list is the default or
 * the name carries a leading `?` (OpenSSL 3.3's own spelling of an
 * optional group, honoured here on every version); otherwise the options
 * are refused, naming the group and the OpenSSL. `*dropped` counts the
 * names dropped. 1 = set; 0 = refused (`r`). Caller holds g_tls_mutex. */
static int lotus_tls__groups_apply(SSL_CTX *ctx, const char *groups, lotus_tls_refusal_t *r,
                                   int *dropped) {
    *dropped = 0;
    int is_default = strcmp(groups, LOTUS_TLS_DEFAULT_GROUPS) == 0;
    if (!groups[0]) {
        lotus_tls__refuse(r, "invalid", 0, "the groups list is empty");
        return 0;
    }
    if (SSL_CTX_set1_groups_list(ctx, groups) == 1) return 1;
    ERR_clear_error();
    size_t n = strlen(groups);
    char *kept = (char *)malloc(n + 1);
    if (!kept) {
        lotus_tls__refuse(r, "io", ENOMEM, "the groups list could not be allocated");
        return 0;
    }
    size_t k = 0;
    const char *p = groups;
    while (*p) {
        const char *colon = strchr(p, ':');
        size_t len = colon ? (size_t)(colon - p) : strlen(p);
        char name[96];
        int optional = len > 0 && p[0] == '?';
        const char *bare = optional ? p + 1 : p;
        size_t blen = optional ? len - 1 : len;
        if (blen == 0 || blen >= sizeof name) {
            lotus_tls__refuse(r, "invalid", 0, "the groups list `%s` has an empty or overlong name", groups);
            free(kept);
            return 0;
        }
        memcpy(name, bare, blen);
        name[blen] = '\0';
        int has = SSL_CTX_set1_groups_list(ctx, name) == 1;
        ERR_clear_error();
        if (has) {
            if (k) kept[k++] = ':';
            memcpy(kept + k, name, blen);
            k += blen;
        } else if (optional || is_default) {
            (*dropped)++;
        } else {
            lotus_tls__refuse(r, "unsupported", 0,
                              "the TLS group `%s` is not available in %s%s", name,
                              OpenSSL_version(OPENSSL_VERSION),
                              lotus_tls__is_mlkem(name)
                                  ? ": hybrid post-quantum key exchange (X25519MLKEM768) needs OpenSSL 3.5 or later"
                                  : "");
            free(kept);
            return 0;
        }
        p = colon ? colon + 1 : p + len;
    }
    kept[k] = '\0';
    if (k == 0) {
        free(kept);
        if (is_default) {
            /* None of the defaults: OpenSSL's own list, which no probe
             * changed (only a name it has is ever set). */
            return 1;
        }
        lotus_tls__refuse(r, "unsupported", 0, "none of the TLS groups `%s` is available in %s", groups,
                          OpenSSL_version(OPENSSL_VERSION));
        return 0;
    }
    if (SSL_CTX_set1_groups_list(ctx, kept) != 1) {
        char why[160];
        lotus_tls__ssl_reason(why, sizeof why);
        lotus_tls__refuse(r, "invalid", 0, "OpenSSL refused the groups list `%s`: %s", kept, why);
        free(kept);
        return 0;
    }
    free(kept);
    return 1;
}

/* ALPN's wire form of a comma-separated protocol list (`h2,http/1.1`,
 * spaces around a name ignored): each name prefixed by its length, into
 * `*wire` (malloc'd) and `*wlen`. 1, or 0 with `r` saying why (an empty
 * name, one over 255 bytes). */
static int lotus_tls__alpn_wire(const char *alpn, unsigned char **wire_out, size_t *wlen,
                                lotus_tls_refusal_t *r) {
    size_t n = strlen(alpn);
    unsigned char *wire = (unsigned char *)malloc(n + 1);
    if (!wire) {
        lotus_tls__refuse(r, "io", ENOMEM, "the ALPN list could not be allocated");
        return 0;
    }
    size_t w = 0;
    const char *p = alpn;
    for (;;) {
        const char *comma = strchr(p, ',');
        const char *end = comma ? comma : p + strlen(p);
        const char *a = p;
        while (a < end && *a == ' ') a++;
        const char *b = end;
        while (b > a && b[-1] == ' ') b--;
        size_t len = (size_t)(b - a);
        if (len == 0 || len > 255) {
            lotus_tls__refuse(r, "invalid", 0, "alpn `%s` has an empty protocol name or one over 255 bytes", alpn);
            free(wire);
            return 0;
        }
        wire[w++] = (unsigned char)len;
        memcpy(wire + w, a, len);
        w += len;
        if (!comma) break;
        p = comma + 1;
    }
    *wire_out = wire;
    *wlen = w;
    return 1;
}

/* A client's ALPN: the protocols offered, in order. 1, or 0 with `r`
 * saying why. */
static int lotus_tls__alpn_apply(SSL_CTX *ctx, const char *alpn, lotus_tls_refusal_t *r) {
    unsigned char *wire = NULL;
    size_t w = 0;
    if (!lotus_tls__alpn_wire(alpn, &wire, &w, r)) return 0;
    /* SSL_CTX_set_alpn_protos answers 0 on success. */
    int bad = SSL_CTX_set_alpn_protos(ctx, wire, (unsigned int)w) != 0;
    free(wire);
    if (bad) {
        char why[160];
        lotus_tls__ssl_reason(why, sizeof why);
        lotus_tls__refuse(r, "invalid", 0, "OpenSSL refused alpn `%s`: %s", alpn, why);
        return 0;
    }
    return 1;
}

/* A server's ALPN list in wire form, the select callback's argument: it
 * lives as long as its context, which is the process. */
typedef struct lotus_tls_alpn_list {
    unsigned char *wire;
    unsigned int   len;
} lotus_tls_alpn_list_t;

/* The server's choice from the protocols the client offered: the first of
 * the server's list, in the server's order, that the client offered too.
 * A client that offered none of them is served with no protocol chosen. */
static int lotus_tls__alpn_select(SSL *ssl, const unsigned char **out, unsigned char *outlen,
                                  const unsigned char *in, unsigned int inlen, void *arg) {
    (void)ssl;
    const lotus_tls_alpn_list_t *mine = (const lotus_tls_alpn_list_t *)arg;
    unsigned char *chosen = NULL;
    unsigned char clen = 0;
    if (SSL_select_next_proto(&chosen, &clen, mine->wire, mine->len, in, inlen) != OPENSSL_NPN_NEGOTIATED) {
        return SSL_TLSEXT_ERR_NOACK;
    }
    *out = chosen;
    *outlen = clen;
    return SSL_TLSEXT_ERR_OK;
}

/* A server context for `o` (`role=server`), or NULL with `r` saying why:
 * the certificate chain and its key, the groups and minimum version a
 * client's are, and, when `client_ca_file` is set, a client certificate
 * required and verified against it. Caller holds g_tls_mutex. */
static SSL_CTX *lotus_tls__server_ctx_build(const lotus_tls_opts_t *o, lotus_tls_refusal_t *r) {
    if (!o->cert_file[0]) {
        lotus_tls__refuse(r, "invalid", 0, "a TLS server needs cert_file, its certificate chain");
        return NULL;
    }
    SSL_CTX *ctx = SSL_CTX_new(TLS_server_method());
    if (!ctx) {
        lotus_tls__diag(3, "SSL_CTX_new failed", "");
        lotus_tls__refuse(r, "io", ENOMEM, "SSL_CTX_new failed");
        return NULL;
    }
    /* Flat memory per idle connection, as the client contexts have it. */
    SSL_CTX_set_mode(ctx, SSL_MODE_RELEASE_BUFFERS);
    SSL_CTX_set_default_passwd_cb(ctx, lotus_tls__no_passphrase);
    if (SSL_CTX_set_min_proto_version(ctx, o->min_version) != 1) {
        char why[160];
        lotus_tls__ssl_reason(why, sizeof why);
        lotus_tls__refuse(r, "unsupported", 0, "this OpenSSL refuses the minimum version: %s", why);
        goto refused;
    }
    int dropped = 0;
    if (!lotus_tls__groups_apply(ctx, o->groups, r, &dropped)) goto refused;
    if (dropped && strcmp(o->groups, LOTUS_TLS_DEFAULT_GROUPS) == 0) {
        char f[256];
        f[0] = '\0';
        lotus_diag_field(f, sizeof f, "openssl", OpenSSL_version(OPENSSL_VERSION));
        lotus_tls__diag(4, "the hybrid post-quantum group X25519MLKEM768 is unavailable: the default groups are X25519 and P-256", f);
    }
    const char *key = o->key_file[0] ? o->key_file : o->cert_file;
    if (!lotus_tls__readable(o->cert_file, "cert_file", r)) goto refused;
    if (SSL_CTX_use_certificate_chain_file(ctx, o->cert_file) != 1) {
        char why[160];
        lotus_tls__ssl_reason(why, sizeof why);
        lotus_tls__refuse(r, "invalid", 0, "cert_file `%s` holds no PEM certificate OpenSSL reads: %s",
                          o->cert_file, why);
        goto refused;
    }
    if (!lotus_tls__readable(key, "key_file", r)) goto refused;
    if (SSL_CTX_use_PrivateKey_file(ctx, key, SSL_FILETYPE_PEM) != 1) {
        char why[160];
        lotus_tls__ssl_reason(why, sizeof why);
        lotus_tls__refuse(r, "invalid", 0,
                          "key_file `%s` holds no unencrypted PEM private key OpenSSL reads: %s", key, why);
        goto refused;
    }
    if (SSL_CTX_check_private_key(ctx) != 1) {
        ERR_clear_error();
        lotus_tls__refuse(r, "invalid", 0, "key_file `%s` is not the key of cert_file `%s`", key, o->cert_file);
        goto refused;
    }
    /* A resumed session is held to the context it was made in; with
     * client verification on OpenSSL refuses to resume one without it. */
    (void)SSL_CTX_set_session_id_context(ctx, (const unsigned char *)"lotus-tls", 9);
    if (o->client_ca_file[0]) {
        /* A client certificate is asked for, required, and verified
         * against this file's certificates; the request names them, so a
         * client holding several picks the one they issued. */
        if (!lotus_tls__readable(o->client_ca_file, "client_ca_file", r)) goto refused;
        if (SSL_CTX_load_verify_locations(ctx, o->client_ca_file, NULL) != 1) {
            char why[160];
            lotus_tls__ssl_reason(why, sizeof why);
            lotus_tls__refuse(r, "invalid", 0, "client_ca_file `%s` holds no certificate OpenSSL reads: %s",
                              o->client_ca_file, why);
            goto refused;
        }
        STACK_OF(X509_NAME) *names = SSL_load_client_CA_file(o->client_ca_file);
        if (names) SSL_CTX_set_client_CA_list(ctx, names);
        SSL_CTX_set_verify(ctx, SSL_VERIFY_PEER | SSL_VERIFY_FAIL_IF_NO_PEER_CERT, NULL);
    } else {
        SSL_CTX_set_verify(ctx, SSL_VERIFY_NONE, NULL);
    }
    if (o->alpn[0]) {
        lotus_tls_alpn_list_t *mine = (lotus_tls_alpn_list_t *)calloc(1, sizeof *mine);
        unsigned char *wire = NULL;
        size_t w = 0;
        if (!mine) {
            lotus_tls__refuse(r, "io", ENOMEM, "the ALPN list could not be allocated");
            goto refused;
        }
        if (!lotus_tls__alpn_wire(o->alpn, &wire, &w, r)) {
            free(mine);
            goto refused;
        }
        mine->wire = wire;
        mine->len = (unsigned int)w;
        /* the list stays with the context, which is never freed */
        SSL_CTX_set_alpn_select_cb(ctx, lotus_tls__alpn_select, mine);
    }
    ERR_clear_error();
    return ctx;
refused:
    ERR_clear_error();
    SSL_CTX_free(ctx);
    return NULL;
}

/* A client context for `o`, or NULL with `r` saying why. Caller holds
 * g_tls_mutex. */
static SSL_CTX *lotus_tls__ctx_build(const lotus_tls_opts_t *o, lotus_tls_refusal_t *r) {
    if (o->server) return lotus_tls__server_ctx_build(o, r);
    SSL_CTX *ctx = SSL_CTX_new(TLS_client_method());
    if (!ctx) {
        lotus_tls__diag(3, "SSL_CTX_new failed", "");
        lotus_tls__refuse(r, "io", ENOMEM, "SSL_CTX_new failed");
        return NULL;
    }
    /* 2026-05-22 PM: SSL_MODE_RELEASE_BUFFERS — release the
     * per-connection read+write buffers (each ~16-32 KiB) back to
     * libc malloc when no record is in flight, rather than holding
     * them for the lifetime of the SSL object. The cost is a
     * libc malloc/free pair per TLS record on the active path,
     * negligible at typical WS-frame rates; the win is flat memory
     * on long-running TLS clients. Without this, downstream-shaped
     * workloads (a handful of long-lived TLS streams, sporadic
     * record traffic) accumulated ~0.12 MB/min in the [heap]
     * segment outside Hale's arena allocator — well-known
     * OpenSSL behavior and well-known fix. See
     * https://www.openssl.org/docs/man3.0/man3/SSL_CTX_set_mode.html
     */
    SSL_CTX_set_mode(ctx, SSL_MODE_RELEASE_BUFFERS);
    SSL_CTX_set_default_passwd_cb(ctx, lotus_tls__no_passphrase);
    if (o->ca_file[0]) {
        /* The peer is verified against this file's certificates instead
         * of the system store (a private CA, a pinned self-signed
         * certificate). */
        if (!lotus_tls__readable(o->ca_file, "ca_file", r)) goto refused;
        if (SSL_CTX_load_verify_locations(ctx, o->ca_file, NULL) != 1) {
            char why[160];
            lotus_tls__ssl_reason(why, sizeof why);
            lotus_tls__refuse(r, "invalid", 0, "ca_file `%s` holds no certificate OpenSSL reads: %s",
                              o->ca_file, why);
            goto refused;
        }
    } else if (SSL_CTX_set_default_verify_paths(ctx) != 1) {
        /* System trust store (e.g. /etc/ssl/certs on Debian/Ubuntu,
         * the macOS Keychain via OpenSSL's adapter). Non-fatal —
         * verification will still attempt against any explicit trust
         * roots set in the environment. */
        lotus_tls__diag(2, "SSL_CTX_set_default_verify_paths failed: verification uses the environment's trust roots", "");
    }
    SSL_CTX_set_verify(ctx, SSL_VERIFY_PEER, NULL);
    if (SSL_CTX_set_min_proto_version(ctx, o->min_version) != 1) {
        char why[160];
        lotus_tls__ssl_reason(why, sizeof why);
        lotus_tls__refuse(r, "unsupported", 0, "this OpenSSL refuses the minimum version: %s", why);
        goto refused;
    }
    int dropped = 0;
    if (!lotus_tls__groups_apply(ctx, o->groups, r, &dropped)) goto refused;
    if (dropped && strcmp(o->groups, LOTUS_TLS_DEFAULT_GROUPS) == 0) {
        char f[256];
        f[0] = '\0';
        lotus_diag_field(f, sizeof f, "openssl", OpenSSL_version(OPENSSL_VERSION));
        lotus_tls__diag(4, "the hybrid post-quantum group X25519MLKEM768 is unavailable: the default groups are X25519 and P-256", f);
    }
    if (o->client_cert[0]) {
        const char *key = o->client_key[0] ? o->client_key : o->client_cert;
        if (!lotus_tls__readable(o->client_cert, "client_cert", r)) goto refused;
        if (SSL_CTX_use_certificate_chain_file(ctx, o->client_cert) != 1) {
            char why[160];
            lotus_tls__ssl_reason(why, sizeof why);
            lotus_tls__refuse(r, "invalid", 0, "client_cert `%s` holds no PEM certificate OpenSSL reads: %s",
                              o->client_cert, why);
            goto refused;
        }
        if (!lotus_tls__readable(key, "client_key", r)) goto refused;
        if (SSL_CTX_use_PrivateKey_file(ctx, key, SSL_FILETYPE_PEM) != 1) {
            char why[160];
            lotus_tls__ssl_reason(why, sizeof why);
            lotus_tls__refuse(r, "invalid", 0,
                              "client_key `%s` holds no unencrypted PEM private key OpenSSL reads: %s", key, why);
            goto refused;
        }
        if (SSL_CTX_check_private_key(ctx) != 1) {
            ERR_clear_error();
            lotus_tls__refuse(r, "invalid", 0, "client_key `%s` is not the key of client_cert `%s`", key,
                              o->client_cert);
            goto refused;
        }
    } else if (o->client_key[0]) {
        lotus_tls__refuse(r, "invalid", 0, "client_key is given without client_cert");
        goto refused;
    }
    if (o->alpn[0] && !lotus_tls__alpn_apply(ctx, o->alpn, r)) goto refused;
    ERR_clear_error();
    return ctx;
refused:
    ERR_clear_error();
    SSL_CTX_free(ctx);
    return NULL;
}

/* The cache entry for the options text (`n` bytes; empty = the defaults),
 * built on first use. NULL only when the parse is refused or memory runs
 * out, with `r` saying why; an entry whose options were refused carries
 * its refusal (ctx NULL). Caller holds g_tls_mutex. */
static lotus_tls_ctx_entry_t *lotus_tls__ctx_for(const char *text, size_t n, lotus_tls_refusal_t *r) {
    lotus_tls_opts_t o;
    if (lotus_tls__opts_parse(text, n, &o, r) != 0) return NULL;
    char *key = lotus_tls__opts_key(&o);
    if (!key) {
        lotus_tls__opts_free(&o);
        lotus_tls__refuse(r, "io", ENOMEM, "the TLS options could not be allocated");
        return NULL;
    }
    for (lotus_tls_ctx_entry_t *e = g_tls_ctxs; e; e = e->next) {
        if (strcmp(e->key, key) == 0) {
            free(key);
            lotus_tls__opts_free(&o);
            return e;
        }
    }
    lotus_tls_ctx_entry_t *e = (lotus_tls_ctx_entry_t *)calloc(1, sizeof *e);
    if (!e) {
        free(key);
        lotus_tls__opts_free(&o);
        lotus_tls__refuse(r, "io", ENOMEM, "the TLS context could not be allocated");
        return NULL;
    }
    e->key = key;
    e->ctx = lotus_tls__ctx_build(&o, &e->refusal);
    if (!e->ctx && o.server) {
        /* A server's refusal is no caller's answer to read when a
         * consumer serves the connections (each handshake ends on it):
         * said once, as the options are refused once. */
        char f[768];
        f[0] = '\0';
        lotus_diag_field(f, sizeof f, "kind", e->refusal.kind);
        lotus_diag_field(f, sizeof f, "detail", e->refusal.detail);
        lotus_tls__diag(3, "the TLS server options were refused", f);
    }
    lotus_tls__opts_free(&o);
    e->next = g_tls_ctxs;
    g_tls_ctxs = e;
    return e;
}

/* The defaults' context (`connect`, `connect_within`, `upgrade`), NULL
 * when it cannot be made. Caller holds g_tls_mutex. */
static SSL_CTX *lotus_tls__ctx_get(void) {
    lotus_tls_refusal_t r;
    lotus_tls_ctx_entry_t *e = lotus_tls__ctx_for("", 0, &r);
    return e ? e->ctx : NULL;
}

/* The handles closed and free to be given again (`lotus_tls_close`
 * pushes, `lotus_tls__register` pops): a server makes a session per
 * connection, so a table that only grew would grow by a slot per
 * connection for the life of the process. A closed handle is given to a
 * later connection as a closed fd number is, and no sooner. */
static int    *g_tls_free     = NULL;
static size_t  g_tls_free_n   = 0;
static size_t  g_tls_free_cap = 0;

/* A handle for the session `ssl` over `raw_fd`: a closed one again, or a
 * new slot (the table grows by doubling). -1 when memory runs out; the
 * caller still owns both. */
static int lotus_tls__register(SSL *ssl, int raw_fd) {
    pthread_mutex_lock(&g_tls_mutex);
    int slot;
    if (g_tls_free_n > 0) {
        slot = g_tls_free[--g_tls_free_n];
    } else {
        if (g_tls_count > (size_t)LOTUS_TLS_SLOT_MASK) {
            pthread_mutex_unlock(&g_tls_mutex);
            return -1;
        }
        if (g_tls_count == g_tls_cap) {
            size_t new_cap = g_tls_cap == 0 ? 8 : g_tls_cap * 2;
            lotus_tls_entry_t *grown = (lotus_tls_entry_t *)
                realloc(g_tls_entries, new_cap * sizeof(*g_tls_entries));
            if (!grown) {
                pthread_mutex_unlock(&g_tls_mutex);
                return -1;
            }
            g_tls_entries = grown;
            g_tls_cap     = new_cap;
        }
        /* the free list can always take every slot back: grown with the
         * table, so a close never fails to record its slot */
        if (g_tls_free_cap < g_tls_cap) {
            int *f = (int *)realloc(g_tls_free, g_tls_cap * sizeof(*g_tls_free));
            if (!f) {
                pthread_mutex_unlock(&g_tls_mutex);
                return -1;
            }
            g_tls_free = f;
            g_tls_free_cap = g_tls_cap;
        }
        slot = (int)g_tls_count;
        g_tls_entries[slot].gen = 0;
        g_tls_count++;
    }
    g_tls_entries[slot].ssl    = ssl;
    g_tls_entries[slot].raw_fd = raw_fd;
    int handle = (g_tls_entries[slot].gen << LOTUS_TLS_SLOT_BITS) | slot;
    pthread_mutex_unlock(&g_tls_mutex);
    return handle;
}

/* The open entry `handle` names, or NULL (no such slot, a closed one, or
 * a slot given again since). Caller holds g_tls_mutex. */
static lotus_tls_entry_t *lotus_tls__entry(int64_t handle) {
    if (handle < 0 || handle > INT_MAX) return NULL;
    size_t slot = (size_t)(handle & LOTUS_TLS_SLOT_MASK);
    int gen = (int)((handle >> LOTUS_TLS_SLOT_BITS) & LOTUS_TLS_GEN_MASK);
    if (slot >= g_tls_count || (handle >> LOTUS_TLS_SLOT_BITS) > LOTUS_TLS_GEN_MASK) return NULL;
    lotus_tls_entry_t *e = &g_tls_entries[slot];
    if (e->gen != gen || !e->ssl) return NULL;
    return e;
}

/* Resolve a handle to its SSL object / raw fd UNDER the table lock.
 *
 * `g_tls_entries` is realloc'd (and thus *moved*) when the handle table
 * grows on connect; every connect/reconnect adds a never-reclaimed slot, so
 * a long-lived program crosses the 8 → 16 → 32 … growth boundaries. A
 * lock-free `g_tls_entries[handle]` read in recv/send racing a sibling's
 * connect-time realloc would index a freed base — a use-after-free that
 * surfaces as a wrong/garbage SSL object on the *other* connection (the
 * "busy sibling silently kills the quiet connection after reconnect churn"
 * shape). Same class as the udp remote-table relocation race fixed in #19.
 *
 * The lock is held only for the table read (a couple of loads) — NOT across
 * the blocking SSL_read/SSL_write below; holding it there would serialize
 * concurrent connections and reintroduce starvation. The SSL object / fd
 * themselves are stable once registered (until close), so using them
 * lock-free after the resolution is safe. */
static SSL *lotus_tls__handle_ssl(int handle) {
    if (handle < 0) return NULL;
    pthread_mutex_lock(&g_tls_mutex);
    lotus_tls_entry_t *e = lotus_tls__entry(handle);
    SSL *ssl = e ? e->ssl : NULL;
    pthread_mutex_unlock(&g_tls_mutex);
    return ssl;
}

static int lotus_tls__handle_fd(int handle) {
    if (handle < 0) return -1;
    pthread_mutex_lock(&g_tls_mutex);
    lotus_tls_entry_t *e = lotus_tls__entry(handle);
    int fd = e ? e->raw_fd : -1;
    pthread_mutex_unlock(&g_tls_mutex);
    return fd;
}

/* 2026-06-14 (TLS recv_stamped fix) — a custom socket BIO whose read does
 * recvmsg(2) and captures the kernel SCM_TIMESTAMPNS control message, so the
 * socket fill that feeds SSL_read records the wire-arrival timestamp. The
 * earlier SIOCGSTAMPNS-after-SSL_read shortcut was wrong: SO_TIMESTAMPNS is
 * delivered through the recvmsg cmsg, not via sk_stamp (which SIOCGSTAMP{,NS}
 * reads) — the ioctl returns ENOENT, so kernel_ns was always 0 (confirmed by
 * the market-data gateway against a live feed). Every TLS connection uses
 * this BIO: recvmsg is equivalent to recv for a stream socket, and the cmsg
 * is present only when SO_TIMESTAMPNS is enabled (set_rx_timestamps), so
 * non-stamped reads are unaffected. */
static __thread int64_t g_tls_last_recv_kernel_ns = 0;
static __thread int64_t g_tls_last_recv_user_ns   = 0;
/* The stamp the BIO saw during one SSL_read: reset right before the call
 * and read right after it, with no park between (SSL_read never parks: a
 * park is the caller's wait, outside it), so a sibling coroutine's fill on
 * the same worker never lands in another read's stamp (#2312 review). The
 * `last_recv_*` pair above is what `last_recv_kernel_ns()` /
 * `last_recv_user_ns()` answer: each stamped read sets both at its end. */
static __thread int64_t g_tls_bio_kernel_ns = 0;

static int lotus_tls__bio_read(BIO *b, char *buf, int len) {
    if (!buf || len <= 0) return 0;
    int fd = (int)(intptr_t)BIO_get_data(b);
    struct iovec iov;
    iov.iov_base = buf;
    iov.iov_len  = (size_t)len;
    union {
        char ctl[CMSG_SPACE(sizeof(struct timespec))];
        struct cmsghdr align;
    } cu;
    struct msghdr msg;
    memset(&msg, 0, sizeof(msg));
    msg.msg_iov = &iov;
    msg.msg_iovlen = 1;
    msg.msg_control = cu.ctl;
    msg.msg_controllen = sizeof(cu.ctl);
    BIO_clear_retry_flags(b);
    ssize_t n = recvmsg(fd, &msg, 0);
    if (n < 0) {
        if (errno == EAGAIN || errno == EWOULDBLOCK || errno == EINTR) {
            BIO_set_retry_read(b);
        }
        return -1;
    }
#ifdef SCM_TIMESTAMPNS
    /* Defensive cmsg read: first control message only, length-validated, no
     * CMSG_NXTHDR walk (some libcs loop forever on a zero-length cmsg). */
    if (n > 0 && !(msg.msg_flags & MSG_CTRUNC)) {
        struct cmsghdr *cm = CMSG_FIRSTHDR(&msg);
        if (cm != NULL
            && cm->cmsg_len >= CMSG_LEN(sizeof(struct timespec))
            && cm->cmsg_level == SOL_SOCKET
            && cm->cmsg_type == SCM_TIMESTAMPNS) {
            struct timespec ts;
            memcpy(&ts, CMSG_DATA(cm), sizeof(ts));
            g_tls_bio_kernel_ns =
                (int64_t)ts.tv_sec * 1000000000LL + (int64_t)ts.tv_nsec;
        }
    }
#endif
    return (int)n;
}

static int lotus_tls__bio_write(BIO *b, const char *buf, int len) {
    int fd = (int)(intptr_t)BIO_get_data(b);
    BIO_clear_retry_flags(b);
    ssize_t n = send(fd, buf, (size_t)len, MSG_NOSIGNAL);
    if (n < 0) {
        if (errno == EAGAIN || errno == EWOULDBLOCK || errno == EINTR) {
            BIO_set_retry_write(b);
        }
        return -1;
    }
    return (int)n;
}

static long lotus_tls__bio_ctrl(BIO *b, int cmd, long num, void *ptr) {
    (void)ptr;
    switch (cmd) {
        case BIO_CTRL_FLUSH:     return 1;
        case BIO_CTRL_DUP:       return 1;
        case BIO_CTRL_GET_CLOSE: return BIO_get_shutdown(b);
        case BIO_CTRL_SET_CLOSE: BIO_set_shutdown(b, (int)num); return 1;
        default:                 return 0;
    }
}

static int lotus_tls__bio_create(BIO *b) {
    BIO_set_init(b, 0);
    BIO_set_data(b, NULL);
    return 1;
}
static int lotus_tls__bio_destroy(BIO *b) { (void)b; return 1; }

static BIO_METHOD *g_tls_recvmsg_bio_method = NULL;

/* Lazily build the BIO_METHOD singleton (guarded by g_tls_mutex). Called
 * from connect after the ctx lock is released, so no recursive lock. */
static const BIO_METHOD *lotus_tls__recvmsg_bio(void) {
    pthread_mutex_lock(&g_tls_mutex);
    if (!g_tls_recvmsg_bio_method) {
        BIO_METHOD *m = BIO_meth_new(
            BIO_get_new_index() | BIO_TYPE_SOURCE_SINK, "lotus recvmsg socket");
        if (m) {
            BIO_meth_set_write(m, lotus_tls__bio_write);
            BIO_meth_set_read(m, lotus_tls__bio_read);
            BIO_meth_set_ctrl(m, lotus_tls__bio_ctrl);
            BIO_meth_set_create(m, lotus_tls__bio_create);
            BIO_meth_set_destroy(m, lotus_tls__bio_destroy);
            g_tls_recvmsg_bio_method = m;
        }
    }
    const BIO_METHOD *r = g_tls_recvmsg_bio_method;
    pthread_mutex_unlock(&g_tls_mutex);
    return r;
}

/* lotus_tls_upgrade(raw_fd, host, verify) — wrap an ALREADY-CONNECTED
 * TCP socket in a client TLS session (STARTTLS-style: the caller has
 * already dialed the fd, optionally spoken a plaintext protocol prologue
 * on it, and now wants the rest of the stream encrypted). Returns the
 * same opaque int handle as lotus_tls_connect — fully interchangeable
 * across send_bytes/recv_bytes/recv_into/close/set_nodelay/etc — or -1
 * on failure.
 *
 * FD OWNERSHIP (asymmetric with lotus_tls_connect — read carefully):
 * upgrade does NOT close raw_fd on failure. The caller owned the fd
 * before this call (it came from std::io::tcp::connect, not from here),
 * so ownership and teardown stay with the caller on every error path.
 * This is the OPPOSITE of lotus_tls_connect, which dials its own fd and
 * therefore closes it on any failure. On SUCCESS the returned handle
 * owns the fd (lotus_tls_close closes it), same as connect.
 *
 * SNI (SSL_set_tlsext_host_name) is ALWAYS sent — harmless when not
 * verifying, and many servers select a cert by it. Peer verification is
 * governed by `verify`:
 *   verify != 0: hostname-checked against the cert via SSL_set1_host,
 *                relying on the ctx-level SSL_VERIFY_PEER + system trust
 *                store (same as connect).
 *   verify == 0: SSL_set_verify(ssl, SSL_VERIFY_NONE, NULL) as a
 *                per-connection override + skip SSL_set1_host — encrypt
 *                without authenticating the peer (sslmode=require
 *                semantics: e.g. AWS RDS, whose CA is not in the system
 *                trust store). SNI is still sent.
 */
/* The TLS handshake on `ssl` (the client's SSL_connect, or with `server`
 * the server's SSL_accept), bounded by `deadline_ns` (absolute
 * CLOCK_MONOTONIC; 0 = none). Off an async_io pool with no deadline it is
 * the blocking call it always was. Otherwise the socket goes
 * non-blocking for the handshake and each SSL_ERROR_WANT_READ /
 * WANT_WRITE waits for the socket (lotus_io_wait_fd): on an async_io pool
 * the coroutine parks and the worker keeps serving the pool, elsewhere the
 * thread polls. The socket's own mode is restored afterwards. 1 = done;
 * 0 = the handshake failed (`*err_out` = the SSL error); -1 = a deadline
 * passed first (errno ETIMEDOUT).
 *
 * The socket's own timeouts bound each wait as the kernel bounds each
 * blocking recv / send: a WANT_READ waits at most SO_RCVTIMEO, a
 * WANT_WRITE at most SO_SNDTIMEO (when set), whichever comes before the
 * call's deadline — so an `upgrade` of a fd with `set_recv_timeout` armed
 * ends on a silent peer on an async_io pool as it does on a blocking
 * socket, where the kernel's expiry surfaces as a WANT_* and is the same
 * timeout (PR #1538 review). */
static int lotus_tls__handshake(SSL *ssl, int raw_fd, int64_t deadline_ns, int server,
                                int *err_out) {
    *err_out = 0;
    if (deadline_ns <= 0 && !lotus_io_on_async_io_pool()) {
        if (ERR_peek_error()) ERR_clear_error();
        int r = server ? SSL_accept(ssl) : SSL_connect(ssl);
        if (r == 1) return 1;
        int err = SSL_get_error(ssl, r);
        if (err == SSL_ERROR_WANT_READ || err == SSL_ERROR_WANT_WRITE) {
            /* A blocking socket answers WANT_* only when its SO_RCVTIMEO
             * / SO_SNDTIMEO expired under the handshake. */
            errno = ETIMEDOUT;
            return -1;
        }
        *err_out = err;
        return 0;
    }
    int flags = fcntl(raw_fd, F_GETFL, 0);
    int set_nb = flags >= 0 && !(flags & O_NONBLOCK);
    if (set_nb) (void)fcntl(raw_fd, F_SETFL, flags | O_NONBLOCK);
    int out;
    for (;;) {
        /* what a sibling left on this thread's error queue while this
         * handshake parked is not this handshake's failure */
        if (ERR_peek_error()) ERR_clear_error();
        int r = server ? SSL_accept(ssl) : SSL_connect(ssl);
        if (r == 1) {
            out = 1;
            break;
        }
        int err = SSL_get_error(ssl, r);
        if (err == SSL_ERROR_WANT_READ || err == SSL_ERROR_WANT_WRITE) {
            uint32_t ev = (err == SSL_ERROR_WANT_WRITE) ? EPOLLOUT : EPOLLIN;
            int64_t t = (ev == EPOLLOUT) ? lotus_sock_get_send_timeout_ns(raw_fd)
                                         : lotus_sock_get_recv_timeout_ns(raw_fd);
            int64_t d = deadline_ns;
            if (t > 0) {
                int64_t own = lotus_tls__now_ns() + t;
                if (d <= 0 || own < d) d = own;
            }
            int w = lotus_io_wait_fd(raw_fd, ev, d);
            if (w == 0) continue;
            if (w == 1) {
                out = -1;
                break;
            }
        }
        *err_out = err;
        out = 0;
        break;
    }
    if (set_nb) (void)fcntl(raw_fd, F_SETFL, flags);
    if (out == -1) errno = ETIMEDOUT;
    return out;
}

/* Why a handshake failed, in OpenSSL's words (`certificate verify
 * failed: self-signed certificate`, `tlsv1 alert protocol version`), or
 * what failed where OpenSSL said nothing: the detail of the IoError the
 * options-taking calls answer. Owned by the one call that fails, passed
 * down to it, never a thread-local: a handshake parks on an async_io
 * pool, and a sibling's failure on the same worker meanwhile would
 * otherwise be read back as this call's (#2312 review). Empty: the
 * errno says it (a timeout, ENOMEM). */
typedef struct lotus_tls_why {
    char text[256];
} lotus_tls_why_t;

static void lotus_tls__note_failure(SSL *ssl, lotus_tls_why_t *why_out) {
    why_out->text[0] = '\0';
    unsigned long e = ERR_peek_last_error();
    const char *why = e ? ERR_reason_error_string(e) : NULL;
    long vr = SSL_get_verify_result(ssl);
    if (vr != X509_V_OK) {
        snprintf(why_out->text, sizeof why_out->text, "%s: %s",
                 why ? why : "certificate verify failed", X509_verify_cert_error_string(vr));
    } else if (why) {
        snprintf(why_out->text, sizeof why_out->text, "%s", why);
    }
}

/* `ctx` NULL: the defaults' context. `why` is the call's own: empty, or
 * what failed, on every failure. */
static int lotus_tls__upgrade_until(SSL_CTX *ctx, int raw_fd, const char *host, int verify,
                                    int64_t deadline_ns, lotus_tls_why_t *why);

int lotus_tls_upgrade(int raw_fd, const char *host, int verify) {
    lotus_tls_why_t why;
    return lotus_tls__upgrade_until(NULL, raw_fd, host, verify, 0, &why);
}

static int lotus_tls__upgrade_until(SSL_CTX *ctx, int raw_fd, const char *host, int verify,
                                    int64_t deadline_ns, lotus_tls_why_t *why) {
    why->text[0] = '\0';
    if (raw_fd < 0 || !host) {
        errno = EINVAL;
        return -1;
    }
    /* A verified connection checks the certificate is the host's: with no
     * host, a chain that verifies says nothing about whose it is. Refused
     * before anything is sent; the caller keeps raw_fd. */
    if (verify && host[0] == '\0') {
        snprintf(why->text, sizeof why->text, "a verified TLS connection needs the peer's host name");
        errno = EINVAL;
        return -1;
    }
    pthread_mutex_lock(&g_tls_mutex);
    if (!ctx) ctx = lotus_tls__ctx_get();
    if (!ctx) {
        pthread_mutex_unlock(&g_tls_mutex);
        /* Caller owns raw_fd — do NOT close it here. */
        errno = ENOMEM;
        return -1;
    }
    SSL *ssl = SSL_new(ctx);
    if (!ssl) {
        pthread_mutex_unlock(&g_tls_mutex);
        errno = ENOMEM;
        return -1;
    }
    pthread_mutex_unlock(&g_tls_mutex);

    /* SNI + hostname-verification both go through the SSL object,
     * not the context — they're per-connection. */
    if (SSL_set_tlsext_host_name(ssl, host) != 1) {
        char f[256];
        f[0] = '\0';
        lotus_diag_field(f, sizeof f, "host", host);
        lotus_tls__diag(2, "SNI not set", f);
    }
    if (verify) {
        if (SSL_set1_host(ssl, host) != 1) {
            char f[256];
            f[0] = '\0';
            lotus_diag_field(f, sizeof f, "host", host);
            lotus_tls__diag(3, "SSL_set1_host failed", f);
            /* without the name check the handshake would accept any
             * certificate the trust store chains: refused, not attempted */
            snprintf(why->text, sizeof why->text, "the peer's host name could not be set for verification");
            SSL_free(ssl);
            /* Caller owns raw_fd — do NOT close it here. */
            errno = EINVAL;
            return -1;
        }
    } else {
        /* Per-connection opt-out of the ctx-level SSL_VERIFY_PEER:
         * encrypt but don't authenticate the peer. */
        SSL_set_verify(ssl, SSL_VERIFY_NONE, NULL);
    }
    /* Use the recvmsg BIO so the kernel SCM_TIMESTAMPNS stamp is captured on
     * the socket fill (see lotus_tls__recvmsg_bio). Falls back to the default
     * socket BIO if the method/alloc fails. */
    const BIO_METHOD *biom = lotus_tls__recvmsg_bio();
    BIO *bio = biom ? BIO_new(biom) : NULL;
    if (bio) {
        BIO_set_data(bio, (void *)(intptr_t)raw_fd);
        BIO_set_init(bio, 1);
        SSL_set_bio(ssl, bio, bio);
    } else {
        SSL_set_fd(ssl, raw_fd);
    }
    /* Partial writes: SSL_write returns once a record is out, so a send
     * that has to wait sees its progress (lotus_tls_send_bytes resets its
     * SO_SNDTIMEO window on it; its loop already takes a short write). */
    SSL_set_mode(ssl, SSL_MODE_ENABLE_PARTIAL_WRITE);

    int err = 0;
    int hs = lotus_tls__handshake(ssl, raw_fd, deadline_ns, 0, &err);
    /* nothing a sibling coroutine left on this thread's OpenSSL error
     * queue while the handshake parked is read past this point as ours */
    if (hs == -1) {
        ERR_clear_error();
        /* The deadline the caller asked for passed mid-handshake: the
         * answer, not a fault — the IoError (kind `timeout`) says it. */
        SSL_free(ssl);
        /* Caller owns raw_fd — do NOT close it here. */
        errno = ETIMEDOUT;
        return -1;
    }
    if (hs != 1) {
        lotus_tls__note_failure(ssl, why);
        {
            char f[512];
            f[0] = '\0';
            lotus_diag_field(f, sizeof f, "host", host);
            lotus_diag_field(f, sizeof f, "verify", verify ? "1" : "0");
            char e[16];
            snprintf(e, sizeof e, "%d", err);
            lotus_diag_field(f, sizeof f, "err", e);
            lotus_tls__diag(3, "handshake failed", f);
        }
        SSL_free(ssl);
        /* Caller owns raw_fd — do NOT close it here. */
        errno = ECONNREFUSED;
        return -1;
    }

    int handle = lotus_tls__register(ssl, raw_fd);
    if (handle < 0) {
        SSL_shutdown(ssl);
        SSL_free(ssl);
        /* Caller owns raw_fd — do NOT close it here. */
        errno = ENOMEM;
        return -1;
    }
    return handle;
}

int lotus_tls_connect_within(const char *host, uint16_t port, int64_t timeout_ns);

int lotus_tls_connect(const char *host, uint16_t port) {
    return lotus_tls_connect_within(host, port, 0);
}

/* `std::io::tls::connect_within`: `connect` with one deadline over the
 * TCP dial AND the handshake — `timeout_ns` from the call, after which
 * either fails ETIMEDOUT (kind `timeout`). `timeout_ns <= 0` is `connect`
 * (no deadline). */
static int lotus_tls__connect_ctx(SSL_CTX *ctx, const char *host, uint16_t port,
                                  int64_t timeout_ns, lotus_tls_why_t *why);

int lotus_tls_connect_within(const char *host, uint16_t port, int64_t timeout_ns) {
    lotus_tls_why_t why;
    return lotus_tls__connect_ctx(NULL, host, port, timeout_ns, &why);
}

/* The dial and the handshake from `ctx` (NULL: the defaults'). */
static int lotus_tls__connect_ctx(SSL_CTX *ctx, const char *host, uint16_t port,
                                  int64_t timeout_ns, lotus_tls_why_t *why) {
    why->text[0] = '\0';
    if (!host) {
        errno = EINVAL;
        return -1;
    }
    int64_t deadline = timeout_ns > 0 ? lotus_tls__now_ns() + timeout_ns : 0;
    int raw_fd = lotus_tcp_connect_within(host, port, timeout_ns);
    if (raw_fd < 0) {
        /* lotus_tcp_connect already set errno + logged. */
        return -1;
    }
    /* connect OWNS the fd it dialed, so it must close raw_fd on any
     * upgrade failure — the inverse of upgrade's caller-owns contract.
     * verify=1 preserves connect's existing external contract (system
     * trust store + SNI hostname match), so the io_tls network tests
     * double as regression coverage for this dial+upgrade refactor. */
    int handle = lotus_tls__upgrade_until(ctx, raw_fd, host, /*verify=*/1, deadline, why);
    if (handle < 0) {
        /* upgrade() already set errno (e.g. ECONNREFUSED/ENOMEM) so
         * the Hale layer can derive IoError.kind from it via
         * lotus_get_errno. close() is free to clobber errno (glibc
         * makes no promise it won't), so save/restore around it —
         * otherwise the caller's error branch reads whatever close()
         * left behind instead of upgrade's real failure reason. */
        int saved_errno = errno;
        if (saved_errno == ETIMEDOUT) {
            /* The asked-for deadline: no stderr line (the IoError says
             * it), only the socket to close. */
            close(raw_fd);
            errno = saved_errno;
            return -1;
        }
        /* Log connect-level context (host+port, which upgrade doesn't
         * have) but stay generic: upgrade fails for alloc reasons too
         * (ctx/SSL_new/realloc → ENOMEM), so don't claim "handshake
         * failed" here — that would both mislabel those paths and, on a
         * genuine handshake failure, duplicate upgrade's own line. */
        {
            char f[512];
            f[0] = '\0';
            lotus_diag_field(f, sizeof f, "host", host);
            char pt[16];
            snprintf(pt, sizeof pt, "%u", (unsigned)port);
            lotus_diag_field(f, sizeof f, "port", pt);
            lotus_tls__diag(3, "connect failed: the TLS upgrade failed", f);
        }
        close(raw_fd);
        errno = saved_errno;
        return -1;
    }
    return handle;
}

/* ----------------------------------------------------------------
 * The options-taking primitives (`io_tls.hl`): Bytes in, Bytes out, so
 * they lower through the one Bytes-to-Bytes table codegen keeps
 * (`lower_std_crypto_bytes_to_bytes`). An integer crosses as 8 bytes,
 * little-endian (`std::u64::to_le_bytes(std::u64::from_bits(n))`); a
 * string as its bytes. A connect's or an upgrade's answer is a status
 * byte: 0 then the handle (8 bytes); 1 then the errno (8 bytes, 0 when
 * the failure is none), the IoError's kind, a newline and its detail.
 * ---------------------------------------------------------------- */

/* The 8-byte little-endian integer `b` holds; 0 when it holds another
 * length (the Hale bodies always pass 8). */
static int lotus_tls__int8(const void *b, int64_t *out) {
    if (!b || lotus_bytes_len(b) != 8) return 0;
    const unsigned char *d = (const unsigned char *)b + sizeof(int64_t);
    uint64_t v = 0;
    for (int i = 7; i >= 0; i--) v = (v << 8) | d[i];
    *out = (int64_t)v;
    return 1;
}

/* `b`'s bytes as a NUL-terminated string (malloc'd), NULL when it holds a
 * NUL or memory runs out. */
static char *lotus_tls__cstr(const void *b) {
    if (!b) return NULL;
    int64_t n = lotus_bytes_len(b);
    if (n < 0) return NULL;
    const char *d = (const char *)b + sizeof(int64_t);
    if (memchr(d, '\0', (size_t)n)) return NULL;
    return lotus_tls__dup(d, (size_t)n);
}

static void *lotus_tls__ok(int64_t handle) {
    void *blob = lotus_caller_or_global_bytes_create(9);
    if (!blob) return lotus_tls__bytes_empty();
    unsigned char *d = (unsigned char *)lotus_bytes_data(blob);
    d[0] = 0;
    for (int i = 0; i < 8; i++) d[1 + i] = (unsigned char)((uint64_t)handle >> (8 * i));
    return blob;
}

static void *lotus_tls__fail(int err_no, const char *kind, const char *detail) {
    size_t kl = strlen(kind), dl = strlen(detail);
    void *blob = lotus_caller_or_global_bytes_create((int64_t)(10 + kl + dl));
    if (!blob) return lotus_tls__bytes_empty();
    unsigned char *d = (unsigned char *)lotus_bytes_data(blob);
    d[0] = 1;
    for (int i = 0; i < 8; i++) d[1 + i] = (unsigned char)((uint64_t)(int64_t)err_no >> (8 * i));
    memcpy(d + 9, kind, kl);
    d[9 + kl] = '\n';
    memcpy(d + 10 + kl, detail, dl);
    return blob;
}

/* A failure that is an errno's: its kind, and `detail` when the TLS
 * layer said more than the errno does (else the platform's message). */
static void *lotus_tls__fail_errno(int e, const char *detail) {
    if (detail && detail[0]) return lotus_tls__fail(e, lotus_io_error_kind((int32_t)e), detail);
    char msg[160];
    snprintf(msg, sizeof msg, "%s", e ? strerror(e) : "the TLS connection failed");
    return lotus_tls__fail(e, lotus_io_error_kind((int32_t)e), msg);
}

/* The context for the options text `opts_b`, or the refusal as an
 * answer in `*fail`. */
static SSL_CTX *lotus_tls__ctx_of(const void *opts_b, void **fail) {
    lotus_tls_refusal_t r;
    int64_t n = opts_b ? lotus_bytes_len(opts_b) : 0;
    const char *text = opts_b ? (const char *)opts_b + sizeof(int64_t) : "";
    pthread_mutex_lock(&g_tls_mutex);
    lotus_tls_ctx_entry_t *e = lotus_tls__ctx_for(text, n > 0 ? (size_t)n : 0, &r);
    SSL_CTX *ctx = e ? e->ctx : NULL;
    if (e && !ctx) r = e->refusal;
    pthread_mutex_unlock(&g_tls_mutex);
    if (!ctx) *fail = lotus_tls__fail(r.err_no, r.kind, r.detail);
    return ctx;
}

/* `std::io::tls::__connect_opts(host, port, timeout_ns, options)`: the
 * dial and the handshake from the options' context, bounded by
 * `timeout_ns` (0: none) as `connect_within` is. Options this OpenSSL
 * cannot honour are refused before anything is dialed. */
void *lotus_tls_connect_opts(const void *host_b, const void *port_b, const void *timeout_b,
                             const void *opts_b) {
    int64_t port = 0, timeout_ns = 0;
    if (!lotus_tls__int8(port_b, &port) || !lotus_tls__int8(timeout_b, &timeout_ns)) {
        return lotus_tls__fail(EINVAL, "invalid", "the port or the timeout is not 8 bytes");
    }
    if (port < 0 || port > 65535) {
        char msg[96];
        snprintf(msg, sizeof msg, "port %lld is outside 0..65535", (long long)port);
        return lotus_tls__fail(EINVAL, "invalid", msg);
    }
    char *host = lotus_tls__cstr(host_b);
    if (!host) return lotus_tls__fail(EINVAL, "invalid", "the host holds a NUL byte");
    void *fail = NULL;
    SSL_CTX *ctx = lotus_tls__ctx_of(opts_b, &fail);
    if (!ctx) {
        free(host);
        return fail;
    }
    lotus_tls_why_t why;
    int handle = lotus_tls__connect_ctx(ctx, host, (uint16_t)port, timeout_ns > 0 ? timeout_ns : 0, &why);
    int e = errno;
    free(host);
    if (handle < 0) return lotus_tls__fail_errno(e, why.text);
    return lotus_tls__ok(handle);
}

/* `std::io::tls::__upgrade_opts(fd, host, verify, options)`: `upgrade`
 * from the options' context. The caller owns `fd` on every failure, as
 * `upgrade`'s does. */
void *lotus_tls_upgrade_opts(const void *fd_b, const void *host_b, const void *verify_b,
                             const void *opts_b) {
    int64_t fd = -1, verify = 1;
    if (!lotus_tls__int8(fd_b, &fd) || !lotus_tls__int8(verify_b, &verify)) {
        return lotus_tls__fail(EINVAL, "invalid", "the fd or the verify flag is not 8 bytes");
    }
    if (fd < 0 || fd > INT_MAX) return lotus_tls__fail_errno(EINVAL, NULL);
    char *host = lotus_tls__cstr(host_b);
    if (!host) return lotus_tls__fail(EINVAL, "invalid", "the host holds a NUL byte");
    void *fail = NULL;
    SSL_CTX *ctx = lotus_tls__ctx_of(opts_b, &fail);
    if (!ctx) {
        free(host);
        return fail;
    }
    lotus_tls_why_t why;
    int handle = lotus_tls__upgrade_until(ctx, (int)fd, host, verify != 0, 0, &why);
    int e = errno;
    free(host);
    if (handle < 0) return lotus_tls__fail_errno(e, why.text);
    return lotus_tls__ok(handle);
}

/* The server side of the connection `raw_fd` (accepted, the caller's):
 * the handshake from the server context `ctx`, bounded by `deadline_ns`
 * (absolute; 0 = none) and parked on an async_io pool as the client's is.
 * A handle, or -1 with errno (ETIMEDOUT: the deadline; ECONNREFUSED: the
 * handshake failed, `why` saying why) and the fd still the
 * caller's. A failure is the client's doing (a wrong certificate, no
 * certificate, plaintext, a scanner), so its record is DEBUG. */
static int lotus_tls__accept_until(SSL_CTX *ctx, int raw_fd, int64_t deadline_ns, lotus_tls_why_t *why) {
    why->text[0] = '\0';
    SSL *ssl = SSL_new(ctx);
    if (!ssl) {
        snprintf(why->text, sizeof why->text, "SSL_new failed");
        errno = ENOMEM;
        return -1;
    }
    const BIO_METHOD *biom = lotus_tls__recvmsg_bio();
    BIO *bio = biom ? BIO_new(biom) : NULL;
    if (bio) {
        BIO_set_data(bio, (void *)(intptr_t)raw_fd);
        BIO_set_init(bio, 1);
        SSL_set_bio(ssl, bio, bio);
    } else {
        SSL_set_fd(ssl, raw_fd);
    }
    SSL_set_accept_state(ssl);
    SSL_set_mode(ssl, SSL_MODE_ENABLE_PARTIAL_WRITE);
    int err = 0;
    int hs = lotus_tls__handshake(ssl, raw_fd, deadline_ns, 1, &err);
    if (hs == -1) {
        snprintf(why->text, sizeof why->text, "the client did not finish the TLS handshake in time");
        SSL_free(ssl);
        ERR_clear_error();
        errno = ETIMEDOUT;
        return -1;
    }
    if (hs != 1) {
        lotus_tls__note_failure(ssl, why);
        if (!why->text[0]) {
            snprintf(why->text, sizeof why->text, "the client ended the TLS handshake");
        }
        char f[512];
        f[0] = '\0';
        char e[16];
        snprintf(e, sizeof e, "%d", err);
        lotus_diag_field(f, sizeof f, "err", e);
        lotus_diag_field(f, sizeof f, "detail", why->text);
        lotus_tls__diag(4, "server handshake failed", f);
        SSL_free(ssl);
        errno = ECONNREFUSED;
        return -1;
    }
    int handle = lotus_tls__register(ssl, raw_fd);
    if (handle < 0) {
        SSL_shutdown(ssl);
        SSL_free(ssl);
        snprintf(why->text, sizeof why->text, "the TLS handle table could not grow");
        errno = ENOMEM;
        return -1;
    }
    return handle;
}

/* `std::io::tls::__accept_opts(fd, timeout_ns, options)`: the server side
 * of the accepted `fd` from the server options' context (`role=server`),
 * its handshake bounded by `timeout_ns` (0 or less: none). The answer is a
 * connect's: the handle, or the IoError (`timeout` past the deadline,
 * `connection_refused` for a failed handshake, the options' refusal before
 * anything is read). The caller owns `fd` on every failure. An `fd` of -1
 * only makes (or finds) the context: the handle is -1, or the refusal
 * (`std::http::Server` checks its options at birth so). */
void *lotus_tls_accept_opts(const void *fd_b, const void *timeout_b, const void *opts_b) {
    int64_t fd = -1, timeout_ns = 0;
    if (!lotus_tls__int8(fd_b, &fd) || !lotus_tls__int8(timeout_b, &timeout_ns)) {
        return lotus_tls__fail(EINVAL, "invalid", "the fd or the timeout is not 8 bytes");
    }
    if (fd < -1 || fd > INT_MAX) return lotus_tls__fail_errno(EBADF, NULL);
    void *fail = NULL;
    SSL_CTX *ctx = lotus_tls__ctx_of(opts_b, &fail);
    if (!ctx) return fail;
    if (SSL_CTX_get_ssl_method(ctx) != TLS_server_method()) {
        return lotus_tls__fail(EINVAL, "invalid", "the TLS options are a client's: a server's start `role=server`");
    }
    if (fd == -1) return lotus_tls__ok(-1);
    lotus_tls_why_t why;
    int64_t deadline = timeout_ns > 0 ? lotus_tls__now_ns() + timeout_ns : 0;
    int handle = lotus_tls__accept_until(ctx, (int)fd, deadline, &why);
    int e = errno;
    if (handle < 0) return lotus_tls__fail_errno(e, why.text);
    return lotus_tls__ok(handle);
}

/* `std::io::tls::__peer_cert_sha256(handle)`: SHA-256 of the DER of the
 * peer's leaf certificate, 32 bytes; empty when the handle is no open
 * connection or the peer sent no certificate. RFC 5929 § 4.1's
 * `tls-server-end-point` (SCRAM's channel binding) is this hash when the
 * certificate's signature uses SHA-256, MD5 or SHA-1; one signed with
 * SHA-384 or SHA-512 binds that hash instead. */
void *lotus_tls_peer_cert_sha256(const void *handle_b) {
    int64_t h = -1;
    if (!lotus_tls__int8(handle_b, &h) || h < 0 || h > INT_MAX) return lotus_tls__bytes_empty();
    /* the certificate is taken (an owned reference) while the table lock
     * keeps the session from a concurrent close; the digest runs after */
    X509 *cert = NULL;
    pthread_mutex_lock(&g_tls_mutex);
    lotus_tls_entry_t *ent = lotus_tls__entry(h);
    SSL *ssl = ent ? ent->ssl : NULL;
    if (ssl) {
#if OPENSSL_VERSION_NUMBER >= 0x30000000L
        cert = SSL_get1_peer_certificate(ssl);
#else
        cert = SSL_get_peer_certificate(ssl);
#endif
    }
    pthread_mutex_unlock(&g_tls_mutex);
    if (!cert) return lotus_tls__bytes_empty();
    unsigned char md[EVP_MAX_MD_SIZE];
    unsigned int mdlen = 0;
    int ok = X509_digest(cert, EVP_sha256(), md, &mdlen) == 1 && mdlen == 32;
    X509_free(cert);
    ERR_clear_error();
    if (!ok) return lotus_tls__bytes_empty();
    void *blob = lotus_caller_or_global_bytes_create(32);
    if (!blob) return lotus_tls__bytes_empty();
    memcpy(lotus_bytes_data(blob), md, 32);
    return blob;
}

/* `std::io::tls::__alpn_selected(handle)`: the protocol the server chose
 * from the options' `alpn`, empty when none was (or none offered). */
void *lotus_tls_alpn_selected(const void *handle_b) {
    int64_t h = -1;
    if (!lotus_tls__int8(handle_b, &h) || h < 0 || h > INT_MAX) return lotus_tls__bytes_empty();
    /* the protocol's bytes are the session's: copied while the table lock
     * keeps it from a concurrent close (a protocol name is at most 255
     * bytes) */
    unsigned char name[256];
    unsigned int n = 0;
    pthread_mutex_lock(&g_tls_mutex);
    lotus_tls_entry_t *ent = lotus_tls__entry(h);
    SSL *ssl = ent ? ent->ssl : NULL;
    if (ssl) {
        const unsigned char *p = NULL;
        SSL_get0_alpn_selected(ssl, &p, &n);
        if (!p || n > sizeof name) n = 0;
        if (n) memcpy(name, p, n);
    }
    pthread_mutex_unlock(&g_tls_mutex);
    if (n == 0) return lotus_tls__bytes_empty();
    void *blob = lotus_caller_or_global_bytes_create((int64_t)n);
    if (!blob) return lotus_tls__bytes_empty();
    memcpy(lotus_bytes_data(blob), name, n);
    return blob;
}

int  lotus_io_nonblock_for_deadline(int fd);
void lotus_io_restore_block(int fd, int was_blocking);

static int lotus_tls__send_bytes(int handle, const void *bytes_ptr, int64_t until);

int lotus_tls_send_bytes(int handle, const void *bytes_ptr) {
    return lotus_tls__send_bytes(handle, bytes_ptr, 0);
}

/* `lotus_tls_send_bytes` that ends by the absolute CLOCK_MONOTONIC
 * `until_ns` (0 = none): the socket is made non-blocking for the call,
 * so every wait — a full send buffer, a renegotiation read — is a poll
 * or a park bounded by it, where a blocking SSL_write's SO_SNDTIMEO
 * restarted on every record a slow peer accepted. Past it the send
 * fails EAGAIN. The HTTP client's call deadline (std::http). */
int lotus_tls_send_bytes_until(int handle, const void *bytes_ptr, int64_t until_ns) {
    int fd = until_ns > 0 ? lotus_tls__handle_fd(handle) : -1;
    int was_blocking = fd >= 0 ? lotus_io_nonblock_for_deadline(fd) : 0;
    int r = lotus_tls__send_bytes(handle, bytes_ptr, until_ns);
    lotus_io_restore_block(fd, was_blocking);
    return r;
}

static int lotus_tls__send_bytes(int handle, const void *bytes_ptr, int64_t until) {
    if (!bytes_ptr) {
        errno = EINVAL;
        return -1;
    }
    SSL *ssl = lotus_tls__handle_ssl(handle);
    if (!ssl) {
        errno = EBADF;
        return -1;
    }
    int64_t total = lotus_bytes_len(bytes_ptr);
    if (total < 0) {
        errno = EINVAL;
        return -1;
    }
    /* On an async_io pool the socket is non-blocking and a full send
     * buffer (SSL_ERROR_WANT_WRITE, or WANT_READ mid-renegotiation) parks
     * the coroutine until the socket is ready — the plain-tcp
     * send_bytes's EPOLLOUT park. The retry passes the same buffer and
     * length, as OpenSSL requires of a retried SSL_write. Off-pool the fd
     * is blocking and SSL_write blocks, as before.
     *
     * The park is bounded by the socket's SO_SNDTIMEO, counted from the
     * write's last progress, as the kernel bounds a blocking send (which
     * it no longer is): a peer that stops reading fails the send once the
     * window passes with no record written, instead of parking forever
     * (PR #1538 review). Partial writes are on for the connection
     * (lotus_tls__upgrade_until), so each record written returns and
     * counts as progress. */
    int async = lotus_io_on_async_io_pool();
    int raw_fd = (async || until > 0) ? lotus_tls__handle_fd(handle) : -1;
    if (raw_fd >= 0 && async) lotus_io_set_nonblock(raw_fd);
    const char *p = (const char *)bytes_ptr + sizeof(int64_t);
    size_t left = (size_t)total;
    int64_t stall = -1;   /* < 0: not read; 0: no SO_SNDTIMEO */
    while (left > 0) {
        if (until > 0 && lotus_tls__now_ns() >= until) {
            errno = EAGAIN;
            return -1;
        }
        int chunk = left > INT_MAX ? INT_MAX : (int)left;
        /* a sibling's leftover error (it ran while this write parked) is
         * not this write's to classify */
        if (ERR_peek_error()) ERR_clear_error();
        int n = SSL_write(ssl, p, chunk);
        if (n > 0) {
            p    += (size_t)n;
            left -= (size_t)n;
            stall = -1;
            continue;
        }
        int sys = errno;   /* the write's, before anything below moves it */
        int err = SSL_get_error(ssl, n);
        if (raw_fd >= 0
            && (err == SSL_ERROR_WANT_WRITE || err == SSL_ERROR_WANT_READ)) {
            uint32_t ev = (err == SSL_ERROR_WANT_READ) ? EPOLLIN : EPOLLOUT;
            if (stall < 0) {
                int64_t t = lotus_sock_get_send_timeout_ns(raw_fd);
                stall = t > 0 ? lotus_tls__now_ns() + t : 0;
            }
            int64_t dl = stall;
            if (until > 0 && (dl <= 0 || dl > until)) dl = until;
            int w = lotus_io_wait_fd(raw_fd, ev, dl);
            if (w == 0) continue;
            if (w == 1 && until > 0 && dl == until) {
                errno = EAGAIN;
                return -1;
            }
            if (w == 1) {
                /* The send timeout: the blocking write's expiry, a status
                 * like any failed write. */
                lotus_tls__diag(3, "send timed out (SO_SNDTIMEO)", "");
                errno = EAGAIN;
                return -1;
            }
        }
        {
            /* The peer hanging up under the write (EPIPE / ECONNRESET
             * from the socket, or its close_notify) is the DEBUG record
             * every send path writes for it (review of #1869, finding
             * 7: the plain-tcp and bus sends had it, this one stayed
             * ERROR); any other failure is ERROR. The socket's errno
             * rides the record. */
            int hangup = (err == SSL_ERROR_ZERO_RETURN)
                || (err == SSL_ERROR_SYSCALL
                    && (sys == EPIPE || sys == ECONNRESET));
            char f[160];
            if (err == SSL_ERROR_SYSCALL) {
                snprintf(f, sizeof f, "err=%d errno=%d", err, sys);
                lotus_diag_field(f, sizeof f, "error", strerror(sys));
            } else {
                snprintf(f, sizeof f, "err=%d", err);
            }
            lotus_tls__diag(hangup ? 4 : 3, "SSL_write failed", f);
        }
        errno = EIO;
        return -1;
    }
    return 0;
}

/* One SSL_read of up to `max` bytes into `buf`: n > 0 bytes read, 0 the
 * peer closed, -2 "timed out, retryable", -1 fatal (printed under `who`).
 *
 * downstream handoff 2026-07-14 (finding 1), extended to every TLS read: on
 * an async_io pool the socket is non-blocking and an SSL_ERROR_WANT_READ
 * (or WANT_WRITE during a renegotiation read) parks the coroutine on the
 * raw fd until it is ready or the deadline mirroring the socket's
 * SO_RCVTIMEO passes — the plain-tcp recv family's contract, so -2 means
 * the deadline expired, never an instant would-block. Off-pool the fd is
 * blocking: a single SSL_read, and -2 when the kernel's SO_RCVTIMEO
 * expired under it. The deadline is computed once, at entry, so a wake
 * that finds no whole record re-parks with the remaining time. */
/* What one read said beyond its count (`lotus_tls_recv_status`): whether
 * it failed (a -1, or a 0 that was no close_notify: a connection cut
 * without one, which OpenSSL 3 reports as `unexpected eof while
 * reading`), its errno and OpenSSL's reason. Owned by the read's caller
 * and passed down, never a thread-local: a read parks on an async_io
 * pool, and a sibling's failed read on the same worker meanwhile would
 * otherwise be reported on this healthy connection (#2312 review). The
 * counts the read answers are unchanged: every other caller (which
 * passes none) reads a cut as the end it always read it as. */
typedef struct lotus_tls_read_fail {
    int  failed;
    int  err_no;
    char detail[256];
    int64_t kernel_ns;   /* the last SCM_TIMESTAMPNS this read's fills saw */
} lotus_tls_read_fail_t;

/* Note the read's failure in `rf` (when the caller asked): `err`
 * (SSL_get_error's) and `sys` (errno as the read left it), with
 * OpenSSL's reason, before anything drains the error queue. */
static void lotus_tls__note_read_failure(lotus_tls_read_fail_t *rf, int err, int sys) {
    if (!rf) return;
    unsigned long e = ERR_peek_last_error();
    const char *why = e ? ERR_reason_error_string(e) : NULL;
    rf->failed = 1;
    if (err == SSL_ERROR_SYSCALL && sys != 0) {
        rf->err_no = sys;
        snprintf(rf->detail, sizeof rf->detail, "%s", why ? why : strerror(sys));
    } else {
        rf->err_no = EIO;
        snprintf(rf->detail, sizeof rf->detail, "%s", why ? why : "the TLS connection ended without a close_notify");
    }
}

static int lotus_tls__read_until(int handle, SSL *ssl, char *buf, int max,
                                 const char *who, int64_t until, lotus_tls_read_fail_t *rf) {
    if (rf) {
        rf->failed = 0;
        rf->err_no = 0;
        rf->detail[0] = '\0';
        rf->kernel_ns = 0;
    }
    int async = lotus_io_on_async_io_pool();
    int raw_fd = lotus_tls__handle_fd(handle);
    int64_t deadline = 0;
    /* Under an absolute deadline (`until`, the HTTP client's) the read is
     * the async one on any thread: a blocking SSL_read re-arms SO_RCVTIMEO
     * on every partial read of a record, so a peer trickling one held it
     * past the deadline. The caller made the socket non-blocking. */
    if (until > 0) async = 1;
    if (async && raw_fd >= 0) {
        lotus_io_set_nonblock(raw_fd);
        int64_t t = lotus_sock_get_recv_timeout_ns(raw_fd);
        if (t > 0) deadline = lotus_tls__now_ns() + t;
        if (until > 0 && (deadline <= 0 || deadline > until)) deadline = until;
    }
    for (;;) {
        /* GH #1858: a stop (a signal's drain, a failed test's) ends a
         * blocking read as the peer's close would (0): the thread is
         * registered around the read (`lotus_kwait_enter`), so the stop's
         * wake signal interrupts it. */
        if (!async && lotus_kwait_enter(raw_fd)) return 0;
        errno = 0;
        /* a sibling's leftover on this thread's error queue (it ran while
         * this read parked) is not this read's to classify */
        if (ERR_peek_error()) ERR_clear_error();
        g_tls_bio_kernel_ns = 0;
        int n = SSL_read(ssl, buf, max);
        int sys = errno;
        if (g_tls_bio_kernel_ns) {
            g_tls_last_recv_kernel_ns = g_tls_bio_kernel_ns;
            if (rf) rf->kernel_ns = g_tls_bio_kernel_ns;
        }
        if (!async) lotus_kwait_leave();
        if (n > 0) return n;
        if (n == 0) {
            /* a close_notify is the end; anything else answering 0 is a
             * cut, noted, and read as the end as it always was */
            int zerr = SSL_get_error(ssl, 0);
            if (zerr != SSL_ERROR_ZERO_RETURN) {
                lotus_tls__note_read_failure(rf, zerr, sys);
                ERR_clear_error();
            }
            return 0;
        }
        int err = SSL_get_error(ssl, n);
        if (!async && errno == EINTR && lotus_kwait_ended(raw_fd)) return 0;
        /* A `SO_RCVTIMEO` timeout on the underlying blocking fd surfaces as
         * SSL_ERROR_WANT_READ (or WANT_WRITE during a renegotiation read).
         * That is *retryable*, not fatal — distinguish it so a caller that
         * set a recv timeout (e.g. a WebSocket liveness loop) can run its
         * ping/pong check instead of tearing the connection down. No error
         * print on the timeout path (it's expected). */
        if (err == SSL_ERROR_WANT_READ || err == SSL_ERROR_WANT_WRITE) {
            if (async && raw_fd >= 0) {
                uint32_t ev = (err == SSL_ERROR_WANT_WRITE) ? EPOLLOUT
                                                            : EPOLLIN;
                if (lotus_io_wait_fd(raw_fd, ev, deadline) == 0) continue;
                /* GH #1858: a wait with no deadline only a stop ends:
                 * closed. */
                if (deadline == 0 && lotus_drain_stop_up()) return 0;
            }
            return -2;
        }
        lotus_tls__note_read_failure(rf, err, sys);
        {
            char f[256];
            f[0] = '\0';
            lotus_diag_field(f, sizeof f, "op", who);
            char e[16];
            snprintf(e, sizeof e, "%d", err);
            lotus_diag_field(f, sizeof f, "err", e);
            lotus_tls__diag(3, "SSL_read failed", f);
        }
        return -1;
    }
}

static int lotus_tls__read(int handle, SSL *ssl, char *buf, int max,
                           const char *who) {
    return lotus_tls__read_until(handle, ssl, buf, max, who, 0, NULL);
}

static void *lotus_tls__recv_bytes(int handle, int max_bytes, int64_t until);

void *lotus_tls_recv_bytes(int handle, int max_bytes) {
    return lotus_tls__recv_bytes(handle, max_bytes, 0);
}

/* `lotus_tls_recv_bytes` bounded by the absolute CLOCK_MONOTONIC
 * `until_ns` (0 = none): empty past it, as at a recv timeout. */
void *lotus_tls_recv_bytes_until(int handle, int max_bytes, int64_t until_ns) {
    int fd = until_ns > 0 ? lotus_tls__handle_fd(handle) : -1;
    int was_blocking = fd >= 0 ? lotus_io_nonblock_for_deadline(fd) : 0;
    void *r = lotus_tls__recv_bytes(handle, max_bytes, until_ns);
    lotus_io_restore_block(fd, was_blocking);
    return r;
}

static void *lotus_tls__recv_bytes(int handle, int max_bytes, int64_t until) {
    if (max_bytes <= 0) {
        return lotus_tls__bytes_empty();
    }
    SSL *ssl = lotus_tls__handle_ssl(handle);
    if (!ssl) return lotus_tls__bytes_empty();

    /* The caller's arena, as lotus_tcp_recv_bytes does: a read's
     * buffer used to be carved from the program-lifetime payload
     * arena, `max_bytes` of it per read, so every HTTPS response a
     * long-running client read stayed until that arena's cap. */
    void *blob = lotus_caller_or_global_bytes_create((int64_t)max_bytes);
    if (!blob) return lotus_tls__bytes_empty();

    char *body = (char *)lotus_bytes_data(blob);
    int n = lotus_tls__read_until(handle, ssl, body, max_bytes,
                                  "lotus_tls_recv_bytes", until, NULL);
    if (n <= 0) {
        /* Peer closed (0), the recv deadline expired (-2) or a read
         * error (-1, printed). Hand back an empty Bytes so the caller
         * can detect "nothing read" — the plain-tcp recv_bytes's
         * convention; the reserved arena memory leaks until program
         * exit (matches lotus_tcp_recv_bytes). */
        return lotus_tls__bytes_empty();
    }
    /* Patch the length prefix down to the actual bytes read. The
     * blob layout is: [int64 len][body bytes], matching
     * lotus_bytes_create. */
    *(int64_t *)blob = (int64_t)n;
    return blob;
}

/* `std::io::tls::__recv_status(handle, max)`: one read of up to `max`
 * bytes, saying how it ended, for `std::io::tcp::Stream` over a TLS
 * session (`recv_bytes` answers empty for the end, a timeout and a failure
 * alike). Bytes in, Bytes out (8-byte little-endian integers): status 0
 * then the bytes read; 2 the peer's close_notify (or a stop); 3 the recv
 * timeout; 1 a failure, as a connect's (errno, then `kind\ndetail`): a
 * read error, a corrupt record, or a connection cut without a
 * close_notify. */
void *lotus_tls_recv_status(const void *handle_b, const void *max_b) {
    int64_t h = -1, max = 0;
    if (!lotus_tls__int8(handle_b, &h) || !lotus_tls__int8(max_b, &max)) {
        return lotus_tls__fail(EINVAL, "invalid", "the handle or the size is not 8 bytes");
    }
    SSL *ssl = (h >= 0 && h <= INT_MAX) ? lotus_tls__handle_ssl((int)h) : NULL;
    if (!ssl) return lotus_tls__fail_errno(EBADF, "the TLS handle names no open connection");
    if (max < 0) max = 0;
    if (max > INT_MAX - 16) max = INT_MAX - 16;
    void *blob = lotus_caller_or_global_bytes_create(1 + max);
    if (!blob) return lotus_tls__fail_errno(ENOMEM, NULL);
    unsigned char *d = (unsigned char *)lotus_bytes_data(blob);
    d[0] = 0;
    if (max == 0) {
        *(int64_t *)blob = 1;
        return blob;
    }
    lotus_tls_read_fail_t rf;
    int n = lotus_tls__read_until((int)h, ssl, (char *)d + 1, (int)max, "lotus_tls_recv_status", 0, &rf);
    if (n > 0) {
        *(int64_t *)blob = (int64_t)(1 + n);
        return blob;
    }
    if (rf.failed) return lotus_tls__fail_errno(rf.err_no, rf.detail);
    *(int64_t *)blob = 1;
    d[0] = n == -2 ? 3 : 2;
    return blob;
}

/* Phase 1: caller-provided destination for TLS. Mirrors
 * lotus_tcp_recv_into / lotus_udp_recv_into in lotus_arena.c —
 * SSL_read into the builder's tail, bump len, no allocation in
 * g_bus_payload_arena. Return semantics: > 0 bytes read, 0 peer
 * closed cleanly, -2 timed out (retryable), -1 fatal error. */
int64_t lotus_tls_recv_into(int handle, void *builder, int64_t max_bytes) {
    if (max_bytes <= 0) return -1;
    SSL *ssl = lotus_tls__handle_ssl(handle);
    if (!ssl) return -1;
    char *tail = (char *)lotus_bytes_builder_reserve(builder, max_bytes);
    if (!tail) return -1;
    int n = lotus_tls__read(handle, ssl, tail, (int)max_bytes,
                            "lotus_tls_recv_into");
    if (n > 0) {
        lotus_bytes_builder_advance(builder, (int64_t)n);
    }
    return (int64_t)n;
}

/* `lotus_tls_recv_into` bounded by the absolute CLOCK_MONOTONIC
 * `until_ns` (0 = none), as `lotus_tls_recv_bytes_until` bounds
 * `recv_bytes`: the read parks on the non-blocking socket, on or off a
 * pool, until a whole record is in or the instant passes (-2), so a peer
 * trickling a record cannot hold it past the deadline. The http client's
 * streamed body reads through it: no allocation per read, where
 * `recv_bytes` reserves `max_bytes` in the payload arena each call. */
int64_t lotus_tls_recv_into_until(int handle, void *builder,
                                  int64_t max_bytes, int64_t until_ns) {
    if (max_bytes <= 0) return -1;
    SSL *ssl = lotus_tls__handle_ssl(handle);
    if (!ssl) return -1;
    char *tail = (char *)lotus_bytes_builder_reserve(builder, max_bytes);
    if (!tail) return -1;
    int fd = until_ns > 0 ? lotus_tls__handle_fd(handle) : -1;
    int was_blocking = fd >= 0 ? lotus_io_nonblock_for_deadline(fd) : 0;
    int n = lotus_tls__read_until(handle, ssl, tail, (int)max_bytes,
                                  "lotus_tls_recv_into_until", until_ns, NULL);
    lotus_io_restore_block(fd, was_blocking);
    if (n > 0) {
        lotus_bytes_builder_advance(builder, (int64_t)n);
    }
    return (int64_t)n;
}

int lotus_tls_close(int handle) {
    pthread_mutex_lock(&g_tls_mutex);
    lotus_tls_entry_t *e = lotus_tls__entry(handle);
    if (!e) {
        /* closed already (its slot empty, or given again since): a no-op
         * that touches nothing of another connection's, answering 0 as a
         * second close always did; a handle never given is EBADF */
        int stale = handle >= 0 && (size_t)(handle & LOTUS_TLS_SLOT_MASK) < g_tls_count;
        pthread_mutex_unlock(&g_tls_mutex);
        if (stale) return 0;
        errno = EBADF;
        return -1;
    }
    SSL *ssl = e->ssl;
    int fd   = e->raw_fd;
    e->ssl    = NULL;
    e->raw_fd = -1;
    /* the slot goes back to be given again, under its next generation;
     * one whose last generation this was is retired instead, so no handle
     * it gave is ever given again */
    if (e->gen >= LOTUS_TLS_GEN_MASK) {
        e->gen = LOTUS_TLS_GEN_RETIRED;
    } else {
        e->gen = e->gen + 1;
        if (g_tls_free_n < g_tls_free_cap) g_tls_free[g_tls_free_n++] = handle & LOTUS_TLS_SLOT_MASK;
    }
    pthread_mutex_unlock(&g_tls_mutex);
    if (ssl) {
        /* Send close_notify; ignore the return — peer may have
         * already closed. SSL_free releases the connection state
         * regardless. */
        SSL_shutdown(ssl);
        SSL_free(ssl);
    }
    if (fd >= 0) close(fd);
    return 0;
}

/* The handle table's test surface, reachable by `@ffi("c")` (as
 * `lotus_tls_diag_queue_test` is): `sessions` sessions opened and closed
 * one after another, no socket under any (an SSL object of a client
 * context, fd -1), which a slot is given again and again; then one held
 * open while the first handle, long closed, is closed again. 0 when every
 * handle given was distinct and the stale close left the open session
 * alone; -1 a handle given twice; -2 the stale close reached the open
 * session; -3 a session could not be made. */
static int lotus_tls__cmp_int(const void *a, const void *b) {
    int x = *(const int *)a, y = *(const int *)b;
    return (x > y) - (x < y);
}

int64_t lotus_tls_handle_reuse_test(int64_t sessions) {
    if (sessions < 1 || sessions > 1000000) return -3;
    SSL_CTX *ctx = SSL_CTX_new(TLS_client_method());
    int *given = (int *)malloc((size_t)sessions * sizeof(int));
    if (!ctx || !given) {
        free(given);
        if (ctx) SSL_CTX_free(ctx);
        return -3;
    }
    int64_t out = 0;
    for (int64_t i = 0; i < sessions; i++) {
        SSL *ssl = SSL_new(ctx);
        int h = ssl ? lotus_tls__register(ssl, -1) : -1;
        if (h < 0) {
            if (ssl) SSL_free(ssl);
            out = -3;
            break;
        }
        given[i] = h;
        (void)lotus_tls_close(h);
    }
    if (out == 0) {
        qsort(given, (size_t)sessions, sizeof(int), lotus_tls__cmp_int);
        for (int64_t i = 1; i < sessions; i++) {
            if (given[i] == given[i - 1]) out = -1;
        }
    }
    if (out == 0) {
        SSL *ssl = SSL_new(ctx);
        int open = ssl ? lotus_tls__register(ssl, -1) : -1;
        if (open < 0) {
            if (ssl) SSL_free(ssl);
            out = -3;
        } else {
            /* every handle the loop gave is closed: closing any of them
             * again (the smallest, the first slot's first) is a no-op */
            (void)lotus_tls_close(given[0]);
            if (!lotus_tls__handle_ssl(open)) out = -2;
            (void)lotus_tls_close(open);
        }
    }
    ERR_clear_error();
    free(given);
    SSL_CTX_free(ctx);
    return out;
}

/* SO_RCVTIMEO / SO_SNDTIMEO on a TLS connection's underlying socket fd.
 * `std::io::tcp::set_recv_timeout` exists but takes a raw fd; a TLS
 * connection is addressed by handle, so this is the handle-aware sibling.
 * The underlying fd is an ordinary TCP socket, so the setsockopt is
 * identical to the plain-TCP path — look the handle up to its raw_fd and
 * reuse lotus_tcp_set_recv_timeout_ns (defined in lotus_arena.c). Used to
 * bound a blocking SSL_read so a half-open connection is detected instead of
 * hanging forever (the WsClient liveness fix). Returns 0 on success, -1 on a
 * bad handle / setsockopt failure. */
extern int lotus_tcp_set_recv_timeout_ns(int fd, int64_t ns);
extern int lotus_tcp_set_send_timeout_ns(int fd, int64_t ns);

int lotus_tls_set_recv_timeout_ns(int handle, int64_t ns) {
    int fd = lotus_tls__handle_fd(handle);
    if (fd < 0) return -1;
    return lotus_tcp_set_recv_timeout_ns(fd, ns);
}

int lotus_tls_set_send_timeout_ns(int handle, int64_t ns) {
    int fd = lotus_tls__handle_fd(handle);
    if (fd < 0) return -1;
    return lotus_tcp_set_send_timeout_ns(fd, ns);
}

/* 2026-06-14 — TLS siblings of the tcp fast-path knobs. The handle's
 * underlying fd is an ordinary TCP socket, so both reuse the plain-tcp
 * primitives after resolving handle -> raw_fd. */
int lotus_tls_set_nodelay(int handle, int on) {
    int fd = lotus_tls__handle_fd(handle);
    if (fd < 0) return -1;
    return lotus_tcp_set_nodelay(fd, on);
}

int lotus_tls_set_rx_timestamps(int handle, int on) {
    int fd = lotus_tls__handle_fd(handle);
    if (fd < 0) return -1;
#ifdef SO_TIMESTAMPNS
    int v = on ? 1 : 0;
    return setsockopt(fd, SOL_SOCKET, SO_TIMESTAMPNS, &v, sizeof(v));
#else
    (void)on; errno = ENOTSUP; return -1;
#endif
}

/* RX timestamps of the most recent record read on this thread via
 * lotus_tls_recv_stamped_into. kernel_ns is set by the recvmsg BIO on the
 * socket fill; user_ns at SSL_read return. Read immediately after the call. */
int64_t lotus_tls_last_recv_kernel_ns(void) { return g_tls_last_recv_kernel_ns; }
int64_t lotus_tls_last_recv_user_ns(void)   { return g_tls_last_recv_user_ns; }

/* recv_stamped_into: identical to recv_into (SSL_read straight into the
 * caller's builder, same >0/0/-1/-2 contract), plus the wire-arrival stamp.
 * The kernel SCM_TIMESTAMPNS stamp is captured by the recvmsg BIO during
 * SSL_read's underlying socket fill (lotus_tls__recvmsg_bio) — reset here
 * first so it reflects this call. user_ns is a CLOCK_REALTIME stamp at
 * SSL_read return; kernel_ns is 0 when the platform/path delivered none
 * (needs SO_TIMESTAMPNS via set_rx_timestamps + an RX-timestamping path). */
int64_t lotus_tls_recv_stamped_into(int handle, void *builder, int64_t max_bytes) {
    g_tls_last_recv_kernel_ns = 0;
    g_tls_last_recv_user_ns = 0;
    if (max_bytes <= 0) return -1;
    SSL *ssl = lotus_tls__handle_ssl(handle);
    if (!ssl) return -1;
    char *tail = (char *)lotus_bytes_builder_reserve(builder, max_bytes);
    if (!tail) return -1;
    /* Same async_io timed park as lotus_tls_recv_into. The stamps are this
     * read's, set at its end: a sibling's stamped read on the same worker
     * while this one parked sets the pair too, so neither is left as it
     * was at entry. */
    lotus_tls_read_fail_t rf;
    int n = lotus_tls__read_until(handle, ssl, tail, (int)max_bytes,
                                  "lotus_tls_recv_stamped_into", 0, &rf);
    g_tls_last_recv_kernel_ns = n > 0 ? rf.kernel_ns : 0;
    g_tls_last_recv_user_ns = 0;
    if (n > 0) {
        lotus_bytes_builder_advance(builder, (int64_t)n);
        struct timespec tu;
        if (clock_gettime(CLOCK_REALTIME, &tu) == 0) {
            g_tls_last_recv_user_ns =
                (int64_t)tu.tv_sec * 1000000000LL + (int64_t)tu.tv_nsec;
        }
    }
    return (int64_t)n;
}

/* ----------------------------------------------------------------
 * ECDSA P-256 (ES256) — a downstream handoff 2026-06-02.
 *
 * Lives in this TU (not lotus_arena.c) because it uses OpenSSL/
 * libcrypto, which is already linked for TLS; keeping it here leaves
 * lotus_arena.c free of the openssl dependency (standalone test
 * drivers compile arena.c alone). The signature form is raw r||s
 * (64 bytes, JWS/COSE), not DER — that's what JWT and most venue
 * APIs want, and it spares every caller a DER→raw conversion.
 * `message` is hashed with SHA-256 internally (ES256 semantics).
 * ---------------------------------------------------------------- */

/* Parse a PEM private key and confirm it is an EC key. Accepts both
 * SEC1 (`-----BEGIN EC PRIVATE KEY-----`, a common format) and
 * PKCS#8 (`-----BEGIN PRIVATE KEY-----`) — PEM_read_bio_PrivateKey
 * handles both. Caller owns the returned EVP_PKEY. */
static EVP_PKEY *lotus_ec_priv_from_pem(const unsigned char *pem, int64_t len) {
    BIO *bio = BIO_new_mem_buf(pem, (int)len);
    if (!bio) return NULL;
    EVP_PKEY *pkey = PEM_read_bio_PrivateKey(bio, NULL, NULL, NULL);
    BIO_free(bio);
    if (pkey && EVP_PKEY_base_id(pkey) != EVP_PKEY_EC) {
        EVP_PKEY_free(pkey);
        return NULL;
    }
    return pkey;
}

/* Inner sign: returns a 64-byte r||s blob, or NULL on any failure
 * (bad key, non-EC key, r/s wider than 32 bytes => not P-256). */
static void *lotus_ecdsa_p256_sign_or_null(const void *key_b, const void *msg_b) {
    if (!key_b || !msg_b) return NULL;
    int64_t key_len = lotus_bytes_len(key_b);
    const unsigned char *key_d = (const unsigned char *)key_b + sizeof(int64_t);
    int64_t msg_len = lotus_bytes_len(msg_b);
    const unsigned char *msg_d = (const unsigned char *)msg_b + sizeof(int64_t);

    EVP_PKEY *pkey = lotus_ec_priv_from_pem(key_d, key_len);
    if (!pkey) return NULL;

    /* SHA-256 + ECDSA -> DER signature (two-pass: size, then fill). */
    EVP_MD_CTX *ctx = EVP_MD_CTX_new();
    unsigned char *der = NULL;
    size_t der_len = 0;
    int ok = 0;
    if (ctx
        && EVP_DigestSignInit(ctx, NULL, EVP_sha256(), NULL, pkey) == 1
        && EVP_DigestSign(ctx, NULL, &der_len, msg_d, (size_t)msg_len) == 1) {
        der = (unsigned char *)malloc(der_len);
        if (der
            && EVP_DigestSign(ctx, der, &der_len, msg_d, (size_t)msg_len) == 1) {
            ok = 1;
        }
    }
    EVP_MD_CTX_free(ctx);
    EVP_PKEY_free(pkey);
    if (!ok) { free(der); return NULL; }

    /* DER ECDSA_SIG -> raw r||s, each left-padded to 32 bytes. */
    const unsigned char *p = der;
    ECDSA_SIG *sig = d2i_ECDSA_SIG(NULL, &p, (long)der_len);
    free(der);
    if (!sig) return NULL;

    const BIGNUM *r = NULL, *s = NULL;
    ECDSA_SIG_get0(sig, &r, &s);
    void *blob = lotus_caller_or_global_bytes_create(64);
    if (!blob) { ECDSA_SIG_free(sig); return NULL; }
    unsigned char *out = (unsigned char *)lotus_bytes_data(blob);
    /* BN_bn2binpad returns -1 if the value needs more than 32 bytes
     * (i.e. not a P-256 r/s) — reject rather than truncate. */
    if (BN_bn2binpad(r, out, 32) != 32 || BN_bn2binpad(s, out + 32, 32) != 32) {
        ECDSA_SIG_free(sig);
        return NULL;
    }
    ECDSA_SIG_free(sig);
    return blob;
}

/* ecdsa_p256_sign(key: Bytes, message: Bytes) -> Bytes.
 * The bare (non-`or`) form: always returns a valid Bytes blob — the
 * 64-byte r||s signature on success, or an EMPTY blob (len 0) on any
 * failure, the same "empty on failure" convention base64::decode
 * uses, so the result is always a well-formed Bytes the caller can
 * length-check (`std::bytes::len(sig) == 0` => signing failed). Fails
 * closed: an empty signature is rejected by any verifier. */
void *lotus_crypto_ecdsa_p256_sign(const void *key_b, const void *msg_b) {
    void *sig = lotus_ecdsa_p256_sign_or_null(key_b, msg_b);
    return sig ? sig : lotus_caller_or_global_bytes_create(0);
}

/* Exported NULL-returning form backing the fallible(CryptoError)
 * lowering: returns the 64-byte r||s blob, or NULL on any failure.
 * The codegen fallible path branches on NULL to synthesize a
 * `CryptoError`; the bare call stays on the empty-bytes form above. */
void *lotus_crypto_ecdsa_p256_sign_or_null(
    const void *key_b, const void *msg_b)
{
    return lotus_ecdsa_p256_sign_or_null(key_b, msg_b);
}

/* ecdsa_p256_verify(pubkey: Bytes (PEM SPKI), message: Bytes,
 *                    sig_rs: Bytes (64-byte r||s)) -> Int (1/0). */
int64_t lotus_crypto_ecdsa_p256_verify(
    const void *pub_b, const void *msg_b, const void *sig_b)
{
    if (!pub_b || !msg_b || !sig_b) return 0;
    int64_t pub_len = lotus_bytes_len(pub_b);
    const unsigned char *pub_d = (const unsigned char *)pub_b + sizeof(int64_t);
    int64_t msg_len = lotus_bytes_len(msg_b);
    const unsigned char *msg_d = (const unsigned char *)msg_b + sizeof(int64_t);
    int64_t sig_len = lotus_bytes_len(sig_b);
    const unsigned char *sig_d = (const unsigned char *)sig_b + sizeof(int64_t);
    if (sig_len != 64) return 0;

    BIO *bio = BIO_new_mem_buf(pub_d, (int)pub_len);
    if (!bio) return 0;
    EVP_PKEY *pkey = PEM_read_bio_PUBKEY(bio, NULL, NULL, NULL);
    BIO_free(bio);
    if (!pkey) return 0;
    if (EVP_PKEY_base_id(pkey) != EVP_PKEY_EC) { EVP_PKEY_free(pkey); return 0; }

    /* raw r||s -> ECDSA_SIG -> DER. */
    ECDSA_SIG *sig = ECDSA_SIG_new();
    BIGNUM *r = BN_bin2bn(sig_d, 32, NULL);
    BIGNUM *s = BN_bin2bn(sig_d + 32, 32, NULL);
    int64_t result = 0;
    if (sig && r && s && ECDSA_SIG_set0(sig, r, s) == 1) {
        /* sig now owns r,s. */
        unsigned char *der = NULL;
        int der_len = i2d_ECDSA_SIG(sig, &der);
        if (der_len > 0) {
            EVP_MD_CTX *ctx = EVP_MD_CTX_new();
            if (ctx
                && EVP_DigestVerifyInit(ctx, NULL, EVP_sha256(), NULL, pkey) == 1) {
                int v = EVP_DigestVerify(
                    ctx, der, (size_t)der_len, msg_d, (size_t)msg_len);
                result = (v == 1) ? 1 : 0;
            }
            EVP_MD_CTX_free(ctx);
            OPENSSL_free(der);
        }
    } else {
        /* set0 not reached / failed: we still own r,s. */
        BN_free(r);
        BN_free(s);
    }
    ECDSA_SIG_free(sig);
    EVP_PKEY_free(pkey);
    return result;
}

/* A PEM passphrase callback that supplies none: an encrypted key fails to
 * parse instead of OpenSSL's default callback prompting on the terminal. */
static int lotus_pem_no_passphrase(char *buf, int size, int rwflag, void *u) {
    (void)buf; (void)size; (void)rwflag; (void)u;
    return 0;
}

/* ----------------------------------------------------------------
 * RSA-PSS with SHA-256 (PS256) — downstream handoff (GH #1929): HTTP
 * APIs that sign each request with an RSA private key in PSS mode.
 *
 * EMSA-PSS (RFC 8017 § 9.1) over SHA-256, MGF1 with SHA-256, the salt
 * as long as the hash (32 bytes) — the parameters JWS's PS256 and
 * `openssl dgst -sha256 -sigopt rsa_padding_mode:pss -sigopt
 * rsa_pss_saltlen:32` use. The signature is as long as the modulus.
 * PSS is randomized (a fresh salt per signature), so two signatures of
 * one message differ and both verify. Verification demands the same
 * 32-byte salt. Failures say nothing about the key: no error text is
 * built here and OpenSSL's error queue is cleared, never printed.
 * ---------------------------------------------------------------- */

static int lotus_pkey_is_rsa(EVP_PKEY *pkey) {
    int id = EVP_PKEY_base_id(pkey);
    return id == EVP_PKEY_RSA || id == EVP_PKEY_RSA_PSS;
}

/* Sets PSS / MGF1-SHA256 / 32-byte salt on a DigestSign/Verify context. */
static int lotus_rsa_pss_sha256_params(EVP_PKEY_CTX *pctx) {
    return EVP_PKEY_CTX_set_rsa_padding(pctx, RSA_PKCS1_PSS_PADDING) > 0
        && EVP_PKEY_CTX_set_rsa_mgf1_md(pctx, EVP_sha256()) > 0
        && EVP_PKEY_CTX_set_rsa_pss_saltlen(pctx, 32) > 0;
}

/* rsa_pss_sha256_sign(key: Bytes (PEM, PKCS#8 or PKCS#1), message: Bytes)
 * -> the signature, or NULL on any failure (unparseable or encrypted PEM,
 * a key that is not RSA, a modulus too small for the encoding). */
void *lotus_crypto_rsa_pss_sha256_sign_or_null(const void *key_b, const void *msg_b) {
    if (!key_b || !msg_b) return NULL;
    int64_t key_len = lotus_bytes_len(key_b);
    const unsigned char *key_d = (const unsigned char *)key_b + sizeof(int64_t);
    int64_t msg_len = lotus_bytes_len(msg_b);
    const unsigned char *msg_d = (const unsigned char *)msg_b + sizeof(int64_t);
    if (key_len <= 0 || key_len > INT_MAX) return NULL;

    BIO *bio = BIO_new_mem_buf(key_d, (int)key_len);
    if (!bio) return NULL;
    EVP_PKEY *pkey = PEM_read_bio_PrivateKey(bio, NULL, lotus_pem_no_passphrase, NULL);
    BIO_free(bio);
    if (!pkey || !lotus_pkey_is_rsa(pkey)) {
        EVP_PKEY_free(pkey);
        ERR_clear_error();
        return NULL;
    }

    void *blob = NULL;
    EVP_MD_CTX *ctx = EVP_MD_CTX_new();
    EVP_PKEY_CTX *pctx = NULL;
    size_t sig_len = 0;
    if (ctx
        && EVP_DigestSignInit(ctx, &pctx, EVP_sha256(), NULL, pkey) == 1
        && lotus_rsa_pss_sha256_params(pctx)
        && EVP_DigestSign(ctx, NULL, &sig_len, msg_d, (size_t)msg_len) == 1
        && sig_len > 0) {
        unsigned char *sig = (unsigned char *)malloc(sig_len);
        if (sig && EVP_DigestSign(ctx, sig, &sig_len, msg_d, (size_t)msg_len) == 1) {
            blob = lotus_caller_or_global_bytes_create((int64_t)sig_len);
            if (blob) memcpy(lotus_bytes_data(blob), sig, sig_len);
        }
        free(sig);
    }
    EVP_MD_CTX_free(ctx);
    EVP_PKEY_free(pkey);
    if (!blob) ERR_clear_error();
    return blob;
}

/* rsa_pss_sha256_verify(public: Bytes (PEM SPKI), message: Bytes,
 * signature: Bytes) -> 1 when the signature is the key's PSS / SHA-256 /
 * 32-byte-salt signature of the message, else 0. */
int64_t lotus_crypto_rsa_pss_sha256_verify(const void *pub_b, const void *msg_b, const void *sig_b) {
    if (!pub_b || !msg_b || !sig_b) return 0;
    int64_t pub_len = lotus_bytes_len(pub_b);
    const unsigned char *pub_d = (const unsigned char *)pub_b + sizeof(int64_t);
    int64_t msg_len = lotus_bytes_len(msg_b);
    const unsigned char *msg_d = (const unsigned char *)msg_b + sizeof(int64_t);
    int64_t sig_len = lotus_bytes_len(sig_b);
    const unsigned char *sig_d = (const unsigned char *)sig_b + sizeof(int64_t);
    if (pub_len <= 0 || pub_len > INT_MAX || sig_len <= 0) return 0;

    BIO *bio = BIO_new_mem_buf(pub_d, (int)pub_len);
    if (!bio) return 0;
    EVP_PKEY *pkey = PEM_read_bio_PUBKEY(bio, NULL, lotus_pem_no_passphrase, NULL);
    BIO_free(bio);
    if (!pkey || !lotus_pkey_is_rsa(pkey)) {
        EVP_PKEY_free(pkey);
        ERR_clear_error();
        return 0;
    }
    int64_t result = 0;
    EVP_MD_CTX *ctx = EVP_MD_CTX_new();
    EVP_PKEY_CTX *pctx = NULL;
    if (ctx
        && EVP_DigestVerifyInit(ctx, &pctx, EVP_sha256(), NULL, pkey) == 1
        && lotus_rsa_pss_sha256_params(pctx)) {
        result = EVP_DigestVerify(ctx, sig_d, (size_t)sig_len, msg_d, (size_t)msg_len) == 1 ? 1 : 0;
    }
    EVP_MD_CTX_free(ctx);
    EVP_PKEY_free(pkey);
    ERR_clear_error();
    return result;
}

/* ----------------------------------------------------------------
 * secp256k1 ECDSA over a 32-byte digest — downstream handoff (GH #1929):
 * the signatures EVM transactions and messages carry.
 *
 * The curve's arithmetic is OpenSSL's (EC_GROUP / EC_POINT / BIGNUM on
 * NID_secp256k1); the protocol around it is here, because no OpenSSL
 * call answers what an EVM signature needs:
 *   - the nonce is RFC 6979's deterministic one (HMAC-SHA256), which
 *     OpenSSL offers only from 3.2, and the runtime builds against 1.1.1
 *     and later;
 *   - the recovery id is the parity of R's y, plus 2 when R's x was not
 *     below n (r = x mod n overflowed), and OpenSSL's ECDSA never
 *     exposes R;
 *   - s is normalized to the low half (EIP-2 / BIP 62), and the
 *     recovery id flipped with it, since -s signs with -R.
 * The nonce's multiplication is OpenSSL's constant-time ladder (k
 * flagged BN_FLG_CONSTTIME), its inversion a constant-time Fermat
 * exponentiation, and the private key enters s only blinded by a random
 * factor that cancels — the signature stays deterministic.
 *
 * The raw functions answer the result, or a one-byte Bytes naming the
 * failure (LOTUS_K1_*), which `crypto.hl`'s bodies turn into a
 * CryptoError. Nothing derived from a key reaches an error or a log.
 * ---------------------------------------------------------------- */

#define LOTUS_K1_BAD_KEY 1      /* the secret key is not a scalar in [1, n-1] */
#define LOTUS_K1_BAD_SIG 2      /* r, s or the recovery id name no point */
#define LOTUS_K1_UNAVAILABLE 3  /* the linked OpenSSL has no secp256k1, or ran out */

static EC_GROUP *g_lotus_k1_group = NULL;
static pthread_once_t g_lotus_k1_once = PTHREAD_ONCE_INIT;

static void lotus_k1_group_init(void) {
    g_lotus_k1_group = EC_GROUP_new_by_curve_name(NID_secp256k1);
}

/* The curve, built once and shared read-only; NULL when this OpenSSL was
 * built without it. */
static const EC_GROUP *lotus_k1_group(void) {
    pthread_once(&g_lotus_k1_once, lotus_k1_group_init);
    return g_lotus_k1_group;
}

static void *lotus_k1_code(int code) {
    ERR_clear_error();
    void *blob = lotus_caller_or_global_bytes_create(1);
    if (blob) ((unsigned char *)lotus_bytes_data(blob))[0] = (unsigned char)code;
    return blob;
}

static const unsigned char *lotus_k1_bytes(const void *b, int64_t want) {
    if (!b || lotus_bytes_len(b) != want) return NULL;
    return (const unsigned char *)b + sizeof(int64_t);
}

/* HMAC-SHA256 of the concatenation `a || [sep] || b || c` (sep < 0 for
 * none), keyed by the 32-byte `key`: RFC 6979's K and V updates. */
static int lotus_k1_hmac(const unsigned char key[32], const unsigned char v[32], int sep,
                         const unsigned char *x, const unsigned char *h, unsigned char out[32]) {
    unsigned char buf[32 + 1 + 32 + 32];
    size_t n = 0;
    memcpy(buf, v, 32);
    n = 32;
    if (sep >= 0) buf[n++] = (unsigned char)sep;
    if (x) { memcpy(buf + n, x, 32); n += 32; }
    if (h) { memcpy(buf + n, h, 32); n += 32; }
    unsigned int out_len = 0;
    int ok = HMAC(EVP_sha256(), key, 32, buf, n, out, &out_len) != NULL && out_len == 32;
    OPENSSL_cleanse(buf, sizeof buf);
    return ok;
}

/* `d` from the 32 big-endian bytes `sk`, refused unless 1 <= d < n. */
static int lotus_k1_secret(const EC_GROUP *group, const unsigned char *sk, BIGNUM *d) {
    if (!BN_bin2bn(sk, 32, d)) return 0;
    BN_set_flags(d, BN_FLG_CONSTTIME);
    return !BN_is_zero(d) && BN_cmp(d, EC_GROUP_get0_order(group)) < 0;
}

/* The 65-byte uncompressed encoding 04 || X || Y of `p` into a new Bytes. */
static void *lotus_k1_point_bytes(const EC_GROUP *group, const EC_POINT *p, BN_CTX *ctx) {
    unsigned char out[65];
    if (EC_POINT_point2oct(group, p, POINT_CONVERSION_UNCOMPRESSED, out, sizeof out, ctx) != 65) {
        return NULL;
    }
    void *blob = lotus_caller_or_global_bytes_create(65);
    if (blob) memcpy(lotus_bytes_data(blob), out, 65);
    return blob;
}

/* `__secp256k1_public_key(secret)`: the 65-byte uncompressed public key
 * d·G, or a one-byte failure code. */
void *lotus_crypto_secp256k1_public_key(const void *sk_b) {
    const EC_GROUP *group = lotus_k1_group();
    if (!group) return lotus_k1_code(LOTUS_K1_UNAVAILABLE);
    const unsigned char *sk = lotus_k1_bytes(sk_b, 32);
    if (!sk) return lotus_k1_code(LOTUS_K1_BAD_KEY);
    BN_CTX *ctx = BN_CTX_new();
    BIGNUM *d = BN_new();
    EC_POINT *q = EC_POINT_new(group);
    void *out = NULL;
    int code = LOTUS_K1_UNAVAILABLE;
    if (ctx && d && q) {
        if (!lotus_k1_secret(group, sk, d)) {
            code = LOTUS_K1_BAD_KEY;
        } else if (EC_POINT_mul(group, q, d, NULL, NULL, ctx) == 1) {
            out = lotus_k1_point_bytes(group, q, ctx);
        }
    }
    EC_POINT_free(q);
    BN_clear_free(d);
    BN_CTX_free(ctx);
    return out ? out : lotus_k1_code(code);
}

/* `__secp256k1_sign(secret, digest)`: r (32) || s (32) || recovery id (1),
 * s in the low half, the nonce RFC 6979's; or a one-byte failure code. */
void *lotus_crypto_secp256k1_sign(const void *sk_b, const void *digest_b) {
    const EC_GROUP *group = lotus_k1_group();
    if (!group) return lotus_k1_code(LOTUS_K1_UNAVAILABLE);
    const unsigned char *sk = lotus_k1_bytes(sk_b, 32);
    const unsigned char *h = lotus_k1_bytes(digest_b, 32);
    if (!sk) return lotus_k1_code(LOTUS_K1_BAD_KEY);
    if (!h) return lotus_k1_code(LOTUS_K1_BAD_SIG);
    const BIGNUM *n = EC_GROUP_get0_order(group);

    BN_CTX *ctx = BN_CTX_new();
    EC_POINT *big_r = EC_POINT_new(group);
    BIGNUM *d = BN_new(), *z = BN_new(), *k = BN_new(), *kinv = BN_new();
    BIGNUM *x = BN_new(), *y = BN_new(), *r = BN_new(), *s = BN_new();
    BIGNUM *b = BN_new(), *binv = BN_new(), *t = BN_new(), *u = BN_new();
    BIGNUM *n2 = BN_new(), *half = BN_new();
    void *out = NULL;
    int code = LOTUS_K1_UNAVAILABLE;
    unsigned char kk[32], vv[32], hb[32];
    memset(kk, 0x00, 32);
    memset(vv, 0x01, 32);

    if (!(ctx && big_r && d && z && k && kinv && x && y && r && s && b && binv && t && u && n2 && half)) {
        goto done;
    }
    if (!lotus_k1_secret(group, sk, d)) { code = LOTUS_K1_BAD_KEY; goto done; }
    BN_set_flags(k, BN_FLG_CONSTTIME);
    BN_set_flags(kinv, BN_FLG_CONSTTIME);
    /* z is the digest as an integer (n is 256 bits, so bits2int keeps all
     * of it); bits2octets(h) is z mod n. */
    if (!BN_bin2bn(h, 32, z) || !BN_nnmod(t, z, n, ctx) || BN_bn2binpad(t, hb, 32) != 32) goto done;
    if (!BN_sub(n2, n, BN_value_one()) || !BN_sub(n2, n2, BN_value_one())) goto done;
    if (!BN_rshift1(half, n)) goto done;

    /* RFC 6979 § 3.2 steps d-g. */
    if (!lotus_k1_hmac(kk, vv, 0x00, sk, hb, kk) || !lotus_k1_hmac(kk, vv, -1, NULL, NULL, vv)) goto done;
    if (!lotus_k1_hmac(kk, vv, 0x01, sk, hb, kk) || !lotus_k1_hmac(kk, vv, -1, NULL, NULL, vv)) goto done;
    /* Step h, bounded: a candidate fails with probability about 2^-128. */
    for (int attempt = 0; attempt < 64 && !out; attempt++) {
        if (attempt > 0) {
            if (!lotus_k1_hmac(kk, vv, 0x00, NULL, NULL, kk) || !lotus_k1_hmac(kk, vv, -1, NULL, NULL, vv)) {
                goto done;
            }
        }
        if (!lotus_k1_hmac(kk, vv, -1, NULL, NULL, vv)) goto done;
        if (!BN_bin2bn(vv, 32, k)) goto done;
        if (BN_is_zero(k) || BN_cmp(k, n) >= 0) continue;
        if (EC_POINT_mul(group, big_r, k, NULL, NULL, ctx) != 1
            || EC_POINT_get_affine_coordinates(group, big_r, x, y, ctx) != 1
            || !BN_nnmod(r, x, n, ctx)) {
            goto done;
        }
        if (BN_is_zero(r)) continue;
        int recid = (BN_is_odd(y) ? 1 : 0) | (BN_cmp(x, n) >= 0 ? 2 : 0);
        /* kinv = k^(n-2) mod n; s = kinv * (z + r*d), with d entering
         * only as b*d for a random b, divided out at the end. */
        if (!BN_mod_exp_mont_consttime(kinv, k, n2, n, ctx, NULL)) goto done;
        do {
            if (!BN_rand_range(b, n)) goto done;
        } while (BN_is_zero(b));
        if (!BN_mod_exp_mont_consttime(binv, b, n2, n, ctx, NULL)
            || !BN_mod_mul(t, b, d, n, ctx)        /* b*d */
            || !BN_mod_mul(t, t, r, n, ctx)        /* b*r*d */
            || !BN_mod_mul(u, b, z, n, ctx)        /* b*z */
            || !BN_mod_add(t, t, u, n, ctx)        /* b*(z + r*d) */
            || !BN_mod_mul(t, t, kinv, n, ctx)
            || !BN_mod_mul(s, t, binv, n, ctx)) {
            goto done;
        }
        if (BN_is_zero(s)) continue;
        if (BN_cmp(s, half) > 0) {
            if (!BN_sub(s, n, s)) goto done;
            recid ^= 1;
        }
        unsigned char sig[65];
        if (BN_bn2binpad(r, sig, 32) != 32 || BN_bn2binpad(s, sig + 32, 32) != 32) goto done;
        sig[64] = (unsigned char)recid;
        out = lotus_caller_or_global_bytes_create(65);
        if (!out) goto done;
        memcpy(lotus_bytes_data(out), sig, 65);
    }

done:
    OPENSSL_cleanse(kk, sizeof kk);
    OPENSSL_cleanse(vv, sizeof vv);
    EC_POINT_free(big_r);
    BN_clear_free(d);
    BN_free(z);
    BN_clear_free(k);
    BN_clear_free(kinv);
    BN_free(x);
    BN_free(y);
    BN_free(r);
    BN_free(s);
    BN_clear_free(b);
    BN_clear_free(binv);
    BN_clear_free(t);
    BN_clear_free(u);
    BN_free(n2);
    BN_free(half);
    BN_CTX_free(ctx);
    return out ? out : lotus_k1_code(code);
}

/* `__secp256k1_recover(digest, r, s, recovery_id)`: the 65-byte
 * uncompressed public key that signed `digest` with (r, s), or a one-byte
 * failure code. R's x is r (plus n when the id's bit 1 is set), its y the
 * root of that parity (bit 0); Q = r^-1 (s·R - z·G). A high s is
 * accepted, as Ethereum's ecrecover accepts it: recovery names the
 * signer, the low-s rule is the verifier's. */
void *lotus_crypto_secp256k1_recover(const void *digest_b, const void *r_b, const void *s_b, int64_t recid) {
    const EC_GROUP *group = lotus_k1_group();
    if (!group) return lotus_k1_code(LOTUS_K1_UNAVAILABLE);
    const unsigned char *h = lotus_k1_bytes(digest_b, 32);
    const unsigned char *rb = lotus_k1_bytes(r_b, 32);
    const unsigned char *sb = lotus_k1_bytes(s_b, 32);
    if (!h || !rb || !sb || recid < 0 || recid > 3) return lotus_k1_code(LOTUS_K1_BAD_SIG);
    const BIGNUM *n = EC_GROUP_get0_order(group);

    BN_CTX *ctx = BN_CTX_new();
    EC_POINT *big_r = EC_POINT_new(group), *q = EC_POINT_new(group);
    BIGNUM *r = BN_new(), *s = BN_new(), *z = BN_new(), *x = BN_new(), *p = BN_new();
    BIGNUM *rinv = BN_new(), *u1 = BN_new(), *u2 = BN_new();
    void *out = NULL;
    int code = LOTUS_K1_UNAVAILABLE;
    if (!(ctx && big_r && q && r && s && z && x && p && rinv && u1 && u2)) goto done;
    if (!BN_bin2bn(rb, 32, r) || !BN_bin2bn(sb, 32, s) || !BN_bin2bn(h, 32, z)) goto done;
    if (!EC_GROUP_get_curve(group, p, NULL, NULL, ctx)) goto done;
    code = LOTUS_K1_BAD_SIG;
    if (BN_is_zero(r) || BN_cmp(r, n) >= 0 || BN_is_zero(s) || BN_cmp(s, n) >= 0) goto done;
    if (!BN_copy(x, r) || ((recid & 2) && !BN_add(x, x, n))) goto done;
    if (BN_cmp(x, p) >= 0) goto done;
    if (EC_POINT_set_compressed_coordinates(group, big_r, x, (int)(recid & 1), ctx) != 1) goto done;
    if (!BN_mod_inverse(rinv, r, n, ctx)
        || !BN_mod_mul(u1, z, rinv, n, ctx)
        || (!BN_is_zero(u1) && !BN_sub(u1, n, u1))   /* -z/r */
        || !BN_mod_mul(u2, s, rinv, n, ctx)          /* s/r */
        || EC_POINT_mul(group, q, u1, big_r, u2, ctx) != 1
        || EC_POINT_is_at_infinity(group, q)) {
        goto done;
    }
    out = lotus_k1_point_bytes(group, q, ctx);
    if (!out) code = LOTUS_K1_UNAVAILABLE;

done:
    EC_POINT_free(big_r);
    EC_POINT_free(q);
    BN_free(r);
    BN_free(s);
    BN_free(z);
    BN_free(x);
    BN_free(p);
    BN_free(rinv);
    BN_free(u1);
    BN_free(u2);
    BN_CTX_free(ctx);
    return out ? out : lotus_k1_code(code);
}

/* `secp256k1_verify(public, digest, signature)`: 1 when `signature` (64
 * bytes, r || s) is the key's signature of the 32-byte `digest` with s in
 * the low half, else 0. `public` is the 65-byte uncompressed or 33-byte
 * compressed SEC 1 encoding, checked to be on the curve. A high-s
 * signature is refused, as libsecp256k1 refuses it: its twin (r, n - s)
 * verifies the same digest, so accepting both would make a signature
 * malleable. */
int64_t lotus_crypto_secp256k1_verify(const void *pub_b, const void *digest_b, const void *sig_b) {
    const EC_GROUP *group = lotus_k1_group();
    if (!group || !pub_b) return 0;
    int64_t pub_len = lotus_bytes_len(pub_b);
    if (pub_len != 65 && pub_len != 33) return 0;
    const unsigned char *pub = (const unsigned char *)pub_b + sizeof(int64_t);
    const unsigned char *h = lotus_k1_bytes(digest_b, 32);
    const unsigned char *sig = lotus_k1_bytes(sig_b, 64);
    if (!h || !sig) return 0;
    const BIGNUM *n = EC_GROUP_get0_order(group);

    BN_CTX *ctx = BN_CTX_new();
    EC_POINT *q = EC_POINT_new(group), *big_x = EC_POINT_new(group);
    BIGNUM *r = BN_new(), *s = BN_new(), *z = BN_new(), *half = BN_new();
    BIGNUM *w = BN_new(), *u1 = BN_new(), *u2 = BN_new(), *x = BN_new();
    int64_t ok = 0;
    if (!(ctx && q && big_x && r && s && z && half && w && u1 && u2 && x)) goto done;
    if (EC_POINT_oct2point(group, q, pub, (size_t)pub_len, ctx) != 1 || EC_POINT_is_at_infinity(group, q)) {
        goto done;
    }
    if (!BN_bin2bn(sig, 32, r) || !BN_bin2bn(sig + 32, 32, s) || !BN_bin2bn(h, 32, z) || !BN_rshift1(half, n)) {
        goto done;
    }
    if (BN_is_zero(r) || BN_cmp(r, n) >= 0 || BN_is_zero(s) || BN_cmp(s, half) > 0) goto done;
    if (!BN_mod_inverse(w, s, n, ctx)
        || !BN_mod_mul(u1, z, w, n, ctx)
        || !BN_mod_mul(u2, r, w, n, ctx)
        || EC_POINT_mul(group, big_x, u1, q, u2, ctx) != 1
        || EC_POINT_is_at_infinity(group, big_x)
        || EC_POINT_get_affine_coordinates(group, big_x, x, NULL, ctx) != 1
        || !BN_nnmod(x, x, n, ctx)) {
        goto done;
    }
    ok = BN_cmp(x, r) == 0 ? 1 : 0;

done:
    EC_POINT_free(q);
    EC_POINT_free(big_x);
    BN_free(r);
    BN_free(s);
    BN_free(z);
    BN_free(half);
    BN_free(w);
    BN_free(u1);
    BN_free(u2);
    BN_free(x);
    BN_CTX_free(ctx);
    ERR_clear_error();
    return ok;
}
