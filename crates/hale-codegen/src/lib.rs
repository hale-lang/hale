//! Lotus codegen targeting LLVM (Phase 3 milestone 0).
//!
//! v0 milestone: lower a tiny subset of lotus to LLVM IR,
//! emit an object file, and link it via clang. The minimum
//! to make `lotus build hello-world/main.hl` produce a
//! runnable executable that prints "hello, world".
//!
//! Subset:
//! - `fn main()` — entry point.
//! - Locus literal `L { ... }` for an ephemeral locus with
//!   only `params` + `birth()`. State is allocated on the
//!   stack (a flat struct); birth() runs inline; dissolve
//!   is a no-op for the simplest case.
//! - String literal params; `self.X` reads.
//! - `println(...)` / `print(...)` builtins. v0 emits one
//!   printf call per argument; the last argument's printf
//!   format string carries the trailing newline for
//!   println.
//!
//! Not yet:
//! - Bus router (no `<-`)
//! - Lifecycle beyond birth()
//! - Closures, accept, contract
//! - Recovery primitives, dissolve cascade
//! - Decimal / Int arithmetic beyond literals
//! - Any non-string types past the println pipe
//!
//! These come as the codegen surface fills in. The
//! interpreter remains the reference for everything not yet
//! lowered.

pub(crate) mod bus;
/// Restarts a supervised child gets before its supervisor gives up,
/// when the `on_failure` handler does not say. `restart(c) for N`
/// overrides it per child.
///
/// Was a bare `2` inline in the post-handler rerun check; named here
/// because two places have to agree — the instantiation that seeds
/// `__restart_bound` and the check that reads it.
pub const DEFAULT_RESTART_BOUND: u64 = 2;

/// GH #1069: the value a failure (`violate`, a failed `birth_check`)
/// stores in a locus's `__drain_requested` latch. `terminate` stores 1.
/// Every reader tests the latch `!= 0`, so both mean "draining"; the
/// run-end and handler-end reclaim tell them apart, keeping a FAILED
/// child's memory while its owner still holds it.
pub(crate) const LATCH_FAILED: u64 = 2;

pub mod deployment;
pub(crate) mod channels;
pub mod codegen;
pub(crate) mod h2_runtime;
pub(crate) mod pqc_runtime;
pub(crate) mod slhdsa_runtime;
pub(crate) mod monocypher_runtime;
pub(crate) mod conversion;
pub(crate) mod form;
pub(crate) mod iteration_arena;
pub(crate) mod drain_chunk;
pub(crate) mod locus;
pub use hale_types::mangle;
pub use hale_types::ownership;
pub mod target;
pub mod openssl_probe;
pub(crate) mod shared;
pub(crate) mod stdlib;
pub(crate) mod string_append;
pub(crate) mod string_len;
pub(crate) mod typed_seam;
pub(crate) mod types;
pub(crate) mod view_bindings;
pub(crate) mod wide_sum;
pub mod vectorize;

pub use ownership::{
    resolve_owners, Entry as OwnerEntry, ExprId, Owner, OwnerTable,
    Produced, ScopeId, ScopeKind, SlotId,
};

pub use codegen::{
    stdlib_doc_sources, stdlib_path_renames,
    build_resolved, BuildOptions, CodegenError, CompileTarget, CANT_COMPILE_YET,
    DebugSourceFile, DebugSources, LtoMode, TargetCpu, host_cpu_name,
    macos_linker_cannot_read_sdk,
};
