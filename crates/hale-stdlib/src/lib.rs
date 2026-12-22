//! The Hale-source half of the standard library.
//!
//! A stdlib function can exist in three places, and for a long time
//! only two of them were reachable from the analyzer:
//!
//!   1. `hale-types::stdlib_surface` — the registry (typecheck
//!      signatures + effect classes).
//!   2. codegen `["std", ns, fn]` dispatch arms — native lowering.
//!   3. **these `.hl` modules** — stdlib written in Hale itself.
//!
//! (3) used to live as a `const` inside `hale-codegen`, downstream of
//! `hale-types`, so the effect analysis structurally could not see
//! these bodies. The consequence was a soundness hole: a method call
//! on a stdlib locus (`file.read_all()`, `resolver.get(…)`) was an
//! unresolved callgraph edge, so `@no_syscall` and friends passed
//! over real I/O. Hoisting the source into its own upstream crate
//! lets BOTH the compiler and the analyzer read it, and makes the
//! effects of these modules *inferred from their bodies* rather than
//! hand-transcribed into a table that drifts.
//!
//! This crate is deliberately dependency-free: it is source text and
//! one name-mapping table, nothing else.

/// GH #1417 (R2a): the runtime of `api::serve` and its in-process
/// transport (`api_rpc.hl`). It is not part of [`AP_SOURCE`]: every stdlib
/// declaration is lowered into every program, so a runtime that most
/// programs never serve through would put its types and loci in all of
/// their IR. A program that serves a surface, or that names a type of the
/// runtime (`std::api::Request`, `std::api::test::Rpc`, …), has it
/// appended to its own declarations before the check
/// (`hale_types::rpc_expand`); the names it declares are mapped in
/// [`PATH_RENAMES`] like the rest of `std::api`.
pub const API_RUNTIME_SOURCE: &str = include_str!("../hl/api_rpc.hl");

/// The `http::Rest` fallback's server (`api_rest_fallback.hl`): the one
/// call of the program's `std::http` handler a REST connection makes for a
/// path no row serves. Appended after [`API_RUNTIME_SOURCE`], and only to a
/// program whose `http::Rest` gives a `fallback:`, so a program that gives
/// none calls no handler from its listener's connections.
pub const API_REST_FALLBACK_SOURCE: &str = include_str!("../hl/api_rest_fallback.hl");

/// The stream hub's runtime (`api_hub.hl`, GH #1417 R5): the core, the
/// listener, the per-connection locus and the adapter a topic bound to a
/// hub becomes. It is appended after [`API_RUNTIME_SOURCE`], and only to a
/// program that binds a topic to a hub: the hub's topics are the program's
/// own rows, and a program that serves a surface and no hub must not carry
/// them.
pub const API_HUB_SOURCE: &str = include_str!("../hl/api_hub.hl");

/// The HTTP/2 server's loci (`io_h2.hl`, GH #1417 R7): the listener and the
/// connection of `std::io::h2`, over the sans-I/O session the runtime builds
/// in (`std::io::h2::__*`). Appended after [`API_RUNTIME_SOURCE`], and only
/// to a program that serves over `grpc::Rpc` or names one of its types, for
/// the reason the hub's is: every stdlib declaration is lowered into every
/// program, and a program with no server carries no HTTP/2.
pub const API_H2_SOURCE: &str = include_str!("../hl/io_h2.hl");

/// The TCP connection substrate (`io_tcp_serve.hl`): the acceptor that
/// binds and accepts and relays each connection over the bus, the
/// consumer that serves what it is handed, and `std::http::Server` built
/// on the two (`std::io::tcp::Listener` is too: [`TCP_LISTENER_SOURCE`]).
/// It declares a topic
/// (`__TcpAcceptedT`, appended beside it), and every stdlib declaration is
/// lowered into every program, so it is appended only to a program that
/// names `std::http::Server` or one of `std::io::tcp::{Listener, Acceptor,
/// Connections, Accepted, ConnHandler}`
/// (`hale_types::rpc_expand`), as the api runtime is.
pub const TCP_SERVE_SOURCE: &str = include_str!("../hl/io_tcp_serve.hl");

/// `std::io::tcp::Listener` (`io_tcp_listener.hl`): a listener and a
/// consumer of the TCP connection substrate whose connection handler calls
/// the `on_connection` callback. Appended after [`TCP_SERVE_SOURCE`], and
/// only to a program that names `std::io::tcp::Listener`, so a program
/// serving with `std::http::Server` carries no Listener.
pub const TCP_LISTENER_SOURCE: &str = include_str!("../hl/io_tcp_listener.hl");

/// A response body read as it arrives (`http_read.hl`, GH #1698):
/// `std::http::BodyReader` and `std::http::SseReader`, on the client's
/// helpers in `http_client.hl`. Every stdlib declaration is lowered into
/// every program, so it is appended only to a program that names one of
/// them (`hale_types::rpc_expand`), and a program that reads no stream
/// carries none of it.
pub const HTTP_READ_SOURCE: &str = include_str!("../hl/http_read.hl");

/// The incremental SHA-256 (`crypto_sha256.hl`): `std::crypto::Sha256`.
/// Every stdlib declaration is lowered into every program, so it is
/// appended only to a program that names it (`hale_types::rpc_expand`),
/// and a program that hashes no stream carries none of it.
pub const SHA256_SOURCE: &str = include_str!("../hl/crypto_sha256.hl");

/// spec/crypto.md's post-quantum half (`crypto_pqc.hl`, F.67): ML-KEM,
/// ML-DSA, `std::crypto::Profile` and the sealed loci that hold their
/// secrets. Every stdlib declaration is lowered into every program, so it
/// is appended only to a program that names `std::crypto::mlkem`,
/// `std::crypto::mldsa` or `std::crypto::Profile`
/// (`hale_types::rpc_expand`), and a program that uses none of them
/// carries none of it.
pub const PQC_SOURCE: &str = include_str!("../hl/crypto_pqc.hl");

/// spec/crypto.md's hybrids (`crypto_hybrid.hl`, F.67): the X25519MLKEM768
/// key encapsulation of RFC 10024 and the Ed25519 + ML-DSA-65 composite
/// signature, over the primitives `crypto_pqc.hl` and
/// `crypto_monocypher.hl` stand on. Appended only to a program that names
/// `std::crypto::hybrid` (with those two files).
pub const HYBRID_SOURCE: &str = include_str!("../hl/crypto_hybrid.hl");

/// spec/crypto.md's LMS and HSS verification (`crypto_lms.hl`, F.67, RFC
/// 8554 and SP 800-208): Hale over SHA-256, appended only to a program
/// that names `std::crypto::lms`.
pub const LMS_SOURCE: &str = include_str!("../hl/crypto_lms.hl");
/// spec/crypto.md's SLH-DSA (`crypto_slhdsa.hl`): `std::crypto::slhdsa`,
/// its parameter sets and the sealed locus that holds its signing key.
/// Every stdlib declaration is lowered into every program, so it is
/// appended only to a program that names `std::crypto::slhdsa`
/// (`hale_types::rpc_expand`), and a program that uses none of it carries
/// none of it.
pub const SLHDSA_SOURCE: &str = include_str!("../hl/crypto_slhdsa.hl");
/// spec/crypto.md's authenticated encryption, BLAKE2b, key derivations
/// and X25519 with their sealed keys (`crypto_monocypher.hl`, F.68).
/// Every stdlib declaration is lowered into every program, so it is
/// appended only to a program that names one of its paths
/// (`hale_types::rpc_expand`), and a program that uses none of them
/// carries none of it.
pub const MONOCYPHER_SOURCE: &str = include_str!("../hl/crypto_monocypher.hl");
/// spec/crypto.md's `xchacha20poly1305::credential_key`
/// (`crypto_credential_key.hl`): appended, with `crypto_monocypher.hl`,
/// only to a program that names it, so a program that uses the rest of the
/// cipher without it reaches no credential source (`std::env`, a file, the
/// vault) and stays portable to wasm32.
pub const CREDENTIAL_KEY_SOURCE: &str = include_str!("../hl/crypto_credential_key.hl");

/// `std::io::tls::Options` and the calls that take one or read the peer
/// (`io_tls.hl`): `connect_with`, `connect_within_with`, `upgrade_with`,
/// `peer_cert_sha256`, `alpn_selected`; and `std::io::tls::ServerOptions`
/// with the server handshake the TCP connection substrate's consumers run.
/// Every stdlib declaration is lowered into every program, so it is
/// appended only to a program that names one of them or carries the
/// substrate (`hale_types::rpc_expand`), and a program that connects with
/// the defaults carries none of it.
pub const IO_TLS_SOURCE: &str = include_str!("../hl/io_tls.hl");

/// The observe backends (`observe.hl`, GH #1592),
/// `std::observe::Scrape` and `std::observe::Otlp`. Every stdlib declaration is lowered
/// into every program, so it is appended only to a program whose main
/// locus holds one as a param (`hale_types::observe_expand`),
/// and a program that observes nothing carries none of it.
pub const OBSERVE_SOURCE: &str = include_str!("../hl/observe.hl");

/// The gRPC transport (`api_grpc.hl`, GH #1417 R7): `std::api::grpc::Rpc`,
/// over the HTTP/2 server of [`API_H2_SOURCE`]. Appended after it, and only
/// to a program that names `grpc::Rpc`.
pub const API_GRPC_SOURCE: &str = include_str!("../hl/api_grpc.hl");

/// The client binding's runtime (`api_client.hl`, spec/api.md § Calling a
/// surface): the transports an `api::client(…)` param holds
/// (`std::api::http::Client`, `std::api::mcp::Client`), the principals it
/// presents, and the outcome types its methods answer. Appended only to a
/// program that holds a client (`hale_types::client_expand`), for the
/// reason the api runtime is.
pub const API_CLIENT_SOURCE: &str = include_str!("../hl/api_client.hl");

/// The in-process client (`api_intra_client.hl`, spec/api.md § The
/// in-process transport): appended after [`API_CLIENT_SOURCE`], and only to a
/// program that holds an `intra_process::Client`, as it publishes to the
/// serving runtime's ingress topic.
pub const API_INTRA_CLIENT_SOURCE: &str = include_str!("../hl/api_intra_client.hl");

/// Bundled Hale source for the stdlib. m73a established the
/// concat-with-user-source mechanism: the parsed stdlib `Program`
/// has its `items` appended to the user's `Program.items` before
/// `lower_program` runs, so each stdlib locus sits in `user_loci`
/// exactly like user-declared loci. Path-qualified references
/// (`std::io::tcp::Listener`) are rewritten at struct-literal
/// codegen sites to the mangled locus names declared in this
/// source via the `PATH_RENAMES` table below.
///
/// m93 split the single stdlib.hl into one file per domain.
/// Order matters: pass A1 walks loci in source order and resolves
/// each locus's param types as it goes. io_tcp.hl declares Stream,
/// so it lands before http.hl (which references Stream in fn
/// signatures).
/// core.hl lands first because text.hl depends on its
/// __replace_all / __html_escape helpers. test.hl is standalone
/// and could go anywhere — it ends up last by convention.
pub const AP_SOURCE: &str = concat!(
    include_str!("../hl/core.hl"),
    "\n",
    // GH #720 — std::str::ByteView. A `type` plus three free fns
    // over `std::str::byte_at_unchecked` / `range_copy` path
    // calls, so nothing else in the bundle has to precede it; it
    // lands next to core.hl because other stdlib scanners are the
    // obvious next callers.
    include_str!("../hl/str_view.hl"),
    "\n",
    include_str!("../hl/io_tcp.hl"),
    "\n",
    // io_udp.hl declares the `Reader` handle and references `IoError`
    // (declared in io_tcp.hl) in its fn signatures, so it must land
    // after io_tcp.hl for pass A1 type resolution. Only path-call
    // primitives otherwise, so its position past io_tcp is the only
    // ordering constraint.
    include_str!("../hl/io_udp.hl"),
    "\n",
    include_str!("../hl/http.hl"),
    "\n",
    // Client surface (promoted from pond/http/client, 2026-07-17).
    // References http.hl's __http_find_header_in_block and
    // io_tcp.hl's IoError, so it lands after both.
    include_str!("../hl/http_client.hl"),
    "\n",
    // std::metrics (promoted from pond/metrics, 2026-07-18) —
    // Endpoint references std::http types, so it lands after http.hl.
    include_str!("../hl/metrics.hl"),
    "\n",
    include_str!("../hl/text.hl"),
    "\n",
    // std::secret (GH #436) — sealed key-holding loci. Only path
    // calls (std::crypto / std::bytes / std::env / std::io::fs /
    // std::str), which resolve at codegen time, so order is free.
    include_str!("../hl/secret.hl"),
    "\n",
    // std::api (GH #1108): the principal and the handler context.
    // Two types and one fn; order is free.
    include_str!("../hl/api.hl"),
    "\n",
    include_str!("../hl/test.hl"),
    "\n",
    include_str!("../hl/log.hl"),
    "\n",
    // m96: tree-sitter substrate. Standalone — references only
    // path-call primitives (`std::ts::*`) plus core builtins
    // (`println`, while, assignment), so order is flexible.
    // Lands last by convention.
    include_str!("../hl/ts.hl"),
    "\n",
    // Post-m102: language-agnostic AST query interface.
    // Wraps `std::ts::*` + per-language node-kind strings
    // behind a single `Lang` locus. Depends on `std::ts::*`
    // path calls and `std::str::index_of`; both are path
    // calls that resolve at codegen time, so source-order
    // dependency on ts.hl is just stylistic — the
    // path-call resolution is independent of bundle order.
    include_str!("../hl/lang.hl"),
    "\n",
    // Corpus-extraction pass: cross-cutting helpers lifted from
    // the apps/ tree into the std seed so they stop being
    // hand-rolled per consumer. Each is a namespace lotus
    // (empty params, methods only). Order between these is
    // flexible — they reference only path-call primitives.
    include_str!("../hl/iter.hl"),
    "\n",
    // tagged.hl depends on iter.hl (Lines is used internally in
    // every Accumulator method), so it must land after.
    include_str!("../hl/tagged.hl"),
    "\n",
    // name.hl is independent — only uses std::str::index_of.
    include_str!("../hl/name.hl"),
    "\n",
    // json.hl depends on iter.hl for build_array's line walk.
    include_str!("../hl/json.hl"),
    "\n",
    // yaml.hl depends on iter.hl for Reader's line walks.
    // Mirrors json.hl's shape (Builder is a namespace lotus
    // returning Strings).
    include_str!("../hl/yaml.hl"),
    "\n",
    // cli.hl is independent — only uses std::str::index_of,
    // std::str::parse_int / can_parse_int, and std::env::*
    // path calls. Lands after the other corpus helpers by
    // convention.
    include_str!("../hl/cli.hl"),
    "\n",
    // source.hl depends on iter.hl (Lines for entry iteration)
    // and references std::lang::Lang in its on_file fn-pointer
    // type — lang.hl must be declared before this file's parse
    // pass A1 resolves param types. lang.hl lands at line ~385
    // above, so source.hl lands here without issue.
    include_str!("../hl/source.hl"),
    "\n",
    // C2 — std::process. References std::io::tcp::__close_fd for
    // pipe-fd cleanup in Child.dissolve(), so io_tcp.hl (declared
    // near the top of this concat) must precede it. Independent
    // of other stdlib files otherwise.
    include_str!("../hl/process.hl"),
    "\n",
    // std::bus::Adapter interface contract for user-supplied
    // protocol-layer transports. No concrete impls live in std;
    // the runtime side of the binding variant lands in Wave B
    // of the bus-transport redesign (gated on F.20 Phase B
    // interface-value storage). Standalone — references only
    // Bytes and String, both core types.
    include_str!("../hl/bus.hl"),
    "\n",
    // std::io::file::File — held-open file I/O locus that
    // complements the one-shot std::io::fs::* path-calls.
    // Lifecycle (birth/dissolve) closes the fd at scope-exit
    // per the m82 deferred-dissolve mechanism. Returned String
    // data lives in the bus payload arena (program-lifetime).
    include_str!("../hl/file.hl"),
    "\n",
    // std::bytes::BytesBuilder — long-lived growing-byte-buffer
    // locus. Replaces the prior `std::bytes::builder_*` free-fn
    // surface so the typechecker can distinguish builder handles
    // from regular Bytes blobs (the two have incompatible runtime
    // ABIs). Lifecycle (birth/dissolve) wraps malloc /free of the
    // underlying lotus_str_builder_t header + buffer. References
    // only path-call primitives (`std::bytes::builder::__*`) that
    // resolve at codegen time; independent of order.
    include_str!("../hl/bytes_builder.hl"),
    "\n",
    // std::io::MirrorRing (#3): double-mmap wrap-free ring. Calls the
    // std::io::mirror::__* path-call primitives; order-independent.
    include_str!("../hl/mirror_ring.hl"),
    "\n",
    // std::term::RawMode guard locus (pond P4 stage 3). Calls the
    // std::term::__raw_* path-call primitives; order-independent.
    include_str!("../hl/term.hl"),
    "\n",
    // GH #1076 (U4): the time catalogue and `Duration` and `Time`, as
    // declarations. Last, so no other file's spans or sites move; the
    // checker reads them from the analysis copy (`units::derive_unit_rows`).
    include_str!("../hl/time.hl"),
    "\n",
    // std::hex: base16 encode / decode / digit. Free fns only, so its
    // place is free; after time.hl so no other file's spans move.
    include_str!("../hl/hex.hl"),
    "\n",
    // std::url: percent-encoding. Free fns over hex.hl's digit; http.hl's
    // path_param / query_param call it, which order does not constrain.
    include_str!("../hl/url.hl"),
    "\n",
    // std::rand::Rng: a seeded generator, a locus over Int arithmetic
    // and `std::math::int_to_float`; nothing in the bundle precedes it.
    include_str!("../hl/rand.hl"),
    "\n",
    // std::crypto: ed25519_keypair and the secp256k1 key, signature and
    // recovery, fns over native primitives.
    include_str!("../hl/crypto.hl"),
    "\n",
    // std::observe::Probes (GH #1477): a locus over one native
    // primitive; order is free.
    include_str!("../hl/probes.hl"),
    "\n",
    // std::u256 / std::i256 (GH #1934): the calls of the 256-bit
    // integers that can fail, over native primitives. Last, so no other
    // file's spans move.
    include_str!("../hl/wide.hl"),
    "\n",
    // std::time::parse_rfc3339 (GH #1948): an offset-aware parse over
    // `parse_time`.
    include_str!("../hl/time_rfc3339.hl"),
    "\n",
    // std::str's splits and trims (GH #1995 S3): free fns over the
    // ByteView primitives. Last, so no other file's spans move.
    include_str!("../hl/str_helpers.hl"),
    "\n",
    // std::net::resolve (GH #1908): a fn over one native primitive and
    // io_tcp.hl's IoError. Last, so no other file's spans move.
    include_str!("../hl/net.hl"),
    "\n",
    // std::u64 (GH #2121): the calls of the 64-bit unsigned integer
    // that can fail, over native primitives. Last, so no other file's
    // spans move.
    include_str!("../hl/u64.hl"),
);

/// Every bundled source that declares part of the public surface: the one
/// each program carries, and those appended only to a program that names
/// them. `hale doc --stdlib` reads all of them; it read `AP_SOURCE` alone,
/// which left a quarter of `PATH_RENAMES` without an entry,
/// `std::http::Server` among them.
pub const DOC_SOURCES: &[&str] = &[
    AP_SOURCE,
    API_RUNTIME_SOURCE,
    API_HUB_SOURCE,
    API_GRPC_SOURCE,
    API_CLIENT_SOURCE,
    API_INTRA_CLIENT_SOURCE,
    API_H2_SOURCE,
    TCP_SERVE_SOURCE,
    TCP_LISTENER_SOURCE,
    HTTP_READ_SOURCE,
    IO_TLS_SOURCE,
    OBSERVE_SOURCE,
    SHA256_SOURCE,
    PQC_SOURCE,
    HYBRID_SOURCE,
    LMS_SOURCE,
    SLHDSA_SOURCE,
    MONOCYPHER_SOURCE,
    CREDENTIAL_KEY_SOURCE,
];

/// `std::law`: the standard constitutions, loaded only when a program
/// or an environment adopts one (never part of `AP_SOURCE`).
pub const LAW_SOURCE: &str = include_str!("../hl/law.hl");

/// The constitutions `LAW_SOURCE` declares, by the path they are adopted
/// under (`std::law::Standard`) and the name `law.hl` declares them by.
pub const LAW_CONSTITUTIONS: &[(&str, &str)] = &[("std::law::Standard", "Standard")];

/// The same sources as `AP_SOURCE`, per file. `AP_SOURCE` is the
/// concatenation of these contents joined by `"\n"` — asserted by
/// a test, since span math depends on it. Downstream handoff
/// (2026-08-11): the LSP resolves a `std::` definition to a span
/// inside `AP_SOURCE`, maps it to its owning file here, and
/// materializes that file to a read-only cache so an editor can
/// jump into stdlib source even when nothing exists on disk (an
/// `install.sh` binary has no stdlib checkout).
pub const AP_FILES: &[(&str, &str)] = &[
    ("core.hl", include_str!("../hl/core.hl")),
    // GH #720 — mirrors its position in AP_SOURCE (span math).
    ("str_view.hl", include_str!("../hl/str_view.hl")),
    ("io_tcp.hl", include_str!("../hl/io_tcp.hl")),
    ("io_udp.hl", include_str!("../hl/io_udp.hl")),
    ("http.hl", include_str!("../hl/http.hl")),
    ("http_client.hl", include_str!("../hl/http_client.hl")),
    ("metrics.hl", include_str!("../hl/metrics.hl")),
    ("text.hl", include_str!("../hl/text.hl")),
    ("secret.hl", include_str!("../hl/secret.hl")),
    ("api.hl", include_str!("../hl/api.hl")),
    ("test.hl", include_str!("../hl/test.hl")),
    ("log.hl", include_str!("../hl/log.hl")),
    ("ts.hl", include_str!("../hl/ts.hl")),
    ("lang.hl", include_str!("../hl/lang.hl")),
    ("iter.hl", include_str!("../hl/iter.hl")),
    ("tagged.hl", include_str!("../hl/tagged.hl")),
    ("name.hl", include_str!("../hl/name.hl")),
    ("json.hl", include_str!("../hl/json.hl")),
    ("yaml.hl", include_str!("../hl/yaml.hl")),
    ("cli.hl", include_str!("../hl/cli.hl")),
    ("source.hl", include_str!("../hl/source.hl")),
    ("process.hl", include_str!("../hl/process.hl")),
    ("bus.hl", include_str!("../hl/bus.hl")),
    ("file.hl", include_str!("../hl/file.hl")),
    ("bytes_builder.hl", include_str!("../hl/bytes_builder.hl")),
    ("mirror_ring.hl", include_str!("../hl/mirror_ring.hl")),
    ("term.hl", include_str!("../hl/term.hl")),
    ("time.hl", include_str!("../hl/time.hl")),
    ("hex.hl", include_str!("../hl/hex.hl")),
    ("url.hl", include_str!("../hl/url.hl")),
    ("rand.hl", include_str!("../hl/rand.hl")),
    ("crypto.hl", include_str!("../hl/crypto.hl")),
    ("probes.hl", include_str!("../hl/probes.hl")),
    ("wide.hl", include_str!("../hl/wide.hl")),
    ("time_rfc3339.hl", include_str!("../hl/time_rfc3339.hl")),
    ("str_helpers.hl", include_str!("../hl/str_helpers.hl")),
    ("net.hl", include_str!("../hl/net.hl")),
    ("u64.hl", include_str!("../hl/u64.hl")),
];

/// Map an `AP_SOURCE` byte offset to `(file_name, file_content,
/// local_offset)` via the concatenation layout (each file's content
/// followed by one `"\n"` separator).
pub fn ap_file_at(offset: usize) -> Option<(&'static str, &'static str, usize)> {
    let mut base = 0usize;
    for (name, content) in AP_FILES {
        let end = base + content.len();
        if offset < end {
            return Some((name, content, offset - base));
        }
        base = end + 1; // the "\n" joiner
    }
    None
}

#[cfg(test)]
mod ap_files_layout {
    use super::*;

    #[test]
    fn ap_files_concat_is_ap_source() {
        let joined: Vec<&str> =
            AP_FILES.iter().map(|(_, c)| *c).collect();
        assert_eq!(
            joined.join("\n"),
            AP_SOURCE,
            "AP_FILES must mirror AP_SOURCE exactly — span math \
             depends on the concatenation layout"
        );
    }
}

/// Maps each user-facing stdlib path (locus OR type) to the
/// mangled name declared in `AP_SOURCE`. The mangled
/// prefix (`__StdIo...`, `__StdHttp...`) makes collision with
/// user-declared identifiers impossible at v0. Each entry is
/// `&[&"std", ...]` → flat string. Whether the resolved name
/// refers to a locus or a type is determined downstream by
/// looking it up in `user_loci` / `user_types` — this table
/// is just the path → name mapping. Keep sorted by path for
/// review.
///
/// `hale-types` reads this to turn a struct-literal path
/// (`std::io::file::File`) into the mangled locus name the
/// bodies above actually declare, so a handle-method call
/// resolves to a real callgraph node.
pub const PATH_RENAMES: &[(&[&str], &str)] = &[
    (&["std", "bus", "Adapter"], "__StdBusAdapter"),
    // GH #233 steps 3-4: the connect-side substrate transport is
    // user-nameable so main can declare
    // `on_failure(t: std::bus::UnixTransport, err: ClosureViolation)`.
    // (The listen side re-arms instead of getting lost, so it
    // stays internal.)
    (&["std", "bus", "UnixTransport"], "__StdBusUnixConnectTransport"),
    (&["std", "bytes", "BytesBuilder"], "__StdBytesBytesBuilder"),
    (&["std", "cli", "Resolver"], "__StdCliResolver"),
    (&["std", "http", "Handler"], "__StdHttpHandler"),
    (&["std", "http", "Request"], "__StdHttpRequest"),
    (&["std", "http", "Response"], "__StdHttpResponse"),
    (&["std", "http", "Server"], "__StdHttpServer"),
    // A streamed response body (2026-10-17): chunked, and Server-Sent
    // Events over it.
    (&["std", "http", "BodyWriter"], "__StdHttpBodyWriter"),
    (&["std", "http", "SseWriter"], "__StdHttpSseWriter"),
    (&["std", "http", "SseEvent"], "__StdHttpSseEvent"),
    // Router battery (promoted from pond/router, 2026-07-17). The
    // free-fn surface (path_param / query_param) routes through
    // this table to its bare implementations in http.hl, same as
    // the std::process fns below.
    (&["std", "http", "Router"], "__StdHttpRouter"),
    (&["std", "http", "Context"], "__StdHttpContext"),
    (&["std", "http", "RouteParams"], "__StdHttpRouteParams"),
    (&["std", "http", "RouteHandler"], "__StdHttpRouteHandler"),
    (&["std", "http", "Middleware"], "__StdHttpMiddleware"),
    (&["std", "http", "RouteEntry"], "__StdHttpRouteEntry"),
    (&["std", "http", "NotFound404"], "__StdHttpNotFound404"),
    (&["std", "http", "path_param"], "__http_path_param"),
    (&["std", "http", "query_param"], "__http_query_param"),
    // Direct-dispatch surface (2026-08-14): a single locus serving
    // many endpoints from its own `handle` — no Router required.
    (&["std", "http", "build_context"], "__http_build_context"),
    (&["std", "http", "is_route"], "__http_is_route"),
    // Client surface (promoted from pond/http/client, 2026-07-17).
    (&["std", "http", "Client"], "__StdHttpClient"),
    (&["std", "http", "ClientRequest"], "__StdHttpClientRequest"),
    (&["std", "http", "ClientResponse"], "__StdHttpClientResponse"),
    (&["std", "http", "HttpError"], "__StdHttpError"),
    (&["std", "http", "Url"], "__StdHttpUrl"),
    (&["std", "http", "get"], "__http_client_get"),
    (&["std", "http", "post"], "__http_client_post"),
    (&["std", "http", "request"], "__http_client_request"),
    (&["std", "http", "parse_url"], "__http_parse_url"),
    // A response body read as it arrives (2026-10-21): the mirror of the
    // Server's BodyWriter / SseWriter.
    (&["std", "http", "BodyReader"], "__StdHttpBodyReader"),
    (&["std", "http", "SseReader"], "__StdHttpSseReader"),
    (&["std", "io", "file", "File"], "__StdIoFileFile"),
    (&["std", "io", "MirrorRing"], "__StdIoMirrorRing"),
    (&["std", "io", "file", "open"], "__std_io_file_open"),
    (&["std", "io", "file", "read_line"], "__std_io_file_read_line"),
    (&["std", "io", "file", "at_eof"], "__std_io_file_at_eof"),
    (&["std", "io", "file", "write_bytes"], "__std_io_file_write_bytes"),
    (&["std", "io", "file", "write_line"], "__std_io_file_write_line"),
    (&["std", "io", "file", "seek"], "__std_io_file_seek"),
    (&["std", "term", "RawMode"], "__StdTermRawMode"),
    (&["std", "term", "TermSize"], "__StdTermTermSize"),
    (&["std", "term", "size"], "__std_term_size"),
    (&["std", "io", "tcp", "Listener"], "__StdIoTcpListener"),
    (&["std", "io", "tcp", "Stream"], "__StdIoTcpStream"),
    // hale-bun upstream item 4b: public raw-fd send for takeover
    // consumers (the write-side companion to `close_fd`).
    (&["std", "io", "tcp", "send_fd"], "__std_io_tcp_send_fd"),
    (&["std", "io", "tcp", "stop"], "__std_io_tcp_stop"),
    // the connection substrate (`io_tcp_serve.hl`, appended to a program
    // that names one of these: `TCP_SERVE_SOURCE`)
    (&["std", "io", "tcp", "Acceptor"], "__StdIoTcpAcceptor"),
    (&["std", "io", "tcp", "Accepted"], "__StdIoTcpAccepted"),
    (&["std", "io", "tcp", "ConnHandler"], "__StdIoTcpConnHandler"),
    (&["std", "io", "tcp", "Connections"], "__StdIoTcpConnections"),
    (&["std", "http", "Responder"], "__StdHttpResponder"),
    (&["std", "io", "udp", "Reader"], "__StdIoUdpReader"),
    // std::io::tls (io_tls.hl, appended on demand): the options record and
    // the calls that take one or read the peer.
    (&["std", "io", "tls", "Options"], "__StdIoTlsOptions"),
    (&["std", "io", "tls", "ServerOptions"], "__StdIoTlsServerOptions"),
    (&["std", "io", "tls", "alpn_selected"], "__std_io_tls_alpn_selected"),
    (&["std", "io", "tls", "connect_with"], "__std_io_tls_connect_with"),
    (&["std", "io", "tls", "connect_within_with"], "__std_io_tls_connect_within_with"),
    (&["std", "io", "tls", "peer_cert_sha256"], "__std_io_tls_peer_cert_sha256"),
    (&["std", "io", "tls", "upgrade_with"], "__std_io_tls_upgrade_with"),
    // std::crypto (crypto.hl): the Ed25519 key pair and secp256k1's key,
    // signature and recovery; the incremental SHA-256 (crypto_sha256.hl,
    // appended to a program that names it).
    (&["std", "crypto", "ed25519_keypair"], "__std_crypto_ed25519_keypair"),
    (&["std", "crypto", "secp256k1_public_key"], "__std_crypto_secp256k1_public_key"),
    (&["std", "crypto", "secp256k1_recover"], "__std_crypto_secp256k1_recover"),
    (&["std", "crypto", "secp256k1_sign"], "__std_crypto_secp256k1_sign"),
    (&["std", "crypto", "Sha256"], "__StdCryptoSha256"),
    // std::crypto's post-quantum surface (crypto_pqc.hl, F.67, appended on
    // demand): the profile, ML-KEM and ML-DSA with their parameter sets
    // and sealed keys.
    (&["std", "crypto", "Profile"], "__StdCryptoProfile"),
    (&["std", "crypto", "Profile", "default"], "__std_crypto_profile_default"),
    (&["std", "crypto", "mlkem", "ParamSet"], "__StdCryptoMlkemParamSet"),
    (&["std", "crypto", "mlkem", "DecapsKey"], "__StdCryptoMlkemDecapsKey"),
    (&["std", "crypto", "mlkem", "SharedSecret"], "__StdCryptoMlkemSharedSecret"),
    (&["std", "crypto", "mlkem", "for_profile"], "__std_crypto_mlkem_for_profile"),
    (&["std", "crypto", "mlkem", "keygen"], "__std_crypto_mlkem_keygen"),
    (&["std", "crypto", "mlkem", "keygen_from_seed"], "__std_crypto_mlkem_keygen_from_seed"),
    (&["std", "crypto", "mlkem", "encaps"], "__std_crypto_mlkem_encaps"),
    (&["std", "crypto", "mlkem", "encaps_from_seed"], "__std_crypto_mlkem_encaps_from_seed"),
    (&["std", "crypto", "mlkem", "decaps"], "__std_crypto_mlkem_decaps"),
    (&["std", "crypto", "mldsa", "ParamSet"], "__StdCryptoMldsaParamSet"),
    (&["std", "crypto", "mldsa", "SigningKey"], "__StdCryptoMldsaSigningKey"),
    (&["std", "crypto", "mldsa", "for_profile"], "__std_crypto_mldsa_for_profile"),
    (&["std", "crypto", "mldsa", "keygen"], "__std_crypto_mldsa_keygen"),
    (&["std", "crypto", "mldsa", "keygen_from_seed"], "__std_crypto_mldsa_keygen_from_seed"),
    (&["std", "crypto", "mldsa", "sign"], "__std_crypto_mldsa_sign"),
    (&["std", "crypto", "mldsa", "sign_from_seed"], "__std_crypto_mldsa_sign_from_seed"),
    (&["std", "crypto", "mldsa", "verify"], "__std_crypto_mldsa_verify"),
    // spec/crypto.md's hybrids (crypto_hybrid.hl, appended on demand)
    (&["std", "crypto", "hybrid", "x25519_mlkem768", "DecapsKey"], "__StdCryptoHybridX25519Mlkem768DecapsKey"),
    (&["std", "crypto", "hybrid", "x25519_mlkem768", "keygen"], "__std_crypto_hybrid_kem_keygen"),
    (&["std", "crypto", "hybrid", "x25519_mlkem768", "keygen_from_seed"], "__std_crypto_hybrid_kem_keygen_from_seed"),
    (&["std", "crypto", "hybrid", "x25519_mlkem768", "encaps"], "__std_crypto_hybrid_kem_encaps"),
    (&["std", "crypto", "hybrid", "x25519_mlkem768", "encaps_from_seed"], "__std_crypto_hybrid_kem_encaps_from_seed"),
    (&["std", "crypto", "hybrid", "x25519_mlkem768", "decaps"], "__std_crypto_hybrid_kem_decaps"),
    (&["std", "crypto", "hybrid", "ed25519_mldsa65", "SigningKey"], "__StdCryptoHybridEd25519Mldsa65SigningKey"),
    (&["std", "crypto", "hybrid", "ed25519_mldsa65", "keygen"], "__std_crypto_hybrid_sig_keygen"),
    (&["std", "crypto", "hybrid", "ed25519_mldsa65", "keygen_from_seed"], "__std_crypto_hybrid_sig_keygen_from_seed"),
    (&["std", "crypto", "hybrid", "ed25519_mldsa65", "sign"], "__std_crypto_hybrid_sig_sign"),
    (&["std", "crypto", "hybrid", "ed25519_mldsa65", "sign_from_seed"], "__std_crypto_hybrid_sig_sign_from_seed"),
    (&["std", "crypto", "hybrid", "ed25519_mldsa65", "verify"], "__std_crypto_hybrid_sig_verify"),
    // LMS / HSS verification (crypto_lms.hl, appended on demand)
    (&["std", "crypto", "lms", "verify"], "__std_crypto_lms_verify"),
    (&["std", "crypto", "lms", "hss_verify"], "__std_crypto_lms_hss_verify"),
    // std::crypto::slhdsa (crypto_slhdsa.hl, appended on demand): SLH-DSA
    // with its parameter sets and sealed signing key.
    (&["std", "crypto", "slhdsa", "ParamSet"], "__StdCryptoSlhdsaParamSet"),
    (&["std", "crypto", "slhdsa", "SigningKey"], "__StdCryptoSlhdsaSigningKey"),
    (&["std", "crypto", "slhdsa", "keygen"], "__std_crypto_slhdsa_keygen"),
    (&["std", "crypto", "slhdsa", "keygen_from_seed"], "__std_crypto_slhdsa_keygen_from_seed"),
    (&["std", "crypto", "slhdsa", "sign"], "__std_crypto_slhdsa_sign"),
    (&["std", "crypto", "slhdsa", "sign_from_seed"], "__std_crypto_slhdsa_sign_from_seed"),
    (&["std", "crypto", "slhdsa", "verify"], "__std_crypto_slhdsa_verify"),
    // spec/crypto.md (crypto_monocypher.hl, appended on demand): BLAKE2b,
    // HKDF-SHA256, Argon2id, the sealed shared secret, X25519 and
    // XChaCha20-Poly1305.
    (&["std", "crypto", "argon2id"], "__std_crypto_argon2id"),
    (&["std", "crypto", "argon2id_with"], "__std_crypto_argon2id_with"),
    (&["std", "crypto", "blake2b"], "__std_crypto_blake2b"),
    (&["std", "crypto", "blake2b_keyed"], "__std_crypto_blake2b_keyed"),
    (&["std", "crypto", "constant_time_eq"], "__std_crypto_constant_time_eq"),
    (&["std", "crypto", "hkdf_sha256"], "__std_crypto_hkdf_sha256"),
    (&["std", "crypto", "hkdf_sha256_expand"], "__std_crypto_hkdf_sha256_expand"),
    (&["std", "crypto", "hkdf_sha256_extract"], "__std_crypto_hkdf_sha256_extract"),
    (&["std", "crypto", "SharedSecret"], "__StdCryptoSharedSecret"),
    (&["std", "crypto", "x25519", "SecretKey"], "__StdCryptoX25519SecretKey"),
    (&["std", "crypto", "x25519", "agree"], "__std_crypto_x25519_agree"),
    (&["std", "crypto", "x25519", "keygen"], "__std_crypto_x25519_keygen"),
    (&["std", "crypto", "x25519", "keygen_from_seed"], "__std_crypto_x25519_keygen_from_seed"),
    (&["std", "crypto", "x25519", "public_key"], "__std_crypto_x25519_public_key"),
    (&["std", "crypto", "x25519", "shared"], "__std_crypto_x25519_shared"),
    (&["std", "crypto", "aead", "xchacha20poly1305", "Key"], "__StdCryptoXChaCha20Poly1305Key"),
    (&["std", "crypto", "aead", "xchacha20poly1305", "credential_key"], "__std_crypto_xchacha20poly1305_credential_key"),
    (&["std", "crypto", "aead", "xchacha20poly1305", "derive_key"], "__std_crypto_xchacha20poly1305_derive_key"),
    (&["std", "crypto", "aead", "xchacha20poly1305", "derive_key_mlkem"], "__std_crypto_xchacha20poly1305_derive_key_mlkem"),
    (&["std", "crypto", "aead", "xchacha20poly1305", "keygen"], "__std_crypto_xchacha20poly1305_keygen"),
    (&["std", "crypto", "aead", "xchacha20poly1305", "open"], "__std_crypto_xchacha20poly1305_open"),
    (&["std", "crypto", "aead", "xchacha20poly1305", "seal"], "__std_crypto_xchacha20poly1305_seal"),
    // std::hex (hex.hl): base16 text of bytes.
    // std::time (time_rfc3339.hl): the offset-aware RFC 3339 parse.
    (&["std", "time", "parse_rfc3339"], "__std_time_parse_rfc3339"),
    (&["std", "hex", "decode"], "__std_hex_decode"),
    (&["std", "hex", "digit"], "__std_hex_digit"),
    (&["std", "hex", "encode"], "__std_hex_encode"),
    (&["std", "net", "resolve"], "__std_net_resolve"),
    (&["std", "iter", "Lines"], "__StdIterLines"),
    // std::u256 / std::i256 (wide.hl, GH #1934): the calls that fail.
    (&["std", "u256", "checked_add"], "__std_u256_checked_add"),
    (&["std", "u256", "checked_div"], "__std_u256_checked_div"),
    (&["std", "u256", "checked_mul"], "__std_u256_checked_mul"),
    (&["std", "u256", "checked_sub"], "__std_u256_checked_sub"),
    (&["std", "u256", "from_be_bytes"], "__std_u256_from_be_bytes"),
    (&["std", "u256", "from_i256"], "__std_u256_from_i256"),
    (&["std", "u256", "mul_div"], "__std_u256_mul_div"),
    (&["std", "u256", "parse"], "__std_u256_parse"),
    (&["std", "u256", "to_int"], "__std_u256_to_int"),
    (&["std", "i256", "checked_add"], "__std_i256_checked_add"),
    (&["std", "i256", "checked_div"], "__std_i256_checked_div"),
    (&["std", "i256", "checked_mul"], "__std_i256_checked_mul"),
    (&["std", "i256", "checked_sub"], "__std_i256_checked_sub"),
    (&["std", "i256", "from_be_bytes"], "__std_i256_from_be_bytes"),
    (&["std", "i256", "from_u256"], "__std_i256_from_u256"),
    (&["std", "i256", "mul_div"], "__std_i256_mul_div"),
    (&["std", "i256", "parse"], "__std_i256_parse"),
    (&["std", "i256", "to_int"], "__std_i256_to_int"),
    // std::u64 (u64.hl, GH #2121): the calls that fail.
    (&["std", "u64", "checked_add"], "__std_u64_checked_add"),
    (&["std", "u64", "checked_div"], "__std_u64_checked_div"),
    (&["std", "u64", "checked_mul"], "__std_u64_checked_mul"),
    (&["std", "u64", "checked_sub"], "__std_u64_checked_sub"),
    (&["std", "u64", "from_be_bytes"], "__std_u64_from_be_bytes"),
    (&["std", "u64", "from_float"], "__std_u64_from_float"),
    (&["std", "u64", "from_le_bytes"], "__std_u64_from_le_bytes"),
    (&["std", "u64", "parse"], "__std_u64_parse"),
    (&["std", "u64", "to_int"], "__std_u64_to_int"),
    // std::rand::Rng (rand.hl): the seeded generator.
    (&["std", "rand", "Rng"], "__StdRandRng"),
    // std::url (url.hl): percent-encoding.
    (&["std", "url", "decode"], "__std_url_decode"),
    (&["std", "url", "decode_query"], "__std_url_decode_query"),
    (&["std", "url", "encode"], "__std_url_encode"),
    (&["std", "json", "ArrayIter"], "__JsonArrayIter"),
    (&["std", "json", "ArrayIterSpan"], "__JsonArrayIterSpan"),
    (&["std", "json", "ObjectIterSpan"], "__JsonObjectIterSpan"),
    (&["std", "json", "Builder"], "__StdJsonBuilder"),
    (&["std", "json", "JsonFieldRange"], "__JsonFieldRange"),
    // GH #719: the typed field read's result shape.
    (&["std", "json", "JsonString"], "__JsonString"),
    // free-form JSON (spec/api.md § Codecs): opaque, validated text
    (&["std", "json", "Value"], "__StdJsonValue"),
    (&["std", "json", "Value", "parse"], "__json_value_parse"),
    (&["std", "json", "Value", "null"], "__json_value_null"),
    (&["std", "lang", "Lang"], "__StdLangLang"),
    (&["std", "lang", "Morpheme"], "__StdLangMorpheme"),
    (&["std", "log", "ConsoleSink"], "__StdLogConsoleSink"),
    (&["std", "log", "FileSink"], "__StdLogFileSink"),
    (&["std", "log", "LogEvent"], "__StdLogEvent"),
    (&["std", "log", "Logger"], "__StdLogLogger"),
    (&["std", "log", "StdoutSink"], "__StdLogStdoutSink"),
    // GH #469 B: structured fields. `kv` is the only new PUBLIC
    // name; the severity/level helpers stay private because their
    // numbering is an implementation detail sinks decode, not a
    // surface callers should be pinning.
    (&["std", "log", "kv"], "__std_log_kv"),
    // std::secret (GH #436).
    // std::api (GH #1108).
    (&["std", "api", "Principal"], "__StdApiPrincipal"),
    (&["std", "api", "Context"], "__StdApiContext"),
    // GH #1109: the membership source the api binding consults, and
    // the stdlib's static-table implementation of it.
    (&["std", "api", "RoleSource"], "__StdApiRoleSource"),
    (&["std", "api", "StaticRoles"], "__StdApiStaticRoles"),
    // GH #1135: who a bearer on the binding's HTTP transport is.
    (&["std", "api", "BearerSource"], "__StdApiBearerSource"),
    (&["std", "api", "NoBearer"], "__StdApiNoBearer"),
    // GH #1417 (R2a): the runtime of `api::serve` (api_rpc.hl) and a role
    // source's and a bearer source's optional extensions (api.hl).
    (&["std", "api", "Grants"], "__StdApiGrants"),
    (&["std", "api", "RevisedRoleSource"], "__StdApiRevisedRoleSource"),
    (&["std", "api", "Revision"], "__StdApiRevision"),
    (&["std", "api", "ExpiringBearerSource"], "__StdApiExpiringBearerSource"),
    (&["std", "api", "RevisedStaticRoles"], "__StdApiRevisedStaticRoles"),
    (&["std", "api", "ServedContext"], "__StdApiServedContext"),
    (&["std", "api", "Request"], "__StdApiRequest"),
    (&["std", "api", "Outcome"], "__StdApiOutcome"),
    (&["std", "api", "ErrorClass"], "__StdApiErrorClass"),
    (&["std", "api", "Rpc"], "__StdApiRpc"),
    (&["std", "api", "Handle"], "__StdApiHandle"),
    (&["std", "api", "run_until_stopped"], "__std_api_run_until_stopped"),
    (&["std", "api", "Surface"], "__StdApiSurface"),
    (&["std", "api", "Exposure"], "__StdApiExposure"),
    (&["std", "api", "RpcIngress"], "__StdApiRpcIngress"),
    (&["std", "api", "RpcLost"], "__StdApiRpcLost"),
    (&["std", "api", "RpcCall"], "__StdApiRpcCall"),
    (&["std", "api", "RpcHello"], "__StdApiRpcHello"),
    (&["std", "api", "RpcEvent"], "__StdApiRpcEvent"),
    (&["std", "api", "test", "Rpc"], "__StdApiTestRpc"),
    (&["std", "api", "intra_process", "Rpc"], "__StdApiIntraRpc"),
    (&["std", "api", "intra_process", "Client"], "__StdApiIntraClient"),
    (&["std", "api", "unix", "Rpc"], "__StdApiUnixRpc"),
    (&["std", "api", "unix", "Listener"], "__StdApiUnixListener"),
    // GH #1417 (R5): the stream hub (api_hub.hl).
    (&["std", "api", "ws", "Hub"], "__StdApiHub"),
    (&["std", "api", "udp", "Hub"], "__StdApiHub"),
    (&["std", "api", "ws", "Listener"], "__StdApiWsListener"),
    (&["std", "api", "udp", "Endpoint"], "__StdApiUdpEndpoint"),
    (&["std", "api", "HubRows"], "__StdApiHubRows"),
    (&["std", "api", "http", "Rpc"], "__StdApiHttpRpc"),
    (&["std", "api", "http", "Rest"], "__StdApiHttpRest"),
    (&["std", "api", "http", "Listener"], "__StdApiHttpListener"),
    (&["std", "api", "mcp", "Rpc"], "__StdApiMcpRpc"),
    // GH #1417 (R7): the HTTP/2 server (io_h2.hl).
    (&["std", "io", "h2", "Listener"], "__StdIoH2Listener"),
    (&["std", "io", "h2", "Conn"], "__StdIoH2Conn"),
    (&["std", "io", "h2", "Event"], "__StdIoH2Event"),
    (&["std", "io", "h2", "Cmd"], "__StdIoH2Cmd"),
    (&["std", "api", "grpc", "Rpc"], "__StdApiGrpcRpc"),
    // the client binding (api_client.hl)
    (&["std", "api", "Refusal"], "__StdApiRefusal"),
    (&["std", "api", "ServerError"], "__StdApiServerError"),
    (&["std", "api", "Lost"], "__StdApiLost"),
    (&["std", "api", "Done"], "__StdApiDone"),
    (&["std", "api", "Address"], "__StdApiAddress"),
    (&["std", "api", "Failure"], "__StdApiFailure"),
    (&["std", "api", "ClientPrincipals"], "__StdApiClientPrincipals"),
    (&["std", "api", "NoPrincipals"], "__StdApiNoPrincipals"),
    (&["std", "api", "VaultPrincipals"], "__StdApiVaultPrincipals"),
    (&["std", "api", "Client"], "__StdApiClientTransport"),
    (&["std", "api", "http", "Client"], "__StdApiHttpClient"),
    (&["std", "api", "mcp", "Client"], "__StdApiMcpClient"),
    (&["std", "api", "test", "Record"], "__StdApiTestRecord"),
    (&["std", "secret", "Credential"], "__StdSecretCredential"),
    (&["std", "secret", "Signer"], "__StdSecretSigner"),
    // GH #989: the local vault directory, exported so a caller that
    // must PROVISION a local entry (vault: is read-only otherwise)
    // writes to the exact path a later read looks in.
    (&["std", "secret", "vault_local_dir"], "__std_secret_vault_local_dir"),
    // The same name-safety check `vault:` itself refuses through,
    // exported so a caller building a name from something less
    // trusted than a literal can refuse it at the credential site
    // too, not only as the vault's own last line of defense.
    (&["std", "secret", "vault_name_is_safe"], "__std_secret_vault_name_is_safe"),
    // std::metrics (promoted from pond/metrics, 2026-07-18).
    (&["std", "metrics", "Counter"], "__StdMetricsCounter"),
    (&["std", "metrics", "Endpoint"], "__StdMetricsEndpoint"),
    (&["std", "metrics", "Gauge"], "__StdMetricsGauge"),
    (&["std", "metrics", "Histogram"], "__StdMetricsHistogram"),
    (&["std", "metrics", "HistogramData"], "__StdMetricsHistogramData"),
    (&["std", "metrics", "HistogramList"], "__StdMetricsHistogramList"),
    (&["std", "metrics", "Labels"], "__StdMetricsLabels"),
    (&["std", "metrics", "MetricEntry"], "__StdMetricsEntry"),
    (&["std", "metrics", "MetricMap"], "__StdMetricsMap"),
    (&["std", "metrics", "Registry"], "__StdMetricsRegistry"),
    (&["std", "metrics", "counter"], "__metrics_counter"),
    (&["std", "metrics", "gauge"], "__metrics_gauge"),
    (&["std", "metrics", "histogram"], "__metrics_histogram"),
    (&["std", "metrics", "labels_append"], "__metrics_labels_append"),
    (&["std", "metrics", "labels_empty"], "__metrics_labels_empty"),
    (&["std", "metrics", "labels_one"], "__metrics_labels_one"),
    (&["std", "metrics", "labels_two"], "__metrics_labels_two"),
    (&["std", "metrics", "metric_key"], "__metrics_key"),
    (&["std", "name", "Convention"], "__StdNameConvention"),
    // std::observe (GH #1592): the observe backends, params of a main locus.
    (&["std", "observe", "Otlp"], "__StdObserveOtlp"),
    (&["std", "observe", "Scrape"], "__StdObserveScrape"),
    // C2 — subprocess. ProcessOutput is the captured-output struct
    // returned by `std::process::run`; Child is the lifecycle-bound
    // handle returned by `std::process::spawn`. The free-fn surface
    // (spawn/wait/kill/write_stdin/read_stdout/read_stderr) is
    // routed through this table too: each path-call resolves to
    // its bare `__std_process_*` implementation in process.hl.
    (&["std", "process", "Child"], "__StdProcessChild"),
    (&["std", "process", "ProcessOutput"], "__StdProcessOutput"),
    (&["std", "process", "SpawnOptions"], "__StdProcessSpawnOptions"),
    // GH #716: the one-owner handle handoff. `__std_process_release`
    // is deliberately absent — it is the shared teardown spine of
    // dissolve and adopt, called bare inside process.hl only.
    (&["std", "process", "adopt"], "__std_process_adopt"),
    // The child's EOF: closes the parent's end of its stdin.
    (&["std", "process", "close_stdin"], "__std_process_close_stdin"),
    (&["std", "process", "kill"], "__std_process_kill"),
    (&["std", "process", "read_stderr"], "__std_process_read_stderr"),
    (&["std", "process", "read_stdout"], "__std_process_read_stdout"),
    // `run` / `spawn` under a SpawnOptions (cwd, env, timeout, rlimits).
    (&["std", "process", "run_with"], "__std_process_run_with"),
    (&["std", "process", "signal"], "__std_process_signal"),
    (&["std", "process", "spawn"], "__std_process_spawn"),
    (&["std", "process", "spawn_with"], "__std_process_spawn_with"),
    (&["std", "process", "try_wait"], "__std_process_try_wait"),
    (&["std", "process", "wait"], "__std_process_wait"),
    (&["std", "process", "write_stdin"], "__std_process_write_stdin"),
    (&["std", "source", "Walk"], "__StdSourceWalk"),
    (&["std", "observe", "Probes"], "__StdObserveProbes"),
    // v1.x polish (2026-05-20): qualified `std::str::ParseError`
    // resolves to the same bare ParseError the stdlib's parse_*
    // fns inject. Lets users disambiguate explicitly in fn
    // signatures and `or raise as e: std::str::ParseError`
    // bindings — useful when a project also has its own
    // local error types.
    (&["std", "str", "ParseError"], "ParseError"),
    // GH #1945: the other stdlib error types, in the spellings the
    // checker's shadowing law suggests (`resolve.rs`,
    // `check_stdlib_error_shadowing`), resolve to the same bare builtins
    // the stdlib's fallible fns fail with, so `fallible(std::crypto::
    // CryptoError)` builds wherever `fallible(CryptoError)` does. Before,
    // the check admitted the path and the build refused it, unlocated.
    (&["std", "io", "IoError"], "IoError"),
    (&["std", "index", "IndexError"], "IndexError"),
    (&["std", "form", "hashmap", "KeyError"], "KeyError"),
    (&["std", "form", "ring_buffer", "EmptyError"], "EmptyError"),
    (&["std", "crypto", "CryptoError"], "CryptoError"),
    // GH #720 — the byte-view surface. `ByteView` is the struct in
    // str_view.hl; the three fns are its constructor and accessors,
    // routed to their bare Hale implementations like the
    // std::process / std::http free fns above.
    (&["std", "str", "ByteView"], "__StrByteView"),
    (&["std", "str", "byte_at"], "__str_byte_at"),
    (&["std", "str", "bytes_view"], "__str_bytes_view"),
    (&["std", "str", "slice"], "__str_slice"),
    (&["std", "str", "find"], "__str_find"),
    (&["std", "str", "view_cp_at"], "__str_view_cp_at"),
    (&["std", "str", "view_cp_size"], "__str_view_cp_size"),
    // str_helpers.hl (GH #1995 S3): the splits and trims.
    (&["std", "str", "cut"], "__str_cut"),
    (&["std", "str", "cut_last"], "__str_cut_last"),
    (&["std", "str", "eq_ignore_case"], "__str_eq_ignore_case"),
    (&["std", "str", "last_index_of"], "__str_last_index_of"),
    (&["std", "str", "parse_bool"], "__str_parse_bool"),
    (&["std", "str", "trim_end"], "__str_trim_end"),
    (&["std", "str", "trim_prefix"], "__str_trim_prefix"),
    (&["std", "str", "trim_start"], "__str_trim_start"),
    (&["std", "str", "trim_suffix"], "__str_trim_suffix"),
    (&["std", "tagged", "Accumulator"], "__StdTaggedAccumulator"),
    (&["std", "text", "Sink"], "__StdTextSink"),
    (&["std", "text", "StdoutSink"], "__StdTextStdoutSink"),
    (&["std", "text", "StringSink"], "__StdTextStringSink"),
    (&["std", "text", "FileSink"], "__StdTextFileSink"),
    (&["std", "yaml", "Builder"], "__StdYamlBuilder"),
    (&["std", "yaml", "Reader"], "__StdYamlReader"),
];
