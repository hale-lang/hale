//! Typecheck M3 stage 1 (2026-07-02): the stdlib path-call NAME
//! surface — typo detection for `std::<ns>::<fn>(...)` calls.
//!
//! R2 (2026-07-29): this table is becoming THE stdlib registry —
//! the single row per fn that the four parallel structures (this
//! surface, `signature_for`, the codegen dispatch arms, the docs)
//! converge on. Each entry now carries an [`EffectSet`] column:
//! the classified frontier #265's effect assertions query. Every
//! entry starts `UNCLASSIFIED`; #265 step 4 classifies the
//! surface, after which an unclassified entry becomes a build
//! error (the "frontier stays true forever" discipline).
//!
//! Names only, deliberately: a wrong name entry here produces a
//! cheap, obvious false "unknown stdlib function" that's fixed by
//! adding the name; a wrong SIGNATURE entry (stage 2) produces an
//! expensive false type mismatch on valid code. Namespaces absent
//! from this table keep the historical permissive behavior
//! (`Ty::Unknown`), so incompleteness degrades to the status quo,
//! never to a false error — EXCEPT within a tabled namespace, where
//! an unknown name is a hard error with a did-you-mean.
//!
//! Source of truth: the codegen dispatch in
//! `crates/hale-codegen/src/stdlib/*.rs` (+ the fallible path-call
//! dispatch in `channels/mod.rs`), cross-checked against
//! `spec/stdlib.md`'s module-surface table. When those two
//! disagree, the DISPATCH is reality; fix the spec.
//!
//! F.40 phase 4, S2: the surface and the signature table are one
//! table, [`SURFACES`], with one [`StdFn`] row per function: its name,
//! whether user code may call it ([`Visibility`]), its effect set, its
//! signature when it has one, and how it lowers ([`Lower`]). Every
//! question below — [`lookup`], [`unknown_fn_error`], [`suggest`],
//! [`effects_for`], [`signature_for`] — reads that one row.

use hale_syntax::ast::PrimType;

use crate::ty::Ty;

/// M3 stage 2 (2026-07-02): const-constructible type vocabulary for
/// the signature table. Maps to `Ty` at check time. `Any` types as
/// Unknown — bidirectionally assignable — for the rare polymorphic
/// arg; use it rather than guessing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SigTy {
    Int,
    U64,
    /// GH #2132: the fixed-width integers.
    I32,
    U32,
    I16,
    U16,
    I8,
    U8,
    Float,
    Bool,
    Str,
    Bytes,
    BytesMut,
    Decimal,
    /// GH #1934.
    U256,
    I256,
    Duration,
    Time,
    /// GH #2111: a window onto a String's bytes (`StringView`), what a
    /// text view of a buffer the callee owns hands back.
    StrView,
    /// GH #2111: a window onto a Bytes value's bytes (`BytesView`).
    BytesView,
    Unit,
    Any,
    /// A stdlib locus/struct handle (File, Stream, Child, ...).
    /// Matches `Ty::Named` by (last-segment) name. Use only when
    /// the handle's typecheck-side name is verified — when in
    /// doubt, `Any` keeps arity/other-arg checking without the
    /// mistyping risk.
    Named(&'static str),
}

impl SigTy {
    pub fn to_ty(self) -> Ty {
        match self {
            SigTy::Int => Ty::Prim(PrimType::Int),
            SigTy::U64 => Ty::Prim(PrimType::U64),
            SigTy::I32 => Ty::Prim(PrimType::I32),
            SigTy::U32 => Ty::Prim(PrimType::U32),
            SigTy::I16 => Ty::Prim(PrimType::I16),
            SigTy::U16 => Ty::Prim(PrimType::U16),
            SigTy::I8 => Ty::Prim(PrimType::I8),
            SigTy::U8 => Ty::Prim(PrimType::U8),
            SigTy::Float => Ty::Prim(PrimType::Float),
            SigTy::Bool => Ty::Prim(PrimType::Bool),
            SigTy::Str => Ty::Prim(PrimType::String),
            SigTy::Bytes => Ty::Prim(PrimType::Bytes),
            SigTy::BytesMut => Ty::Prim(PrimType::BytesMut),
            SigTy::Decimal => Ty::Prim(PrimType::DECIMAL),
            SigTy::U256 => Ty::Prim(PrimType::U256),
            SigTy::I256 => Ty::Prim(PrimType::I256),
            SigTy::Duration => Ty::Prim(PrimType::Duration),
            SigTy::Time => Ty::Prim(PrimType::Time),
            SigTy::StrView => Ty::Prim(PrimType::StringView),
            SigTy::BytesView => Ty::Prim(PrimType::BytesView),
            SigTy::Unit => Ty::Unit,
            SigTy::Any => Ty::Unknown,
            SigTy::Named(n) => Ty::Named(n.to_string()),
        }
    }

    /// Arg-position acceptance — strict prim equality plus the
    /// coercions the LOWERING actually performs (verified per-fn,
    /// 2026-07-02), permissive on Unknown either side:
    /// - Bytes family: BytesView/BytesMut are runtime-identical
    ///   windows; readers accept all three (raw `_raw` siblings).
    /// - Str accepts StringView (unpack_view_if_needed at every
    ///   String-arg position).
    /// - Float accepts Int (math fns sitofp-coerce); a `U64` converts
    ///   by `Float(x)`, never at an argument.
    pub fn accepts(self, got: &Ty) -> bool {
        if matches!(got, Ty::Unknown) || self == SigTy::Any {
            return true;
        }
        match (self, got) {
            (
                SigTy::Bytes | SigTy::BytesMut,
                Ty::Prim(
                    PrimType::Bytes
                    | PrimType::BytesView
                    | PrimType::BytesMut,
                ),
            ) => true,
            (
                SigTy::Str,
                Ty::Prim(PrimType::String | PrimType::StringView),
            ) => true,
            (
                SigTy::Float,
                Ty::Prim(PrimType::Float | PrimType::Int),
            ) => true,
            // A `Decimal` parameter reads every scale: the lowering
            // takes the scale from the argument's type
            // (`std::decimal::format`, `to_float`).
            (SigTy::Decimal, Ty::Prim(PrimType::Decimal(_))) => true,
            _ => self.to_ty().assignable_from(got),
        }
    }
}

/// A function's signature: its row's `sig` column. `fallible`
/// carries the stdlib error type's NAME (users declare the shape
/// locally; resolve.rs's check_stdlib_error_shadowing validates it),
/// producing `Ty::Fallible { success: ret, payload: Named(name) }` so
/// `or` dispositions check the substitute/handler against the REAL
/// success type instead of Unknown.
#[derive(Debug, Clone, Copy)]
pub struct Sig {
    pub params: &'static [SigTy],
    pub ret: SigTy,
    pub fallible: Option<&'static str>,
}

/// Look up the signature for a full `std::...` path (segs including
/// the leading "std"). Any row answers, public or internal: an
/// internal row's signature still types a call the checker sees.
pub fn signature_for(segs: &[&str]) -> Option<&'static Sig> {
    row(segs).and_then(|f| f.sig.as_ref())
}

impl Sig {
    /// Type of a BARE (no `or`) call. A bare call of a fallible row is
    /// the bare-fallible law's error, and lowering has no bare form of
    /// one (F.40 phase 4, S5), so it types Unknown and the call reports
    /// that one error and no type mismatch, while `or` positions get the
    /// precise types via `or_types`: the call an `or` handles is typed
    /// `Fallible` from them, and the Or arm reads them (GH #2111).
    pub fn ret_ty(&self) -> Ty {
        match self.fallible {
            Some(_) => Ty::Unknown,
            None => self.ret.to_ty(),
        }
    }

    /// (success, payload) for `call() or ...` positions. None for
    /// non-fallible rows.
    pub fn or_types(&self) -> Option<(Ty, Ty)> {
        self.fallible.map(|err| {
            (self.ret.to_ty(), Ty::Named(err.to_string()))
        })
    }
}

/// R2/#265: one effect-class bitmask per stdlib fn — the leaf
/// lattice of the effect-assertion engine (`crate::callgraph`).
/// Const-constructible so the registry stays a static table.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EffectSet(pub u64);

impl EffectSet {
    pub const PURE: EffectSet = EffectSet(0);
    pub const SYSCALL: EffectSet = EffectSet(1 << 0);
    pub const BLOCK: EffectSet = EffectSet(1 << 1);
    pub const PUBLISH: EffectSet = EffectSet(1 << 2);
    pub const TIME: EffectSet = EffectSet(1 << 3);
    pub const ENTROPY: EffectSet = EffectSet(1 << 4);
    pub const ENV: EffectSet = EffectSet(1 << 5);
    pub const ALLOC: EffectSet = EffectSet(1 << 6);
    /// GH #436 follow-up: privileged use of confined secret material.
    /// Bits 7-9 sit below `BUILTIN_BITS`, so this costs no user
    /// capacity.
    pub const SECRET_USE: EffectSet = EffectSet(1 << 7);
    /// A write to fd 1 or 2. A sub-class of `SYSCALL`: no leaf carries
    /// it alone (`stdio_is_a_syscall` pins that), so every contract
    /// over `syscall` still sees it.
    pub const STDIO: EffectSet = EffectSet(1 << 8);
    /// Not yet classified (#265 step 4 turns the surface; until
    /// then queries must treat this as "may do anything").
    pub const UNCLASSIFIED: EffectSet = EffectSet(u64::MAX);

    pub const fn union(self, o: EffectSet) -> EffectSet {
        EffectSet(self.0 | o.0)
    }
    pub fn contains(self, o: EffectSet) -> bool {
        (self.0 & o.0) == o.0
    }
    pub fn is_unclassified(self) -> bool {
        self.0 == u64::MAX
    }
    /// What a declared set ADMITS: its classes and their sub-classes.
    /// A set naming `syscall` admits `stdio`, a kind of syscall, so a
    /// contract that allowed every syscall before `stdio` existed
    /// allows the same operations now.
    pub fn admitted(self) -> EffectSet {
        if self.contains(EffectSet::SYSCALL) {
            self.union(EffectSet::STDIO)
        } else {
            self
        }
    }
}

/// Who may call a stdlib function.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Visibility {
    /// A name user code may call: [`unknown_fn_error`] accepts it,
    /// [`effects_for`] classifies it, [`suggest`] offers it, the
    /// catalogue documents it.
    Public,
    /// Called only by the stdlib's own seeds, and invisible to
    /// [`unknown_fn_error`] (a call from user code is an unknown
    /// function), [`effects_for`], [`suggest`] and the catalogue: the
    /// paths a dispatcher has an arm for and the surface never listed.
    /// An internal row carries [`EffectSet::UNCLASSIFIED`], which no
    /// query reads.
    Internal,
}

/// How a stdlib function lowers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lower {
    /// Lowered natively: a dispatcher has an arm for it.
    Intrinsic(IntrinsicId),
    /// A Hale body in the stdlib seeds that a dispatcher arm calls by
    /// name (`lower_user_fn_call("__md_to_html", ..)`). Not a rename: a
    /// rename enters the call graph, and the body's effects would then
    /// be inferred rather than read from the row.
    HaleBody(&'static str),
    /// An overload on the first argument: one Hale body per receiver
    /// type, each pair `(type name, body)` naming the receiver's mangled
    /// type (`__StdHttpRequest`) and the body that serves it. Lowering
    /// lowers the receiver once and calls the body its type picks.
    HaleBodyByReceiver(&'static [(&'static str, &'static str)]),
    /// Reached through `hale_stdlib::PATH_RENAMES` by the dispatchers'
    /// fallback.
    Renamed,
    /// No way to lower it today: lowering answers "not implemented".
    Unlowered,
}

/// One stdlib function: what it is, and how it lowers.
#[derive(Debug, Clone, Copy)]
pub struct StdFn {
    pub name: &'static str,
    pub visibility: Visibility,
    /// R2/#265: the leaf effect class the effect assertions query.
    pub effects: EffectSet,
    /// `None`: the function has no signature row; the checker types
    /// its call `Unknown`.
    pub sig: Option<Sig>,
    pub lower: Lower,
}

impl StdFn {
    pub fn is_public(&self) -> bool {
        self.visibility == Visibility::Public
    }
}

/// One namespace's accepted surface.
pub struct NsSurface {
    /// Path segments after `std` identifying the namespace
    /// (e.g. `["io", "fs"]` for `std::io::fs`). Longest match wins,
    /// so `std::io::fs` shadows a hypothetical `std::io` table for
    /// three-segment paths.
    pub ns: &'static [&'static str],
    /// The namespace's functions, public and internal. A reader of
    /// the user-facing surface walks [`NsSurface::public`].
    pub fns: &'static [StdFn],
    /// Prefixes the dispatch accepts open-endedly (rare). A name
    /// starting with one of these passes without being listed.
    pub open_prefixes: &'static [&'static str],
}

impl NsSurface {
    /// The functions user code may call, in table order.
    pub fn public(&self) -> impl Iterator<Item = &'static StdFn> {
        self.fns.iter().filter(|f| f.is_public())
    }
}

/// The row for a full `std::...` path (segs including the leading
/// "std"), public or internal.
pub fn row(segs: &[&str]) -> Option<&'static StdFn> {
    let (name, ns) = segs.split_last()?;
    if ns.first() != Some(&"std") {
        return None;
    }
    SURFACES.iter().find(|s| s.ns == &ns[1..])?.fns.iter().find(|f| f.name == *name)
}

/// Every row with its namespace, in table order.
pub fn rows() -> impl Iterator<Item = (&'static NsSurface, &'static StdFn)> {
    SURFACES.iter().flat_map(|s| s.fns.iter().map(move |f| (s, f)))
}

/// Locus/type paths that appear in path position but are NOT fn
/// calls (`std::io::file::File { ... }` etc.) — never flagged.
pub const LOCUS_PATHS: &[&[&str]] = &[
    &["std", "bus", "Adapter"],
    // R2 parity: the event-driven datagram ingest handle is a
    // LOCUS (`std::io::udp::Reader { addr, port, cap }`), not a
    // path-call — it was missing from this list, so the parity
    // check saw it as an unregistered lowered path.
    &["std", "io", "udp", "Reader"],
    &["std", "bytes", "BytesBuilder"],
    &["std", "cli", "Resolver"],
    // the incremental SHA-256 (crypto.hl)
    &["std", "crypto", "Sha256"],
    // the post-quantum surface's types (crypto_pqc.hl, F.67, appended on demand)
    &["std", "crypto", "Profile"],
    &["std", "crypto", "mldsa", "ParamSet"],
    &["std", "crypto", "mldsa", "SigningKey"],
    &["std", "crypto", "mlkem", "DecapsKey"],
    &["std", "crypto", "mlkem", "ParamSet"],
    &["std", "crypto", "mlkem", "SharedSecret"],
    // spec/crypto.md's hybrids' sealed keys (crypto_hybrid.hl)
    &["std", "crypto", "hybrid", "ed25519_mldsa65", "SigningKey"],
    &["std", "crypto", "hybrid", "x25519_mlkem768", "DecapsKey"],
    // SLH-DSA's (crypto_slhdsa.hl, appended on demand)
    &["std", "crypto", "slhdsa", "ParamSet"],
    &["std", "crypto", "slhdsa", "SigningKey"],
    // spec/crypto.md's sealed values (crypto_monocypher.hl, appended on
    // demand): a shared secret, an
    // X25519 secret key and an XChaCha20-Poly1305 key
    &["std", "crypto", "SharedSecret"],
    &["std", "crypto", "aead", "xchacha20poly1305", "Key"],
    &["std", "crypto", "x25519", "SecretKey"],
    &["std", "http", "Client"],
    &["std", "bus", "UnixTransport"],
    &["std", "http", "ClientRequest"],
    &["std", "http", "ClientResponse"],
    &["std", "http", "Context"],
    &["std", "http", "HttpError"],
    &["std", "http", "Url"],
    &["std", "http", "Handler"],
    &["std", "http", "Middleware"],
    &["std", "http", "NotFound404"],
    &["std", "http", "Request"],
    &["std", "http", "Responder"],
    &["std", "http", "Response"],
    &["std", "http", "RouteEntry"],
    &["std", "http", "RouteHandler"],
    &["std", "http", "RouteParams"],
    &["std", "http", "Router"],
    &["std", "http", "Server"],
    // a streamed response body (http.hl, 2026-10-17)
    &["std", "http", "BodyWriter"],
    &["std", "http", "SseEvent"],
    &["std", "http", "SseWriter"],
    // a response body read as it arrives (http_client.hl, 2026-10-21)
    &["std", "http", "BodyReader"],
    &["std", "http", "SseReader"],
    &["std", "io", "MirrorRing"],
    &["std", "io", "file", "File"],
    // R7: the HTTP/2 server's loci and its two messages (io_h2.hl)
    &["std", "io", "h2", "Cmd"],
    &["std", "io", "h2", "Conn"],
    &["std", "io", "h2", "Event"],
    &["std", "io", "h2", "Listener"],
    &["std", "io", "tcp", "Acceptor"],
    &["std", "io", "tcp", "Accepted"],
    &["std", "io", "tcp", "ConnHandler"],
    &["std", "io", "tcp", "Connections"],
    &["std", "io", "tcp", "Listener"],
    &["std", "io", "tcp", "LogEvent"],
    &["std", "io", "tcp", "Stream"],
    &["std", "iter", "Lines"],
    &["std", "json", "ArrayIter"],
    &["std", "json", "ArrayIterSpan"],
    &["std", "json", "Builder"],
    &["std", "json", "JsonFieldRange"],
    &["std", "json", "JsonString"],
    &["std", "json", "ObjectIterSpan"],
    &["std", "lang", "Lang"],
    &["std", "lang", "Morpheme"],
    &["std", "log", "ConsoleSink"],
    &["std", "log", "FileSink"],
    &["std", "log", "LogEvent"],
    &["std", "log", "Logger"],
    &["std", "log", "StdoutSink"],
    &["std", "metrics", "Counter"],
    &["std", "metrics", "Endpoint"],
    &["std", "metrics", "Gauge"],
    &["std", "metrics", "Histogram"],
    &["std", "metrics", "HistogramData"],
    &["std", "metrics", "HistogramList"],
    &["std", "metrics", "Labels"],
    &["std", "metrics", "MetricEntry"],
    &["std", "metrics", "MetricMap"],
    &["std", "metrics", "Registry"],
    &["std", "name", "Convention"],
    &["std", "secret", "Credential"],
    &["std", "secret", "Signer"],
    &["std", "process", "Child"],
    &["std", "rand", "Rng"],
    &["std", "process", "ProcessOutput"],
    &["std", "process", "SpawnOptions"],
    &["std", "source", "Walk"],
    &["std", "str", "ByteView"],
    &["std", "str", "ParseError"],
    &["std", "tagged", "Accumulator"],
    &["std", "term", "RawMode"],
    &["std", "term", "TermSize"],
    &["std", "text", "FileSink"],
    &["std", "text", "Sink"],
    &["std", "text", "StdoutSink"],
    &["std", "text", "StringSink"],
    &["std", "yaml", "Builder"],
    &["std", "yaml", "Reader"],
];

// The row constructors. A row reads
//
//     row!("parse_int", PURE, [Str] -> Int ! "ParseError", Intrinsic(StrParseInt)),
//
// — name, effect classes (`SYSCALL | BLOCK`), signature, lowering —
// and an internal one drops the effect column:
//
//     internal!("__note_pass", _, Intrinsic(TestNotePassRaw)),
//
// The signature is `_` when the function has none (its call types
// `Unknown`), else the parameters, the success type and, after `!`, the
// stdlib error type's name when the function is fallible. Its rows were
// filled from the per-function lowering verification (each lowering
// fn's arg-count checks + type coercions read directly, cross-checked
// against spec/stdlib.md); UNCERTAIN signatures are EXCLUDED, not
// guessed (M3 stage 2, 2026-07-02). Since F.40 phase 4, S6 every public
// row has the signature its lowering enforces, save a rename (the check
// types its call against the Hale body's own signature) and the few
// whose comment says why they have none.
//
// GH #771: a type slot is a bare `SigTy` variant (`Str`, `Int`) OR
// `Named("__JsonString")` — the tuple variant, written the way the
// enum spells it. Both positions take both forms, so the rows for
// struct-returning helpers read like every other row:
//
//     row!("string_field", PURE, [Str, Str] -> Named("__JsonString"), HaleBody("__json_string_field")),
//
// The name is the MANGLED one, because that is the one the checker
// sees: `resolve_type_expr` puts a user's `std::json::JsonString`
// through `hale_stdlib::PATH_RENAMES` and the stdlib's own `type`
// declaration IS `__JsonString`, so the two meet at the mangled
// spelling and unify. (Diagnostics demangle it back — a wrong field
// reads `no field `knd` on `std::json::JsonString``.) A typo here
// would silently mean "some nominal type nobody declared", so
// `crates/hale-types/tests/stdlib_named_returns.rs` pins every
// `Named` name in this table against `PATH_RENAMES`.
//
// The unclassified-default row constructor `f(name)` used to live
// here. It is gone because nothing calls it: every public row is
// classified (#265 phase 2 finished the sweep). Its absence is a small
// enforcement — adding an unclassified row now means deliberately
// reintroducing a constructor for one.
macro_rules! row {
    ($name:literal, $($eff:ident)|+, $sig:tt $(-> $ret:ident $(($rn:literal))? $(! $err:literal)?)?, $($lower:tt)+) => {
        StdFn {
            name: $name,
            visibility: Visibility::Public,
            effects: EffectSet($(EffectSet::$eff.0)|+),
            sig: sig!($sig $(-> $ret $(($rn))? $(! $err)?)?),
            lower: lower!($($lower)+),
        }
    };
}

macro_rules! internal {
    ($name:literal, $sig:tt $(-> $ret:ident $(($rn:literal))? $(! $err:literal)?)?, $($lower:tt)+) => {
        StdFn {
            name: $name,
            visibility: Visibility::Internal,
            effects: EffectSet::UNCLASSIFIED,
            sig: sig!($sig $(-> $ret $(($rn))? $(! $err)?)?),
            lower: lower!($($lower)+),
        }
    };
}

macro_rules! sig {
    (_) => {
        None
    };
    ([$($p:ident $(($pn:literal))?),*] -> $ret:ident $(($rn:literal))? $(! $err:literal)?) => {
        Some(Sig {
            params: &[$(SigTy::$p $(($pn))?),*],
            ret: SigTy::$ret $(($rn))?,
            fallible: fallible!($($err)?),
        })
    };
}

macro_rules! fallible {
    () => {
        None
    };
    ($err:literal) => {
        Some($err)
    };
}

macro_rules! lower {
    (Intrinsic($id:ident)) => {
        Lower::Intrinsic(IntrinsicId::$id)
    };
    (HaleBody($body:literal)) => {
        Lower::HaleBody($body)
    };
    (HaleBodyByReceiver([$(($ty:literal, $body:literal)),+ $(,)?])) => {
        Lower::HaleBodyByReceiver(&[$(($ty, $body)),+])
    };
    (Renamed) => {
        Lower::Renamed
    };
    (Unlowered) => {
        Lower::Unlowered
    };
}

// Table policy: entries are the UNION of the codegen dispatch (the
// truth — mechanically extracted from the ["std", ...] slice
// patterns across codegen.rs, channels/mod.rs, and stdlib/*.rs)
// and spec/stdlib.md. Including a name the dispatch rejects is
// free (no typo detection for it); OMITTING a dispatched name
// causes a false compile error on valid code. Namespaces whose
// dispatch matches non-literally (std::io::sockopt constants,
// std::io::mirror, std::shm, std::ts) are deliberately NOT tabled
// — they keep the permissive Unknown behavior. Regenerate with
// the extraction described in notes/typecheck-m3.md stage 1.
//
// Every path a dispatcher has an arm for has a row here: those the
// surface never listed are `internal!` rows, after their namespace's
// public ones. A row's last column says how it lowers, and
// `crates/hale-codegen/tests/stdlib_registry_parity.rs` holds that
// column to the dispatchers and to `PATH_RENAMES`.
pub const SURFACES: &[NsSurface] = &[
    // #353: linear-time regex. Pure — the engine allocates nothing on
    // the match path beyond fixed state lists sized from the pattern,
    // so a match is countable against a budget.
    NsSurface {
        ns: &["regex"],
        fns: &[
            row!("matches", PURE, [Str, Str] -> Bool, Intrinsic(RegexMatches)),
            row!("find", PURE, [Str, Str] -> Int, Intrinsic(RegexFind)),
            row!("valid", PURE, [Str] -> Bool, Intrinsic(RegexValid)),
        ],
        open_prefixes: &[],
    },
    NsSurface {
        ns: &["bus"],
        fns: &[
            row!("__local_dispatch", PUBLISH, [Str, Bytes] -> Int, Intrinsic(BusLocalDispatchRaw)),
            // GH #233: the unix transports' lifecycle primitives, called
            // by `__StdBusUnixConnectTransport` / `__StdBusUnixListenTransport`.
            internal!("__binding_fail", [Str, Str] -> Unit, Intrinsic(BusBindingFailRaw)),
            internal!("__transport_realize", [Str, Str, Int] -> Int, Intrinsic(BusTransportRealizeRaw)),
            internal!("__transport_reclaim", [Int] -> Unit, Intrinsic(BusTransportReclaimRaw)),
            internal!("__transport_spawn_server", [Int] -> Int, Intrinsic(BusTransportSpawnServerRaw)),
        ],
        open_prefixes: &[],
    },
    // The `std::io::MirrorRing` locus's backing primitives. Internal
    // (`__`-prefixed, not a user-facing surface) but still frontier
    // LEAVES — `mirror_ring.hl` calls them, so an effect assertion
    // reaching a MirrorRing method reaches these. An unregistered
    // namespace is invisible to classification, which is the hole
    // this whole pass exists to close; "internal" is not a reason to
    // leave a leaf unclassified.
    NsSurface {
        ns: &["io", "mirror"],
        fns: &[
            // Double-mmap setup and teardown: mmap/munmap.
            // `__new` and `__recv_into` count their arguments. The other
            // seven's helper reads the arguments it needs without counting
            // them; their signatures are the count and types it reads, so
            // the check refuses the extra arguments lowering ignored (F.40
            // phase 4, S6's ruling).
            row!("__new", SYSCALL, [Int] -> Int, Intrinsic(IoMirrorNewRaw)),
            row!("__free", SYSCALL, [Int] -> Int, Intrinsic(IoMirrorFreeRaw)),
            // Datagram read straight into the ring.
            row!("__recv_into", SYSCALL, [Int, Int, Int] -> Int, Intrinsic(IoMirrorRecvIntoRaw)),
            // Cursor arithmetic over an already-mapped region.
            row!("__commit", PURE, [Int, Int] -> Int, Intrinsic(IoMirrorCommitRaw)),
            row!("__consume", PURE, [Int, Int] -> Int, Intrinsic(IoMirrorConsumeRaw)),
            row!("__readable", PURE, [Int] -> BytesMut, Intrinsic(IoMirrorReadableRaw)),
            row!("__writable", PURE, [Int] -> BytesMut, Intrinsic(IoMirrorWritableRaw)),
            row!("__len", PURE, [Int] -> Int, Intrinsic(IoMirrorLenRaw)),
            row!("__capacity", PURE, [Int] -> Int, Intrinsic(IoMirrorCapacityRaw)),
        ],
        open_prefixes: &[],
    },
    NsSurface {
        ns: &["bytes"],
        fns: &[
            row!("__is_alloc_fail", PURE, [Bytes] -> Int, Intrinsic(BytesIsAllocFailRaw)),
            // std::bytes — reads accept Bytes/BytesView/BytesMut; writes
            // require a BytesMut window (accepts() stays permissive on the
            // family, favoring no-false-error over full strictness).
            row!("at", PURE, [Bytes, Int] -> Int ! "IndexError", Intrinsic(BytesAt)),
            row!("clone", PURE, [Bytes] -> Bytes, Intrinsic(BytesClone)),
            row!("concat", PURE, [Bytes, Bytes] -> Bytes, Intrinsic(BytesConcat)),
            row!("find_byte", PURE, [Bytes, Int, Int] -> Int, Intrinsic(BytesFindByte)),
            row!("from_int", PURE, [Int] -> Bytes, Intrinsic(BytesFromInt)),
            row!("from_string", PURE, [Str] -> Bytes, Intrinsic(BytesFromString)),
            row!("read_f32_le", PURE, [Bytes, Int] -> Float ! "IndexError", Intrinsic(BytesReadF32Le)),
            row!("read_f64_be", PURE, [Bytes, Int] -> Float ! "IndexError", Intrinsic(BytesReadF64Be)),
            row!("read_f64_le", PURE, [Bytes, Int] -> Float ! "IndexError", Intrinsic(BytesReadF64Le)),
            row!("read_i16_be", PURE, [Bytes, Int] -> Int ! "IndexError", Intrinsic(BytesReadI16Be)),
            row!("read_i16_le", PURE, [Bytes, Int] -> Int ! "IndexError", Intrinsic(BytesReadI16Le)),
            row!("read_i32_be", PURE, [Bytes, Int] -> Int ! "IndexError", Intrinsic(BytesReadI32Be)),
            row!("read_i32_le", PURE, [Bytes, Int] -> Int ! "IndexError", Intrinsic(BytesReadI32Le)),
            row!("read_i64_be", PURE, [Bytes, Int] -> Int ! "IndexError", Intrinsic(BytesReadI64Be)),
            row!("read_i64_le", PURE, [Bytes, Int] -> Int ! "IndexError", Intrinsic(BytesReadI64Le)),
            row!("read_i8", PURE, [Bytes, Int] -> Int ! "IndexError", Intrinsic(BytesReadI8)),
            row!("read_u16_be", PURE, [Bytes, Int] -> Int ! "IndexError", Intrinsic(BytesReadU16Be)),
            row!("read_u16_le", PURE, [Bytes, Int] -> Int ! "IndexError", Intrinsic(BytesReadU16Le)),
            row!("read_u32_be", PURE, [Bytes, Int] -> Int ! "IndexError", Intrinsic(BytesReadU32Be)),
            row!("read_u32_le", PURE, [Bytes, Int] -> Int ! "IndexError", Intrinsic(BytesReadU32Le)),
            row!("read_u64_be", PURE, [Bytes, Int] -> Int ! "IndexError", Intrinsic(BytesReadU64Be)),
            row!("read_u64_le", PURE, [Bytes, Int] -> Int ! "IndexError", Intrinsic(BytesReadU64Le)),
            row!("read_u8", PURE, [Bytes, Int] -> Int ! "IndexError", Intrinsic(BytesReadU8)),
            row!("slice", PURE, [Bytes, Int, Int] -> Bytes, Intrinsic(BytesSlice)),
            row!("write_f32_le", PURE, [BytesMut, Int, Float] -> Int ! "IndexError", Intrinsic(BytesWriteF32Le)),
            row!("write_f64_be", PURE, [BytesMut, Int, Float] -> Int ! "IndexError", Intrinsic(BytesWriteF64Be)),
            row!("write_f64_le", PURE, [BytesMut, Int, Float] -> Int ! "IndexError", Intrinsic(BytesWriteF64Le)),
            row!("write_i16_be", PURE, [BytesMut, Int, Int] -> Int ! "IndexError", Intrinsic(BytesWriteI16Be)),
            row!("write_i16_le", PURE, [BytesMut, Int, Int] -> Int ! "IndexError", Intrinsic(BytesWriteI16Le)),
            row!("write_i32_be", PURE, [BytesMut, Int, Int] -> Int ! "IndexError", Intrinsic(BytesWriteI32Be)),
            row!("write_i32_le", PURE, [BytesMut, Int, Int] -> Int ! "IndexError", Intrinsic(BytesWriteI32Le)),
            row!("write_i64_be", PURE, [BytesMut, Int, Int] -> Int ! "IndexError", Intrinsic(BytesWriteI64Be)),
            row!("write_i64_le", PURE, [BytesMut, Int, Int] -> Int ! "IndexError", Intrinsic(BytesWriteI64Le)),
            row!("write_i8", PURE, [BytesMut, Int, Int] -> Int ! "IndexError", Intrinsic(BytesWriteI8)),
            row!("write_u16_be", PURE, [BytesMut, Int, Int] -> Int ! "IndexError", Intrinsic(BytesWriteU16Be)),
            row!("write_u16_le", PURE, [BytesMut, Int, Int] -> Int ! "IndexError", Intrinsic(BytesWriteU16Le)),
            row!("write_u32_be", PURE, [BytesMut, Int, Int] -> Int ! "IndexError", Intrinsic(BytesWriteU32Be)),
            row!("write_u32_le", PURE, [BytesMut, Int, Int] -> Int ! "IndexError", Intrinsic(BytesWriteU32Le)),
            row!("write_u64_be", PURE, [BytesMut, Int, Int] -> Int ! "IndexError", Intrinsic(BytesWriteU64Be)),
            row!("write_u64_le", PURE, [BytesMut, Int, Int] -> Int ! "IndexError", Intrinsic(BytesWriteU64Le)),
            row!("write_u8", PURE, [BytesMut, Int, Int] -> Int ! "IndexError", Intrinsic(BytesWriteU8)),
        ],
        open_prefixes: &[],
    },
    NsSurface {
        ns: &["bytes", "builder"],
        fns: &[
            // The `BytesBuilder` locus's primitives (F.40 phase 4, S6: the
            // signatures their helpers enforce). The handle is the C
            // builder's pointer as an Int; `__text_view` and `__view`
            // return a StringView and a BytesView over its buffer.
            row!("__append", PURE, [Int, Bytes] -> Int, Intrinsic(BytesBuilderAppendRaw)),
            row!("__append_f32", PURE, [Int, Float, Int] -> Int, Intrinsic(BytesBuilderAppendF32Raw)),
            row!("__append_f64", PURE, [Int, Float, Int] -> Int, Intrinsic(BytesBuilderAppendF64Raw)),
            row!("__append_pad", PURE, [Int, Int] -> Int, Intrinsic(BytesBuilderAppendPadRaw)),
            row!("__append_scalar", PURE, [Int, Int, Int, Int] -> Int, Intrinsic(BytesBuilderAppendScalarRaw)),
            row!("__append_slice", PURE, [Int, Bytes, Int, Int] -> Int, Intrinsic(BytesBuilderAppendSliceRaw)),
            row!("__append_str", PURE, [Int, Str] -> Int, Intrinsic(BytesBuilderAppendStrRaw)),
            row!("__clear", PURE, [Int] -> Int, Intrinsic(BytesBuilderClearRaw)),
            row!("__finish", PURE, [Int] -> Bytes, Intrinsic(BytesBuilderFinishRaw)),
            row!("__free", PURE, [Int] -> Int, Intrinsic(BytesBuilderFreeRaw)),
            row!("__len", PURE, [Int] -> Int, Intrinsic(BytesBuilderLenRaw)),
            row!("__new", PURE, [Int] -> Int, Intrinsic(BytesBuilderNewRaw)),
            row!("__shift_front", PURE, [Int, Int] -> Int, Intrinsic(BytesBuilderShiftFrontRaw)),
            row!("__snapshot", PURE, [Int] -> Bytes, Intrinsic(BytesBuilderSnapshotRaw)),
            row!("__truncate", PURE, [Int, Int] -> Int, Intrinsic(BytesBuilderTruncateRaw)),
            row!("__text_view", PURE, [Int] -> StrView, Intrinsic(BytesBuilderTextViewRaw)),
            row!("__view", PURE, [Int] -> BytesView, Intrinsic(BytesBuilderViewRaw)),
            row!("__xor_mask_into", PURE, [Int, Bytes, Int] -> Int, Intrinsic(BytesBuilderXorMaskIntoRaw)),
        ],
        open_prefixes: &[],
    },
    NsSurface {
        ns: &["tar"],
        fns: &[
            // std::tar (GH #254): one-shot ustar over Bytes. Read side is
            // indexed (list-then-extract shape); write side is append-style
            // (start from empty Bytes, pack entries, finish appends the
            // terminating zero blocks).
            row!("entries", PURE, [Bytes] -> Int ! "IoError", Intrinsic(TarEntries)),
            row!("entry_data", PURE, [Bytes, Int] -> Bytes ! "IoError", Intrinsic(TarEntryData)),
            row!("entry_name", PURE, [Bytes, Int] -> Str ! "IoError", Intrinsic(TarEntryName)),
            row!("entry_size", PURE, [Bytes, Int] -> Int ! "IoError", Intrinsic(TarEntrySize)),
            row!("entry_type", PURE, [Bytes, Int] -> Str ! "IoError", Intrinsic(TarEntryType)),
            row!("finish", PURE, [Bytes] -> Bytes ! "IoError", Intrinsic(TarFinish)),
            row!("pack", PURE, [Bytes, Str, Bytes] -> Bytes ! "IoError", Intrinsic(TarPack)),
            row!("pack_dir", PURE, [Bytes, Str] -> Bytes ! "IoError", Intrinsic(TarPackDir)),
        ],
        open_prefixes: &[],
    },
    NsSurface {
        ns: &["compress"],
        fns: &[
            row!("gunzip", PURE, [Bytes] -> Bytes ! "IoError", Intrinsic(CompressGunzip)),
            // std::compress (GH #254): one-shot Bytes -> Bytes. gzip pair
            // rides zlib (-lz, universal); zstd pair dlopens libzstd at
            // first use — on a machine without it the call fails
            // kind="not_found" rather than the program failing to link.
            row!("gzip", PURE, [Bytes] -> Bytes ! "IoError", Intrinsic(CompressGzip)),
            row!("unzstd", PURE, [Bytes] -> Bytes ! "IoError", Intrinsic(CompressUnzstd)),
            row!("zstd", PURE, [Bytes] -> Bytes ! "IoError", Intrinsic(CompressZstd)),
        ],
        open_prefixes: &[],
    },
    NsSurface {
        ns: &["crypto"],
        fns: &[
            // spec/crypto.md: XChaCha20-Poly1305, BLAKE2b, Argon2id and
            // X25519 over Monocypher (`lotus_monocypher.c`), Bytes in and
            // Bytes out, an empty result for a refused input (the AEAD
            // open's first byte is its status). The surface is the Hale
            // bodies in `crypto_monocypher.hl`, appended only to a program
            // that names one (the `Renamed` rows here and under
            // `crypto::x25519` / `crypto::aead::xchacha20poly1305`), which
            // check every input and name every refusal; HKDF-SHA256 is a
            // body over `hmac_sha256`.
            row!("__argon2id", PURE, [Bytes, Bytes, Bytes, Bytes, Bytes] -> Bytes, Intrinsic(CryptoArgon2idRaw)),
            row!("__blake2b", PURE, [Bytes, Bytes, Bytes] -> Bytes, Intrinsic(CryptoBlake2bRaw)),
            row!("__x25519", PURE, [Bytes, Bytes] -> Bytes, Intrinsic(CryptoX25519Raw)),
            row!("__x25519_public_key", PURE, [Bytes] -> Bytes, Intrinsic(CryptoX25519PublicKeyRaw)),
            row!("__xchacha20poly1305_open", PURE, [Bytes, Bytes, Bytes, Bytes] -> Bytes, Intrinsic(CryptoXchacha20poly1305OpenRaw)),
            row!("__xchacha20poly1305_seal", PURE, [Bytes, Bytes, Bytes, Bytes] -> Bytes, Intrinsic(CryptoXchacha20poly1305SealRaw)),
            row!("argon2id", PURE, _, Renamed),
            row!("argon2id_with", PURE, _, Renamed),
            row!("blake2b", PURE, _, Renamed),
            row!("blake2b_keyed", PURE, _, Renamed),
            row!("constant_time_eq", PURE, _, Renamed),
            row!("crc32", PURE, [Bytes] -> Int, Intrinsic(CryptoCrc32)),
            // One mode, fallible (F.40 phase 4, S5): the bare form that
            // answered an empty Bytes on a bad key is gone.
            row!("ecdsa_p256_sign", PURE, [Bytes, Bytes] -> Bytes ! "CryptoError", Intrinsic(CryptoEcdsaP256Sign)),
            row!("ecdsa_p256_verify", PURE, [Bytes, Bytes, Bytes] -> Bool, Intrinsic(CryptoEcdsaP256Verify)),
            // Ed25519, RFC 8032 (Monocypher, vendored; pure computation,
            // sans-I/O). The key pair is a Hale body (`crypto.hl`) over the
            // public-key primitive, since a pair is a tuple no row's
            // signature states; signing refuses a malformed secret key.
            row!("__ed25519_public_key", PURE, [Bytes] -> Bytes, Intrinsic(CryptoEd25519PublicKeyRaw)),
            row!("ed25519_keypair", PURE, _, Renamed),
            row!("ed25519_sign", PURE, [Bytes, Bytes] -> Bytes ! "CryptoError", Intrinsic(CryptoEd25519Sign)),
            row!("ed25519_verify", PURE, [Bytes, Bytes, Bytes] -> Bool, Intrinsic(CryptoEd25519Verify)),
            row!("hkdf_sha256", PURE, _, Renamed),
            row!("hkdf_sha256_expand", PURE, _, Renamed),
            row!("hkdf_sha256_extract", PURE, _, Renamed),
            row!("hmac_sha256", PURE, [Bytes, Bytes] -> Bytes, Intrinsic(CryptoHmacSha256)),
            row!("hmac_sha384", PURE, [Bytes, Bytes] -> Bytes, Intrinsic(CryptoHmacSha384)),
            row!("hmac_sha512", PURE, [Bytes, Bytes] -> Bytes, Intrinsic(CryptoHmacSha512)),
            // Keccak-256 with Keccak's own 0x01 padding (Ethereum's
            // keccak256), not SHA3-256; hand-rolled in lotus_arena.c.
            row!("keccak256", PURE, [Bytes] -> Bytes, Intrinsic(CryptoKeccak256)),
            // RSA-PSS over SHA-256, MGF1-SHA256, a 32-byte salt (GH #1929;
            // OpenSSL, lotus_tls.c): signing refuses a key it cannot read.
            row!("rsa_pss_sha256_sign", PURE, [Bytes, Bytes] -> Bytes ! "CryptoError", Intrinsic(CryptoRsaPssSha256Sign)),
            row!("rsa_pss_sha256_verify", PURE, [Bytes, Bytes, Bytes] -> Bool, Intrinsic(CryptoRsaPssSha256Verify)),
            // secp256k1 ECDSA over a 32-byte digest (GH #1929; OpenSSL's
            // curve arithmetic, RFC 6979 nonces and the recovery id in
            // lotus_tls.c). The raw primitives answer the result or a
            // one-byte failure code, which the Hale bodies (`crypto.hl`)
            // turn into a CryptoError; a signature is a tuple no row's
            // signature states.
            row!("__secp256k1_public_key", PURE, [Bytes] -> Bytes, Intrinsic(CryptoSecp256k1PublicKeyRaw)),
            row!("__secp256k1_recover", PURE, [Bytes, Bytes, Bytes, Int] -> Bytes, Intrinsic(CryptoSecp256k1RecoverRaw)),
            row!("__secp256k1_sign", PURE, [Bytes, Bytes] -> Bytes, Intrinsic(CryptoSecp256k1SignRaw)),
            row!("secp256k1_public_key", PURE, _, Renamed),
            row!("secp256k1_recover", PURE, _, Renamed),
            row!("secp256k1_sign", PURE, _, Renamed),
            row!("secp256k1_verify", PURE, [Bytes, Bytes, Bytes] -> Bool, Intrinsic(CryptoSecp256k1Verify)),
            row!("sha1", PURE, [Bytes] -> Bytes, Intrinsic(CryptoSha1)),
            row!("sha256", PURE, [Bytes] -> Bytes, Intrinsic(CryptoSha256)),
            // SHA-256 without the whole input in memory: the file read in
            // fixed-size blocks, and the `Sha256` locus's primitives (the
            // C context's pointer as an Int, the BytesBuilder convention).
            // One core with `sha256` (lotus_arena.c).
            row!("sha256_file", SYSCALL, [Str] -> Bytes ! "IoError", Intrinsic(CryptoSha256File)),
            row!("__sha256_finish", PURE, [Int] -> Bytes, Intrinsic(CryptoSha256FinishRaw)),
            row!("__sha256_free", PURE, [Int] -> Int, Intrinsic(CryptoSha256FreeRaw)),
            row!("__sha256_new", PURE, [] -> Int, Intrinsic(CryptoSha256NewRaw)),
            row!("__sha256_update", PURE, [Int, Bytes] -> Int, Intrinsic(CryptoSha256UpdateRaw)),
            row!("sha512", PURE, [Bytes] -> Bytes, Intrinsic(CryptoSha512)),
            // ML-KEM (FIPS 203) and ML-DSA (FIPS 204), PQClean in the
            // runtime (F.67): the parameter set as its number (512 / 768 /
            // 1024, 44 / 65 / 87), Bytes in and Bytes out, an empty
            // result for a refused input. Pure: no entropy inside — the
            // Hale bodies (`crypto_pqc.hl`, appended to a program that
            // names one) draw it and pass it in.
            row!("__mldsa_keygen", PURE, [Bytes, Bytes] -> Bytes, Intrinsic(CryptoMldsaKeygenRaw)),
            row!("__mldsa_sign", PURE, [Bytes, Bytes, Bytes, Bytes, Bytes] -> Bytes, Intrinsic(CryptoMldsaSignRaw)),
            row!("__mldsa_verify", PURE, [Bytes, Bytes, Bytes, Bytes, Bytes] -> Bytes, Intrinsic(CryptoMldsaVerifyRaw)),
            row!("__mlkem_decaps", PURE, [Bytes, Bytes, Bytes] -> Bytes, Intrinsic(CryptoMlkemDecapsRaw)),
            row!("__mlkem_encaps", PURE, [Bytes, Bytes, Bytes] -> Bytes, Intrinsic(CryptoMlkemEncapsRaw)),
            row!("__mlkem_keygen", PURE, [Bytes, Bytes] -> Bytes, Intrinsic(CryptoMlkemKeygenRaw)),
            // SLH-DSA (FIPS 205), slhdsa-c in the runtime: the parameter
            // set as FIPS 205 Table 2's SHA2 row (1 128s, 2 128f, 5 256s),
            // Bytes in and Bytes out as ML-DSA's; the Hale bodies
            // (`crypto_slhdsa.hl`, appended to a program that names
            // `std::crypto::slhdsa`) draw the randomness.
            row!("__slhdsa_keygen", PURE, [Bytes, Bytes] -> Bytes, Intrinsic(CryptoSlhdsaKeygenRaw)),
            row!("__slhdsa_sign", PURE, [Bytes, Bytes, Bytes, Bytes, Bytes] -> Bytes, Intrinsic(CryptoSlhdsaSignRaw)),
            row!("__slhdsa_verify", PURE, [Bytes, Bytes, Bytes, Bytes, Bytes] -> Bytes, Intrinsic(CryptoSlhdsaVerifyRaw)),
        ],
        open_prefixes: &[],
    },
    // `std::crypto::Profile::default()`: a function under the enum's path
    // (its variants are values by that path, `std::crypto::Profile::Nist`).
    NsSurface {
        ns: &["crypto", "Profile"],
        fns: &[row!("default", PURE, _, Renamed)],
        open_prefixes: &[],
    },
    NsSurface {
        ns: &["crypto", "mldsa"],
        fns: &[
            row!("for_profile", PURE, _, Renamed),
            row!("keygen", ENTROPY | SYSCALL, _, Renamed),
            row!("keygen_from_seed", PURE, _, Renamed),
            row!("sign", ENTROPY | SYSCALL, _, Renamed),
            row!("sign_from_seed", PURE, _, Renamed),
            row!("verify", PURE, _, Renamed),
        ],
        open_prefixes: &[],
    },
    NsSurface {
        ns: &["crypto", "mlkem"],
        fns: &[
            row!("decaps", PURE, _, Renamed),
            row!("encaps", ENTROPY | SYSCALL, _, Renamed),
            row!("encaps_from_seed", PURE, _, Renamed),
            row!("for_profile", PURE, _, Renamed),
            row!("keygen", ENTROPY | SYSCALL, _, Renamed),
            row!("keygen_from_seed", PURE, _, Renamed),
        ],
        open_prefixes: &[],
    },
    NsSurface {
        ns: &["crypto", "slhdsa"],
        fns: &[
            row!("keygen", ENTROPY | SYSCALL, _, Renamed),
            row!("keygen_from_seed", PURE, _, Renamed),
            row!("sign", ENTROPY | SYSCALL, _, Renamed),
            row!("sign_from_seed", PURE, _, Renamed),
            row!("verify", PURE, _, Renamed),
        ],
        open_prefixes: &[],
    },
    // spec/crypto.md § Hybrids (crypto_hybrid.hl): RFC 10024's
    // X25519MLKEM768 and the Ed25519 + ML-DSA-65 composite, each with its
    // sealed key. The plain forms draw from `std::os::getrandom`.
    NsSurface {
        ns: &["crypto", "hybrid", "ed25519_mldsa65"],
        fns: &[
            row!("keygen", ENTROPY | SYSCALL, _, Renamed),
            row!("keygen_from_seed", PURE, _, Renamed),
            row!("sign", ENTROPY | SYSCALL, _, Renamed),
            row!("sign_from_seed", PURE, _, Renamed),
            row!("verify", PURE, _, Renamed),
        ],
        open_prefixes: &[],
    },
    NsSurface {
        ns: &["crypto", "hybrid", "x25519_mlkem768"],
        fns: &[
            row!("decaps", PURE, _, Renamed),
            row!("encaps", ENTROPY | SYSCALL, _, Renamed),
            row!("encaps_from_seed", PURE, _, Renamed),
            row!("keygen", ENTROPY | SYSCALL, _, Renamed),
            row!("keygen_from_seed", PURE, _, Renamed),
        ],
        open_prefixes: &[],
    },
    // spec/crypto.md § LMS and HSS verification (crypto_lms.hl): Hale over
    // SHA-256.
    NsSurface {
        ns: &["crypto", "lms"],
        fns: &[row!("hss_verify", PURE, _, Renamed), row!("verify", PURE, _, Renamed)],
        open_prefixes: &[],
    },
    // spec/crypto.md: XChaCha20-Poly1305 with its sealed key, and X25519
    // with its sealed secret key (crypto_monocypher.hl). `keygen` draws from
    // `std::os::getrandom`.
    NsSurface {
        ns: &["crypto", "aead", "xchacha20poly1305"],
        fns: &[
            // a vault entry is read fresh (a file, or the vault's HTTP API)
            row!("credential_key", SECRET_USE | ENV | SYSCALL | BLOCK, _, Renamed),
            row!("derive_key", PURE, _, Renamed),
            row!("derive_key_mlkem", PURE, _, Renamed),
            row!("keygen", ENTROPY | SYSCALL, _, Renamed),
            row!("open", PURE, _, Renamed),
            row!("seal", PURE, _, Renamed),
        ],
        open_prefixes: &[],
    },
    NsSurface {
        ns: &["crypto", "x25519"],
        fns: &[
            row!("agree", PURE, _, Renamed),
            row!("keygen", ENTROPY | SYSCALL, _, Renamed),
            row!("keygen_from_seed", PURE, _, Renamed),
            row!("public_key", PURE, _, Renamed),
            row!("shared", PURE, _, Renamed),
        ],
        open_prefixes: &[],
    },
    NsSurface {
        ns: &["ring"],
        fns: &[
            row!("__spsc_emit", SYSCALL, [Int, Int, Int, Int, Int] -> Unit, Intrinsic(RingSpscEmitRaw)),
            row!("__spsc_init", SYSCALL, [Int, Int, Int, Int] -> Unit, Intrinsic(RingSpscInitRaw)),
            row!("__spsc_note_drop", SYSCALL, [Int] -> Unit, Intrinsic(RingSpscNoteDropRaw)),
            row!("__spsc_read", SYSCALL, [Int, Int, Int, Int, Int, Int, Int] -> Int, Intrinsic(RingSpscReadRaw)),
            row!("__spsc_set_tag_b", SYSCALL, [Int, Int] -> Unit, Intrinsic(RingSpscSetTagBRaw)),
        ],
        open_prefixes: &[],
    },
    NsSurface {
        ns: &["decimal"],
        fns: &[
            row!("format", PURE, [Decimal, Int] -> Str, Intrinsic(DecimalFormat)),
            // The two conversions into Decimal (downstream handoff: they
            // went through `parse_decimal(to_string(x))`). An Int is
            // exact; a Float rounds half away from zero at the ninth
            // place and refuses NaN, an infinity and what no i128 holds.
            row!("from_float", PURE, [Float] -> Decimal ! "ParseError", Intrinsic(DecimalFromFloat)),
            row!("from_int", PURE, [Int] -> Decimal, Intrinsic(DecimalFromInt)),
            row!("to_float", PURE, [Decimal] -> Float, Intrinsic(DecimalToFloat)),
        ],
        open_prefixes: &[],
    },
    // GH #1934: the 256-bit integers. `U256::f` / `I256::f` is the
    // spelling (the parser reads it as `std::u256::f` / `std::i256::f`).
    // What can fail is a Hale body (`wide.hl`) over the `__` intrinsics,
    // which cannot.
    NsSurface {
        ns: &["i256"],
        fns: &[
            row!("__add_overflows", PURE, [I256, I256] -> Bool, Intrinsic(I256AddOverflowsRaw)),
            row!("__from_be_bytes", PURE, [Bytes] -> I256, Intrinsic(I256FromBeBytesRaw)),
            row!("__from_bits", PURE, [U256] -> I256, Intrinsic(I256FromBitsRaw)),
            row!("__low", PURE, [I256] -> Int, Intrinsic(I256LowRaw)),
            row!("__mul_div", PURE, [I256, I256, I256] -> I256, Intrinsic(I256MulDivRaw)),
            row!("__mul_div_overflows", PURE, [I256, I256, I256] -> Bool, Intrinsic(I256MulDivOverflowsRaw)),
            row!("__mul_overflows", PURE, [I256, I256] -> Bool, Intrinsic(I256MulOverflowsRaw)),
            row!("__parse", PURE, [Str] -> I256, Intrinsic(I256ParseRaw)),
            row!("__parses", PURE, [Str] -> Bool, Intrinsic(I256ParsesRaw)),
            row!("__sub_overflows", PURE, [I256, I256] -> Bool, Intrinsic(I256SubOverflowsRaw)),
            row!("checked_add", PURE, _, Renamed),
            row!("checked_div", PURE, _, Renamed),
            row!("checked_mul", PURE, _, Renamed),
            row!("checked_sub", PURE, _, Renamed),
            row!("from_be_bytes", PURE, _, Renamed),
            row!("from_int", PURE, [Int] -> I256, Intrinsic(I256FromInt)),
            row!("from_u256", PURE, _, Renamed),
            row!("max", PURE, [] -> I256, Intrinsic(I256Max)),
            row!("min", PURE, [] -> I256, Intrinsic(I256Min)),
            row!("mul_div", PURE, _, Renamed),
            row!("parse", PURE, _, Renamed),
            row!("to_be_bytes", PURE, [I256] -> Bytes, Intrinsic(I256ToBeBytes)),
            row!("to_hex", PURE, [I256] -> Str, Intrinsic(I256ToHex)),
            row!("to_int", PURE, _, Renamed),
        ],
        open_prefixes: &[],
    },
    NsSurface {
        ns: &["u256"],
        fns: &[
            row!("__add_overflows", PURE, [U256, U256] -> Bool, Intrinsic(U256AddOverflowsRaw)),
            row!("__from_be_bytes", PURE, [Bytes] -> U256, Intrinsic(U256FromBeBytesRaw)),
            row!("__from_bits", PURE, [I256] -> U256, Intrinsic(U256FromBitsRaw)),
            row!("__low", PURE, [U256] -> Int, Intrinsic(U256LowRaw)),
            row!("__mul_div", PURE, [U256, U256, U256] -> U256, Intrinsic(U256MulDivRaw)),
            row!("__mul_div_overflows", PURE, [U256, U256, U256] -> Bool, Intrinsic(U256MulDivOverflowsRaw)),
            row!("__mul_overflows", PURE, [U256, U256] -> Bool, Intrinsic(U256MulOverflowsRaw)),
            row!("__parse", PURE, [Str] -> U256, Intrinsic(U256ParseRaw)),
            row!("__parses", PURE, [Str] -> Bool, Intrinsic(U256ParsesRaw)),
            row!("__sub_overflows", PURE, [U256, U256] -> Bool, Intrinsic(U256SubOverflowsRaw)),
            row!("checked_add", PURE, _, Renamed),
            row!("checked_div", PURE, _, Renamed),
            row!("checked_mul", PURE, _, Renamed),
            row!("checked_sub", PURE, _, Renamed),
            row!("from_be_bytes", PURE, _, Renamed),
            row!("from_i256", PURE, _, Renamed),
            row!("from_int", PURE, [Int] -> U256, Intrinsic(U256FromInt)),
            row!("max", PURE, [] -> U256, Intrinsic(U256Max)),
            row!("mul_div", PURE, _, Renamed),
            row!("parse", PURE, _, Renamed),
            row!("to_be_bytes", PURE, [U256] -> Bytes, Intrinsic(U256ToBeBytes)),
            row!("to_hex", PURE, [U256] -> Str, Intrinsic(U256ToHex)),
            row!("to_int", PURE, _, Renamed),
        ],
        open_prefixes: &[],
    },
    // GH #2121: the 64-bit unsigned integer. `U64::f` is the spelling
    // (the parser reads it as `std::u64::f`). What can fail is a Hale
    // body (`u64.hl`) over the intrinsics, which cannot.
    NsSurface {
        ns: &["u64"],
        fns: &[
            row!("__from_float", PURE, [Float] -> U64, Intrinsic(U64FromFloatRaw)),
            row!("__parse", PURE, [Str] -> U64, Intrinsic(U64ParseRaw)),
            row!("__parses", PURE, [Str] -> Bool, Intrinsic(U64ParsesRaw)),
            row!("checked_add", PURE, _, Renamed),
            row!("checked_div", PURE, _, Renamed),
            row!("checked_mul", PURE, _, Renamed),
            row!("checked_sub", PURE, _, Renamed),
            row!("from_be_bytes", PURE, _, Renamed),
            row!("from_bits", PURE, [Int] -> U64, Intrinsic(U64FromBits)),
            row!("from_float", PURE, _, Renamed),
            row!("from_int", PURE, [Int] -> U64, Intrinsic(U64FromInt)),
            row!("from_le_bytes", PURE, _, Renamed),
            row!("max", PURE, [] -> U64, Intrinsic(U64Max)),
            row!("parse", PURE, _, Renamed),
            row!("to_be_bytes", PURE, [U64] -> Bytes, Intrinsic(U64ToBeBytes)),
            row!("to_bits", PURE, [U64] -> Int, Intrinsic(U64ToBits)),
            row!("to_hex", PURE, [U64] -> Str, Intrinsic(U64ToHex)),
            row!("to_int", PURE, _, Renamed),
            row!("to_le_bytes", PURE, [U64] -> Bytes, Intrinsic(U64ToLeBytes)),
            row!("wrapping_add", PURE, [U64, U64] -> U64, Intrinsic(U64WrappingAdd)),
            row!("wrapping_mul", PURE, [U64, U64] -> U64, Intrinsic(U64WrappingMul)),
            row!("wrapping_shl", PURE, [U64, Int] -> U64, Intrinsic(U64WrappingShl)),
            row!("wrapping_shr", PURE, [U64, Int] -> U64, Intrinsic(U64WrappingShr)),
            row!("wrapping_sub", PURE, [U64, U64] -> U64, Intrinsic(U64WrappingSub)),
        ],
        open_prefixes: &[],
    },
    // GH #2132: the fixed-width integers. `U8::f` is the spelling (the
    // parser reads it as `std::u8::f`). Every one is lowered natively,
    // `checked_*` under its `or`, so a program that names none carries
    // none of them.
    NsSurface {
        ns: &["i32"],
        fns: &[
            row!("checked_add", PURE, [I32, I32] -> I32 ! "ArithError", Intrinsic(I32CheckedAdd)),
            row!("checked_div", PURE, [I32, I32] -> I32 ! "ArithError", Intrinsic(I32CheckedDiv)),
            row!("checked_mul", PURE, [I32, I32] -> I32 ! "ArithError", Intrinsic(I32CheckedMul)),
            row!("checked_sub", PURE, [I32, I32] -> I32 ! "ArithError", Intrinsic(I32CheckedSub)),
            row!("max", PURE, [] -> I32, Intrinsic(I32Max)),
            row!("min", PURE, [] -> I32, Intrinsic(I32Min)),
            row!("wrapping_add", PURE, [I32, I32] -> I32, Intrinsic(I32WrappingAdd)),
            row!("wrapping_mul", PURE, [I32, I32] -> I32, Intrinsic(I32WrappingMul)),
            row!("wrapping_shl", PURE, [I32, Int] -> I32, Intrinsic(I32WrappingShl)),
            row!("wrapping_shr", PURE, [I32, Int] -> I32, Intrinsic(I32WrappingShr)),
            row!("wrapping_sub", PURE, [I32, I32] -> I32, Intrinsic(I32WrappingSub)),
        ],
        open_prefixes: &[],
    },
    NsSurface {
        ns: &["u32"],
        fns: &[
            row!("checked_add", PURE, [U32, U32] -> U32 ! "ArithError", Intrinsic(U32CheckedAdd)),
            row!("checked_div", PURE, [U32, U32] -> U32 ! "ArithError", Intrinsic(U32CheckedDiv)),
            row!("checked_mul", PURE, [U32, U32] -> U32 ! "ArithError", Intrinsic(U32CheckedMul)),
            row!("checked_sub", PURE, [U32, U32] -> U32 ! "ArithError", Intrinsic(U32CheckedSub)),
            row!("max", PURE, [] -> U32, Intrinsic(U32Max)),
            row!("min", PURE, [] -> U32, Intrinsic(U32Min)),
            row!("wrapping_add", PURE, [U32, U32] -> U32, Intrinsic(U32WrappingAdd)),
            row!("wrapping_mul", PURE, [U32, U32] -> U32, Intrinsic(U32WrappingMul)),
            row!("wrapping_shl", PURE, [U32, Int] -> U32, Intrinsic(U32WrappingShl)),
            row!("wrapping_shr", PURE, [U32, Int] -> U32, Intrinsic(U32WrappingShr)),
            row!("wrapping_sub", PURE, [U32, U32] -> U32, Intrinsic(U32WrappingSub)),
        ],
        open_prefixes: &[],
    },
    NsSurface {
        ns: &["i16"],
        fns: &[
            row!("checked_add", PURE, [I16, I16] -> I16 ! "ArithError", Intrinsic(I16CheckedAdd)),
            row!("checked_div", PURE, [I16, I16] -> I16 ! "ArithError", Intrinsic(I16CheckedDiv)),
            row!("checked_mul", PURE, [I16, I16] -> I16 ! "ArithError", Intrinsic(I16CheckedMul)),
            row!("checked_sub", PURE, [I16, I16] -> I16 ! "ArithError", Intrinsic(I16CheckedSub)),
            row!("max", PURE, [] -> I16, Intrinsic(I16Max)),
            row!("min", PURE, [] -> I16, Intrinsic(I16Min)),
            row!("wrapping_add", PURE, [I16, I16] -> I16, Intrinsic(I16WrappingAdd)),
            row!("wrapping_mul", PURE, [I16, I16] -> I16, Intrinsic(I16WrappingMul)),
            row!("wrapping_shl", PURE, [I16, Int] -> I16, Intrinsic(I16WrappingShl)),
            row!("wrapping_shr", PURE, [I16, Int] -> I16, Intrinsic(I16WrappingShr)),
            row!("wrapping_sub", PURE, [I16, I16] -> I16, Intrinsic(I16WrappingSub)),
        ],
        open_prefixes: &[],
    },
    NsSurface {
        ns: &["u16"],
        fns: &[
            row!("checked_add", PURE, [U16, U16] -> U16 ! "ArithError", Intrinsic(U16CheckedAdd)),
            row!("checked_div", PURE, [U16, U16] -> U16 ! "ArithError", Intrinsic(U16CheckedDiv)),
            row!("checked_mul", PURE, [U16, U16] -> U16 ! "ArithError", Intrinsic(U16CheckedMul)),
            row!("checked_sub", PURE, [U16, U16] -> U16 ! "ArithError", Intrinsic(U16CheckedSub)),
            row!("max", PURE, [] -> U16, Intrinsic(U16Max)),
            row!("min", PURE, [] -> U16, Intrinsic(U16Min)),
            row!("wrapping_add", PURE, [U16, U16] -> U16, Intrinsic(U16WrappingAdd)),
            row!("wrapping_mul", PURE, [U16, U16] -> U16, Intrinsic(U16WrappingMul)),
            row!("wrapping_shl", PURE, [U16, Int] -> U16, Intrinsic(U16WrappingShl)),
            row!("wrapping_shr", PURE, [U16, Int] -> U16, Intrinsic(U16WrappingShr)),
            row!("wrapping_sub", PURE, [U16, U16] -> U16, Intrinsic(U16WrappingSub)),
        ],
        open_prefixes: &[],
    },
    NsSurface {
        ns: &["i8"],
        fns: &[
            row!("checked_add", PURE, [I8, I8] -> I8 ! "ArithError", Intrinsic(I8CheckedAdd)),
            row!("checked_div", PURE, [I8, I8] -> I8 ! "ArithError", Intrinsic(I8CheckedDiv)),
            row!("checked_mul", PURE, [I8, I8] -> I8 ! "ArithError", Intrinsic(I8CheckedMul)),
            row!("checked_sub", PURE, [I8, I8] -> I8 ! "ArithError", Intrinsic(I8CheckedSub)),
            row!("max", PURE, [] -> I8, Intrinsic(I8Max)),
            row!("min", PURE, [] -> I8, Intrinsic(I8Min)),
            row!("wrapping_add", PURE, [I8, I8] -> I8, Intrinsic(I8WrappingAdd)),
            row!("wrapping_mul", PURE, [I8, I8] -> I8, Intrinsic(I8WrappingMul)),
            row!("wrapping_shl", PURE, [I8, Int] -> I8, Intrinsic(I8WrappingShl)),
            row!("wrapping_shr", PURE, [I8, Int] -> I8, Intrinsic(I8WrappingShr)),
            row!("wrapping_sub", PURE, [I8, I8] -> I8, Intrinsic(I8WrappingSub)),
        ],
        open_prefixes: &[],
    },
    NsSurface {
        ns: &["u8"],
        fns: &[
            row!("checked_add", PURE, [U8, U8] -> U8 ! "ArithError", Intrinsic(U8CheckedAdd)),
            row!("checked_div", PURE, [U8, U8] -> U8 ! "ArithError", Intrinsic(U8CheckedDiv)),
            row!("checked_mul", PURE, [U8, U8] -> U8 ! "ArithError", Intrinsic(U8CheckedMul)),
            row!("checked_sub", PURE, [U8, U8] -> U8 ! "ArithError", Intrinsic(U8CheckedSub)),
            row!("max", PURE, [] -> U8, Intrinsic(U8Max)),
            row!("min", PURE, [] -> U8, Intrinsic(U8Min)),
            row!("wrapping_add", PURE, [U8, U8] -> U8, Intrinsic(U8WrappingAdd)),
            row!("wrapping_mul", PURE, [U8, U8] -> U8, Intrinsic(U8WrappingMul)),
            row!("wrapping_shl", PURE, [U8, Int] -> U8, Intrinsic(U8WrappingShl)),
            row!("wrapping_shr", PURE, [U8, Int] -> U8, Intrinsic(U8WrappingShr)),
            row!("wrapping_sub", PURE, [U8, U8] -> U8, Intrinsic(U8WrappingSub)),
        ],
        open_prefixes: &[],
    },
    NsSurface {
        ns: &["diag"],
        fns: &[
            row!("heap_alloc_count", SYSCALL, [] -> Int, Intrinsic(DiagHeapAllocCount)),
            row!("syscall_count", SYSCALL, [Str] -> Int, Intrinsic(DiagSyscallCount)),
        ],
        open_prefixes: &[],
    },
    NsSurface {
        ns: &["env"],
        fns: &[
            row!("arg", ENV, [Int] -> Str, Intrinsic(EnvArg)),
            row!("arg_or", ENV, [Int, Str] -> Str, Intrinsic(EnvArgOr)),
            row!("args_count", ENV, [] -> Int, Intrinsic(EnvArgsCount)),
            row!("var", ENV, [Str] -> Str, Intrinsic(EnvVar)),
            row!("var_exists", ENV, [Str] -> Bool, Intrinsic(EnvVarExists)),
        ],
        open_prefixes: &[],
    },
    NsSurface {
        ns: &["http"],
        fns: &[
            row!("build_context", PURE, _, Renamed),
            row!("get", SYSCALL | BLOCK, _, Renamed),
            // The header of a Request or of a Response: the receiver's type
            // picks the body (F.40 phase 4, S5; an arm chose it from the
            // receiver's lowered type until then, lowering it twice). The
            // receiver is either type, which one SigTy cannot say: `Any`
            // (F.40 phase 4, S6).
            row!("header", PURE, [Any, Str] -> Str, HaleBodyByReceiver([
                ("__StdHttpRequest", "__http_request_header"),
                ("__StdHttpResponse", "__http_response_header"),
            ])),
            row!("is_route", PURE, _, Renamed),
            // GH #771: the one non-json member of the same class — also
            // dispatch-routed, also a struct return.
            row!("parse_request", PURE, [Str] -> Named("__StdHttpRequest"), HaleBody("__parse_http_request")),
            row!("parse_url", PURE, _, Renamed),
            row!("path_param", PURE, _, Renamed),
            row!("post", SYSCALL | BLOCK, _, Renamed),
            row!("query_param", PURE, _, Renamed),
            row!("request", SYSCALL | BLOCK, _, Renamed),
            row!("write_response", SYSCALL | BLOCK, [Named("__StdIoTcpStream"), Named("__StdHttpResponse")] -> Unit, HaleBody("__write_http_response")),
        ],
        open_prefixes: &[],
    },
    // std::hex: base16 text of bytes, Hale bodies in `hex.hl`.
    NsSurface {
        ns: &["hex"],
        fns: &[
            row!("decode", PURE, [Str] -> Bytes ! "ParseError", Renamed),
            row!("digit", PURE, [Int] -> Int, Renamed),
            row!("encode", PURE, [Bytes] -> Str, Renamed),
        ],
        open_prefixes: &[],
    },
    NsSurface {
        ns: &["io", "file"],
        fns: &[
            row!("__at_eof", SYSCALL, [Int] -> Bool, Intrinsic(IoFileAtEofRaw)),
            row!("__close", SYSCALL, [Int] -> Int, Intrinsic(IoFileCloseRaw)),
            // The three primitives `file.hl`'s `File` wraps lower only under
            // an `or`, so their rows say they can fail and a bare call is
            // the checker's (F.40 phase 4, S5).
            row!("__open", SYSCALL, [Str, Str] -> Int ! "IoError", Intrinsic(IoFileOpenRaw)),
            row!("__read_line", SYSCALL | BLOCK, [Int] -> Str, Intrinsic(IoFileReadLineRaw)),
            row!("__seek", SYSCALL, [Int, Int] -> Unit ! "IoError", Intrinsic(IoFileSeekRaw)),
            row!("__write_bytes", SYSCALL, [Int, Bytes] -> Unit ! "IoError", Intrinsic(IoFileWriteBytesRaw)),
            row!("at_eof", SYSCALL, [Int] -> Bool, Renamed),
            row!("open", SYSCALL, [Str, Str] -> Int ! "IoError", Renamed),
            row!("read_line", SYSCALL | BLOCK, [Int] -> Str, Renamed),
            row!("seek", SYSCALL, [Int, Int] -> Unit ! "IoError", Renamed),
            row!("write_bytes", SYSCALL, [Int, Bytes] -> Unit ! "IoError", Renamed),
            row!("write_line", SYSCALL, _, Renamed),
        ],
        open_prefixes: &[],
    },
    NsSurface {
        ns: &["io", "fs"],
        fns: &[
            // GH #2032: every row here that reaches the file system is
            // `block` — a read, a write, a stat or a directory walk waits
            // on the disk and holds its thread for the wait (a regular
            // file is no epoll park target), so it is a blocking leaf of
            // the async_io and classic-pool advisories and of `@no_block`
            // (spec/verification.md, docs/src/effects.md). They carried
            // `syscall` only, so none of the three saw a file call.
            // `extension` reads its argument's text, not the disk.
            row!("extension", SYSCALL, [Str] -> Str, Intrinsic(IoFsExtension)),
            row!("file_exists", SYSCALL | BLOCK, [Str] -> Bool, Intrinsic(IoFsFileExists)),
            row!("file_size", SYSCALL | BLOCK, [Str] -> Int ! "IoError", Intrinsic(IoFsFileSize)),
            row!("is_dir", SYSCALL | BLOCK, [Str] -> Bool, Intrinsic(IoFsIsDir)),
            row!("is_file", SYSCALL | BLOCK, [Str] -> Bool, Intrinsic(IoFsIsFile)),
            row!("list_dir_at", SYSCALL | BLOCK, [Str, Int] -> Str ! "IoError", Intrinsic(IoFsListDirAt)),
            row!("list_dir_count", SYSCALL | BLOCK, [Str] -> Int ! "IoError", Intrinsic(IoFsListDirCount)),
            row!("mkdir", SYSCALL | BLOCK, [Str] -> Unit ! "IoError", Intrinsic(IoFsMkdir)),
            row!("mktemp", SYSCALL | BLOCK, [Str, Str] -> Str ! "IoError", Intrinsic(IoFsMktemp)),
            row!("read_bytes", SYSCALL | BLOCK, [Str] -> Bytes ! "IoError", Intrinsic(IoFsReadBytes)),
            // ── Tranche 2 (2026-07-02): the I/O namespaces. Verified the
            // same way (per-fn lowering read). EXCLUDED-not-guessed: all
            // std::json/std::http rows and process write_stdin/read_std*
            // (routed through Hale-stdlib __ fns — codegen never validates
            // their args, so there's no ground truth to table);
            // io::file::write_line (lowering ambiguous; the tcp timeout
            // setters, once here too, have their rows since F.40 phase 4,
            // S5); io::fs::list_dir (spec-only); the 7 spec'd
            // std::io::tls fns with NO lowering then (recv_stamped_into,
            // last_recv_*, set_*), all lowered and signed since (the last
            // two at F.40 phase 4, S6).
            // Handle args are plain Int FDs at the path-call level (the
            // File/Stream locus wrappers live in stdlib .hl seeds).
            row!("read_file", SYSCALL | BLOCK, [Str] -> Str ! "IoError", Intrinsic(IoFsReadFile)),
            row!("rename", SYSCALL | BLOCK, [Str, Str] -> Unit ! "IoError", Intrinsic(IoFsRename)),
            row!("unlink", SYSCALL | BLOCK, [Str] -> Unit ! "IoError", Intrinsic(IoFsUnlink)),
            row!("write_bytes", SYSCALL | BLOCK, [Str, Bytes] -> Unit ! "IoError", Intrinsic(IoFsWriteBytes)),
            row!("write_file", SYSCALL | BLOCK, [Str, Str] -> Unit ! "IoError", Intrinsic(IoFsWriteFile)),
            row!("__write_private", SYSCALL | BLOCK, [Str, Bytes] -> Unit ! "IoError", Intrinsic(IoFsWritePrivateRaw)),
            // GH #535 (DNA F.9): the `or` form lowers through the same
            // fallible channel as write_file (Unit success); a bare call
            // types Unknown like every bare fallible row (its Int-status
            // bare form left lowering at F.40 phase 4, S5). The row used to say Int and the checker
            // admitted `let n = ... or 0`, which codegen then refused with a
            // message about something else.
            row!("write_file_append", SYSCALL | BLOCK, [Str, Str] -> Unit ! "IoError", Intrinsic(IoFsWriteFileAppend)),
        ],
        open_prefixes: &[],
    },
    NsSurface {
        ns: &["io", "stdin"],
        fns: &[
            row!("read_byte", SYSCALL | BLOCK, [Int] -> Int, Intrinsic(IoStdinReadByte)),
            row!("read_line", SYSCALL | BLOCK, [] -> Str, Intrinsic(IoStdinReadLine)),
            row!("read_line_status", SYSCALL | BLOCK, [] -> Int, Intrinsic(IoStdinReadLineStatus)),
        ],
        open_prefixes: &[],
    },
    NsSurface {
        ns: &["io", "stdout"],
        fns: &[
            row!("write_bytes", SYSCALL | STDIO, [Str] -> Int, Intrinsic(IoStdoutWriteBytes)),
        ],
        open_prefixes: &[],
    },
    NsSurface {
        ns: &["api"],
        fns: &[
            // GH #1108: the local context a handler reached in-process gets.
            row!("local_context", ALLOC, [] -> Named("__StdApiContext"), HaleBody("__api_local_context")),
            // GH #1444: a serving `main locus`'s `run()` parks here; the body
            // is `Handle.wait()`, which ends in `time::__idle_wait`.
            row!("run_until_stopped", SYSCALL | BLOCK | TIME, [Named("__StdApiHandle")] -> Unit, HaleBody("__std_api_run_until_stopped")),
            // GH #2534: a call inside the program (`intra_process::Rpc`,
            // `intra_process::Client`): a slot per call, where the
            // exposure's transport leaves the answer and the caller waits.
            // an inline frame: a call's cells to subscribers on this
            // thread run here when it closes, not from the queue (part 2)
            row!("__rv_frame_close", SYSCALL | BLOCK, [Int] -> Unit, Intrinsic(ApiRvFrameCloseRaw)),
            row!("__rv_frame_open", SYSCALL, [Int] -> Int, Intrinsic(ApiRvFrameOpenRaw)),
            row!("__rv_lookup", SYSCALL, [Str] -> Int, Intrinsic(ApiRvLookupRaw)),
            row!("__rv_name", SYSCALL, [Str, Int] -> Unit, Intrinsic(ApiRvNameRaw)),
            row!("__rv_open", SYSCALL, [Int] -> Int, Intrinsic(ApiRvOpenRaw)),
            row!("__rv_put", SYSCALL, [Int, Str] -> Unit, Intrinsic(ApiRvPutRaw)),
            row!("__rv_start", SYSCALL, [Int] -> Int, Intrinsic(ApiRvStartRaw)),
            row!("__rv_take", SYSCALL, [Int] -> Str, Intrinsic(ApiRvTakeRaw)),
            row!("__rv_wait", SYSCALL | BLOCK, [Int] -> Int, Intrinsic(ApiRvWaitRaw)),
        ],
        open_prefixes: &[],
    },
    NsSurface {
        ns: &["io", "unix"],
        fns: &[
            row!("connect", SYSCALL | BLOCK, [Str] -> Int ! "IoError", Intrinsic(IoUnixConnect)),
            row!("connect_wait", SYSCALL | BLOCK, [Str, Duration] -> Int ! "IoError", Intrinsic(IoUnixConnectWait)),
            row!("group_id", SYSCALL, [Str] -> Int, Intrinsic(IoUnixGroupId)),
            // GH #1106: AF_UNIX stream sockets; accept/recv/send/close are tcp's.
            row!("listen_socket", SYSCALL, [Str] -> Int ! "IoError", Intrinsic(IoUnixListenSocket)),
            row!("peer_gid", SYSCALL, [Int] -> Int, Intrinsic(IoUnixPeerGid)),
            row!("peer_group_at", SYSCALL, [Int, Int] -> Int, Intrinsic(IoUnixPeerGroupAt)),
            row!("peer_groups_count", SYSCALL, [Int] -> Int, Intrinsic(IoUnixPeerGroupsCount)),
            row!("peer_pid", SYSCALL, [Int] -> Int, Intrinsic(IoUnixPeerPid)),
            row!("peer_uid", SYSCALL, [Int] -> Int, Intrinsic(IoUnixPeerUid)),
            // A listener's socket file, removed only while its path still
            // names the file the listener bound (spec/stdlib.md § "The TCP
            // connection substrate").
            row!("__release_path", SYSCALL, [Str, Int] -> Int, Intrinsic(IoUnixReleasePathRaw)),
            // GH #1109: the static role table's `user:` / `group:` spellings.
            row!("user_id", SYSCALL, [Str] -> Int, Intrinsic(IoUnixUserId)),
        ],
        open_prefixes: &[],
    },
    NsSurface {
        ns: &["io", "tcp"],
        fns: &[
            row!("__accept_one", SYSCALL | BLOCK, [Int] -> Int, Intrinsic(IoTcpAcceptOneRaw)),
            row!("__close_fd", SYSCALL, [Int] -> Int, Intrinsic(IoTcpCloseFdRaw)),
            row!("__connect", SYSCALL | BLOCK, [Str, Int] -> Int, Intrinsic(IoTcpConnectRaw)),
            row!("__io_error_kind", PURE, [Int] -> Str, Intrinsic(IoTcpIoErrorKindRaw)),
            // The platform's message for an errno: IoError.detail.
            row!("__io_error_detail", PURE, [Int] -> Str, Intrinsic(IoTcpIoErrorDetailRaw)),
            row!("__last_io_status", PURE, [] -> Int, Intrinsic(IoTcpLastIoStatusRaw)),
            row!("__listen_socket", SYSCALL, [Str, Int] -> Int, Intrinsic(IoTcpListenSocketRaw)),
            // 1 when a blocking socket call here parks the coroutine (an
            // `async_io` pool's worker), 0 when it holds the thread: the
            // `std::http::Server` serves a connection per coroutine only
            // where one parks (spec/stdlib.md § std::http::Server).
            row!("__parks", PURE, [] -> Int, Intrinsic(IoTcpParksRaw)),
            // 1 on a cooperative pool's worker, 0 on main or a pinned
            // thread: where a `yield` in a loop that never returns runs
            // the thread's queued cells (spec/stdlib.md § "The TCP
            // connection substrate").
            row!("__on_pool", PURE, [] -> Int, Intrinsic(IoTcpOnPoolRaw)),
            // A listener's name, its address in the process for `stop`.
            row!("__name_listener", SYSCALL, [Str, Int] -> Int, Intrinsic(IoTcpNameListenerRaw)),
            row!("__local_port", SYSCALL, [Int] -> Int, Intrinsic(IoTcpLocalPortRaw)),
            row!("__stop_listener", SYSCALL, [Str] -> Int, Intrinsic(IoTcpStopListenerRaw)),
            row!("__recv", SYSCALL | BLOCK, [Int, Int] -> Str, Intrinsic(IoTcpRecvRaw)),
            row!("__recv_bytes", SYSCALL | BLOCK, [Int, Int] -> Bytes, Intrinsic(IoTcpRecvBytesRaw)),
            row!("__send", SYSCALL, [Int, Str] -> Int, Intrinsic(IoTcpSendRaw)),
            row!("__send_bytes", SYSCALL, [Int, Bytes] -> Int, Intrinsic(IoTcpSendBytesRaw)),
            row!("__send_bytes_until", SYSCALL, [Int, Bytes, Int] -> Int, Intrinsic(IoTcpSendBytesUntilRaw)),
            row!("__set_recv_timeout_ns", SYSCALL, [Int, Int] -> Int, Intrinsic(IoTcpSetRecvTimeoutNsRaw)),
            row!("__shutdown_listen_socket", SYSCALL, [Int] -> Int, Intrinsic(IoTcpShutdownListenSocketRaw)),
            row!("accept_one", SYSCALL | BLOCK, [Int] -> Int ! "IoError", Intrinsic(IoTcpAcceptOne)),
            row!("close_fd", SYSCALL, [Int] -> Int, Intrinsic(IoTcpCloseFd)),
            row!("connect", SYSCALL | BLOCK, [Str, Int] -> Int ! "IoError", Intrinsic(IoTcpConnect)),
            row!("connect_wait", SYSCALL | BLOCK, [Str, Int, Duration] -> Int ! "IoError", Intrinsic(IoTcpConnectWait)),
            row!("connect_within", SYSCALL | BLOCK, [Str, Int, Duration] -> Int ! "IoError", Intrinsic(IoTcpConnectWithin)),
            row!("last_recv_kernel_ns", PURE, [] -> Int, Intrinsic(IoTcpLastRecvKernelNs)),
            row!("last_recv_user_ns", PURE, [] -> Int, Intrinsic(IoTcpLastRecvUserNs)),
            row!("listen_socket", SYSCALL, [Str, Int] -> Int ! "IoError", Intrinsic(IoTcpListenSocket)),
            // GH #829: the `buf` slot is not polymorphic — the lowering
            // (`lower_recv_into_common`) accepts exactly one codegen type,
            // `LocusRef("__StdBytesBytesBuilder")`, and refuses everything
            // else with a spanless "buf must be std::bytes::BytesBuilder".
            // `Any` here made `recv_into(0, 0, 64)` a check-clean program
            // that does not build. Named by the mangled spelling, which is
            // what both `resolve_type_expr` (through `PATH_RENAMES`) and the
            // stdlib's own `locus __StdBytesBytesBuilder` produce.
            row!("recv_into", SYSCALL | BLOCK, [Int, Named("__StdBytesBytesBuilder"), Int] -> Int, Intrinsic(IoTcpRecvInto)),
            row!("recv_stamped_into", SYSCALL | BLOCK, [Int, Named("__StdBytesBytesBuilder"), Int] -> Int, Intrinsic(IoTcpRecvStampedInto)),
            row!("send_fd", SYSCALL, _, Renamed),
            row!("set_nodelay", SYSCALL, [Int, Bool] -> Unit ! "IoError", Intrinsic(IoTcpSetNodelay)),
            row!("set_recv_timeout", SYSCALL, [Int, Duration] -> Unit ! "IoError", Intrinsic(IoTcpSetRecvTimeout)),
            row!("set_rx_timestamps", SYSCALL, [Int, Bool] -> Unit ! "IoError", Intrinsic(IoTcpSetRxTimestamps)),
            row!("set_send_timeout", SYSCALL, [Int, Duration] -> Unit ! "IoError", Intrinsic(IoTcpSetSendTimeout)),
            row!("stop", SYSCALL, _, Renamed),
        ],
        open_prefixes: &[],
    },
    // The HTTP/2 server session (`runtime/lotus_h2.c`, nghttp2 inside): bytes
    // in, bytes out, a queue of events, every one a computation on the
    // caller's thread. The handle is the session's pointer as an Int, as the
    // BytesBuilder's is. Nothing here touches a socket: `std::io::h2`'s loci
    // read and write the descriptor with `std::io::tcp` and hand the bytes
    // across.
    NsSurface {
        ns: &["io", "h2"],
        fns: &[
            row!("__alive", ALLOC, [Int] -> Int, Intrinsic(IoH2AliveRaw)),
            row!("__close", ALLOC, [Int] -> Int, Intrinsic(IoH2CloseRaw)),
            row!("__drain", ALLOC, [Int] -> Bytes, Intrinsic(IoH2DrainRaw)),
            row!("__ev_bytes", ALLOC, [Int] -> Bytes, Intrinsic(IoH2EvBytesRaw)),
            row!("__ev_code", ALLOC, [Int] -> Int, Intrinsic(IoH2EvCodeRaw)),
            row!("__ev_stream", ALLOC, [Int] -> Int, Intrinsic(IoH2EvStreamRaw)),
            row!("__feed", ALLOC, [Int, Any] -> Int, Intrinsic(IoH2FeedRaw)),
            row!("__goaway", ALLOC, [Int, Int] -> Int, Intrinsic(IoH2GoawayRaw)),
            row!("__open", ALLOC, [] -> Int, Intrinsic(IoH2OpenRaw)),
            row!("__poll", ALLOC, [Int] -> Int, Intrinsic(IoH2PollRaw)),
            row!("__reset", ALLOC, [Int, Int, Int] -> Int, Intrinsic(IoH2ResetRaw)),
            row!("__respond", ALLOC, [Int, Int, Bytes, Bytes, Bytes] -> Int, Intrinsic(IoH2RespondRaw)),
        ],
        open_prefixes: &[],
    },
    // The named platform constants (`std::io::sockopt::SO_REUSEADDR()`):
    // zero-argument getters, each a C function returning the platform's
    // number, so a program never hardcodes one. Codegen has always lowered
    // them (`SOCKOPT_NAMES`); this table is what the checker consults, and
    // without an entry the namespace was refused as unknown. Keep in step
    // with `SOCKOPT_NAMES` (a test in this crate's suite compares them).
    NsSurface {
        ns: &["io", "sockopt"],
        fns: &[
            row!("IPPROTO_IP", PURE, [] -> Int, Intrinsic(IoSockoptIpprotoIp)),
            row!("IPPROTO_IPV6", PURE, [] -> Int, Intrinsic(IoSockoptIpprotoIpv6)),
            row!("IPPROTO_TCP", PURE, [] -> Int, Intrinsic(IoSockoptIpprotoTcp)),
            row!("IPPROTO_UDP", PURE, [] -> Int, Intrinsic(IoSockoptIpprotoUdp)),
            row!("IP_ADD_MEMBERSHIP", PURE, [] -> Int, Intrinsic(IoSockoptIpAddMembership)),
            row!("IP_DROP_MEMBERSHIP", PURE, [] -> Int, Intrinsic(IoSockoptIpDropMembership)),
            row!("IP_MTU_DISCOVER", PURE, [] -> Int, Intrinsic(IoSockoptIpMtuDiscover)),
            row!("IP_MULTICAST_IF", PURE, [] -> Int, Intrinsic(IoSockoptIpMulticastIf)),
            row!("IP_MULTICAST_LOOP", PURE, [] -> Int, Intrinsic(IoSockoptIpMulticastLoop)),
            row!("IP_MULTICAST_TTL", PURE, [] -> Int, Intrinsic(IoSockoptIpMulticastTtl)),
            row!("IP_PKTINFO", PURE, [] -> Int, Intrinsic(IoSockoptIpPktinfo)),
            row!("IP_PMTUDISC_DO", PURE, [] -> Int, Intrinsic(IoSockoptIpPmtudiscDo)),
            row!("IP_PMTUDISC_DONT", PURE, [] -> Int, Intrinsic(IoSockoptIpPmtudiscDont)),
            row!("IP_PMTUDISC_PROBE", PURE, [] -> Int, Intrinsic(IoSockoptIpPmtudiscProbe)),
            row!("IP_PMTUDISC_WANT", PURE, [] -> Int, Intrinsic(IoSockoptIpPmtudiscWant)),
            row!("IP_TOS", PURE, [] -> Int, Intrinsic(IoSockoptIpTos)),
            row!("IP_TTL", PURE, [] -> Int, Intrinsic(IoSockoptIpTtl)),
            row!("SOL_SOCKET", PURE, [] -> Int, Intrinsic(IoSockoptSolSocket)),
            row!("SO_BINDTODEVICE", PURE, [] -> Int, Intrinsic(IoSockoptSoBindtodevice)),
            row!("SO_BROADCAST", PURE, [] -> Int, Intrinsic(IoSockoptSoBroadcast)),
            row!("SO_KEEPALIVE", PURE, [] -> Int, Intrinsic(IoSockoptSoKeepalive)),
            row!("SO_LINGER", PURE, [] -> Int, Intrinsic(IoSockoptSoLinger)),
            row!("SO_PRIORITY", PURE, [] -> Int, Intrinsic(IoSockoptSoPriority)),
            row!("SO_RCVBUF", PURE, [] -> Int, Intrinsic(IoSockoptSoRcvbuf)),
            row!("SO_RCVTIMEO", PURE, [] -> Int, Intrinsic(IoSockoptSoRcvtimeo)),
            row!("SO_REUSEADDR", PURE, [] -> Int, Intrinsic(IoSockoptSoReuseaddr)),
            row!("SO_REUSEPORT", PURE, [] -> Int, Intrinsic(IoSockoptSoReuseport)),
            row!("SO_SNDBUF", PURE, [] -> Int, Intrinsic(IoSockoptSoSndbuf)),
            row!("SO_SNDTIMEO", PURE, [] -> Int, Intrinsic(IoSockoptSoSndtimeo)),
            row!("TCP_NODELAY", PURE, [] -> Int, Intrinsic(IoSockoptTcpNodelay)),
        ],
        open_prefixes: &[],
    },
    NsSurface {
        ns: &["io", "tls"],
        fns: &[
            // `std::io::tls::Options` and the calls that take one or read
            // what a connection says of its peer: Hale bodies (`io_tls.hl`,
            // appended only to a program that names one of them,
            // `rpc_expand::inject_io_tls`) over primitives that are Bytes
            // in, Bytes out (an integer as 8 little-endian bytes;
            // `lotus_tls.c`), which answer a status byte then the handle
            // or the IoError's errno, kind and detail.
            // the server side of an accepted fd (`ServerOptions`: the
            // consumer's handshake, io_tcp_serve.hl): the fd, the
            // handshake's timeout and the options' text, answered as a
            // connect is
            row!("__accept_opts", SYSCALL | BLOCK, [Bytes, Bytes, Bytes] -> Bytes, Intrinsic(IoTlsAcceptOptsRaw)),
            row!("__alpn_selected", PURE, [Bytes] -> Bytes, Intrinsic(IoTlsAlpnSelectedRaw)),
            row!("__connect_opts", SYSCALL | BLOCK, [Bytes, Bytes, Bytes, Bytes] -> Bytes, Intrinsic(IoTlsConnectOptsRaw)),
            row!("__peer_cert_sha256", PURE, [Bytes] -> Bytes, Intrinsic(IoTlsPeerCertSha256Raw)),
            // one read that says how it ended (`std::io::tcp::Stream` over
            // a TLS session, io_tcp.hl): the handle and the size, answered
            // as status 0 and the bytes, 2 the end, 3 the recv timeout, or
            // 1 and the IoError
            row!("__recv_status", SYSCALL | BLOCK, [Bytes, Bytes] -> Bytes, Intrinsic(IoTlsRecvStatusRaw)),
            row!("__upgrade_opts", SYSCALL | BLOCK, [Bytes, Bytes, Bytes, Bytes] -> Bytes, Intrinsic(IoTlsUpgradeOptsRaw)),
            row!("alpn_selected", PURE, _, Renamed),
            row!("close", SYSCALL, [Int] -> Int, Intrinsic(IoTlsClose)),
            row!("connect", SYSCALL | BLOCK, [Str, Int] -> Int ! "IoError", Intrinsic(IoTlsConnect)),
            row!("connect_with", SYSCALL | BLOCK, _, Renamed),
            row!("connect_within", SYSCALL | BLOCK, [Str, Int, Duration] -> Int ! "IoError", Intrinsic(IoTlsConnectWithin)),
            row!("connect_within_with", SYSCALL | BLOCK, _, Renamed),
            row!("last_recv_kernel_ns", PURE, [] -> Int, Intrinsic(IoTlsLastRecvKernelNs)),
            row!("last_recv_user_ns", PURE, [] -> Int, Intrinsic(IoTlsLastRecvUserNs)),
            row!("recv_bytes", SYSCALL | BLOCK, [Int, Int] -> Bytes, Intrinsic(IoTlsRecvBytes)),
            row!("__recv_bytes_until", SYSCALL | BLOCK, [Int, Int, Int] -> Bytes, Intrinsic(IoTlsRecvBytesUntilRaw)),
            row!("recv_into", SYSCALL | BLOCK, [Int, Named("__StdBytesBytesBuilder"), Int] -> Int, Intrinsic(IoTlsRecvInto)),
            // the http client's streamed body: `recv_into` bounded by an
            // absolute CLOCK_MONOTONIC instant (i64 ns, 0 = none)
            row!("__recv_into_until", SYSCALL | BLOCK, [Int, Named("__StdBytesBytesBuilder"), Int, Int] -> Int, Intrinsic(IoTlsRecvIntoUntilRaw)),
            // GH #829: `tls::recv_stamped_into` is dispatched by codegen
            // through the same `lower_recv_into_common` and is named by the
            // surface table, but had no signature row at all — so neither
            // its arity nor its buffer was checked. The family is only
            // closed if every member of it is.
            row!("recv_stamped_into", SYSCALL | BLOCK, [Int, Named("__StdBytesBytesBuilder"), Int] -> Int, Intrinsic(IoTlsRecvStampedInto)),
            row!("send_bytes", SYSCALL, [Int, Bytes] -> Int, Intrinsic(IoTlsSendBytes)),
            row!("__send_bytes_until", SYSCALL, [Int, Bytes, Int] -> Int, Intrinsic(IoTlsSendBytesUntilRaw)),
            row!("set_nodelay", SYSCALL, [Int, Bool] -> Unit ! "IoError", Intrinsic(IoTlsSetNodelay)),
            row!("set_recv_timeout", SYSCALL, [Int, Duration] -> Unit ! "IoError", Intrinsic(IoTlsSetRecvTimeout)),
            row!("set_rx_timestamps", SYSCALL, [Int, Bool] -> Unit ! "IoError", Intrinsic(IoTlsSetRxTimestamps)),
            row!("set_send_timeout", SYSCALL, [Int, Duration] -> Unit ! "IoError", Intrinsic(IoTlsSetSendTimeout)),
            row!("peer_cert_sha256", PURE, _, Renamed),
            row!("upgrade", SYSCALL | BLOCK, [Int, Str, Bool] -> Int ! "IoError", Intrinsic(IoTlsUpgrade)),
            row!("upgrade_with", SYSCALL | BLOCK, _, Renamed),
        ],
        open_prefixes: &[],
    },
    NsSurface {
        ns: &["io", "udp"],
        fns: &[
            row!("__bind", SYSCALL, [Str, Int] -> Int ! "IoError", Intrinsic(IoUdpBindRaw)),
            row!("__close", SYSCALL, [Int] -> Int, Intrinsic(IoUdpCloseRaw)),
            row!("__recv", SYSCALL | BLOCK, [Int, Int] -> Bytes ! "IoError", Intrinsic(IoUdpRecvRaw)),
            row!("__send", SYSCALL, [Int, Str, Int, Str] -> Unit ! "IoError", Intrinsic(IoUdpSendRaw)),
            row!("bind", SYSCALL, [Str, Int] -> Int ! "IoError", Intrinsic(IoUdpBind)),
            row!("close", SYSCALL, [Int] -> Int, Intrinsic(IoUdpClose)),
            row!("get_option_int", SYSCALL, [Int, Int, Int] -> Int ! "IoError", Intrinsic(IoUdpGetOptionInt)),
            row!("join_group", SYSCALL, [Int, Str, Str] -> Unit ! "IoError", Intrinsic(IoUdpJoinGroup)),
            row!("last_source_host", PURE, [] -> Str, Intrinsic(IoUdpLastSourceHost)),
            row!("last_source_port", PURE, [] -> Int, Intrinsic(IoUdpLastSourcePort)),
            row!("leave_group", SYSCALL, [Int, Str, Str] -> Unit ! "IoError", Intrinsic(IoUdpLeaveGroup)),
            row!("recv", SYSCALL | BLOCK, [Int, Int] -> Bytes ! "IoError", Intrinsic(IoUdpRecv)),
            row!("recv_into", SYSCALL | BLOCK, [Int, Named("__StdBytesBytesBuilder"), Int] -> Int, Intrinsic(IoUdpRecvInto)),
            row!("recv_with_source", SYSCALL | BLOCK, [Int, Int] -> Bytes ! "IoError", Intrinsic(IoUdpRecvWithSource)),
            row!("send", SYSCALL, [Int, Str, Int, Str] -> Unit ! "IoError", Intrinsic(IoUdpSend)),
            row!("set_multicast_iface", SYSCALL, [Int, Str] -> Unit ! "IoError", Intrinsic(IoUdpSetMulticastIface)),
            row!("set_multicast_loop", SYSCALL, [Int, Bool] -> Unit ! "IoError", Intrinsic(IoUdpSetMulticastLoop)),
            row!("set_multicast_ttl", SYSCALL, [Int, Int] -> Unit ! "IoError", Intrinsic(IoUdpSetMulticastTtl)),
            row!("set_option_bool", SYSCALL, [Int, Int, Int, Bool] -> Unit ! "IoError", Intrinsic(IoUdpSetOptionBool)),
            row!("set_option_int", SYSCALL, [Int, Int, Int, Int] -> Unit ! "IoError", Intrinsic(IoUdpSetOptionInt)),
            row!("set_recv_timeout", SYSCALL, [Int, Duration] -> Unit ! "IoError", Intrinsic(IoUdpSetRecvTimeout)),
            row!("set_send_timeout", SYSCALL, [Int, Duration] -> Unit ! "IoError", Intrinsic(IoUdpSetSendTimeout)),
        ],
        open_prefixes: &[],
    },
    NsSurface {
        ns: &["json"],
        fns: &[
            row!("array_first", PURE, [Str] -> Named("__JsonArrayIter"), HaleBody("__json_array_first")),
            row!("array_first_span", PURE, [Str] -> Named("__JsonArrayIterSpan"), HaleBody("__json_array_first_span")),
            row!("array_next", PURE, [Named("__JsonArrayIter")] -> Named("__JsonArrayIter"), HaleBody("__json_array_next")),
            row!("array_next_span", PURE, [Named("__JsonArrayIterSpan"), Str] -> Named("__JsonArrayIterSpan"), HaleBody("__json_array_next_span")),
            row!("escape_string", PURE, [Str] -> Str, HaleBody("__json_escape_string")),
            row!("find_bool_field", PURE, [Str, Str] -> Bool, HaleBody("__json_find_bool_field")),
            row!("find_field_range_in", PURE, [Str, Str, Int, Int] -> Named("__JsonFieldRange"), HaleBody("__json_find_field_range_in")),
            row!("find_field_raw", PURE, [Str, Str] -> Str, HaleBody("__json_find_field_raw")),
            row!("find_field_raw_in", PURE, [Str, Str, Int, Int] -> Str, HaleBody("__json_find_field_raw_in")),
            row!("find_int_field", PURE, [Str, Str] -> Int, HaleBody("__json_find_int_field")),
            // GH #535 (DNA F.8): the flat-object json readers are Hale-source
            // stdlib fns with no rename entry, so a call typed Unknown and an
            // `or` on one slid through the checker to fail at build. Tabled,
            // they type precisely and an `or` is refused where it is written.
            row!("find_string_field", PURE, [Str, Str] -> Str, HaleBody("__json_find_string_field")),
            row!("iter_find_bool_field", PURE, [Named("__JsonArrayIterSpan"), Str, Str] -> Bool, HaleBody("__json_iter_find_bool_field")),
            row!("iter_find_field_range", PURE, [Named("__JsonArrayIterSpan"), Str, Str] -> Named("__JsonFieldRange"), HaleBody("__json_iter_find_field_range")),
            row!("iter_find_field_raw", PURE, [Named("__JsonArrayIterSpan"), Str, Str] -> Str, HaleBody("__json_iter_find_field_raw")),
            row!("iter_find_int_field", PURE, [Named("__JsonArrayIterSpan"), Str, Str] -> Int, HaleBody("__json_iter_find_int_field")),
            row!("iter_find_string_field", PURE, [Named("__JsonArrayIterSpan"), Str, Str] -> Str, HaleBody("__json_iter_find_string_field")),
            row!("iter_find_string_field_range", PURE, [Named("__JsonArrayIterSpan"), Str, Str] -> Named("__JsonFieldRange"), HaleBody("__json_iter_find_string_field_range")),
            row!("iter_substring", PURE, [Named("__JsonArrayIterSpan"), Str] -> Str, HaleBody("__json_iter_substring")),
            row!("next_non_ws", PURE, [Str, Int, Int] -> Int, Intrinsic(JsonNextNonWs)),
            row!("next_quote_or_bs", PURE, [Str, Int, Int] -> Int, Intrinsic(JsonNextQuoteOrBs)),
            row!("next_struct_or_quote", PURE, [Str, Int, Int] -> Int, Intrinsic(JsonNextStructOrQuote)),
            row!("obj_key_eq", PURE, [Named("__JsonObjectIterSpan"), Str, Str] -> Bool, HaleBody("__json_obj_key_eq")),
            row!("obj_key_len", PURE, [Named("__JsonObjectIterSpan")] -> Int, HaleBody("__json_obj_key_len")),
            row!("obj_key_string", PURE, [Named("__JsonObjectIterSpan"), Str] -> Str, HaleBody("__json_obj_key_string")),
            row!("obj_value_bool", PURE, [Named("__JsonObjectIterSpan"), Str] -> Bool, HaleBody("__json_obj_value_bool")),
            row!("obj_value_float", PURE, [Named("__JsonObjectIterSpan"), Str] -> Float, HaleBody("__json_obj_value_float")),
            row!("obj_value_int", PURE, [Named("__JsonObjectIterSpan"), Str] -> Int, HaleBody("__json_obj_value_int")),
            row!("obj_value_raw", PURE, [Named("__JsonObjectIterSpan"), Str] -> Str, HaleBody("__json_obj_value_raw")),
            row!("obj_value_string", PURE, [Named("__JsonObjectIterSpan"), Str] -> Str, HaleBody("__json_obj_value_string")),
            row!("object_first", PURE, [Str] -> Named("__JsonObjectIterSpan"), HaleBody("__json_obj_first_span")),
            row!("object_next", PURE, [Named("__JsonObjectIterSpan"), Str] -> Named("__JsonObjectIterSpan"), HaleBody("__json_obj_next_span")),
            // GH #719: the typed field read — a byte scan over the
            // caller's String, like every other reader here.
            // GH #771: the struct-returning half of the same surface. These
            // reach their `__json_*` implementations through a codegen
            // DISPATCH arm rather than a `PATH_RENAMES` entry, so the
            // "renames to a registered Hale-source fn" path in check.rs
            // (GH #470) never fired for them and the call typed `Unknown` —
            // which made `.knd` on a `JsonString`, and every arity or
            // fallibility question about anything reached through one, a
            // silent pass. Each return name is the `type` declared in
            // `crates/hale-stdlib/hl/json.hl`; the receiver params are named
            // too, so a swapped `(json, it)` argument pair is a located
            // error rather than a runtime field read at the wrong offset.
            row!("string_field", PURE, [Str, Str] -> Named("__JsonString"), HaleBody("__json_string_field")),
            row!("unescape_string", PURE, [Str] -> Str, HaleBody("__json_unescape_string")),
            // GH #754: syntax validation. Both are byte scans over
            // one immutable String with no allocation at all — the
            // uniqueness table is a fixed local array — so PURE is
            // the honest class, not ALLOC.
            // GH #754: one well-formed RFC 8259 value / a top-level object
            // with unique literal keys.
            row!("valid", PURE, [Str] -> Bool, HaleBody("__json_valid")),
            row!("valid_object", PURE, [Str] -> Bool, HaleBody("__json_valid_object")),
            // 2026-11-07: the index just past the JSON number at `from`
            // (RFC 8259 § 6), or -1; what a generated codec holds a
            // Decimal field's text to before it reads the digits.
            row!("number_end", PURE, [Str, Int, Int] -> Int, HaleBody("__json_number_end")),
        ],
        open_prefixes: &[],
    },
    // `std::json::Value::parse(text)`: a program's own `Value`, held to
    // the codecs' rules (well-formed, 64 levels, 64 KiB)
    NsSurface {
        ns: &["json", "Value"],
        fns: &[
            row!("parse", PURE, [Str] -> Named("__StdJsonValue") ! "ParseError", Renamed),
            // the JSON value `null`: what a codec holds before it reads one
            row!("null", PURE, [] -> Named("__StdJsonValue"), Renamed),
        ],
        open_prefixes: &[],
    },
    // GH #265 / R2 parity: `std::ts` (tree-sitter parsing) and
    // `std::shm` (shared-memory ring reads) are lowered by codegen
    // and called from stdlib `.hl`, but were absent from this table
    // — so they typed as `Ty::Unknown` (no arity/fallibility
    // checking) AND escaped effect classification entirely, which
    // would let a `@no_syscall` fn call them unchallenged. Parsing
    // and shm reads both touch the OS.
    NsSurface {
        ns: &["ts"],
        fns: &[
            row!("node_child", PURE, [Int, Int] -> Int, Intrinsic(TsNodeChild)),
            row!("node_child_count", PURE, [Int] -> Int, Intrinsic(TsNodeChildCount)),
            row!("node_end_byte", PURE, [Int] -> Int, Intrinsic(TsNodeEndByte)),
            row!("node_is_named", PURE, [Int] -> Int, Intrinsic(TsNodeIsNamed)),
            row!("node_kind", PURE, [Int] -> Str, Intrinsic(TsNodeKind)),
            row!("node_named_child", PURE, [Int, Int] -> Int, Intrinsic(TsNodeNamedChild)),
            row!("node_named_child_count", PURE, [Int] -> Int, Intrinsic(TsNodeNamedChildCount)),
            row!("node_start_byte", PURE, [Int] -> Int, Intrinsic(TsNodeStartByte)),
            row!("node_text", PURE, [Int] -> Str, Intrinsic(TsNodeText)),
            row!("parse_go", ALLOC, [Str] -> Int, Intrinsic(TsParseGo)),
            row!("root_node", PURE, [Int] -> Int, Intrinsic(TsRootNode)),
        ],
        open_prefixes: &[],
    },
    NsSurface {
        ns: &["shm"],
        fns: &[
            row!("last_record_kernel_ns", PURE, [] -> Int, Intrinsic(ShmLastRecordKernelNs)),
            row!("last_record_seq", PURE, [] -> Int, Intrinsic(ShmLastRecordSeq)),
            row!("last_record_user_ns", PURE, [] -> Int, Intrinsic(ShmLastRecordUserNs)),
        ],
        open_prefixes: &[],
    },
    NsSurface {
        ns: &["math"],
        fns: &[
            row!("acos", PURE, [Float] -> Float, Intrinsic(MathAcos)),
            row!("asin", PURE, [Float] -> Float, Intrinsic(MathAsin)),
            row!("atan", PURE, [Float] -> Float, Intrinsic(MathAtan)),
            row!("atan2", PURE, [Float, Float] -> Float, Intrinsic(MathAtan2)),
            row!("ceil", PURE, [Float] -> Float, Intrinsic(MathCeil)),
            row!("cos", PURE, [Float] -> Float, Intrinsic(MathCos)),
            row!("exp", PURE, [Float] -> Float, Intrinsic(MathExp)),
            row!("float_to_int", PURE, [Float] -> Int, Intrinsic(MathFloatToInt)),
            row!("floor", PURE, [Float] -> Float, Intrinsic(MathFloor)),
            row!("inf", PURE, [] -> Float, Intrinsic(MathInf)),
            row!("int_to_float", PURE, [Int] -> Float, Intrinsic(MathIntToFloat)),
            row!("is_nan", PURE, [Float] -> Bool, Intrinsic(MathIsNan)),
            row!("log", PURE, [Float] -> Float, Intrinsic(MathLog)),
            row!("nan", PURE, [] -> Float, Intrinsic(MathNan)),
            row!("pow", PURE, [Float, Float] -> Float, Intrinsic(MathPow)),
            row!("round", PURE, [Float] -> Int, Intrinsic(MathRound)),
            row!("sin", PURE, [Float] -> Float, Intrinsic(MathSin)),
            // std::math — unary/binary fns sitofp-coerce Int args.
            row!("sqrt", PURE, [Float] -> Float, Intrinsic(MathSqrt)),
            row!("tan", PURE, [Float] -> Float, Intrinsic(MathTan)),
            row!("tanh", PURE, [Float] -> Float, Intrinsic(MathTanh)),
            row!("trunc", PURE, [Float] -> Int, Intrinsic(MathTrunc)),
        ],
        open_prefixes: &[],
    },
    // GH #1592: the process-wide series table a `std::observe::Scrape`
    // scrapes. `std::metrics` registers and updates through the first six,
    // which lower to nothing (and -1 for an id) in a program that holds no
    // scrape; `std::observe::Scrape` reads it through
    // the snapshot. A series update is a write to the program's own
    // memory, as the registry's own map write is.
    NsSurface {
        // GH #1908: name resolution. `resolve` is `net.hl`'s body over
        // the `__resolve` primitive (getaddrinfo on the calling thread).
        ns: &["net"],
        fns: &[
            row!("__resolve", SYSCALL | BLOCK, [Str] -> Str, Intrinsic(NetResolveRaw)),
            row!("resolve", SYSCALL | BLOCK, _, Renamed),
        ],
        open_prefixes: &[],
    },
    NsSurface {
        ns: &["observe"],
        fns: &[
            row!("__registry", ALLOC, [Str] -> Int, Intrinsic(ObserveRegistryRaw)),
            row!("__drop_registry", PURE, [Int] -> Int, Intrinsic(ObserveDropRegistryRaw)),
            row!("__series", ALLOC, [Int, Str, Str, Int, Str] -> Int, Intrinsic(ObserveSeriesRaw)),
            row!("__add", PURE, [Int, Float] -> Int, Intrinsic(ObserveAddRaw)),
            row!("__set", PURE, [Int, Float] -> Int, Intrinsic(ObserveSetRaw)),
            row!("__observe", PURE, [Int, Float] -> Int, Intrinsic(ObserveObserveRaw)),
            row!("__snapshot", SYSCALL | ALLOC, [] -> Int, Intrinsic(ObserveSnapshotRaw)),
            row!("__snap_str", ALLOC, [Int, Int] -> Str, Intrinsic(ObserveSnapStrRaw)),
            row!("__snap_num", PURE, [Int, Int] -> Float, Intrinsic(ObserveSnapNumRaw)),
            row!("__snap_int", PURE, [Int, Int] -> Int, Intrinsic(ObserveSnapIntRaw)),
            // GH #1592 S4: the lifecycle event ring a declared `observe {
            // events }` fills, drained by `std::observe::Otlp`; constants in
            // any other program.
            row!("__events_take", ALLOC, [Int] -> Int, Intrinsic(ObserveEventsTakeRaw)),
            row!("__event_str", ALLOC, [Int, Int] -> Str, Intrinsic(ObserveEventStrRaw)),
            row!("__event_int", PURE, [Int, Int] -> Int, Intrinsic(ObserveEventIntRaw)),
            row!("__events_dropped", PURE, [Int] -> Int, Intrinsic(ObserveEventsDroppedRaw)),
        ],
        open_prefixes: &[],
    },
    NsSurface {
        ns: &["os"],
        fns: &[
            row!("getrandom", SYSCALL | ENTROPY, [Int] -> Bytes ! "IoError", Intrinsic(OsGetrandom)),
        ],
        open_prefixes: &[],
    },
    NsSurface {
        ns: &["process"],
        fns: &[
            // The primitives `process.hl` wraps lower only under an `or`, so
            // their rows say they can fail (F.40 phase 4, S5). The handles
            // `__spawn` and the two waits return (`__StdProcessSpawnHandle`,
            // `__StdProcessWaitOutcome`) have no public spelling, so their
            // success is `Any`, as `run`'s is.
            row!("__kill_escalate", SYSCALL, [Int] -> Unit ! "IoError", Intrinsic(ProcessKillEscalateRaw)),
            row!("__pipe_read", SYSCALL | BLOCK, [Int] -> Str ! "IoError", Intrinsic(ProcessPipeReadRaw)),
            row!("__pipe_write", SYSCALL, [Int, Str] -> Int ! "IoError", Intrinsic(ProcessPipeWriteRaw)),
            row!("__run_with", SYSCALL | BLOCK, [Str, Str, Str, Str, Bool, Int, Int, Int, Int, Int, Str] -> Named("__StdProcessOutput") ! "IoError", Intrinsic(ProcessRunWithRaw)),
            row!("__signal_pid", SYSCALL, [Int, Int] -> Unit ! "IoError", Intrinsic(ProcessSignalPidRaw)),
            row!("__spawn", SYSCALL, [Str] -> Named("__StdProcessSpawnHandle") ! "IoError", Intrinsic(ProcessSpawnRaw)),
            row!("__spawn_with", SYSCALL, [Str, Str, Str, Str, Bool, Int, Int, Int, Int, Int] -> Named("__StdProcessSpawnHandle") ! "IoError", Intrinsic(ProcessSpawnWithRaw)),
            row!("__try_wait_pid", SYSCALL, [Int] -> Named("__StdProcessWaitOutcome") ! "IoError", Intrinsic(ProcessTryWaitPidRaw)),
            row!("__wait_deadline", SYSCALL | BLOCK, [Int, Int, Int] -> Named("__StdProcessWaitOutcome") ! "IoError", Intrinsic(ProcessWaitDeadlineRaw)),
            row!("__wait_pid", SYSCALL | BLOCK, [Int] -> Named("__StdProcessWaitOutcome") ! "IoError", Intrinsic(ProcessWaitPidRaw)),
            // GH #716: adopt closes the outgoing handle's fds and
            // TERM/KILL-reaps its process, so it carries the same
            // syscall class as kill — not PURE, despite reading like
            // an assignment.
            // Reached through its rename like the other `process.hl`
            // wrappers: a statement calls a body that returns nothing (F.40
            // phase 4, S5; a hand-kept statement branch until then).
            row!("adopt", SYSCALL, _, Renamed),
            // Closes the parent's end of the child's stdin (its EOF);
            // a statement, through its rename like `adopt`.
            row!("close_stdin", SYSCALL, _, Renamed),
            row!("dump_arena_residency", SYSCALL | STDIO, [] -> Int, Intrinsic(ProcessDumpArenaResidency)),
            row!("dump_pool_residency", SYSCALL | STDIO, [] -> Int, Intrinsic(ProcessDumpPoolResidency)),
            row!("exit", SYSCALL, [Int] -> Unit, Intrinsic(ProcessExit)),
            row!("kill", SYSCALL, [Int] -> Unit ! "IoError", Renamed),
            row!("peak_rss_bytes", SYSCALL, [] -> Int, Intrinsic(ProcessPeakRssBytes)),
            row!("pid", SYSCALL, [] -> Int, Intrinsic(ProcessPid)),
            row!("uid", SYSCALL, [] -> Int, Intrinsic(ProcessUid)),
            row!("read_stderr", SYSCALL | BLOCK, _, Renamed),
            row!("read_stdout", SYSCALL | BLOCK, _, Renamed),
            row!("rss_bytes", SYSCALL, [] -> Int, Intrinsic(ProcessRssBytes)),
            // std::process child management — success types are internal
            // handles (__StdProcessSpawnHandle etc.); Any keeps arity +
            // arg + fallible checking without naming them.
            row!("run", SYSCALL | BLOCK, [Str] -> Named("__StdProcessOutput") ! "IoError", Intrinsic(ProcessRun)),
            // `run` / `spawn` under a `SpawnOptions` (cwd, environment,
            // timeout, rlimits): `process.hl` bodies over `__run_with` /
            // `__spawn_with`, typed against those bodies' signatures.
            row!("run_with", SYSCALL | BLOCK, _, Renamed),
            row!("signal", SYSCALL, _, Renamed),
            row!("spawn", SYSCALL, [Str] -> Any ! "IoError", Renamed),
            row!("spawn_with", SYSCALL, _, Renamed),
            row!("try_wait", SYSCALL, _, Renamed),
            row!("wait", SYSCALL | BLOCK, [Int] -> Any ! "IoError", Renamed),
            row!("write_stdin", SYSCALL, _, Renamed),
            // GH #1477: a `std::observe::Probes` param's birth starts the
            // runtime's probe thread; only the stdlib's seed calls it
            internal!("__probes_start", [Int] -> Unit, Intrinsic(ProcessProbesStartRaw)),
        ],
        open_prefixes: &[],
    },
    // GH #469 B: `std::log::kv(k, v)` renders one structured field.
    // Pure — it is string formatting; the I/O happens in the sink,
    // which is an ordinary bus subscriber.
    NsSurface {
        ns: &["log"],
        fns: &[
            // GH #469 B: one structured log field, logfmt-quoted.
            row!("kv", PURE, [Str, Str] -> Str, Renamed),
        ],
        open_prefixes: &[],
    },
    NsSurface {
        ns: &["metrics"],
        fns: &[
            row!("counter", PURE, _, Renamed),
            row!("gauge", PURE, _, Renamed),
            row!("histogram", PURE, _, Renamed),
            row!("labels_append", PURE, _, Renamed),
            row!("labels_empty", PURE, _, Renamed),
            row!("labels_one", PURE, _, Renamed),
            row!("labels_two", PURE, _, Renamed),
            row!("metric_key", PURE, _, Renamed),
        ],
        open_prefixes: &[],
    },
    NsSurface {
        ns: &["rand"],
        fns: &[
            row!("next_int", ENTROPY, [Int] -> Int, Intrinsic(RandNextInt)),
            row!("seed_from_time", TIME | ENTROPY, [] -> Unit, Intrinsic(RandSeedFromTime)),
        ],
        open_prefixes: &[],
    },
    // GH #989: the vault: source's two free-fn escapes — `Credential`
    // and `Signer` are LOCUS paths (tracked as such, not here) with
    // no registry row of their own, so their methods carry no entry;
    // these are the first `std::secret` free fns.
    NsSurface {
        ns: &["secret"],
        fns: &[
            row!("vault_local_dir", ENV, _, Renamed),
            row!("vault_name_is_safe", PURE, _, Renamed),
        ],
        open_prefixes: &[],
    },
    NsSurface {
        ns: &["str"],
        fns: &[
            row!("builder_append", PURE, [Bytes, Str] -> Bytes, Intrinsic(StrBuilderAppend)),
            row!("builder_finish", PURE, [Bytes] -> Str, Intrinsic(StrBuilderFinish)),
            row!("builder_len", PURE, [Bytes] -> Int, Intrinsic(StrBuilderLen)),
            row!("builder_new", PURE, [] -> Bytes, Intrinsic(StrBuilderNew)),
            row!("byte_at_unchecked", PURE, [Str, Int] -> Int, Intrinsic(StrByteAtUnchecked)),
            row!("can_parse_float", PURE, [Str] -> Bool, Intrinsic(StrCanParseFloat)),
            row!("can_parse_int", PURE, [Str] -> Bool, Intrinsic(StrCanParseInt)),
            row!("clone", PURE, [Str] -> Str, Intrinsic(StrClone)),
            row!("from_bytes", PURE, [Bytes] -> Str, Intrinsic(StrFromBytes)),
            // GH #720 — ByteView byte scanning. All three are pure:
            // `bytes_view` is one strlen, `byte_at` a bounds-checked
            // load, `slice` / `range_copy` an arena copy of a range
            // the caller already bounded.
            row!("byte_at", PURE, [Named("__StrByteView"), Int] -> Int, Renamed),
            // GH #720 — the ByteView surface. The view is the struct
            // `str_view.hl` declares, named here by the mangled name
            // PATH_RENAMES maps `std::str::ByteView` onto, so a view built
            // by `bytes_view` and a view annotated by hand are the same
            // type to the checker. `range_copy` is the strlen-free
            // substring `slice` is built on — public because a scanner
            // that already tracks its own bounds (the JSON range walkers)
            // wants it directly, and named `range_*` because it carries
            // that family's caller-owns-the-bounds contract.
            row!("bytes_view", PURE, [Str] -> Named("__StrByteView"), Renamed),
            row!("range_copy", PURE, [Str, Int, Int, Int] -> Str, Intrinsic(StrRangeCopy)),
            row!("slice", PURE, [Named("__StrByteView"), Int, Int] -> Str, Renamed),
            // the code-point readers over a view, bounded by its `n`: the
            // String forms pay the offset to find the String's end
            row!("view_cp_at", PURE, [Named("__StrByteView"), Int] -> Int, Renamed),
            row!("view_cp_size", PURE, [Named("__StrByteView"), Int] -> Int, Renamed),
            row!("index_of", PURE, [Str, Str] -> Int, Intrinsic(StrIndexOf)),
            // `index_of` from a byte offset on, the index into `s`: a
            // scanner's next search without slicing the tail (downstream
            // handoff).
            row!("index_of_from", PURE, [Str, Str, Int] -> Int, Intrinsic(StrIndexOfFrom)),
            // a Float's shortest text that reads back as the same double:
            // what the api codec writes (spec/api.md § Codecs)
            row!("__float_text", PURE, [Float] -> Str, Intrinsic(StrFloatTextRaw)),
            // `index_of_from` for a caller holding the length (a view's
            // `n`): no strlen per call, so a scan with it is linear. The
            // range family's contract, the caller owns the bound; `find`
            // is the view's safe form.
            row!("range_index_of", PURE, [Str, Int, Str, Int] -> Int, Intrinsic(StrRangeIndexOf)),
            row!("find", PURE, [Named("__StrByteView"), Str, Int] -> Int, Renamed),
            row!("contains", PURE, [Str, Str] -> Bool, Intrinsic(StrContains)),
            // #353: the everyday predicates. The runtime carried
            // `lotus_str_contains` / `_starts_with` all along; `ends_with` is
            // new. Pure reads over immutable data — no effects.
            row!("split_into", PURE, [Str, Str, Any] -> Unit, Intrinsic(StrSplitInto)),
            row!("join", PURE, [Any, Str] -> Str, Intrinsic(StrJoin)),
            row!("cp_count", PURE, [Str] -> Int, Intrinsic(StrCpCount)),
            row!("cp_at", PURE, [Str, Int] -> Int, Intrinsic(StrCpAt)),
            row!("cp_size", PURE, [Str, Int] -> Int, Intrinsic(StrCpSize)),
            row!("starts_with", PURE, [Str, Str] -> Bool, Intrinsic(StrStartsWith)),
            row!("ends_with", PURE, [Str, Str] -> Bool, Intrinsic(StrEndsWith)),
            row!("lower", PURE, [Str] -> Str, Intrinsic(StrLower)),
            row!("pad_left", PURE, [Str, Int, Str] -> Str, Intrinsic(StrPadLeft)),
            row!("pad_right", PURE, [Str, Int, Str] -> Str, Intrinsic(StrPadRight)),
            row!("parse_decimal", PURE, [Str] -> Decimal ! "ParseError", Intrinsic(StrParseDecimal)),
            row!("parse_float", PURE, [Str] -> Float ! "ParseError", Intrinsic(StrParseFloat)),
            row!("parse_int", PURE, [Str] -> Int ! "ParseError", Intrinsic(StrParseInt)),
            row!("range_eq", PURE, [Str, Int, Int, Str] -> Bool, Intrinsic(StrRangeEq)),
            row!("range_parse_decimal", PURE, [Str, Int, Int] -> Decimal ! "ParseError", Intrinsic(StrRangeParseDecimal)),
            row!("range_parse_int", PURE, [Str, Int, Int] -> Int ! "ParseError", Intrinsic(StrRangeParseInt)),
            row!("repeat", PURE, [Str, Int] -> Str, Intrinsic(StrRepeat)),
            row!("replace", PURE, [Str, Str, Str] -> Str, Intrinsic(StrReplace)),
            row!("substring", PURE, [Str, Int, Int] -> Str, Intrinsic(StrSubstring)),
            row!("trim", PURE, [Str] -> Str, Intrinsic(StrTrim)),
            row!("upper", PURE, [Str] -> Str, Intrinsic(StrUpper)),
            // GH #1995 S3: the splits and trims a program otherwise writes
            // with a magic offset, Hale bodies in `str_helpers.hl`. `cut`
            // and `cut_last` return a tuple, which the signature
            // vocabulary has no word for: the checker reads their types
            // from the bodies.
            row!("cut", PURE, _, Renamed),
            row!("cut_last", PURE, _, Renamed),
            row!("eq_ignore_case", PURE, [Str, Str] -> Bool, Renamed),
            row!("last_index_of", PURE, [Str, Str] -> Int, Renamed),
            row!("parse_bool", PURE, [Str] -> Bool ! "ParseError", Renamed),
            row!("trim_end", PURE, [Str] -> Str, Renamed),
            row!("trim_prefix", PURE, [Str, Str] -> Str, Renamed),
            row!("trim_start", PURE, [Str] -> Str, Renamed),
            row!("trim_suffix", PURE, [Str, Str] -> Str, Renamed),
            // GH #1995 S2: the text `for` sources. Not functions: the
            // desugar sequence rewrites every `for x in std::str::split(s,
            // sep)` (`lines(s)`, `words(s)`) into one `while` over a view
            // (`hale_syntax::str_sources`), and the checker refuses a call
            // left as written, so nothing lowers one. No signature: there is
            // no value to type. Pure, as every call the loop is made of.
            row!("lines", PURE, _, Unlowered),
            row!("split", PURE, _, Unlowered),
            row!("words", PURE, _, Unlowered),
        ],
        open_prefixes: &[],
    },
    NsSurface {
        ns: &["term"],
        fns: &[
            row!("__raw_disable", SYSCALL, [] -> Int, Intrinsic(TermRawDisableRaw)),
            row!("__raw_enable", SYSCALL, [] -> Int, Intrinsic(TermRawEnableRaw)),
            row!("__size_packed", SYSCALL, [] -> Int, Intrinsic(TermSizePackedRaw)),
            row!("is_tty", SYSCALL, [Int] -> Bool, Intrinsic(TermIsTty)),
            row!("size", SYSCALL, _, Renamed),
        ],
        open_prefixes: &[],
    },
    NsSurface {
        ns: &["test"],
        fns: &[
            row!("assert", PURE, [Bool, Str] -> Unit, HaleBody("__test_assert")),
            row!("assert_eq_int", PURE, [Int, Int, Str] -> Unit, HaleBody("__test_assert_eq_int")),
            row!("assert_eq_str", PURE, [Str, Str, Str] -> Unit, HaleBody("__test_assert_eq_str")),
            // A Float compare within a tolerance; its failure prints both
            // values and the difference.
            row!("assert_near", PURE, [Float, Float, Float, Str] -> Unit, HaleBody("__test_assert_near")),
            // GH #230 / #717: the pass counter and the recorded-failure
            // latch, called by the `__test_assert*` bodies and
            // `__test_fail_trailer`.
            internal!("__failed", [] -> Int, Intrinsic(TestFailedRaw)),
            internal!("__note_fail", [] -> Unit, Intrinsic(TestNoteFailRaw)),
            internal!("__note_pass", [] -> Unit, Intrinsic(TestNotePassRaw)),
            internal!("__passes", [] -> Int, Intrinsic(TestPassesRaw)),
        ],
        open_prefixes: &[],
    },
    NsSurface {
        ns: &["text"],
        fns: &[
            row!("is_alnum", PURE, [Int] -> Bool, Intrinsic(TextIsAlnum)),
            // std::text byte-class predicates + tokenizer (vec target is a
            // user @form(vec) locus — Any).
            row!("is_alpha", PURE, [Int] -> Bool, Intrinsic(TextIsAlpha)),
            row!("is_digit", PURE, [Int] -> Bool, Intrinsic(TextIsDigit)),
            row!("is_whitespace", PURE, [Int] -> Bool, Intrinsic(TextIsWhitespace)),
            row!("is_word_char", PURE, [Int] -> Bool, Intrinsic(TextIsWordChar)),
            row!("md_to_html", PURE, [Str] -> Str, HaleBody("__md_to_html")),
            row!("tokenize_words_into", PURE, [Str, Any] -> Unit, Intrinsic(TextTokenizeWordsInto)),
        ],
        open_prefixes: &[],
    },
    NsSurface {
        ns: &["text", "base64"],
        fns: &[
            row!("decode", PURE, [Str] -> Bytes, Intrinsic(TextBase64Decode)),
            row!("encode", PURE, [Bytes] -> Str, Intrinsic(TextBase64Encode)),
            row!("url_encode", PURE, [Bytes] -> Str, Intrinsic(TextBase64UrlEncode)),
        ],
        open_prefixes: &[],
    },
    // std::url: percent-encoding, Hale bodies in `url.hl`.
    NsSurface {
        ns: &["url"],
        fns: &[
            row!("decode", PURE, [Str] -> Str, Renamed),
            row!("decode_query", PURE, [Str] -> Str, Renamed),
            row!("encode", PURE, [Str] -> Str, Renamed),
        ],
        open_prefixes: &[],
    },
    NsSurface {
        ns: &["time"],
        // GH #1076 (U4): `Duration` and `Time` are declared in the stdlib's
        // seed (`hale-stdlib/hl/time.hl`: the time catalogue, `type
        // Duration = quantity Int in ns;`, `type Time = point Duration;`).
        // Each is the primitive a type position reads by its name, so these
        // rows take and return them as `SigTy::Duration` and `SigTy::Time`,
        // nanoseconds at the C boundary as they always were.
        fns: &[
            // #353: the inverse of `time_from_unix`, which already yields
            // ISO-8601 text. Returns unix seconds. UTC only, and PURE — it
            // reads no clock and no TZ.
            row!("parse_iso8601", PURE, [Str] -> Int ! "ParseError", Intrinsic(TimeParseIso8601)),
            row!("can_parse_iso8601", PURE, [Str] -> Bool, Intrinsic(TimeCanParseIso8601)),
            // GH #607: Time is a value. `current()` reads the wall clock as an
            // instant (`now()` stays epoch seconds as Int);
            // `iso8601` / `parse_time` round-trip through text; `unix` and
            // `nanos` / `from_nanos` are the integer views.
            row!("current", TIME, [] -> Time, Intrinsic(TimeCurrent)),
            row!("iso8601", PURE, [Time] -> Str, Intrinsic(TimeIso8601)),
            row!("parse_time", PURE, [Str] -> Time ! "ParseError", Intrinsic(TimeParseTime)),
            // GH #1948: RFC 3339 with its offset applied, a Hale body
            // (`time_rfc3339.hl`) over `parse_time` and the integer views.
            row!("parse_rfc3339", PURE, _, Renamed),
            row!("unix", PURE, [Time] -> Int, Intrinsic(TimeUnix)),
            row!("nanos", PURE, [Time] -> Int, Intrinsic(TimeNanos)),
            row!("from_nanos", PURE, [Int] -> Time, Intrinsic(TimeFromNanos)),
            // std::time — sleep takes Duration (Int rejected in lowering);
            // now() is epoch SECONDS as Int; time_from_unix returns Time.
            row!("monotonic", TIME, [] -> Duration, Intrinsic(TimeMonotonic)),
            row!("monotonic_ns", TIME, [] -> Int, Intrinsic(TimeMonotonicNs)),
            row!("now", TIME, [] -> Int, Intrinsic(TimeNow)),
            row!("sleep", SYSCALL | BLOCK | TIME, [Duration] -> Unit, Intrinsic(TimeSleep)),
            // A bounded wait for work: `sleep`, except that on the main
            // thread a foreign-thread delivery to its bus queue ends it
            // (`lotus_bus_queue_idle_wait`). `api_rpc.hl`'s `wait()` is its
            // one caller.
            row!("__idle_wait", SYSCALL | BLOCK | TIME, [Duration] -> Unit, Intrinsic(TimeIdleWaitRaw)),
            row!("time_from_unix", PURE, [Int] -> Time, Intrinsic(TimeTimeFromUnix)),
        ],
        open_prefixes: &[],
    },
];

/// One id per natively lowered stdlib function (a row whose lowering is
/// [`Lower::Intrinsic`]), in table order. The name is mechanical and
/// injective: the path's segments after `std` in CamelCase, a leading
/// `__` rendered as a trailing `Raw` (`std::io::tcp::__connect` is
/// `IoTcpConnectRaw`). `stdlib_registry_parity` holds every row's id to that
/// rendering of its path, and this file's tests no two rows to one id.
/// GH #2132: what a fixed-width integer's native function does, for
/// every width ([`IntrinsicId::fixed_int`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FixedIntOp {
    CheckedAdd,
    CheckedSub,
    CheckedMul,
    CheckedDiv,
    Max,
    Min,
    WrappingAdd,
    WrappingSub,
    WrappingMul,
    WrappingShl,
    WrappingShr,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum IntrinsicId {
    RegexMatches,
    RegexFind,
    RegexValid,
    BusLocalDispatchRaw,
    BusBindingFailRaw,
    BusTransportRealizeRaw,
    BusTransportReclaimRaw,
    BusTransportSpawnServerRaw,
    IoMirrorNewRaw,
    IoMirrorFreeRaw,
    IoMirrorRecvIntoRaw,
    IoMirrorCommitRaw,
    IoMirrorConsumeRaw,
    IoMirrorReadableRaw,
    IoMirrorWritableRaw,
    IoMirrorLenRaw,
    IoMirrorCapacityRaw,
    BytesIsAllocFailRaw,
    BytesAt,
    BytesClone,
    BytesConcat,
    BytesFindByte,
    BytesFromInt,
    BytesFromString,
    BytesReadF32Le,
    BytesReadF64Be,
    BytesReadF64Le,
    BytesReadI16Be,
    BytesReadI16Le,
    BytesReadI32Be,
    BytesReadI32Le,
    BytesReadI64Be,
    BytesReadI64Le,
    BytesReadI8,
    BytesReadU16Be,
    BytesReadU16Le,
    BytesReadU32Be,
    BytesReadU32Le,
    BytesReadU64Be,
    BytesReadU64Le,
    BytesReadU8,
    BytesSlice,
    BytesWriteF32Le,
    BytesWriteF64Be,
    BytesWriteF64Le,
    BytesWriteI16Be,
    BytesWriteI16Le,
    BytesWriteI32Be,
    BytesWriteI32Le,
    BytesWriteI64Be,
    BytesWriteI64Le,
    BytesWriteI8,
    BytesWriteU16Be,
    BytesWriteU16Le,
    BytesWriteU32Be,
    BytesWriteU32Le,
    BytesWriteU64Be,
    BytesWriteU64Le,
    BytesWriteU8,
    BytesBuilderAppendRaw,
    BytesBuilderAppendF32Raw,
    BytesBuilderAppendF64Raw,
    BytesBuilderAppendPadRaw,
    BytesBuilderAppendScalarRaw,
    BytesBuilderAppendSliceRaw,
    BytesBuilderAppendStrRaw,
    BytesBuilderClearRaw,
    BytesBuilderFinishRaw,
    BytesBuilderFreeRaw,
    BytesBuilderLenRaw,
    BytesBuilderNewRaw,
    BytesBuilderShiftFrontRaw,
    BytesBuilderTruncateRaw,
    BytesBuilderSnapshotRaw,
    BytesBuilderTextViewRaw,
    BytesBuilderViewRaw,
    BytesBuilderXorMaskIntoRaw,
    TarEntries,
    TarEntryData,
    TarEntryName,
    TarEntrySize,
    TarEntryType,
    TarFinish,
    TarPack,
    TarPackDir,
    CompressGunzip,
    CompressGzip,
    CompressUnzstd,
    CompressZstd,
    CryptoCrc32,
    CryptoEcdsaP256Sign,
    CryptoEcdsaP256Verify,
    CryptoEd25519PublicKeyRaw,
    CryptoEd25519Sign,
    CryptoEd25519Verify,
    CryptoHmacSha256,
    CryptoHmacSha384,
    CryptoHmacSha512,
    CryptoKeccak256,
    CryptoMldsaKeygenRaw,
    CryptoMldsaSignRaw,
    CryptoMldsaVerifyRaw,
    CryptoMlkemDecapsRaw,
    CryptoMlkemEncapsRaw,
    CryptoMlkemKeygenRaw,
    CryptoSlhdsaKeygenRaw,
    CryptoSlhdsaSignRaw,
    CryptoSlhdsaVerifyRaw,
    CryptoArgon2idRaw,
    CryptoBlake2bRaw,
    CryptoX25519Raw,
    CryptoX25519PublicKeyRaw,
    CryptoXchacha20poly1305OpenRaw,
    CryptoXchacha20poly1305SealRaw,
    CryptoRsaPssSha256Sign,
    CryptoRsaPssSha256Verify,
    CryptoSecp256k1PublicKeyRaw,
    CryptoSecp256k1RecoverRaw,
    CryptoSecp256k1SignRaw,
    CryptoSecp256k1Verify,
    CryptoSha1,
    CryptoSha256,
    CryptoSha256File,
    CryptoSha256FinishRaw,
    CryptoSha256FreeRaw,
    CryptoSha256NewRaw,
    CryptoSha256UpdateRaw,
    CryptoSha512,
    RingSpscEmitRaw,
    RingSpscInitRaw,
    RingSpscNoteDropRaw,
    RingSpscReadRaw,
    RingSpscSetTagBRaw,
    DecimalFormat,
    DecimalFromFloat,
    DecimalFromInt,
    DecimalToFloat,
    I256AddOverflowsRaw,
    I256FromBeBytesRaw,
    I256FromBitsRaw,
    I256LowRaw,
    I256MulDivRaw,
    I256MulDivOverflowsRaw,
    I256MulOverflowsRaw,
    I256ParseRaw,
    I256ParsesRaw,
    I256SubOverflowsRaw,
    I256FromInt,
    I256Max,
    I256Min,
    I256ToBeBytes,
    I256ToHex,
    U256AddOverflowsRaw,
    U256FromBeBytesRaw,
    U256FromBitsRaw,
    U256LowRaw,
    U256MulDivRaw,
    U256MulDivOverflowsRaw,
    U256MulOverflowsRaw,
    U256ParseRaw,
    U256ParsesRaw,
    U256SubOverflowsRaw,
    U256FromInt,
    U256Max,
    U256ToBeBytes,
    U256ToHex,
    U64FromFloatRaw,
    U64ParseRaw,
    U64ParsesRaw,
    U64FromBits,
    U64FromInt,
    U64Max,
    U64ToBeBytes,
    U64ToBits,
    U64ToHex,
    U64ToLeBytes,
    U64WrappingAdd,
    U64WrappingMul,
    U64WrappingShl,
    U64WrappingShr,
    U64WrappingSub,
    I32Max,
    I32Min,
    I32WrappingAdd,
    I32WrappingMul,
    I32WrappingShl,
    I32WrappingShr,
    I32WrappingSub,
    U32Max,
    U32Min,
    U32WrappingAdd,
    U32WrappingMul,
    U32WrappingShl,
    U32WrappingShr,
    U32WrappingSub,
    I16Max,
    I16Min,
    I16WrappingAdd,
    I16WrappingMul,
    I16WrappingShl,
    I16WrappingShr,
    I16WrappingSub,
    U16Max,
    U16Min,
    U16WrappingAdd,
    U16WrappingMul,
    U16WrappingShl,
    U16WrappingShr,
    U16WrappingSub,
    I8Max,
    I8Min,
    I8WrappingAdd,
    I8WrappingMul,
    I8WrappingShl,
    I8WrappingShr,
    I8WrappingSub,
    U8Max,
    U8Min,
    U8WrappingAdd,
    U8WrappingMul,
    U8WrappingShl,
    U8WrappingShr,
    U8WrappingSub,
    I32CheckedAdd,
    I32CheckedDiv,
    I32CheckedMul,
    I32CheckedSub,
    U32CheckedAdd,
    U32CheckedDiv,
    U32CheckedMul,
    U32CheckedSub,
    I16CheckedAdd,
    I16CheckedDiv,
    I16CheckedMul,
    I16CheckedSub,
    U16CheckedAdd,
    U16CheckedDiv,
    U16CheckedMul,
    U16CheckedSub,
    I8CheckedAdd,
    I8CheckedDiv,
    I8CheckedMul,
    I8CheckedSub,
    U8CheckedAdd,
    U8CheckedDiv,
    U8CheckedMul,
    U8CheckedSub,
    DiagHeapAllocCount,
    DiagSyscallCount,
    EnvArg,
    EnvArgOr,
    EnvArgsCount,
    EnvVar,
    EnvVarExists,
    ObserveRegistryRaw,
    ObserveDropRegistryRaw,
    ObserveSeriesRaw,
    ObserveAddRaw,
    ObserveSetRaw,
    ObserveObserveRaw,
    ObserveSnapshotRaw,
    ObserveSnapStrRaw,
    ObserveSnapNumRaw,
    ObserveSnapIntRaw,
    ObserveEventsTakeRaw,
    ObserveEventStrRaw,
    ObserveEventIntRaw,
    ObserveEventsDroppedRaw,
    IoFileAtEofRaw,
    IoFileCloseRaw,
    IoFileOpenRaw,
    IoFileReadLineRaw,
    IoFileSeekRaw,
    IoFileWriteBytesRaw,
    IoFsExtension,
    IoFsFileExists,
    IoFsFileSize,
    IoFsIsDir,
    IoFsIsFile,
    IoFsListDirAt,
    IoFsListDirCount,
    IoFsMkdir,
    IoFsMktemp,
    IoFsReadBytes,
    IoFsReadFile,
    IoFsRename,
    IoFsUnlink,
    IoFsWriteBytes,
    IoFsWriteFile,
    IoFsWritePrivateRaw,
    IoFsWriteFileAppend,
    IoH2AliveRaw,
    IoH2CloseRaw,
    IoH2DrainRaw,
    IoH2EvBytesRaw,
    IoH2EvCodeRaw,
    IoH2EvStreamRaw,
    IoH2FeedRaw,
    IoH2GoawayRaw,
    IoH2OpenRaw,
    IoH2PollRaw,
    IoH2ResetRaw,
    IoH2RespondRaw,
    IoStdinReadByte,
    IoStdinReadLine,
    IoStdinReadLineStatus,
    IoStdoutWriteBytes,
    IoUnixConnect,
    IoUnixConnectWait,
    IoUnixGroupId,
    IoUnixListenSocket,
    IoUnixPeerGid,
    IoUnixPeerGroupAt,
    IoUnixPeerGroupsCount,
    IoUnixPeerPid,
    IoUnixReleasePathRaw,
    IoUnixPeerUid,
    IoUnixUserId,
    ApiRvLookupRaw,
    ApiRvNameRaw,
    ApiRvOpenRaw,
    ApiRvPutRaw,
    ApiRvStartRaw,
    ApiRvTakeRaw,
    ApiRvWaitRaw,
    ApiRvFrameOpenRaw,
    ApiRvFrameCloseRaw,
    IoTcpAcceptOneRaw,
    IoTcpCloseFdRaw,
    IoTcpConnectRaw,
    IoTcpIoErrorKindRaw,
    IoTcpIoErrorDetailRaw,
    /// `std::net::__resolve` (GH #1908).
    NetResolveRaw,
    IoTcpLastIoStatusRaw,
    IoTcpListenSocketRaw,
    IoTcpParksRaw,
    IoTcpOnPoolRaw,
    IoTcpNameListenerRaw,
    IoTcpStopListenerRaw,
    IoTcpLocalPortRaw,
    IoTcpRecvRaw,
    IoTcpRecvBytesRaw,
    IoTcpSendRaw,
    IoTcpSendBytesRaw,
    IoTcpSendBytesUntilRaw,
    IoTcpSetRecvTimeoutNsRaw,
    IoTcpShutdownListenSocketRaw,
    IoTcpAcceptOne,
    IoTcpCloseFd,
    IoTcpConnect,
    IoTcpConnectWait,
    IoTcpConnectWithin,
    IoTcpLastRecvKernelNs,
    IoTcpLastRecvUserNs,
    IoTcpListenSocket,
    IoTcpRecvInto,
    IoTcpRecvStampedInto,
    IoTcpSetNodelay,
    IoTcpSetRecvTimeout,
    IoTcpSetRxTimestamps,
    IoTcpSetSendTimeout,
    IoSockoptIpprotoIp,
    IoSockoptIpprotoIpv6,
    IoSockoptIpprotoTcp,
    IoSockoptIpprotoUdp,
    IoSockoptIpAddMembership,
    IoSockoptIpDropMembership,
    IoSockoptIpMtuDiscover,
    IoSockoptIpMulticastIf,
    IoSockoptIpMulticastLoop,
    IoSockoptIpMulticastTtl,
    IoSockoptIpPktinfo,
    IoSockoptIpPmtudiscDo,
    IoSockoptIpPmtudiscDont,
    IoSockoptIpPmtudiscProbe,
    IoSockoptIpPmtudiscWant,
    IoSockoptIpTos,
    IoSockoptIpTtl,
    IoSockoptSolSocket,
    IoSockoptSoBindtodevice,
    IoSockoptSoBroadcast,
    IoSockoptSoKeepalive,
    IoSockoptSoLinger,
    IoSockoptSoPriority,
    IoSockoptSoRcvbuf,
    IoSockoptSoRcvtimeo,
    IoSockoptSoReuseaddr,
    IoSockoptSoReuseport,
    IoSockoptSoSndbuf,
    IoSockoptSoSndtimeo,
    IoSockoptTcpNodelay,
    IoTlsAcceptOptsRaw,
    IoTlsAlpnSelectedRaw,
    IoTlsClose,
    IoTlsConnect,
    IoTlsConnectOptsRaw,
    IoTlsConnectWithin,
    IoTlsLastRecvKernelNs,
    IoTlsLastRecvUserNs,
    IoTlsPeerCertSha256Raw,
    IoTlsRecvBytes,
    IoTlsRecvBytesUntilRaw,
    IoTlsRecvInto,
    IoTlsRecvIntoUntilRaw,
    IoTlsRecvStampedInto,
    IoTlsRecvStatusRaw,
    IoTlsSendBytes,
    IoTlsSendBytesUntilRaw,
    IoTlsSetNodelay,
    IoTlsSetRecvTimeout,
    IoTlsSetRxTimestamps,
    IoTlsSetSendTimeout,
    IoTlsUpgrade,
    IoTlsUpgradeOptsRaw,
    IoUdpBindRaw,
    IoUdpCloseRaw,
    IoUdpRecvRaw,
    IoUdpSendRaw,
    IoUdpBind,
    IoUdpClose,
    IoUdpGetOptionInt,
    IoUdpJoinGroup,
    IoUdpLastSourceHost,
    IoUdpLastSourcePort,
    IoUdpLeaveGroup,
    IoUdpRecv,
    IoUdpRecvInto,
    IoUdpRecvWithSource,
    IoUdpSend,
    IoUdpSetMulticastIface,
    IoUdpSetMulticastLoop,
    IoUdpSetMulticastTtl,
    IoUdpSetOptionBool,
    IoUdpSetOptionInt,
    IoUdpSetRecvTimeout,
    IoUdpSetSendTimeout,
    JsonNextNonWs,
    JsonNextQuoteOrBs,
    JsonNextStructOrQuote,
    TsNodeChild,
    TsNodeChildCount,
    TsNodeEndByte,
    TsNodeIsNamed,
    TsNodeKind,
    TsNodeNamedChild,
    TsNodeNamedChildCount,
    TsNodeStartByte,
    TsNodeText,
    TsParseGo,
    TsRootNode,
    ShmLastRecordKernelNs,
    ShmLastRecordSeq,
    ShmLastRecordUserNs,
    MathAcos,
    MathAsin,
    MathAtan,
    MathAtan2,
    MathCeil,
    MathCos,
    MathExp,
    MathFloatToInt,
    MathFloor,
    MathInf,
    MathIntToFloat,
    MathIsNan,
    MathLog,
    MathNan,
    MathPow,
    MathRound,
    MathSin,
    MathSqrt,
    MathTan,
    MathTanh,
    MathTrunc,
    OsGetrandom,
    ProcessKillEscalateRaw,
    ProcessPipeReadRaw,
    ProcessPipeWriteRaw,
    ProcessSignalPidRaw,
    ProcessSpawnRaw,
    ProcessSpawnWithRaw,
    ProcessRunWithRaw,
    ProcessWaitDeadlineRaw,
    ProcessTryWaitPidRaw,
    ProcessWaitPidRaw,
    ProcessDumpArenaResidency,
    ProcessDumpPoolResidency,
    ProcessExit,
    /// GH #1477: `std::process::__probes_start(port)`, a
    /// `std::observe::Probes` param's birth: the runtime's probe thread
    /// on `port`.
    ProcessProbesStartRaw,
    ProcessPid,
    ProcessUid,
    ProcessRssBytes,
    ProcessPeakRssBytes,
    ProcessRun,
    RandNextInt,
    RandSeedFromTime,
    StrBuilderAppend,
    StrBuilderFinish,
    StrBuilderLen,
    StrBuilderNew,
    StrByteAtUnchecked,
    StrCanParseFloat,
    StrCanParseInt,
    StrClone,
    StrFromBytes,
    StrRangeCopy,
    StrIndexOf,
    StrIndexOfFrom,
    StrFloatTextRaw,
    StrRangeIndexOf,
    StrContains,
    StrSplitInto,
    StrJoin,
    StrCpCount,
    StrCpAt,
    StrCpSize,
    StrStartsWith,
    StrEndsWith,
    StrLower,
    StrPadLeft,
    StrPadRight,
    StrParseDecimal,
    StrParseFloat,
    StrParseInt,
    StrRangeEq,
    StrRangeParseDecimal,
    StrRangeParseInt,
    StrRepeat,
    StrReplace,
    StrSubstring,
    StrTrim,
    StrUpper,
    TermRawDisableRaw,
    TermRawEnableRaw,
    TermSizePackedRaw,
    TermIsTty,
    TestFailedRaw,
    TestNoteFailRaw,
    TestNotePassRaw,
    TestPassesRaw,
    TextIsAlnum,
    TextIsAlpha,
    TextIsDigit,
    TextIsWhitespace,
    TextIsWordChar,
    TextTokenizeWordsInto,
    TextBase64Decode,
    TextBase64Encode,
    TextBase64UrlEncode,
    TimeParseIso8601,
    TimeCanParseIso8601,
    TimeCurrent,
    TimeIso8601,
    TimeParseTime,
    TimeUnix,
    TimeNanos,
    TimeFromNanos,
    TimeMonotonic,
    TimeMonotonicNs,
    TimeNow,
    TimeSleep,
    TimeIdleWaitRaw,
    TimeTimeFromUnix,
}

/// Longest-prefix namespace lookup for a full `std::...` path
/// (segs INCLUDING the leading "std"). Returns the surface and the
/// index of the fn-name segment.
pub fn lookup(segs: &[&str]) -> Option<(&'static NsSurface, usize)> {
    if segs.first() != Some(&"std") {
        return None;
    }
    let mut best: Option<(&'static NsSurface, usize)> = None;
    for s in SURFACES {
        let want = s.ns.len();
        // Path must be exactly ns + one fn segment.
        if segs.len() == want + 2 && segs[1..=want] == *s.ns {
            match best {
                Some((b, _)) if b.ns.len() >= want => {}
                _ => best = Some((s, want + 1)),
            }
        }
    }
    best
}

/// True iff the full path names a known stdlib locus/type (never a
/// fn typo).
pub fn is_locus_path(segs: &[&str]) -> bool {
    LOCUS_PATHS.iter().any(|p| *p == segs)
}

/// Nearest tabled namespace, for the did-you-mean on an unknown one.
fn nearest_namespace(segs: &[&str]) -> Option<String> {
    let want = segs.join("::");
    let mut best: Option<(String, usize)> = None;
    for s in SURFACES {
        let cand = s.ns.join("::");
        let d = edit_distance(&want, &cand);
        if d * 2 <= cand.len().max(want.len()) {
            match &best {
                Some((_, bd)) if *bd <= d => {}
                _ => best = Some((cand, d)),
            }
        }
    }
    best.map(|(n, _)| n)
}

/// Stdlib types a program reaches for under a name they do not have
/// (GH #1948): the path written, the type it means, and how it is used
/// for what the name suggests. Read by [`type_hint`].
const MOVED_TYPES: &[(&[&str], &str, &str)] = &[(
    &["std", "str", "Builder"],
    "std::bytes::BytesBuilder",
    "It builds text too: `append_str(s)`, then `text_view()` (no copy) or `finish()`",
)];

/// The did-you-mean for a `std::` type path that names nothing
/// (GH #1948): a tabled move ([`MOVED_TYPES`]), else the one stdlib type
/// of the same name in another namespace (`std::http::Listener` →
/// `std::io::tcp::Listener`). `segs` includes the leading `std`.
pub fn type_hint(segs: &[&str]) -> Option<String> {
    if let Some((_, to, how)) = MOVED_TYPES.iter().find(|(from, _, _)| *from == segs) {
        return Some(format!("did you mean `{to}`? {how}"));
    }
    let last = segs.last()?;
    let mut same: Vec<String> =
        LOCUS_PATHS.iter().filter(|p| p.last() == Some(last) && **p != segs).map(|p| p.join("::")).collect();
    same.dedup();
    match same.as_slice() {
        [one] => Some(format!("did you mean `{one}`?")),
        _ => None,
    }
}

/// Every public stdlib fn named `name`, by its full path, in table
/// order (GH #1948): the did-you-mean for a bare call that names nothing
/// (`substring(s, 0, 2)` → `std::str::substring`). A stdlib fn is called
/// by its path.
pub fn fn_paths_named(name: &str) -> Vec<String> {
    SURFACES
        .iter()
        .filter(|s| s.public().any(|f| f.name == name))
        .map(|s| format!("std::{}::{}", s.ns.join("::"), name))
        .collect()
}

/// Nearest known name within the namespace, for the did-you-mean
/// hint. Only offered when the edit distance is small relative to
/// the name length (a distance-2 match on a 3-char name is noise).
pub fn suggest(surface: &NsSurface, name: &str) -> Option<&'static str> {
    let mut best: Option<(&'static str, usize)> = None;
    for entry in surface.public() {
        let cand = &entry.name;
        let d = edit_distance(name, cand);
        match best {
            Some((_, bd)) if bd <= d => {}
            _ => best = Some((cand, d)),
        }
    }
    match best {
        Some((cand, d)) if d <= 2 && name.len() >= 4 => Some(cand),
        Some((cand, 1)) => Some(cand),
        _ => None,
    }
}

/// GH #2420: up to three public fns of `surface` that share a word with
/// `name` — one contains the other (at least three characters) — nearest
/// first. For a guess no row is within edit distance of, these are what
/// the reader meant to find; an unrelated name is never offered.
pub fn related(surface: &NsSurface, name: &str) -> Vec<&'static str> {
    let lower = name.to_ascii_lowercase();
    let mut found: Vec<(&'static str, usize)> = surface
        .public()
        .filter(|e| !e.name.starts_with("__"))
        .filter(|e| {
            let c = e.name.to_ascii_lowercase();
            (c.len() >= 3 && lower.contains(&c)) || (lower.len() >= 3 && c.contains(&lower))
        })
        .map(|e| (e.name, edit_distance(name, e.name)))
        .collect();
    found.sort_by(|a, b| a.1.cmp(&b.1).then(a.0.cmp(b.0)));
    found.dedup_by(|a, b| a.0 == b.0);
    found.into_iter().take(3).map(|(n, _)| n).collect()
}

/// GH #241: generic nearest-name suggestion for user-scope
/// diagnostics (unknown field/method/type names), same threshold
/// policy as the stdlib `suggest` above: distance ≤ 2 on names of
/// length ≥ 4, or distance 1 on anything.
pub fn nearest_name<'a, I>(name: &str, candidates: I) -> Option<String>
where
    I: IntoIterator<Item = &'a str>,
{
    let mut best: Option<(&'a str, usize)> = None;
    for cand in candidates {
        let d = edit_distance(name, cand);
        match best {
            Some((_, bd)) if bd <= d => {}
            _ => best = Some((cand, d)),
        }
    }
    match best {
        Some((cand, d)) if d <= 2 && name.len() >= 4 => {
            Some(cand.to_string())
        }
        Some((cand, 1)) => Some(cand.to_string()),
        _ => None,
    }
}

/// GH #2068: up to `n` of `candidates` nearest `name`, nearest first:
/// within an edit distance of a third of the name's length (at least 2),
/// or sharing its first three letters.
pub fn nearest_names<'a, I>(name: &str, candidates: I, n: usize) -> Vec<&'a str>
where
    I: IntoIterator<Item = &'a str>,
{
    let limit = (name.len() / 3).max(2);
    let mut scored: Vec<(usize, &'a str)> = candidates
        .into_iter()
        .map(|c| (edit_distance(name, c), c))
        .filter(|(d, c)| *d <= limit || name.get(..3).is_some_and(|p| name.len() >= 3 && c.starts_with(p)))
        .collect();
    scored.sort();
    scored.into_iter().take(n).map(|(_, c)| c).collect()
}

fn edit_distance(a: &str, b: &str) -> usize {
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    let mut cur = vec![0usize; b.len() + 1];
    for i in 1..=a.len() {
        cur[0] = i;
        for j in 1..=b.len() {
            let cost = if a[i - 1] == b[j - 1] { 0 } else { 1 };
            cur[j] = (prev[j] + 1)
                .min(cur[j - 1] + 1)
                .min(prev[j - 1] + cost);
        }
        std::mem::swap(&mut prev, &mut cur);
    }
    prev[b.len()]
}

// GH #722: the advice strings. One per operation, shared by every
// spelling of it, so a new row cannot invent a call shape — the
// tests pin this set and typecheck each shape.
const LEN_OF_STRING: &str =
    "the length of a String is the builtin `len(s)`";
const LEN_OF_BYTES: &str = "the length of a Bytes is the builtin `len(b)`";
const LEN_OF_ARRAY: &str = "the length of an array is the builtin `len(a)`";
const ABS_OF: &str = "the absolute value of a number is the builtin `abs(x)`";
const MIN_OF: &str = "the smaller of two numbers is the builtin `min(a, b)`";
const MAX_OF: &str = "the larger of two numbers is the builtin `max(a, b)`";
const PRINT_TO: &str = "writing to stdout is the builtin `print(x)`";
const PRINTLN_TO: &str =
    "writing a line to stdout is the builtin `println(x)`";
const RENDER_AS: &str =
    "rendering a value as a String is the builtin `to_string(x)`";

/// GH #722: the conventional spellings — the `std::` path an author
/// arriving from Rust / Go / Python / Java reaches for — of
/// operations Hale answers with a BARE BUILTIN rather than a stdlib
/// fn. Edit distance cannot bridge a namespace→builtin move, and
/// left to itself it actively misleads: `std::string::len` drew
/// "did you mean `std::ring`?" and `std::math::min` drew "did you
/// mean `std::math::sin`?".
///
/// Every row's advice is a real builtin call shape at the arity the
/// codegen dispatch enforces (`lower_len_builtin`,
/// `lower_to_string_builtin` and `lower_math_builtin`: one arg for
/// `len`/`to_string`/`abs`, two for `min`/`max`; the printers are
/// variadic). Operations with NO builtin equivalent are deliberately
/// absent — `std::json::parse`, `std::str::concat` and
/// `std::str::to_lower` keep the plain unknown-fn diagnostic rather
/// than gain a suggestion that is not a valid call.
pub const BUILTIN_SPELLINGS: &[(&[&str], &str)] = &[
    (&["std", "bytes", "len"], LEN_OF_BYTES),
    (&["std", "cmp", "max"], MAX_OF),
    (&["std", "cmp", "min"], MIN_OF),
    (&["std", "fmt", "print"], PRINT_TO),
    (&["std", "fmt", "println"], PRINTLN_TO),
    (&["std", "io", "print"], PRINT_TO),
    (&["std", "io", "println"], PRINTLN_TO),
    (&["std", "io", "stdout", "print"], PRINT_TO),
    (&["std", "io", "stdout", "println"], PRINTLN_TO),
    (&["std", "math", "abs"], ABS_OF),
    (&["std", "math", "max"], MAX_OF),
    (&["std", "math", "min"], MIN_OF),
    (&["std", "str", "from_int"], RENDER_AS),
    (&["std", "str", "len"], LEN_OF_STRING),
    (&["std", "str", "length"], LEN_OF_STRING),
    (&["std", "str", "to_string"], RENDER_AS),
    (&["std", "string", "len"], LEN_OF_STRING),
    (&["std", "string", "length"], LEN_OF_STRING),
    (&["std", "vec", "len"], LEN_OF_ARRAY),
];

/// GH #722: the table lookup, consulted before either did-you-mean.
/// `None` for every path that is not a tabled spelling, so unrelated
/// unknown functions keep their existing diagnostic.
fn builtin_spelling_error(segs: &[&str]) -> Option<String> {
    let advice = BUILTIN_SPELLINGS
        .iter()
        .find(|(path, _)| *path == segs)
        .map(|(_, advice)| *advice)?;
    Some(format!(
        "`{}` is not a stdlib function; {}",
        segs.join("::"),
        advice
    ))
}

/// GH #722, member half: `s.len()` / `s.length` is the same
/// namespace→builtin move in member spelling. Returns the advice to
/// append to an existing "no field" error, for the primitives whose
/// length the `len` builtin actually answers — a `@form` collection
/// has a real `.len()` method and never reaches the error site.
pub fn builtin_member_advice(recv: &Ty, field: &str) -> Option<&'static str> {
    if !matches!(field, "len" | "length" | "size") {
        return None;
    }
    match recv {
        Ty::Prim(PrimType::String) | Ty::Prim(PrimType::StringView) => {
            Some(LEN_OF_STRING)
        }
        Ty::Prim(PrimType::Bytes) | Ty::Prim(PrimType::BytesView) => {
            Some(LEN_OF_BYTES)
        }
        _ => None,
    }
}

/// GH #1995 S3, the rest of the member half: `s.trim()` on a String is
/// the method spelling of a `std::str` free function, and Hale has no
/// methods on its primitives. For a field named like a public `std::str`
/// fn that takes the String first, the advice names the call to write
/// (`std::str::trim(s)`, `std::str::cut(s, …)`). The fns over a
/// `ByteView` take no String first and are not suggested.
pub fn str_fn_member_advice(recv: &Ty, field: &str) -> Option<String> {
    let ns = receiver_namespace(recv)?;
    if !receiver_fn_names(recv).contains(&field) {
        return None;
    }
    // GH #2068 (F.59): a call `x.trim()` is `std::str::trim(x)`; read
    // without the call it is no value.
    Some(format!("`{field}` is the fn `std::{ns}::{field}`, called on the value as `.{field}(…)`; it is not a field"))
}

/// GH #2068 (F.59): the namespace a receiver call on a value of `recv`
/// reads its fn from: `str` for a String, a StringView or a
/// `std::str::ByteView`, `bytes` for a Bytes, a BytesView or a BytesMut;
/// `None` for every other type, which has no receiver calls.
pub fn receiver_namespace(recv: &Ty) -> Option<&'static str> {
    match recv {
        Ty::Prim(PrimType::String | PrimType::StringView) => Some("str"),
        Ty::Prim(PrimType::Bytes | PrimType::BytesView | PrimType::BytesMut) => Some("bytes"),
        // a `std::str::ByteView`, a String's byte view, by the name its
        // declaration is merged under
        Ty::Named(n) if Some(n.as_str()) == byte_view_name() => Some("str"),
        _ => None,
    }
}

/// The merged name of `std::str::ByteView` (GH #720).
pub fn byte_view_name() -> Option<&'static str> {
    hale_stdlib::PATH_RENAMES.iter().find(|(p, _)| *p == ["std", "str", "ByteView"]).map(|(_, m)| *m)
}

/// GH #2068: whether `name` is a public fn of `std::str` or `std::bytes`,
/// the names a receiver call can spell: the check types a method call's
/// receiver to decide only for one of these.
pub fn is_receiver_fn_name(name: &str) -> bool {
    !name.starts_with("__")
        && ["str", "bytes"].iter().any(|ns| row(&["std", ns, name]).is_some_and(|f| f.is_public()))
}

/// GH #2068: the public fns of the receiver's namespace that take a value
/// of `recv` first, by name: what a receiver call on it may spell, and
/// what an unknown one is matched against. A fn written in Hale (no
/// signature row) is listed; the check confirms its first parameter.
pub fn receiver_fn_names(recv: &Ty) -> Vec<&'static str> {
    let Some(ns) = receiver_namespace(recv) else { return Vec::new() };
    let Some(surface) = SURFACES.iter().find(|s| s.ns == [ns]) else { return Vec::new() };
    surface
        .public()
        .filter(|f| !f.name.starts_with("__"))
        .filter(|f| match &f.sig {
            Some(sig) => sig.params.first().is_some_and(|p| *p != SigTy::Any && p.accepts(recv)),
            None => true,
        })
        .map(|f| f.name)
        .collect()
}

/// The stage-1 check: for a call whose callee is a `std::` path,
/// return an error message when the namespace is tabled and the fn
/// name is unknown. `None` means "fine or not our business".
pub fn unknown_fn_error(segs: &[&str]) -> Option<String> {
    if is_locus_path(segs) {
        return None;
    }
    // GH #722: a conventional spelling of a builtin is answered by
    // the explicit table, before either generic did-you-mean.
    if let Some(msg) = builtin_spelling_error(segs) {
        return Some(msg);
    }
    // #353 item 9: an UNTABLED namespace used to short-circuit here —
    // `lookup` returned None and the call was waved through as "not our
    // business". So `std::totally::fake()` passed `hale check` and only
    // codegen rejected it, which meant a typo'd or imagined stdlib call
    // was invisible to the checker, to the CI check gate and to the
    // LSP. `std::` is a closed namespace; an unknown one is an error.
    if lookup(segs).is_none() && segs.first() == Some(&"std") && segs.len() >= 2
    {
        let ns = segs[..segs.len() - 1].join("::");
        let known = nearest_namespace(&segs[1..segs.len() - 1]);
        let hint = match known {
            Some(k) => format!(" — did you mean `std::{}`?", k),
            None => String::new(),
        };
        return Some(format!("unknown stdlib namespace `{}`{}", ns, hint));
    }
    let (surface, fn_idx) = lookup(segs)?;
    let name = segs[fn_idx];
    if surface.public().any(|e| e.name == name) {
        return None;
    }
    if surface
        .open_prefixes
        .iter()
        .any(|p| name.starts_with(p))
    {
        return None;
    }
    let ns_path = format!("std::{}", surface.ns.join("::"));
    let hint = match suggest(surface, name) {
        Some(s) => format!(" — did you mean `{}::{}`?", ns_path, s),
        None => {
            // GH #2420: no near miss, but names that share a word with the
            // guess are the ones a reader wants listed (`splitlines` →
            // `split`, `lines`), never a far edit-distance guess.
            let rel = related(surface, name);
            if rel.is_empty() {
                String::new()
            } else {
                format!(
                    " — `{}` has {}",
                    ns_path,
                    rel.iter().map(|r| format!("`{r}`")).collect::<Vec<_>>().join(", ")
                )
            }
        }
    };
    Some(format!(
        "unknown stdlib function `{}::{}`{}",
        ns_path, name, hint
    ))
}

/// R2/#265: the effect classification for a fully-qualified stdlib
/// path (`["std", ns.., fn]`), or None when the path isn't in the
/// registry. UNCLASSIFIED entries are exactly that — the caller
/// must treat them as may-do-anything until #265 classifies the
/// surface.
/// Language BUILTINS that carry effects. These are not `std::` paths
/// — they are bare idents the parser knows — so they sit outside
/// `SURFACES` and were invisible to the frontier: a `@no_syscall` fn
/// could `println` freely while the violation diagnostic for
/// `std::io::fs::*` described the syscall class as covering "stdio".
/// The surface contradicted itself; writing to a stream is a
/// `write(2)`, it can block, and a hot-path certificate that permits
/// it is not certifying what it claims.
pub fn builtin_effects(name: &str) -> Option<EffectSet> {
    match name {
        "println" | "print" | "eprintln" | "eprint" => {
            Some(EffectSet::SYSCALL.union(EffectSet::STDIO))
        }
        _ => None,
    }
}

pub fn effects_for(segs: &[&str]) -> Option<EffectSet> {
    if segs.len() == 1 {
        return builtin_effects(segs[0]);
    }
    row(segs).filter(|f| f.is_public()).map(|f| f.effects)
}

/// GH #791: the `block`-classified stdlib leaves that **park** on a
/// `where async_io` cooperative pool instead of holding its worker.
///
/// The `block` classification in [`SURFACES`] is a property of the
/// CALL — "this waits" — and stays placement-independent: the same
/// `sleep` on a classic pool really does hold that pool's OS thread.
/// What depends on placement is whether waiting *stalls anyone
/// else*. On an async_io pool these leaves swap the coro out and the
/// worker goes on draining, so the placement-implied advisory
/// (`effects::placement_implied_diags`) must not count them — it
/// used to, which made every async handler that sleeps carry a
/// warning whose suggested fix (`@no_block`) is a compile error on
/// the correct program.
///
/// Enumerated from the park lowering, not guessed. Each entry's
/// lowering reaches a runtime primitive that calls
/// `lotus_coop_park_on_fd{,_deadline}` or
/// `lotus_time_sleep_park_try` when `lotus_io_on_async_io_pool()`,
/// and has no blocking fallback on that path:
///
/// | path | runtime primitive |
/// |---|---|
/// | `std::time::sleep` | `lotus_time_sleep_park_try` (timer-only park, PR #285) |
/// | `std::io::tcp::accept_one`, `__accept_one` | `lotus_tcp_accept_one` |
/// | `std::io::tcp::connect`, `connect_wait`, `connect_within`, `__connect` | `lotus_tcp_dial` (non-blocking `connect(2)` + `lotus_io_wait_fd`; the refused-retry backoff is a timer park) |
/// | `std::io::tcp::__recv` | `lotus_tcp_recv_str` |
/// | `std::io::tcp::__recv_bytes` | `lotus_tcp_recv_bytes` |
/// | `std::io::tcp::recv_into` | `lotus_tcp_recv_into` |
/// | `std::io::tcp::recv_stamped_into` | `lotus_tcp_recv_stamped` |
/// | `std::io::udp::recv`, `__recv`, `recv_with_source` | `lotus_udp_recvfrom_async` |
/// | `std::io::udp::recv_into` | `lotus_udp_recv_into` |
/// | `std::io::tls::recv_into`, `__recv_into_until`, `recv_stamped_into`, `recv_bytes`, `__recv_bytes_until` | `lotus_tls__read` (`SSL_read` on the non-blocking socket, each `WANT_READ` / `WANT_WRITE` a park) |
/// | `std::io::tls::connect`, `connect_within`, `upgrade` | the tcp dial, then `lotus_tls__handshake` (`SSL_connect` on the non-blocking socket, each `WANT_*` a park) |
/// | `std::io::tls::connect_with`, `connect_within_with`, `upgrade_with`, `__connect_opts`, `__upgrade_opts` | the same dial and handshake, from the options' context (`lotus_tls_connect_opts`, `lotus_tls_upgrade_opts`; the Hale bodies of `io_tls.hl` call nothing else that waits) |
/// | `std::io::tls::__recv_status` | `lotus_tls__read` (as `recv_bytes`), its answer saying how the read ended |
/// | `std::io::tls::__accept_opts` | the server's handshake on an accepted fd (`lotus_tls_accept_opts`: `SSL_accept` on the non-blocking socket, each `WANT_*` a park, bounded by `ServerOptions.handshake_timeout`) |
/// | `std::http::get`, `post`, `request` | Hale bodies (`http_client.hl`) whose every wait is one of the rows above or `tcp::__send_bytes` / `tls::send_bytes` (each a park on EPOLLOUT) |
///
/// | `std::io::fs::*` (all but `extension`), `std::io::file`'s `read_line` | `lotus_offload`: the call runs on a helper thread, the coro parks on its completion (GH #2532) |
/// | `std::net::resolve`, `__resolve` | `lotus_getaddrinfo`, the same way |
/// | `std::process::{run, run_with, __run_with, wait, __wait_pid}`, `std::io::stdin::read_line` | `lotus_offload`: the call on a helper thread (GH #2532) |
/// | `std::process::__wait_deadline`, `std::io::stdin::read_byte` | a timer park between its polls; a park on stdin's readiness |
///
/// The tcp dial resolves a non-numeric host through `lotus_getaddrinfo`
/// before it connects, so the lookup parks as the connect does (spec/stdlib.md
/// § std::io::tcp). With every TLS wait parking,
/// the `std::http` client (dial, `send_bytes`, `recv_bytes`, the 50 ms
/// retry `sleep`) reaches no leaf that holds the worker; the one-shot fns
/// are rows of their own (the advisory meets them by name, before their
/// bodies), so they are listed, and the `Client` locus's methods are
/// walked into.
///
/// A leaf's row here says two things: the advisory need not name it, and
/// other handlers may run before it answers. The second is what makes
/// `view_bindings` copy a field handed to a call that reaches the leaf, so
/// a leaf that parks and is missing here reads a field replaced under it
/// (GH #2532: `net::resolve`'s error named the field's later value).
///
/// Deliberately ABSENT, and each for a reason read off the runtime:
/// `std::process::{read_stdout, read_stderr}` (which never wait: a child's
/// pipes are read without blocking) and `io::stdin::read_line_status`. These still stall the worker, so they still warn.
pub const ASYNC_IO_PARKING: &[&[&str]] = &[
    &["std", "io", "file", "__read_line"],
    &["std", "io", "file", "read_line"],
    &["std", "io", "fs", "__write_private"],
    &["std", "io", "fs", "file_exists"],
    &["std", "io", "fs", "file_size"],
    &["std", "io", "fs", "is_dir"],
    &["std", "io", "fs", "is_file"],
    &["std", "io", "fs", "list_dir_at"],
    &["std", "io", "fs", "list_dir_count"],
    &["std", "io", "fs", "mkdir"],
    &["std", "io", "fs", "mktemp"],
    &["std", "io", "fs", "read_bytes"],
    &["std", "io", "fs", "read_file"],
    &["std", "io", "fs", "rename"],
    &["std", "io", "fs", "unlink"],
    &["std", "io", "fs", "write_bytes"],
    &["std", "io", "fs", "write_file"],
    &["std", "io", "fs", "write_file_append"],
    &["std", "api", "__rv_wait"],
    &["std", "api", "__rv_frame_close"],
    &["std", "process", "__run_with"],
    &["std", "process", "__wait_deadline"],
    &["std", "process", "__wait_pid"],
    &["std", "process", "run"],
    &["std", "process", "run_with"],
    &["std", "process", "wait"],
    &["std", "io", "stdin", "read_line"],
    &["std", "io", "stdin", "read_byte"],
    &["std", "net", "__resolve"],
    &["std", "net", "resolve"],
    &["std", "io", "tcp", "__accept_one"],
    &["std", "io", "tcp", "__connect"],
    &["std", "io", "tcp", "__recv"],
    &["std", "io", "tcp", "__recv_bytes"],
    &["std", "io", "tcp", "accept_one"],
    &["std", "io", "tcp", "connect"],
    &["std", "io", "tcp", "connect_wait"],
    &["std", "io", "tcp", "connect_within"],
    &["std", "io", "tcp", "recv_into"],
    &["std", "io", "tcp", "recv_stamped_into"],
    &["std", "io", "tls", "__accept_opts"],
    &["std", "io", "tls", "__connect_opts"],
    &["std", "io", "tls", "__upgrade_opts"],
    &["std", "io", "tls", "connect"],
    &["std", "io", "tls", "connect_with"],
    &["std", "io", "tls", "connect_within"],
    &["std", "io", "tls", "connect_within_with"],
    &["std", "io", "tls", "recv_bytes"],
    &["std", "io", "tls", "__recv_bytes_until"],
    &["std", "io", "tls", "recv_into"],
    &["std", "io", "tls", "__recv_into_until"],
    &["std", "io", "tls", "__recv_status"],
    &["std", "io", "tls", "recv_stamped_into"],
    &["std", "io", "tls", "upgrade"],
    &["std", "io", "tls", "upgrade_with"],
    &["std", "io", "udp", "__recv"],
    &["std", "io", "udp", "recv"],
    &["std", "io", "udp", "recv_into"],
    &["std", "io", "udp", "recv_with_source"],
    &["std", "http", "get"],
    &["std", "http", "post"],
    &["std", "http", "request"],
    &["std", "time", "sleep"],
    &["std", "time", "__idle_wait"],
    &["std", "api", "run_until_stopped"],
];

/// The leaves that park on an async_io pool and are not `block`: a send,
/// which waits only for a full socket buffer (`lotus_io_wait_writable`,
/// `lotus_io_wait_fd`), and a held-open file's open and writes
/// (`lotus_offload`, GH #2532). The advisory never named them, so they are
/// no subtraction from it; they are here because other handlers may run
/// before one answers, which `view_bindings` has to know (above).
pub const ASYNC_IO_PARKING_NOT_BLOCK: &[&[&str]] = &[
    &["std", "io", "file", "__open"],
    &["std", "io", "file", "__write_bytes"],
    &["std", "io", "file", "open"],
    &["std", "io", "file", "write_bytes"],
    &["std", "io", "file", "write_line"],
    &["std", "io", "tcp", "__send"],
    &["std", "io", "tcp", "__send_bytes"],
    &["std", "io", "tcp", "__send_bytes_until"],
    &["std", "io", "tcp", "send_fd"],
    &["std", "io", "tls", "send_bytes"],
    &["std", "io", "tls", "__send_bytes_until"],
];

/// Does this stdlib path park (rather than hold the worker) when it
/// runs on a `where async_io` cooperative pool? See
/// [`ASYNC_IO_PARKING`] and [`ASYNC_IO_PARKING_NOT_BLOCK`].
pub fn parks_on_async_io(segs: &[&str]) -> bool {
    ASYNC_IO_PARKING.iter().chain(ASYNC_IO_PARKING_NOT_BLOCK).any(|p| *p == segs)
}

/// GH #830: the `block`-classified leaves that, on a CLASSIC (non-
/// `async_io`) cooperative pool, do **not** hold the pool's worker
/// for the whole wait — so blocking there stalls nobody and is not
/// a finding for `check_cooperative_pool_blocking`.
///
/// This is a different subtraction from [`ASYNC_IO_PARKING`], and
/// deliberately so. The park list is the *async_io-pool* rule: those
/// leaves swap the coro out, which only happens when the pool has an
/// event loop. `check_cooperative_pool_blocking` never looks at an
/// async_io pool — the placement walk `continue`s on the `where
/// async_io` constraint before it reads a single call — so on every
/// placement it *does* look at, a parking leaf takes its blocking
/// path and really does hold the thread. Subtracting the park list
/// there would delete `tcp::recv_into`, `tls::recv_into`,
/// `udp::recv` and five more from the lint, which is the whole
/// shape the lint exists to catch.
///
/// One entry, read off the lowering rather than guessed:
///
/// | path | why it yields |
/// |---|---|
/// | `std::time::sleep` | `lower_time_sleep` chunks the sleep into ≤100ms slices and drains the pool's bus queue between them, so a sleeping locus keeps the queue serviced ~10×/s |
/// | `std::time::__idle_wait` | on main it waits on the queue and a delivery ends it; anywhere else it is `sleep` |
/// | `std::api::run_until_stopped` | its body is `Handle.wait()`, which is `__idle_wait` in a loop |
///
/// That slicing is what makes "handlers plus a `time::sleep` loop"
/// the *prescribed* event-driven shape — the shape both blocking
/// diagnostics name as the fix — so counting `sleep` as a stall
/// would have the lint flag its own advice.
pub const COOPERATIVE_YIELDING_BLOCK_LEAVES: &[&[&str]] =
    &[&["std", "time", "sleep"], &["std", "time", "__idle_wait"], &["std", "api", "run_until_stopped"]];

/// Does this stdlib path hold a classic cooperative pool's OS thread
/// for the duration of its wait? The registry's `block` rows minus
/// [`COOPERATIVE_YIELDING_BLOCK_LEAVES`] — one classification, not a
/// second hand list (GH #830).
pub fn holds_cooperative_worker(segs: &[&str]) -> bool {
    effects_for(segs).is_some_and(|e| e.contains(EffectSet::BLOCK))
        && !COOPERATIVE_YIELDING_BLOCK_LEAVES.iter().any(|p| *p == segs)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    fn path(s: &NsSurface, f: &StdFn) -> String {
        format!("std::{}::{}", s.ns.join("::"), f.name)
    }

    /// `stdio` is a sub-class of `syscall`: no leaf, row or builtin,
    /// carries it alone, so a law or contract over `syscall` sees every
    /// write to fd 1 or 2.
    #[test]
    fn stdio_is_a_syscall() {
        for (s, f) in rows() {
            if !f.effects.is_unclassified() && f.effects.contains(EffectSet::STDIO) {
                assert!(f.effects.contains(EffectSet::SYSCALL), "{} carries stdio without syscall", path(s, f));
            }
        }
        for b in ["println", "print", "eprintln", "eprint"] {
            let e = builtin_effects(b).unwrap();
            assert!(e.contains(EffectSet::STDIO) && e.contains(EffectSet::SYSCALL), "{b}");
        }
    }

    #[test]
    fn one_row_per_path_and_one_surface_per_namespace() {
        let mut seen = BTreeMap::new();
        for s in SURFACES {
            assert!(seen.insert(s.ns.join("::"), ()).is_none(), "two surfaces for std::{}", s.ns.join("::"));
        }
        let mut rows_seen = BTreeMap::new();
        for (s, f) in rows() {
            assert!(rows_seen.insert(path(s, f), ()).is_none(), "two rows for {}", path(s, f));
        }
    }

    /// No two rows share an intrinsic id. (That each id is its path's
    /// mechanical name is held by `stdlib_registry_parity`.)
    #[test]
    fn no_two_rows_share_an_intrinsic_id() {
        let mut ids = BTreeMap::new();
        for (s, f) in rows() {
            if let Lower::Intrinsic(id) = f.lower {
                if let Some(other) = ids.insert(id, path(s, f)) {
                    panic!("{other} and {} share an intrinsic id", path(s, f));
                }
            }
        }
        assert!(ids.len() > 300, "only {} intrinsic rows", ids.len());
    }

    /// A public row is classified (the frontier stays true); an internal
    /// row carries `UNCLASSIFIED`, which no query reads.
    #[test]
    fn a_rows_effects_are_classified_exactly_when_it_is_public() {
        for (s, f) in rows() {
            assert_eq!(
                f.effects.is_unclassified(),
                !f.is_public(),
                "{} is {:?} with effects {:?}",
                path(s, f),
                f.visibility,
                f.effects
            );
        }
    }

    /// Each namespace lists its public rows before its internal ones,
    /// and holds at least one public row (an all-internal namespace
    /// would make `lookup` find a namespace user code cannot name).
    #[test]
    fn internal_rows_follow_their_namespaces_public_ones() {
        for s in SURFACES {
            let first_internal = s.fns.iter().position(|f| !f.is_public()).unwrap_or(s.fns.len());
            assert!(first_internal > 0, "std::{} has no public row", s.ns.join("::"));
            assert!(
                s.fns[first_internal..].iter().all(|f| !f.is_public()),
                "std::{} lists a public row after an internal one",
                s.ns.join("::")
            );
        }
    }
}

impl IntrinsicId {
    /// GH #2132: a fixed-width integer's native function, as the
    /// operation and the integer: one lowering for every width.
    pub fn fixed_int(self) -> Option<(FixedIntOp, PrimType)> {
        Some(match self {
            IntrinsicId::I32Max => (FixedIntOp::Max, PrimType::I32),
            IntrinsicId::I32Min => (FixedIntOp::Min, PrimType::I32),
            IntrinsicId::I32WrappingAdd => (FixedIntOp::WrappingAdd, PrimType::I32),
            IntrinsicId::I32WrappingMul => (FixedIntOp::WrappingMul, PrimType::I32),
            IntrinsicId::I32WrappingShl => (FixedIntOp::WrappingShl, PrimType::I32),
            IntrinsicId::I32WrappingShr => (FixedIntOp::WrappingShr, PrimType::I32),
            IntrinsicId::I32WrappingSub => (FixedIntOp::WrappingSub, PrimType::I32),
            IntrinsicId::U32Max => (FixedIntOp::Max, PrimType::U32),
            IntrinsicId::U32Min => (FixedIntOp::Min, PrimType::U32),
            IntrinsicId::U32WrappingAdd => (FixedIntOp::WrappingAdd, PrimType::U32),
            IntrinsicId::U32WrappingMul => (FixedIntOp::WrappingMul, PrimType::U32),
            IntrinsicId::U32WrappingShl => (FixedIntOp::WrappingShl, PrimType::U32),
            IntrinsicId::U32WrappingShr => (FixedIntOp::WrappingShr, PrimType::U32),
            IntrinsicId::U32WrappingSub => (FixedIntOp::WrappingSub, PrimType::U32),
            IntrinsicId::I16Max => (FixedIntOp::Max, PrimType::I16),
            IntrinsicId::I16Min => (FixedIntOp::Min, PrimType::I16),
            IntrinsicId::I16WrappingAdd => (FixedIntOp::WrappingAdd, PrimType::I16),
            IntrinsicId::I16WrappingMul => (FixedIntOp::WrappingMul, PrimType::I16),
            IntrinsicId::I16WrappingShl => (FixedIntOp::WrappingShl, PrimType::I16),
            IntrinsicId::I16WrappingShr => (FixedIntOp::WrappingShr, PrimType::I16),
            IntrinsicId::I16WrappingSub => (FixedIntOp::WrappingSub, PrimType::I16),
            IntrinsicId::U16Max => (FixedIntOp::Max, PrimType::U16),
            IntrinsicId::U16Min => (FixedIntOp::Min, PrimType::U16),
            IntrinsicId::U16WrappingAdd => (FixedIntOp::WrappingAdd, PrimType::U16),
            IntrinsicId::U16WrappingMul => (FixedIntOp::WrappingMul, PrimType::U16),
            IntrinsicId::U16WrappingShl => (FixedIntOp::WrappingShl, PrimType::U16),
            IntrinsicId::U16WrappingShr => (FixedIntOp::WrappingShr, PrimType::U16),
            IntrinsicId::U16WrappingSub => (FixedIntOp::WrappingSub, PrimType::U16),
            IntrinsicId::I8Max => (FixedIntOp::Max, PrimType::I8),
            IntrinsicId::I8Min => (FixedIntOp::Min, PrimType::I8),
            IntrinsicId::I8WrappingAdd => (FixedIntOp::WrappingAdd, PrimType::I8),
            IntrinsicId::I8WrappingMul => (FixedIntOp::WrappingMul, PrimType::I8),
            IntrinsicId::I8WrappingShl => (FixedIntOp::WrappingShl, PrimType::I8),
            IntrinsicId::I8WrappingShr => (FixedIntOp::WrappingShr, PrimType::I8),
            IntrinsicId::I8WrappingSub => (FixedIntOp::WrappingSub, PrimType::I8),
            IntrinsicId::U8Max => (FixedIntOp::Max, PrimType::U8),
            IntrinsicId::U8Min => (FixedIntOp::Min, PrimType::U8),
            IntrinsicId::U8WrappingAdd => (FixedIntOp::WrappingAdd, PrimType::U8),
            IntrinsicId::U8WrappingMul => (FixedIntOp::WrappingMul, PrimType::U8),
            IntrinsicId::U8WrappingShl => (FixedIntOp::WrappingShl, PrimType::U8),
            IntrinsicId::U8WrappingShr => (FixedIntOp::WrappingShr, PrimType::U8),
            IntrinsicId::U8WrappingSub => (FixedIntOp::WrappingSub, PrimType::U8),
            IntrinsicId::I32CheckedAdd => (FixedIntOp::CheckedAdd, PrimType::I32),
            IntrinsicId::I32CheckedDiv => (FixedIntOp::CheckedDiv, PrimType::I32),
            IntrinsicId::I32CheckedMul => (FixedIntOp::CheckedMul, PrimType::I32),
            IntrinsicId::I32CheckedSub => (FixedIntOp::CheckedSub, PrimType::I32),
            IntrinsicId::U32CheckedAdd => (FixedIntOp::CheckedAdd, PrimType::U32),
            IntrinsicId::U32CheckedDiv => (FixedIntOp::CheckedDiv, PrimType::U32),
            IntrinsicId::U32CheckedMul => (FixedIntOp::CheckedMul, PrimType::U32),
            IntrinsicId::U32CheckedSub => (FixedIntOp::CheckedSub, PrimType::U32),
            IntrinsicId::I16CheckedAdd => (FixedIntOp::CheckedAdd, PrimType::I16),
            IntrinsicId::I16CheckedDiv => (FixedIntOp::CheckedDiv, PrimType::I16),
            IntrinsicId::I16CheckedMul => (FixedIntOp::CheckedMul, PrimType::I16),
            IntrinsicId::I16CheckedSub => (FixedIntOp::CheckedSub, PrimType::I16),
            IntrinsicId::U16CheckedAdd => (FixedIntOp::CheckedAdd, PrimType::U16),
            IntrinsicId::U16CheckedDiv => (FixedIntOp::CheckedDiv, PrimType::U16),
            IntrinsicId::U16CheckedMul => (FixedIntOp::CheckedMul, PrimType::U16),
            IntrinsicId::U16CheckedSub => (FixedIntOp::CheckedSub, PrimType::U16),
            IntrinsicId::I8CheckedAdd => (FixedIntOp::CheckedAdd, PrimType::I8),
            IntrinsicId::I8CheckedDiv => (FixedIntOp::CheckedDiv, PrimType::I8),
            IntrinsicId::I8CheckedMul => (FixedIntOp::CheckedMul, PrimType::I8),
            IntrinsicId::I8CheckedSub => (FixedIntOp::CheckedSub, PrimType::I8),
            IntrinsicId::U8CheckedAdd => (FixedIntOp::CheckedAdd, PrimType::U8),
            IntrinsicId::U8CheckedDiv => (FixedIntOp::CheckedDiv, PrimType::U8),
            IntrinsicId::U8CheckedMul => (FixedIntOp::CheckedMul, PrimType::U8),
            IntrinsicId::U8CheckedSub => (FixedIntOp::CheckedSub, PrimType::U8),
            _ => return None,
        })
    }
}
