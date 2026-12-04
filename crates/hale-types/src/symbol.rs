//! Symbol tables and the per-scope shapes the resolver builds.
//!
//! A `Bundle` is a set of parsed Programs, keyed by import path,
//! that the type checker treats as one logical compilation unit.
//! For milestone 2 we collect all top-level decls across the
//! bundle into a single `BundleScope` and resolve names against
//! it.

use std::collections::BTreeMap;

use hale_syntax::ast::{ProjectionClass, ScheduleClass};
use hale_syntax::Span;

use crate::ty::Ty;

/// A logical compilation unit: a set of named programs (one per
/// source file) referenced by import path. The type checker
/// builds a single shared scope from the bundle's top-level
/// decls; per-program scopes layer on top.
pub struct Bundle<'a> {
    pub programs: BTreeMap<String, &'a hale_syntax::ast::Program>,
    /// Cross-seed import renames: `["alias", "name"] -> mangled`.
    ///
    /// `hale build` merges an imported seed's items under mangled
    /// symbols and hands this table to codegen, which resolves
    /// `alias::name` at lowering time. The ANALYSIS phases had no
    /// equivalent, so a cross-seed call was an unresolved edge —
    /// effect assertions, budgets and taint all stopped at the seed
    /// boundary while reading as if they had not. Carrying the table
    /// on the bundle lets the callgraph resolve the same names
    /// codegen does.
    ///
    /// Empty for a single-seed bundle, which is every in-repo test.
    pub import_renames: Vec<(Vec<String>, String)>,
    /// GH #408 Phase 0: the source map.
    ///
    /// Spans in this bundle are bundle-GLOBAL byte offsets — a
    /// concatenation artifact, meaningful only inside the process
    /// that built it. A consumer composing artifacts from separately
    /// compiled applications cannot turn `[1204, 1231]` into a
    /// location, so no cross-artifact witness can say where to look.
    ///
    /// Each entry maps a slice of that global space back to a file,
    /// so the artifact can emit `(source, [local_start, local_end])`.
    /// Paths are RELATIVE to the checked target: an absolute path
    /// would make the artifact differ per machine, and the artifact
    /// is supposed to be comparable.
    pub sources: Vec<SourceFile>,
    /// The target the configuration names (`--target`, or the host).
    /// The effective-target row
    /// ([`crate::capability::target_row`]) reads it beside the
    /// programs' declarations; the checker reads the row, never this.
    /// [`Bundle::new`] defaults it to the host, named by nothing.
    pub target: crate::capability::ConfiguredTarget,
    /// F.40 phase 1.1b-iii: the identities minted for this bundle's
    /// programs (`snapshot::mint`, run by every entry point after its
    /// last desugar). Empty on a path that has not minted (a harness
    /// build).
    pub snapshot: crate::snapshot::Snapshot,
    /// GH #2255: the load's seeds and what each imports, as the loader
    /// resolved them: what an imported `main locus`'s own world is, which
    /// its law is judged in. Empty when nothing recorded it (a bundle a
    /// test built by hand), and then no law's world is narrowed.
    pub seed_graph: Vec<SeedLib>,
}

/// One seed of a load ([`Bundle::seed_graph`]).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SeedLib {
    /// The library's id, as its declarations are mangled under; empty
    /// for the entry seed.
    pub id: String,
    /// Its declarations, by their names in the merged program: an
    /// imported seed's mangled, the entry's as written.
    pub decls: std::collections::BTreeSet<String>,
    /// The ids of the libraries its own `import`s name.
    pub imports: std::collections::BTreeSet<String>,
}

/// One file's slice of the bundle-global offset space.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SourceFile {
    /// Stable within one artifact; provenance rows reference it.
    pub id: u32,
    /// Relative to the checked target, forward slashes.
    pub path: String,
    /// FNV-1a/64 of the file's bytes. Lets a consumer tell whether
    /// two artifacts were built from the same text without shipping
    /// the text, and catches a stale artifact paired with edited
    /// source.
    pub digest: String,
    /// The file's start in the bundle-global space, and its length.
    pub base: u32,
    pub len: u32,
}

impl<'a> Bundle<'a> {
    /// A bundle with no cross-seed imports.
    pub fn new(
        programs: BTreeMap<String, &'a hale_syntax::ast::Program>,
    ) -> Self {
        Self {
            programs,
            import_renames: Vec::new(),
            sources: Vec::new(),
            target: crate::capability::ConfiguredTarget::host(),
            snapshot: crate::snapshot::Snapshot::default(),
            seed_graph: Vec::new(),
        }
    }
}

/// Top-level symbol — a binding visible at module / bundle scope.
#[derive(Debug, Clone)]
pub enum TopSymbol {
    Locus(LocusInfo),
    Type(TypeInfo),
    Const(ConstInfo),
    Fn(FnSig),
    Interface(InterfaceInfo),
    Topic(TopicInfo),
    RingLayout(RingLayoutInfo),
}

impl TopSymbol {
    pub fn span(&self) -> Span {
        match self {
            TopSymbol::Locus(l) => l.span,
            TopSymbol::Type(t) => t.span,
            TopSymbol::Const(c) => c.span,
            TopSymbol::Fn(f) => f.span,
            TopSymbol::Interface(i) => i.span,
            TopSymbol::Topic(t) => t.span,
            TopSymbol::RingLayout(r) => r.span,
        }
    }
}

/// shm-ring-interop Proposal B: a resolved `ring_layout` declaration.
/// Carries the full AST decl so codegen (PR3) can build the runtime
/// ring descriptor from its fields; PR1/PR2 only need it to exist as a
/// resolvable symbol a `shm_ring(..., layout: Name)` binding references.
#[derive(Debug, Clone)]
pub struct RingLayoutInfo {
    pub name: String,
    pub decl: hale_syntax::ast::RingLayoutDecl,
    pub span: Span,
}

/// Resolved `topic Foo { payload: T; }` declaration. The payload
/// type is the single source of truth for every subscribe /
/// publish / send site referencing this topic by name.
///
/// `parent` (Phase 2) is the optional declared parent topic — it
/// roots a hierarchy used to derive a wire subject for transports
/// that benefit from path-shaped routing (NATS, MQTT). The
/// `wire_subject` field is the materialized dot-path: own
/// `subject` if no parent, else `parent.wire_subject + "." +
/// subject`. Defaults to the topic's lowercased name when no
/// `subject:` is declared.
#[derive(Debug, Clone)]
pub struct TopicInfo {
    pub name: String,
    pub payload: Ty,
    pub parent: Option<String>,
    pub subject: String,
    pub wire_subject: String,
    /// Phase 3 routing keys (2026-05-25): the payload field
    /// that holds the routing key, if declared. None for
    /// unkeyed topics.
    pub keyed_by: Option<String>,
    /// Phase 3 routing keys (2026-05-25): policy for keyed
    /// publishes that don't match any subscriber's filter.
    /// None means the topic is unkeyed (no policy
    /// meaningful) OR keyed with the default `swallow`
    /// policy. Codegen treats None as Swallow at lowering
    /// time.
    pub on_unmatched: Option<hale_syntax::ast::UnmatchedPolicy>,
    /// GH #255 phase 2: `bounded(N)` — topic-level refusal
    /// capacity (requires `on_full: fail`).
    pub bounded: Option<i64>,
    /// GH #255 phase 2: `on_full: fail` — publishes are
    /// refusal-fallible; send sites must carry a disposition.
    pub on_full_fail: bool,
    pub span: Span,
}

/// Resolved interface — a named set of method signatures. Order
/// is significant (vtable layout follows declaration order).
#[derive(Debug, Clone)]
pub struct InterfaceInfo {
    pub name: String,
    pub methods: Vec<InterfaceMethodInfo>,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct InterfaceMethodInfo {
    pub name: String,
    pub params: Vec<(String, Ty)>,
    pub ret: Ty,
    /// GH #732: the declared `fallible(E)` error type, as on
    /// `MethodInfo.fallible`.
    pub fallible: Option<Ty>,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct LocusInfo {
    pub name: String,
    /// GH #436: declared `@sealed` — its `params` are readable only
    /// from inside its own methods. Others may still call it.
    pub sealed: bool,
    pub params: Vec<ParamInfo>,
    pub bus_publishes: Vec<BusPublishInfo>,
    pub bus_subscribes: Vec<BusSubscribeInfo>,
    pub accept_param: Option<(String, Ty)>,
    /// The `accept` param's type as written, its path joined by `::`:
    /// an interface's name when the clause accepts through one (the
    /// resolved `accept_param` type is then `Unknown`, as every
    /// interface-typed slot's is).
    pub accept_written: Option<String>,
    pub annotations: Annotations,
    /// Fields the locus exposes upward to its coordinator
    /// (the F.8 typed surface).
    pub contract_expose: Vec<ContractEntry>,
    /// Fields the locus consumes downward from its
    /// coordinatees. Each entry must match an `expose` on
    /// the accept-param child type.
    pub contract_consume: Vec<ContractEntry>,
    /// Methods callable as `handle.name(...)`: the locus's `fn`
    /// members.
    pub methods: Vec<MethodInfo>,
    /// F.22 capacity-tuple slot names declared on this locus
    /// (`pool X of T;` / `heap Y of T;`). Just the names —
    /// typecheck only needs to recognize `self.<X>` as
    /// referring to a slot rather than a field, so the
    /// `self.X.method()` shape doesn't error with
    /// "no field `X`". Slot kinds + element types live on
    /// the codegen-side LocusInfo where dispatch happens.
    pub capacity_slot_names: Vec<String>,
    /// v1.x-VIOLATE (F.27): closure declarations on this locus.
    /// Used by typecheck to resolve `violate NAME;` against the
    /// enclosing locus and enforce the `epoch inline` gate.
    pub closures: Vec<ClosureSymInfo>,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct ClosureSymInfo {
    pub name: String,
    /// True iff the closure has an `epoch inline` clause. Inline
    /// closures fire only via `violate`; auto-epoch closures fire
    /// at epoch boundaries and do not accept `violate`.
    pub is_inline: bool,
    /// The closure's epoch, by the AST's one rule (`ClosureDecl::epoch`:
    /// the last clause, `Dissolve` by default). `Birth` and `Dissolve`
    /// fire inside the lifecycle cascade, which a pinned locus's owner
    /// cannot reach across threads (rule 6); a tick, duration,
    /// explicit or inline closure fires on the locus's own thread.
    pub epoch: hale_syntax::ast::EpochSpec,
    /// Field names from the `captures:` clause (if any). Each
    /// must reference an existing locus param/state field.
    pub captures: Vec<String>,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct MethodInfo {
    pub name: String,
    pub params: Vec<Ty>,
    /// GH #229: arity lower bound — index of the first
    /// defaulted param (callers may omit trailing defaulted
    /// params, never required ones). None = no defaults, every
    /// param required.
    pub min_params: Option<usize>,
    pub ret: Ty,
    /// v1.x-FORM-1: payload type when the method was declared
    /// (or synthesized) `fallible(E)`. Mirrors `FnSig.fallible`
    /// for top-level fns; lets method-call sites produce
    /// `Ty::Fallible` so the caller is forced to address the
    /// error with `or` / `match`.
    pub fallible: Option<Ty>,
}

#[derive(Debug, Clone)]
pub struct ContractEntry {
    pub name: String,
    pub ty: Ty,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct ParamInfo {
    pub name: String,
    pub ty: Ty,
    pub has_default: bool,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct BusPublishInfo {
    pub subject: String,
    pub payload: Ty,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct BusSubscribeInfo {
    pub subject: String,
    pub handler: String,
    pub payload: Ty,
    pub span: Span,
}

#[derive(Debug, Clone, Default)]
pub struct Annotations {
    pub tier: Option<i64>,
    pub projection: Option<ProjectionClass>,
    pub schedule: Option<ScheduleClass>,
}

#[derive(Debug, Clone)]
pub struct TypeInfo {
    pub name: String,
    pub kind: TypeKind,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub enum TypeKind {
    Struct(Vec<FieldInfo>),
    Enum(Vec<VariantInfo>),
    Alias(Ty),
    /// GH #1076: an identity (`distinct Int`) or a range (`Int { range:
    /// 0..256; }`), carrying its representation, `Int`. Unlike an alias
    /// the name survives resolution (`Ty::Named`), so the type is
    /// nominal; what it is beyond its representation (its kind, parent
    /// and range) is its row of the `unit_declarations` family, by this
    /// name. Every predicate that asks what a value is laid out as
    /// (printable, flat, a key, a field) answers through the
    /// representation.
    Scalar(Ty),
}

impl TypeKind {
    /// The representation of a scalar type: `Int`.
    pub fn scalar_representation() -> Ty {
        Ty::Prim(hale_syntax::ast::PrimType::Int)
    }

    /// Is this an enum no variant of which carries a payload? Lowering
    /// lays such an enum out as its `i32` tag, inline in the record, list
    /// slot or local that holds it, as it does a `Bool`
    /// (hale-codegen's `EnumInfo::has_payload` is this predicate's
    /// negation, by the same rule: some variant has fields); an enum
    /// with a payload is a pointer to a cell of its own (spec/types.md,
    /// the `Enum` row: "a payload-free enum is stored as its tag").
    pub fn is_payload_free_enum(&self) -> bool {
        matches!(self, TypeKind::Enum(vs) if vs.iter().all(|v| v.fields.is_empty()))
    }
}

#[derive(Debug, Clone)]
pub struct FieldInfo {
    pub name: String,
    pub ty: Ty,
    pub has_default: bool,
    /// The field's raw backtick metadata tag, if any (e.g.
    /// `repr:"u32_le"`). Carried so the checker can validate
    /// repr-tagged-field accessors (`T::field` / `T::set_field`).
    pub tag: Option<String>,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct VariantInfo {
    pub name: String,
    pub fields: Vec<Ty>,
    pub span: Span,
    /// A set type's member (GH #1530 step 1): named for its one field's
    /// type, which is the discriminant.
    pub member: bool,
    /// The variant's raw backtick metadata tag (GH #1951 item 5), read
    /// for its catch-all option by the refusals of `E::parse` and
    /// `E::variants` (RFC #1995 E1).
    pub tag: Option<String>,
}

#[derive(Debug, Clone)]
pub struct ConstInfo {
    pub name: String,
    pub ty: Ty,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct FnSig {
    pub name: String,
    pub params: Vec<(String, Ty)>,
    /// GH #229: arity lower bound (see MethodInfo::min_params).
    pub min_params: Option<usize>,
    pub ret: Ty,
    /// v1.x-FORM-1: payload type when the fn was declared
    /// `-> T fallible(E)`. Calls to fallible fns produce a
    /// [`Ty::Fallible { success: ret, payload: this }`] result
    /// that the caller must address via `or` or `match`.
    pub fallible: Option<Ty>,
    pub span: Span,
}

impl MethodInfo {
    /// Required-argument count: params before the first default.
    pub fn required_params(&self) -> usize {
        self.min_params.unwrap_or(self.params.len())
    }
}

impl FnSig {
    /// Required-argument count: params before the first default.
    pub fn required_params(&self) -> usize {
        self.min_params.unwrap_or(self.params.len())
    }
}

