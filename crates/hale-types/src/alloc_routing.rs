//! The allocation-routing rows of the lowering view (F.40 phase 3, E3a):
//! the facts codegen reads when it decides which arena an allocation
//! lands in, derived here once over the program lowering walks
//! ([`crate::resolved::LoweringView::merged`]) and read, never
//! re-derived, by lowering.
//!
//! [`derive_alloc_routing`] produces them; [`AllocRouting`] holds:
//!
//! - `scratch_local`: the free fns whose allocations cannot outlive
//!   the call except through the return value (GH #1148).
//! - `nonalloc`: the free fns that provably allocate nothing (FORM-3),
//!   with the numeric-returning subset.
//! - `elidable_methods`: per locus, the `fn` methods whose
//!   `self.m()` call allocates nothing (stage 2 of method-scratch
//!   elision).
//! - `loci`: per locus, whether its arena is elided, and per lifecycle
//!   hook, `fn` method and mode, whether it lowers without its per-call
//!   scratch ([`LocusElision`]).
//!
//! - `caller_arena_publish`: per free fn, whether its entry publishes
//!   the caller's arena to the caller-arena TLS.
//!
//! A generic locus's or fn's monomorph is synthesized by lowering, so
//! the view has no row for it: lowering asks
//! [`AllocRouting::specialize`] / [`AllocRouting::specialize_fn`], the
//! same producer over the synthesized declaration.
//!
//! The rows are the classifications codegen computed while it lowered,
//! moved as they were. The checker's reclaim model
//! (`crate::alloc_summary::ReclaimScope`) reads the scratch-local one:
//! the summary runs [`scratch_local_free_fns`] once, over the
//! declarations lowering lowers, and the rows are handed its set.

use std::collections::{BTreeMap, BTreeSet};

use hale_syntax::ast::*;

/// One locus's elision rows.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LocusElision {
    /// The locus's arena is elided at instantiation: `__arena` is the
    /// caller's current arena, and dissolve destroys none.
    pub arena: bool,
    /// By position in the locus's `members`: whether that lifecycle
    /// hook or `fn` method lowers without its per-call scratch
    /// subregion (stage-1 method-scratch elision).
    pub scratch: BTreeMap<usize, bool>,
}

/// The allocation-routing rows over one program.
#[derive(Debug, Clone, Default)]
pub struct AllocRouting {
    /// The scratch-local free fns, by the name the call site spells
    /// ([`scratch_local_free_fns`]).
    pub scratch_local: BTreeSet<String>,
    /// The FORM-3 non-allocating free fns ([`nonalloc_free_fns`]): each
    /// skips its per-call scratch arena, and a call to one allocates
    /// nothing.
    pub nonalloc: BTreeSet<String>,
    /// Of `nonalloc`, the fns returning a numeric scalar.
    pub nonalloc_numeric_ret: BTreeSet<String>,
    /// Stage 2 of method-scratch elision ([`elidable_methods`]): per
    /// locus name, the elidable `fn` methods, and the
    /// numeric-returning subset. A monomorph has no entry.
    pub elidable_methods: BTreeMap<String, (BTreeSet<String>, BTreeSet<String>)>,
    /// Per non-generic locus of the program, by name.
    pub loci: BTreeMap<String, LocusElision>,
    /// Per free fn of the program, by name: whether its entry publishes
    /// the caller's arena to the caller-arena TLS
    /// ([`publishes_caller_arena`]).
    pub caller_arena_publish: BTreeMap<String, bool>,
    /// GH #2163: the free fns a call of which leaves nothing in the arena
    /// it is handed ([`caller_arena_untouched_free_fns`]), so a loop whose
    /// body only calls them gains nothing from an iteration arena.
    pub caller_arena_untouched: BTreeSet<String>,
    /// What [`AllocRouting::specialize`] reads beside the rows.
    types: TypeFacts,
}

/// The program's type facts the elision rows read: what a field's
/// declared type denotes, as lowering's own type mapping resolves it.
#[derive(Debug, Clone, Default)]
struct TypeFacts {
    /// `type Name = T;` targets by name, for every non-generic alias,
    /// later declarations overriding earlier ones.
    aliases: BTreeMap<String, TypeExpr>,
    /// The cross-seed rename table, keyed by the path a use spells.
    imports: BTreeMap<Vec<String>, String>,
    /// Every flat `type` record's numeric-scalar fields
    /// ([`struct_numeric_field_map`]).
    structs: BTreeMap<String, BTreeSet<String>>,
}

impl AllocRouting {
    /// Whether the free fn `name` is scratch-local.
    pub fn is_scratch_local(&self, name: &str) -> bool {
        self.scratch_local.contains(name)
    }

    /// Whether the free fn `name` allocates nothing.
    pub fn is_nonalloc(&self, name: &str) -> bool {
        self.nonalloc.contains(name)
    }

    /// Whether a call of the free fn `name` leaves nothing in the arena
    /// it is handed (GH #2163).
    pub fn leaves_caller_arena_untouched(&self, name: &str) -> bool {
        self.caller_arena_untouched.contains(name)
    }

    /// The rows of a locus the view does not hold: a generic locus's
    /// monomorph, which lowering synthesizes. The same producer as the
    /// view's rows, over the synthesized declaration; a monomorph has no
    /// stage-2 set, so a `self.m()` call in its bodies stays
    /// conservative, as it always has.
    pub fn specialize(&self, l: &LocusDecl) -> LocusElision {
        locus_elision(l, self, &self.types)
    }

    /// The caller-arena publish row of a free fn the view does not
    /// hold: a generic fn's monomorph, which lowering synthesizes. The
    /// same producer over the synthesized declaration.
    pub fn specialize_fn(&self, f: &FnDecl) -> bool {
        publishes_caller_arena(f, &self.nonalloc)
    }
}

/// Whether the free fn `f` publishes its caller's arena to the
/// caller-arena TLS at entry (GH #375, #522): its body can reach a
/// TLS-reading lowering, which every one is a call or a struct
/// literal under, and it is not proven non-allocating (a body that
/// never allocates has no TLS reader to heal).
fn publishes_caller_arena(f: &FnDecl, nonalloc: &BTreeSet<String>) -> bool {
    !nonalloc.contains(&f.name.name) && block_names_call_or_struct(&f.body)
}

/// Whether a body names a call or a struct literal anywhere in it, at
/// any depth, a type ascription's array size included. Moved from a
/// substring test over the body's Debug rendering (`Call {`,
/// `Struct {`), and it answers as that test did: a string, decimal or
/// time literal whose text spells either counts too. Over-matching
/// costs one publish; under-matching would leave a TLS reader stale.
fn block_names_call_or_struct(b: &Block) -> bool {
    b.stmts.iter().any(stmt_names_call_or_struct)
        || b.tail.as_deref().is_some_and(expr_names_call_or_struct)
}

fn stmt_names_call_or_struct(s: &Stmt) -> bool {
    let e = |x: &Expr| expr_names_call_or_struct(x);
    let t = |x: &Option<TypeExpr>| x.as_ref().is_some_and(type_names_call_or_struct);
    match s {
        Stmt::Let { ty, value, .. } | Stmt::LetTuple { ty, value, .. } => t(ty) || e(value),
        Stmt::Assign { target, value, .. } => {
            target.tail.iter().any(|seg| match seg {
                LValueSeg::Index(i) => e(i),
                LValueSeg::Field(_) => false,
            }) || e(value)
        }
        Stmt::If(i) => if_names_call_or_struct(i),
        Stmt::Match(m) => match_names_call_or_struct(m),
        Stmt::For { iter, body, .. } => e(iter) || block_names_call_or_struct(body),
        Stmt::While { cond, body, .. } => e(cond) || block_names_call_or_struct(body),
        Stmt::Return(v, _) => v.as_ref().is_some_and(e),
        Stmt::Break(_)
        | Stmt::Continue(_)
        | Stmt::Yield(_)
        | Stmt::Terminate(_) => false,
        Stmt::Fail { value, .. } => e(value),
        Stmt::Block(b) => block_names_call_or_struct(b),
        Stmt::Recovery { args, modifier, .. } => {
            args.iter().any(e)
                || modifier.as_ref().is_some_and(|m| match m {
                    RecoveryModifier::For(x) | RecoveryModifier::Until(x) => e(x),
                })
        }
        Stmt::Violate { payload, .. } => payload.as_ref().is_some_and(e),
        Stmt::Send { subject, value, or_disposition, .. } => {
            e(subject)
                || e(value)
                || or_disposition.as_ref().is_some_and(or_names_call_or_struct)
        }
        Stmt::ShmWrite { max, body, .. } => e(max) || block_names_call_or_struct(body),
        Stmt::Expr(x) => e(x),
    }
}

fn if_names_call_or_struct(i: &IfStmt) -> bool {
    expr_names_call_or_struct(&i.cond)
        || block_names_call_or_struct(&i.then_block)
        || i.else_block.as_deref().is_some_and(|b| match b {
            ElseBranch::Else(b) => block_names_call_or_struct(b),
            ElseBranch::ElseIf(inner) => if_names_call_or_struct(inner),
        })
}

fn match_names_call_or_struct(m: &MatchStmt) -> bool {
    expr_names_call_or_struct(&m.scrutinee)
        || m.arms.iter().any(|arm| {
            pattern_names_call_or_struct(&arm.pattern)
                || arm.guard.as_ref().is_some_and(expr_names_call_or_struct)
                || match &arm.body {
                    MatchArmBody::Expr(x) => expr_names_call_or_struct(x),
                    MatchArmBody::Block(b) => block_names_call_or_struct(b),
                }
        })
}

fn pattern_names_call_or_struct(p: &Pattern) -> bool {
    match p {
        Pattern::Literal(l, _) => literal_spells_call_or_struct(l),
        Pattern::Wildcard(_) | Pattern::Binding(_) => false,
        Pattern::Constructor { args, .. } | Pattern::DotVariant { args, .. } | Pattern::Tuple(args, _) | Pattern::Or(args, _) => {
            args.iter().any(pattern_names_call_or_struct)
        }
    }
}

fn or_names_call_or_struct(d: &OrDisposition) -> bool {
    match d {
        OrDisposition::Raise(_) | OrDisposition::Discard(_) | OrDisposition::Wait(_) => false,
        OrDisposition::Substitute(x) | OrDisposition::Fail(x, _) => expr_names_call_or_struct(x),
    }
}

fn type_names_call_or_struct(t: &TypeExpr) -> bool {
    match t {
        TypeExpr::Primitive(..) => false,
        TypeExpr::Named { generic_args, .. } => generic_args.iter().any(type_names_call_or_struct),
        TypeExpr::Projection { inner, .. } => type_names_call_or_struct(inner),
        TypeExpr::Array { elem, size, .. } => {
            type_names_call_or_struct(elem) || size.as_ref().is_some_and(expr_names_call_or_struct)
        }
        TypeExpr::Bounded { elem, .. } => type_names_call_or_struct(elem),
        TypeExpr::Tuple(parts, _) => parts.iter().any(type_names_call_or_struct),
        TypeExpr::Function { params, ret, .. } => {
            params.iter().any(type_names_call_or_struct)
                || ret.as_deref().is_some_and(type_names_call_or_struct)
        }
    }
}

/// A literal whose Debug rendering spells `Call {` or `Struct {`: a
/// string, decimal or time literal whose text does.
fn literal_spells_call_or_struct(l: &Literal) -> bool {
    match l {
        Literal::String(s) | Literal::Decimal(s) | Literal::Time(s) => {
            s.contains("Call {") || s.contains("Struct {")
        }
        Literal::Int(_)
        | Literal::U64(_)
        | Literal::Float(_)
        | Literal::Bool(_)
        | Literal::Nil
        | Literal::Bytes(_)
        // A quantity literal's unit is an identifier.
        | Literal::Quantity { .. } => false,
    }
}

fn expr_names_call_or_struct(x: &Expr) -> bool {
    let e = |y: &Expr| expr_names_call_or_struct(y);
    match x {
        Expr::Call { .. } | Expr::Struct { .. } => true,
        Expr::Literal(l, _) => literal_spells_call_or_struct(l),
        Expr::Ident(_) | Expr::Path(_) | Expr::KwSelf(_) => false,
        Expr::Binary { left, right, .. } => e(left) || e(right),
        Expr::Unary { operand, .. } => e(operand),
        Expr::Field { receiver, .. } | Expr::Path2 { receiver, .. } => e(receiver),
        Expr::Index { receiver, index, .. } => e(receiver) || e(index),
        Expr::Tuple(parts, _) | Expr::Array(parts, _) => parts.iter().any(e),
        Expr::Block(b) => block_names_call_or_struct(b),
        Expr::If(i) => if_names_call_or_struct(i),
        Expr::Match(m) => match_names_call_or_struct(m),
        Expr::Sum(inner, _) | Expr::Prod(inner, _) => e(inner),
        Expr::Approx { left, right, tolerance, .. } => e(left) || e(right) || e(tolerance),
        Expr::Range { lo, hi, .. } => e(lo) || e(hi),
        Expr::ArrayRepeat { val, .. } => e(val),
        Expr::Or { inner, disposition, .. } => e(inner) || or_names_call_or_struct(disposition),
    }
}

/// The elision rows of one locus: its arena verdict
/// ([`locus_arena_elidable`]) and every lifecycle hook's, `fn`
/// method's and mode's scratch verdict ([`member_scratch_elidable`]).
fn locus_elision(l: &LocusDecl, rows: &AllocRouting, types: &TypeFacts) -> LocusElision {
    let (numeric_self_fields, scalar_self_fields) = self_field_classes(l, types);
    let empty_methods = BTreeSet::new();
    let (elidable_self_methods, numeric_ret_self_methods) = rows
        .elidable_methods
        .get(&l.name.name)
        .map(|(e, n)| (e, n))
        .unwrap_or((&empty_methods, &empty_methods));
    let mut scratch = BTreeMap::new();
    for (i, m) in l.members.iter().enumerate() {
        let (body, params, ret) = match m {
            LocusMember::Lifecycle(lc) => (&lc.body, &lc.params, lc.ret.as_ref()),
            LocusMember::Fn(fd) => (&fd.body, &fd.params, fd.ret.as_ref()),
            _ => continue,
        };
        let ctx = MemberCtx {
            nonalloc: &rows.nonalloc,
            numeric_ret: &rows.nonalloc_numeric_ret,
            numeric_self_fields: &numeric_self_fields,
            scalar_self_fields: &scalar_self_fields,
            elidable_self_methods,
            numeric_ret_self_methods,
            structs: &types.structs,
        };
        scratch.insert(i, member_scratch_elidable(body, params, ret, &ctx));
    }
    LocusElision { arena: locus_arena_elidable(l), scratch }
}

/// What a member's scratch verdict reads beside its own declaration.
struct MemberCtx<'a> {
    nonalloc: &'a BTreeSet<String>,
    numeric_ret: &'a BTreeSet<String>,
    numeric_self_fields: &'a BTreeSet<String>,
    scalar_self_fields: &'a BTreeSet<String>,
    elidable_self_methods: &'a BTreeSet<String>,
    numeric_ret_self_methods: &'a BTreeSet<String>,
    structs: &'a BTreeMap<String, BTreeSet<String>>,
}

/// Method-scratch elision (stage 1, 2026-06-28): true iff this
/// method's per-call scratch subregion can be skipped entirely —
/// its body provably allocates nothing AND its return value is a
/// by-value scalar (or Unit), so no return deep-copy is needed.
/// When true the caller skips `open_method_scratch`, leaving
/// `current_method_scratch` None: allocations (there are none) would
/// fall through to `self.__arena`, destroy/close become no-ops, and
/// the return path takes the no-deep-copy "store the pointer
/// directly" branch (correct precisely because the body builds no
/// fresh heap value to return).
///
/// Conservative: false-negatives just keep a redundant scratch;
/// a false-positive that skips a needed scratch/deep-copy is a
/// memory bug, so both gates must hold.
///   1. `ret` is `None` or a scalar primitive (Int/U64/Float/
///      Bool/Duration). Any heap return (String/Bytes/struct/array)
///      keeps the scratch — eliding would dangle the return alias.
///   2. The body is non-allocating under the method-aware
///      classifier (self numeric fields → arithmetic, scalar
///      self-field writes → by-value).
fn member_scratch_elidable(
    body: &Block,
    params: &[Param],
    ret: Option<&TypeExpr>,
    cx: &MemberCtx,
) -> bool {
    // Gate 1: by-value scalar (or Unit) return only.
    match ret {
        None => {}
        Some(TypeExpr::Primitive(
            PrimType::Int
            | PrimType::U64
            | PrimType::I32
            | PrimType::U32
            | PrimType::I16
            | PrimType::U16
            | PrimType::I8
            | PrimType::U8
            | PrimType::Float
            | PrimType::Bool
            | PrimType::Duration,
            _,
        )) => {}
        Some(_) => return false,
    }
    // Gate 2: method-aware non-allocating body, seeded with the
    // locus's self-field classes.
    let param_seed: BTreeSet<String> = params
        .iter()
        .filter(|p| type_expr_is_numeric_scalar(&p.ty))
        .map(|p| p.name.name.clone())
        .collect();
    // Scalar-param-field facts (2026-06-30): a read of a numeric-scalar
    // field of a struct-typed param (`s.value` for `s: Sample`) is a
    // non-allocating numeric scalar, so `self.sum + s.value` is
    // arithmetic — exactly what lets a quiet handler like
    // `Aggregator.on_sample(s: Sample)` drop its per-call scratch. Built
    // from the same whole-program `type` map the fixpoints use.
    let param_field_numeric = param_field_numeric_map(params, cx.structs);
    // Stage 2: the same-locus elidable-method sets, so a `self.m(args)`
    // call in this body resolves as non-allocating exactly when `m`
    // reached the elidable fixpoint.
    let fnptr_numeric_ret = fnptr_numeric_param_set(params);
    let ctx = AllocCtx {
        nonalloc: cx.nonalloc,
        numeric_ret: cx.numeric_ret,
        numeric_self_fields: cx.numeric_self_fields,
        scalar_self_fields: cx.scalar_self_fields,
        elidable_self_methods: cx.elidable_self_methods,
        numeric_ret_self_methods: cx.numeric_ret_self_methods,
        param_field_numeric: &param_field_numeric,
        fnptr_numeric_ret: &fnptr_numeric_ret,
        vec_locals: &BTreeMap::new(),
    };
    fn_body_definitely_non_allocating(&body.stmts, &ctx, &param_seed)
}

/// A field's scalar class: whether lowering stores it as a numeric
/// scalar (`Int`, `Float`, `Duration`: `self.x + 1` is arithmetic) or
/// as a `Bool` (a by-value store), or as neither.
#[derive(Clone, Copy, PartialEq, Eq)]
enum ScalarClass {
    Numeric,
    Bool,
}

/// The self-field classes of `l` (numeric, then scalar: numeric plus
/// `Bool`), from its `params { }` blocks, each field typed as lowering
/// lays it out: a literal default by its literal, anything else by its
/// ascription, through `type` aliases and the rename table.
fn self_field_classes(l: &LocusDecl, types: &TypeFacts) -> (BTreeSet<String>, BTreeSet<String>) {
    let mut numeric = BTreeSet::new();
    let mut scalar = BTreeSet::new();
    for m in &l.members {
        let LocusMember::Params(pb) = m else { continue };
        for p in &pb.params {
            let literal = match &p.init {
                ParamInit::Value(e) => literal_class(e),
                ParamInit::Inferred => None,
            };
            let class = match literal {
                Some(c) => c,
                None => p.ty.as_ref().and_then(|t| type_class(t, types, &mut Vec::new())),
            };
            match class {
                Some(ScalarClass::Numeric) => {
                    numeric.insert(p.name.name.clone());
                    scalar.insert(p.name.name.clone());
                }
                Some(ScalarClass::Bool) => {
                    scalar.insert(p.name.name.clone());
                }
                None => {}
            }
        }
    }
    (numeric, scalar)
}

/// A literal default's class, `Some(None)` for a literal of no scalar
/// class (a String, Decimal or Time), `None` when the default is not a
/// literal and the field takes its ascription's type.
fn literal_class(e: &Expr) -> Option<Option<ScalarClass>> {
    match e {
        // A quantity literal (`5s`, `3cent`) is the `Int` it counts.
        Expr::Literal(Literal::Int(_) | Literal::Float(_) | Literal::Quantity { .. }, _) => {
            Some(Some(ScalarClass::Numeric))
        }
        Expr::Literal(Literal::Bool(_), _) => Some(Some(ScalarClass::Bool)),
        Expr::Literal(Literal::String(_) | Literal::Decimal(_) | Literal::Time(_), _) => {
            Some(None)
        }
        _ => None,
    }
}

/// A declared type's class, resolved through non-generic `type`
/// aliases (a single-segment name, or a qualified one through the
/// stdlib's path table and then the rename table); an alias chain
/// that comes back to itself denotes no scalar.
fn type_class(t: &TypeExpr, types: &TypeFacts, seen: &mut Vec<String>) -> Option<ScalarClass> {
    let alias = |name: &str, seen: &mut Vec<String>| -> Option<ScalarClass> {
        if seen.iter().any(|s| s == name) {
            return None;
        }
        let target = types.aliases.get(name)?;
        seen.push(name.to_string());
        type_class(target, types, seen)
    };
    match t {
        TypeExpr::Primitive(PrimType::Int | PrimType::Float | PrimType::Duration, _) => {
            Some(ScalarClass::Numeric)
        }
        TypeExpr::Primitive(PrimType::Bool, _) => Some(ScalarClass::Bool),
        TypeExpr::Named { path, generic_args, .. }
            if generic_args.is_empty() && path.segments.len() == 1 =>
        {
            alias(&path.segments[0].name, seen)
        }
        TypeExpr::Named { path, generic_args, .. }
            if generic_args.is_empty() && path.segments.len() > 1 =>
        {
            let segs: Vec<&str> = path.segments.iter().map(|s| s.name.as_str()).collect();
            let mangled = match crate::ownership::stdlib_mangled_for_path(&segs) {
                Some(name) => name.to_string(),
                None => {
                    let key: Vec<String> = segs.iter().map(|s| s.to_string()).collect();
                    types.imports.get(&key)?.clone()
                }
            };
            alias(&mangled, seen)
        }
        _ => None,
    }
}

/// The rows of `program` (the view's `merged`), cross-seed calls
/// resolved through `import_renames`, the rename table the view was
/// resolved with. `scratch_local` is the allocation summary's set
/// ([`crate::alloc_summary::AllocSummary::scratch_local`]): the same
/// classifier, run once over the declarations `program` holds.
pub fn derive_alloc_routing(
    program: &Program,
    import_renames: &[(Vec<String>, String)],
    scratch_local: &BTreeSet<String>,
) -> AllocRouting {
    let imports: BTreeMap<Vec<String>, String> = import_renames
        .iter()
        .map(|(segs, mangled)| (segs.clone(), mangled.clone()))
        .collect();
    let (nonalloc, nonalloc_numeric_ret) = nonalloc_free_fns(&program.items);
    let caller_arena_untouched =
        caller_arena_untouched_free_fns(&program.items, &nonalloc, &nonalloc_numeric_ret);
    let elidable = elidable_methods(&program.items, &nonalloc, &nonalloc_numeric_ret);
    let mut aliases = BTreeMap::new();
    for item in program.items.iter() {
        if let TopDecl::Type(t) = item {
            if let TypeDeclBody::Alias(te) = &t.body {
                if t.generics.is_empty() {
                    aliases.insert(t.name.name.clone(), te.clone());
                }
            }
        }
    }
    let types = TypeFacts {
        aliases,
        imports: imports.clone(),
        structs: struct_numeric_field_map(&program.items),
    };
    let mut rows = AllocRouting {
        scratch_local: scratch_local.clone(),
        nonalloc,
        nonalloc_numeric_ret,
        elidable_methods: elidable,
        loci: BTreeMap::new(),
        caller_arena_publish: BTreeMap::new(),
        caller_arena_untouched,
        types,
    };
    rows.caller_arena_publish = program.items.iter()
        .filter_map(|item| match item {
            TopDecl::Fn(f) => Some((f.name.name.clone(), publishes_caller_arena(f, &rows.nonalloc))),
            _ => None,
        })
        .collect();
    let loci: BTreeMap<String, LocusElision> = program.items.iter()
        .filter_map(|item| match item {
            TopDecl::Locus(l) if l.generics.is_empty() => {
                Some((l.name.name.clone(), locus_elision(l, &rows, &rows.types)))
            }
            _ => None,
        })
        .collect();
    rows.loci = loci;
    rows
}

/// GH #1148: the free fns whose allocations provably cannot outlive the
/// call except through the return value — "scratch-local" fns. Their body
/// allocates into the fn's own m49 subregion (destroyed at return, after
/// the epilogue deep-copies the return value into the caller's arena),
/// not into the caller's arena, which every other free fn uses because
/// codegen has no general escape analysis (see `current_arena_ptr`).
///
/// Why it matters: a helper that walks a String by re-slicing a
/// loop-carried local — `rest = rest[(nl + 1)..len(rest)]`, the shape of
/// every line scanner — makes one fresh suffix copy per iteration. In
/// the caller's arena none of them is reclaimed until the CALLER's scope
/// ends, so a method that calls the helper once per line holds a cubic
/// amount of garbage at once: a composed API head scanning a ~600-row
/// record grew past its 512 MiB address-space bound in one command and
/// died on the NULL the exhausted allocator returned (downstream
/// handoff). In the fn's own subregion the same garbage lives for one
/// call.
///
/// The class is a greatest fixpoint over a deliberately narrow shape, so
/// that nothing the body allocates can be reachable from anywhere but the
/// return value:
///   * signature: not fallible, not FFI, not generic, not exported; every
///     param a by-value scalar, a String or a *plain record*
///     ([`plain_records`]: a `type` record whose fields are scalars,
///     Strings, `bounded` lists of those and plain records, with literal
///     defaults), and the return (if any) a scalar or a String — no locus,
///     Bytes, array or fn pointer can carry a pointer in, and nothing but
///     a scalar or a String comes out. A returned record stays out of the
///     class: it escapes, and built in the fn's own arena it would be
///     deep-copied whole at every return (measured 33% slower on a helper
///     returning a 64-row record per call), where the caller's arena
///     takes it as it is built;
///   * body: no locus literal, no method call, no publish, no `self`;
///     record literals only of plain records; assignments to a bare
///     local; a write through a place (a field assignment, or the
///     `bounded` builtins that write: `push`, `set`, `clear`, `truncate`)
///     only at one of [`own_write_sites`], rooted at a `let` that holds
///     only values the fn made (never a parameter, which is the caller's
///     value passed by reference, nor a `for` binding over a list); the
///     reading builtins (`at`, `count`) anywhere; `for` over a range or a
///     field (a `bounded` list); calls only to other fns of the class (by
///     name, by import path, or by a `std::` path that names a
///     Hale-source stdlib fn), to the value-returning builtins in
///     `SCRATCH_LOCAL_BUILTINS`, or to runtime primitives in the pure
///     `std::` namespaces of `SCRATCH_LOCAL_STD_NAMESPACES`.
/// Anything else demotes the fn to the caller-arena default.
///
/// GH #2090: the class used to refuse every record, so a helper that built
/// a local record with a `bounded` field and returned a count allocated the
/// record's block in its caller's arena — one block per call that a loop in
/// `fn main` (which has no per-iteration arena) never got back.
///
/// A Hale-source stdlib fn is held to the class like any other fn, not
/// waved through by its namespace: `std::str::bytes_view` returns a
/// struct carrying its argument, and that struct is deep-copied into the
/// calling fn's arena. In the caller's arena the copy of a String that
/// already lives there is skipped (`lotus_str_clone`'s same-arena
/// passthrough); in a fresh subregion it is a real copy of the whole
/// text per call.
const SCRATCH_LOCAL_STD_NAMESPACES: &[&str] =
    &["str", "math", "json", "crypto", "env"];

/// Builtin callees (bare identifiers) that return a fresh value or
/// nothing and retain no argument.
const SCRATCH_LOCAL_BUILTINS: &[&str] = &[
    "len", "to_string", "min", "max", "abs", "Int", "Float", "println",
    "eprintln", "print", "eprint",
];

/// The `bounded` builtins that read their list (GH #2090): a read retains
/// nothing. Each is the call the snapshot writes for the operation
/// (`xs.at(i)`, F.66: `hale_syntax::bounded_ops`).
const SCRATCH_LOCAL_BOUNDED_READS: &[&str] = &[".at", ".count"];

/// The `bounded` builtins that write into the list their first argument
/// names (GH #2090): in the class only when that list is rooted at a local
/// the body binds with `let`, so the element lands in a block the fn's
/// own arena holds.
const SCRATCH_LOCAL_BOUNDED_WRITES: &[&str] = &[".push", ".set", ".clear", ".truncate"];

fn type_expr_is_scratch_scalar(ty: &TypeExpr) -> bool {
    matches!(
        ty,
        TypeExpr::Primitive(
            PrimType::Int
                | PrimType::U64
                | PrimType::I32
                | PrimType::U32
                | PrimType::I16
                | PrimType::U16
                | PrimType::I8
                | PrimType::U8
                | PrimType::Float
                | PrimType::Bool
                | PrimType::Duration
                | PrimType::String,
            _,
        )
    )
}

/// A value a scratch-local fn may take: a scratch scalar, a String, or a
/// plain record by its bare name.
fn type_expr_is_scratch_value(ty: &TypeExpr, plain: &BTreeSet<String>) -> bool {
    type_expr_is_scratch_scalar(ty) || plain_record_name(ty).is_some_and(|n| plain.contains(n))
}

fn plain_record_name(ty: &TypeExpr) -> Option<&str> {
    match ty {
        TypeExpr::Named { path, generic_args, .. }
            if generic_args.is_empty() && path.segments.len() == 1 =>
        {
            Some(path.segments[0].name.as_str())
        }
        _ => None,
    }
}

/// GH #2090: the plain records — non-generic `type` records whose every
/// field is a scratch scalar, a String, a plain record or a `bounded` list
/// of those, and whose defaults are literals (a default runs where the
/// literal is built). A greatest fixpoint, so records that hold each other
/// stay in. No locus, no Bytes, no array, no tuple, no fn pointer: a
/// plain record carries no pointer to anything but its own Strings and
/// lists.
fn plain_records(items: &[&TopDecl]) -> BTreeSet<String> {
    let loci: BTreeSet<&str> = items
        .iter()
        .filter_map(|it| match it {
            TopDecl::Locus(l) => Some(l.name.name.as_str()),
            _ => None,
        })
        .collect();
    let records: Vec<(&str, &Vec<StructField>)> = items
        .iter()
        .filter_map(|it| match it {
            TopDecl::Type(td) if td.generics.is_empty() && !loci.contains(td.name.name.as_str()) => {
                match &td.body {
                    TypeDeclBody::Struct(fields) => Some((td.name.name.as_str(), fields)),
                    _ => None,
                }
            }
            _ => None,
        })
        .collect();
    let mut set: BTreeSet<String> = records.iter().map(|(n, _)| n.to_string()).collect();
    fn field_ok(ty: &TypeExpr, set: &BTreeSet<String>) -> bool {
        match ty {
            TypeExpr::Bounded { elem, .. } => field_ok(elem, set),
            _ => type_expr_is_scratch_value(ty, set),
        }
    }
    loop {
        let demote: Vec<&str> = records
            .iter()
            .filter(|(n, _)| set.contains(*n))
            .filter(|(_, fields)| {
                !fields.iter().all(|f| {
                    field_ok(&f.ty, &set)
                        && f.default.as_ref().map_or(true, |d| matches!(d, Expr::Literal(..)))
                })
            })
            .map(|(n, _)| *n)
            .collect();
        if demote.is_empty() {
            return set;
        }
        for n in demote {
            set.remove(n);
        }
    }
}

/// What the scratch-local classifier reads beside the body: what a
/// qualified call path names, the plain records, and, for the fn being
/// walked, its parameter names and the locals a write may target.
struct ScratchPaths<'a> {
    imports: &'a BTreeMap<Vec<String>, String>,
    plain: &'a BTreeSet<String>,
    /// The write sites whose root is a value the fn made, by address
    /// ([`own_write_sites`]).
    own_writes: BTreeSet<usize>,
}

impl<'a> ScratchPaths<'a> {
    /// Whether the write at `site` (an assignment's target, a writing
    /// builtin's list argument) lands in a block the fn's own arena holds
    /// (GH #2090; [`own_write_sites`]).
    fn own_write<T>(&self, site: &T) -> bool {
        self.own_writes.contains(&(site as *const T as usize))
    }

    /// The root identifier of a place expression (`a`, `a.b.c`, `a[i].b`).
    fn place_root(e: &'a Expr) -> Option<&'a str> {
        match e {
            Expr::Ident(id) => Some(id.name.as_str()),
            Expr::Field { receiver, .. } | Expr::Index { receiver, .. } => Self::place_root(receiver),
            _ => None,
        }
    }
}

/// A name's binding at a point of a fn body (GH #2090 review).
#[derive(Clone, Copy)]
enum Bind<'a> {
    Param(&'a TypeExpr),
    /// A `for` binding: an `Int` over a range (`range`), else an element
    /// of the list it iterates, of that list's element type when known.
    For { elem: Option<&'a TypeExpr>, range: bool },
    /// The `n`th `let` of the body.
    Let(usize),
}

type Visible<'a> = Vec<(&'a str, Bind<'a>)>;

fn lookup<'a>(vis: &Visible<'a>, name: &str) -> Option<Bind<'a>> {
    vis.iter().rev().find(|(n, _)| *n == name).map(|(_, b)| *b)
}

/// A scoped walk of a fn body: each name resolved to the binding in scope
/// where it is used.
struct Scoped<'a, 'f> {
    fields: &'f BTreeMap<&'a str, &'a [StructField]>,
    vis: Visible<'a>,
    lets: usize,
    /// Each value a `let` binding is given (its initializer, an assignment
    /// to it or to a field of it), with the bindings visible there.
    given: Vec<(usize, &'a Expr, Visible<'a>)>,
    /// Each write site, by address, and the binding its root names.
    writes: Vec<(usize, Option<Bind<'a>>)>,
}

impl<'a, 'f> Scoped<'a, 'f> {
    fn place_type(&self, e: &Expr, vis: &Visible<'a>) -> Option<&'a TypeExpr> {
        match e {
            Expr::Ident(id) => match lookup(vis, &id.name)? {
                Bind::Param(t) => Some(t),
                Bind::For { elem, .. } => elem,
                Bind::Let(_) => None,
            },
            Expr::Field { receiver, name, .. } => {
                let rec = plain_record_name(self.place_type(receiver, vis)?)?;
                self.fields.get(rec)?.iter().find(|fd| fd.name.name == name.name).map(|fd| &fd.ty)
            }
            _ => None,
        }
    }

    fn block(&mut self, b: &'a Block) {
        let depth = self.vis.len();
        for st in &b.stmts {
            self.stmt(st);
        }
        if let Some(t) = b.tail.as_deref() {
            self.expr(t);
        }
        self.vis.truncate(depth);
    }

    fn stmt(&mut self, st: &'a Stmt) {
        match st {
            Stmt::Let { name, value, .. } => {
                self.expr(value);
                let id = self.lets;
                self.lets += 1;
                self.given.push((id, value, self.vis.clone()));
                self.vis.push((name.name.as_str(), Bind::Let(id)));
            }
            Stmt::Assign { target, value, .. } => {
                self.expr(value);
                let root = lookup(&self.vis, &target.head.name);
                if let Some(Bind::Let(id)) = root {
                    self.given.push((id, value, self.vis.clone()));
                }
                if !target.tail.is_empty() {
                    self.writes.push((target as *const LValue as usize, root));
                }
            }
            Stmt::If(i) => self.if_stmt(i),
            Stmt::While { cond, body, .. } => {
                self.expr(cond);
                self.block(body);
            }
            Stmt::For { name, iter, body, .. } => {
                self.expr(iter);
                let bind = match iter {
                    Expr::Range { .. } => Bind::For { elem: None, range: true },
                    _ => Bind::For {
                        elem: self.place_type(iter, &self.vis).and_then(|t| match t {
                            TypeExpr::Bounded { elem, .. } => Some(elem.as_ref()),
                            _ => None,
                        }),
                        range: false,
                    },
                };
                let depth = self.vis.len();
                self.vis.push((name.name.as_str(), bind));
                self.block(body);
                self.vis.truncate(depth);
            }
            Stmt::Block(b) => self.block(b),
            Stmt::Return(Some(e), _) | Stmt::Expr(e) => self.expr(e),
            _ => {}
        }
    }

    fn if_stmt(&mut self, i: &'a IfStmt) {
        self.expr(&i.cond);
        self.block(&i.then_block);
        match i.else_block.as_deref() {
            None => {}
            Some(ElseBranch::Else(b)) => self.block(b),
            Some(ElseBranch::ElseIf(inner)) => self.if_stmt(inner),
        }
    }

    fn expr(&mut self, e: &'a Expr) {
        match e {
            Expr::Block(b) => self.block(b),
            Expr::If(i) => self.if_stmt(i),
            Expr::Binary { left, right, .. } => {
                self.expr(left);
                self.expr(right);
            }
            Expr::Unary { operand, .. } => self.expr(operand),
            Expr::Call { callee, args, .. } => {
                if let (Expr::Ident(id), Some(list)) = (callee.as_ref(), args.first()) {
                    if SCRATCH_LOCAL_BOUNDED_WRITES.contains(&id.name.as_str()) {
                        let root = ScratchPaths::place_root(list).and_then(|r| lookup(&self.vis, r));
                        self.writes.push((list as *const Expr as usize, root));
                    }
                }
                args.iter().for_each(|a| self.expr(a));
            }
            Expr::Struct { inits, .. } => inits.iter().for_each(|i| self.expr(&i.value)),
            Expr::Field { receiver, .. } => self.expr(receiver),
            Expr::Index { receiver, index, .. } => {
                self.expr(receiver);
                self.expr(index);
            }
            Expr::Tuple(parts, _) => parts.iter().for_each(|p| self.expr(p)),
            Expr::Or { inner, disposition, .. } => {
                self.expr(inner);
                if let OrDisposition::Substitute(sub) = disposition {
                    self.expr(sub);
                }
            }
            _ => {}
        }
    }

    /// Whether the value `e`, read with `vis` in scope, may alias storage
    /// the fn did not make: a place rooted at a parameter, at a `for`
    /// binding over a list or at a `let` given such a value, whose type is
    /// a record or cannot be read (a record is held by reference: `Wrap {
    /// inner: r }` holds the caller's `r`), or an element `at` reads from
    /// such a list. A scalar, a String and a `bounded` list are copied
    /// where they are stored.
    fn aliases(&self, e: &Expr, vis: &Visible<'a>, tainted: &BTreeSet<usize>) -> bool {
        let outside = |root: Option<Bind<'a>>| match root {
            None => true,
            Some(Bind::Let(id)) => tainted.contains(&id),
            Some(Bind::For { range: true, .. }) => false,
            Some(_) => true,
        };
        match e {
            Expr::Ident(_) | Expr::Field { .. } | Expr::Index { .. } => {
                let root = ScratchPaths::place_root(e).and_then(|r| lookup(vis, r));
                if !outside(root) {
                    return false;
                }
                if matches!(root, Some(Bind::Let(_))) {
                    return true;
                }
                self.place_type(e, vis).map_or(true, |t| {
                    !(type_expr_is_scratch_scalar(t) || matches!(t, TypeExpr::Bounded { .. }))
                })
            }
            Expr::Call { callee, args, .. } => {
                hale_syntax::bounded_ops::op_of_callee(callee) == Some("at")
                    && args.first().is_some_and(|l| outside(ScratchPaths::place_root(l).and_then(|r| lookup(vis, r))))
            }
            Expr::Struct { inits, .. } => inits.iter().any(|i| self.aliases(&i.value, vis, tainted)),
            Expr::Tuple(parts, _) | Expr::Array(parts, _) => parts.iter().any(|p| self.aliases(p, vis, tainted)),
            Expr::Block(b) => b.tail.as_deref().is_some_and(|t| self.aliases(t, vis, tainted)),
            Expr::If(i) => self.if_aliases(i, vis, tainted),
            Expr::Or { inner, disposition, .. } => {
                self.aliases(inner, vis, tainted)
                    || matches!(disposition, OrDisposition::Substitute(sub) if self.aliases(sub, vis, tainted))
            }
            Expr::Literal(..) | Expr::Binary { .. } | Expr::Unary { .. } | Expr::Range { .. } => false,
            _ => true,
        }
    }

    fn if_aliases(&self, i: &IfStmt, vis: &Visible<'a>, tainted: &BTreeSet<usize>) -> bool {
        i.then_block.tail.as_deref().is_some_and(|t| self.aliases(t, vis, tainted))
            || match i.else_block.as_deref() {
                None => false,
                Some(ElseBranch::Else(b)) => b.tail.as_deref().is_some_and(|t| self.aliases(t, vis, tainted)),
                Some(ElseBranch::ElseIf(inner)) => self.if_aliases(inner, vis, tainted),
            }
    }
}

/// GH #2090 review: the write sites of a scratch-local fn whose root is a
/// value the fn made, in its own arena. A write (a field assignment, a
/// `bounded` builtin that writes) lands where its root's value lives, so
/// it is the fn's own only when the root, resolved to the binding in scope
/// at the write, is a `let` of the body never given a value that may alias
/// storage the fn did not make ([`Scoped::aliases`]) — to a fixpoint, a
/// `let` given another such `let` being one too. A parameter is the
/// caller's value, passed by reference; a `for` binding over a list is an
/// element of it, the caller's when the list is.
fn own_write_sites(f: &FnDecl, fields: &BTreeMap<&str, &[StructField]>) -> BTreeSet<usize> {
    let mut w = Scoped {
        fields,
        vis: f.params.iter().map(|p| (p.name.name.as_str(), Bind::Param(&p.ty))).collect(),
        lets: 0,
        given: Vec::new(),
        writes: Vec::new(),
    };
    w.block(&f.body);
    let mut tainted: BTreeSet<usize> = BTreeSet::new();
    loop {
        let grew: Vec<usize> = w
            .given
            .iter()
            .filter(|(id, value, vis)| !tainted.contains(id) && w.aliases(value, vis, &tainted))
            .map(|(id, _, _)| *id)
            .collect();
        if grew.is_empty() {
            break;
        }
        tainted.extend(grew);
    }
    w.writes
        .iter()
        .filter(|(_, root)| matches!(root, Some(Bind::Let(id)) if !tainted.contains(id)))
        .map(|(site, _)| *site)
        .collect()
}

impl<'a> ScratchPaths<'a> {
    /// The fn of the class a call by `q` needs (`Ok(Some)`), or whether
    /// the call is in the class whatever the class holds (`Ok(None)` for
    /// a runtime primitive of a pure namespace, `Err` for anything else).
    fn call_needs(&self, q: &hale_syntax::ast::QualifiedName) -> Result<Option<&'a str>, ()> {
        let segs = &q.segments;
        if !self.imports.is_empty() {
            let spelled: Vec<String> = segs.iter().map(|s| s.name.clone()).collect();
            if let Some(target) = self.imports.get(&spelled) {
                return Ok(Some(target.as_str()));
            }
        }
        if let Some((_, target)) = hale_stdlib::PATH_RENAMES
            .iter()
            .find(|(p, _)| p.len() == segs.len() && p.iter().zip(segs).all(|(a, b)| *a == b.name))
        {
            return Ok(Some(target));
        }
        if segs.len() >= 3 && segs[0].name == "std" && SCRATCH_LOCAL_STD_NAMESPACES.contains(&segs[1].name.as_str()) {
            Ok(None)
        } else {
            Err(())
        }
    }
}

/// The checker's reclaim model reads this classification
/// ([`crate::alloc_summary::ReclaimScope::FnReturn`]) and lowering the
/// same one: the summary runs it once, over the declarations lowering
/// lowers (the program's and the stdlib's), and keeps the set
/// ([`crate::alloc_summary::AllocSummary::scratch_local`]), which
/// [`derive_alloc_routing`] is handed (F.40 phase 4, Q1). The two never
/// disagree about which fn frees its own allocations at return.
pub(crate) fn scratch_local_free_fns<'a>(
    items: impl Iterator<Item = &'a TopDecl>,
    imports: &BTreeMap<Vec<String>, String>,
) -> BTreeSet<String> {
    SCRATCH_LOCAL_DERIVATIONS.with(|n| n.set(n.get() + 1));
    let items: Vec<&TopDecl> = items.collect();
    let plain = plain_records(&items);
    let fields: BTreeMap<&str, &[StructField]> = items
        .iter()
        .filter_map(|it| match it {
            TopDecl::Type(td) if plain.contains(td.name.name.as_str()) => match &td.body {
                TypeDeclBody::Struct(fs) => Some((td.name.name.as_str(), fs.as_slice())),
                _ => None,
            },
            _ => None,
        })
        .collect();
    let fns: Vec<&FnDecl> = items
        .iter()
        .filter_map(|it| match it {
            TopDecl::Fn(f)
                if f.fallible.is_none()
                    && f.ffi.is_none()
                    && !f.export
                    && f.generics.is_empty()
                    && f.params.iter().all(|p| type_expr_is_scratch_value(&p.ty, &plain))
                    && f.ret.as_ref().map_or(true, type_expr_is_scratch_scalar) =>
            {
                Some(f)
            }
            _ => None,
        })
        .collect();
    // A body is in the class under a set of names when its shape is and
    // every fn of the class it calls is in the set: one walk per body
    // reads both, and the fixpoint runs over the names alone.
    let shapes: Vec<(&str, Option<Vec<&str>>)> = fns
        .iter()
        .map(|f| {
            let paths = ScratchPaths {
                imports,
                plain: &plain,
                own_writes: own_write_sites(f, &fields),
            };
            let mut needs = Vec::new();
            let shaped = scratch_local_block(&f.body, &mut needs, &paths);
            (f.name.name.as_str(), shaped.then_some(needs))
        })
        .collect();
    let mut set: BTreeSet<String> =
        fns.iter().map(|f| f.name.name.clone()).collect();
    loop {
        let demote: Vec<&str> = shapes
            .iter()
            .filter(|(name, _)| set.contains(*name))
            .filter(|(_, needs)| needs.as_ref().map_or(true, |n| !n.iter().all(|c| set.contains(*c))))
            .map(|(name, _)| *name)
            .collect();
        if demote.is_empty() {
            return set;
        }
        for n in demote {
            set.remove(n);
        }
    }
}

thread_local! {
    static SCRATCH_LOCAL_DERIVATIONS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// How many times this thread classified the scratch-local free fns: the
/// accounting a test reads to pin that a build derives the set once, in
/// the allocation summary, and lowering reads it there.
pub fn scratch_local_derivations_on_this_thread() -> u64 {
    SCRATCH_LOCAL_DERIVATIONS.with(|n| n.get())
}

/// Whether `b` has the class's shape, with the fns of the class it calls
/// pushed onto `needs`.
fn scratch_local_block<'a>(b: &'a Block, needs: &mut Vec<&'a str>, paths: &ScratchPaths<'a>) -> bool {
    b.stmts.iter().all(|s| scratch_local_stmt(s, needs, paths))
        && b.tail.as_deref().map_or(true, |e| scratch_local_expr(e, needs, paths))
}

fn scratch_local_if<'a>(i: &'a IfStmt, needs: &mut Vec<&'a str>, paths: &ScratchPaths<'a>) -> bool {
    scratch_local_expr(&i.cond, needs, paths)
        && scratch_local_block(&i.then_block, needs, paths)
        && match i.else_block.as_deref() {
            None => true,
            Some(ElseBranch::Else(b)) => scratch_local_block(b, needs, paths),
            Some(ElseBranch::ElseIf(inner)) => scratch_local_if(inner, needs, paths),
        }
}

fn scratch_local_stmt<'a>(s: &'a Stmt, needs: &mut Vec<&'a str>, paths: &ScratchPaths<'a>) -> bool {
    match s {
        Stmt::Let { value, .. } => scratch_local_expr(value, needs, paths),
        Stmt::Assign { target, value, .. } => {
            target.head.name != "self"
                && (target.tail.is_empty()
                    || (paths.own_write(target)
                        && target.tail.iter().all(|seg| match seg {
                            LValueSeg::Field(_) => true,
                            LValueSeg::Index(i) => scratch_local_expr(i, needs, paths),
                        })))
                && scratch_local_expr(value, needs, paths)
        }
        Stmt::Return(e, _) => {
            e.as_ref().map_or(true, |e| scratch_local_expr(e, needs, paths))
        }
        Stmt::Expr(e) => scratch_local_expr(e, needs, paths),
        Stmt::If(i) => scratch_local_if(i, needs, paths),
        Stmt::While { cond, body, .. } => {
            scratch_local_expr(cond, needs, paths) && scratch_local_block(body, needs, paths)
        }
        Stmt::For { iter, body, .. } => {
            matches!(iter, Expr::Range { .. } | Expr::Field { .. })
                && scratch_local_expr(iter, needs, paths)
                && scratch_local_block(body, needs, paths)
        }
        Stmt::Block(b) => scratch_local_block(b, needs, paths),
        Stmt::Break(_) | Stmt::Continue(_) => true,
        _ => false,
    }
}

fn scratch_local_expr<'a>(e: &'a Expr, needs: &mut Vec<&'a str>, paths: &ScratchPaths<'a>) -> bool {
    match e {
        Expr::Literal(_, _) | Expr::Ident(_) => true,
        Expr::Field { receiver, .. } => {
            !matches!(receiver.as_ref(), Expr::KwSelf(_))
                && scratch_local_expr(receiver, needs, paths)
        }
        Expr::Index { receiver, index, .. } => {
            scratch_local_expr(receiver, needs, paths) && scratch_local_expr(index, needs, paths)
        }
        Expr::Range { lo, hi, .. } => {
            scratch_local_expr(lo, needs, paths) && scratch_local_expr(hi, needs, paths)
        }
        Expr::Unary { operand, .. } => scratch_local_expr(operand, needs, paths),
        Expr::Binary { left, right, .. } => {
            scratch_local_expr(left, needs, paths) && scratch_local_expr(right, needs, paths)
        }
        Expr::Tuple(parts, _) if parts.len() <= 1 => {
            parts.iter().all(|p| scratch_local_expr(p, needs, paths))
        }
        Expr::If(i) => scratch_local_if(i, needs, paths),
        Expr::Block(b) => scratch_local_block(b, needs, paths),
        Expr::Or { inner, disposition, .. } => {
            scratch_local_expr(inner, needs, paths)
                && match disposition {
                    OrDisposition::Substitute(sub) => scratch_local_expr(sub, needs, paths),
                    OrDisposition::Discard(_) => true,
                    _ => false,
                }
        }
        Expr::Struct { path, inits, .. } => {
            path.segments.len() == 1
                && paths.plain.contains(path.segments[0].name.as_str())
                && inits.iter().all(|i| scratch_local_expr(&i.value, needs, paths))
        }
        Expr::Call { callee, args, .. } => {
            let callee_ok = match callee.as_ref() {
                Expr::Ident(id) if SCRATCH_LOCAL_BOUNDED_WRITES.contains(&id.name.as_str()) => {
                    args.first().is_some_and(|list| paths.own_write(list))
                }
                Expr::Ident(id) => {
                    if !SCRATCH_LOCAL_BUILTINS.contains(&id.name.as_str())
                        && !SCRATCH_LOCAL_BOUNDED_READS.contains(&id.name.as_str())
                    {
                        needs.push(&id.name);
                    }
                    true
                }
                Expr::Path(q) => match paths.call_needs(q) {
                    Ok(need) => {
                        needs.extend(need);
                        true
                    }
                    Err(()) => false,
                },
                _ => false,
            };
            callee_ok && args.iter().all(|a| scratch_local_expr(a, needs, paths))
        }
        _ => false,
    }
}

/// FORM-3 (2026-05-13): syntactic classifier for fn bodies that
/// provably don't allocate. Conservative — false negatives are
/// fine (just leaves the existing subregion wrapping in place);
/// false positives would skip the subregion when an allocation
/// actually happens and the resulting allocation would land in
/// the *caller's* arena rather than a per-call subregion. That's
/// a correctness break, not just a perf bug — so the predicate
/// errs strongly on the side of `false`.
///
/// Safe (returns true): literal values (incl. String — those are
/// global statics, no per-use alloc), identifier reads, KwSelf,
/// field reads, indexed reads on non-range indices, Unary on a
/// safe operand, Binary on two safe operands when the op is
/// numeric (Sub/Mul/Div/Mod/comparisons/bool/bitwise). If with
/// non-allocating arms.
///
/// Unsafe (returns false): Add (could be String concat — no type
/// info at AST walk), function/path/method calls (callee may
/// allocate), struct/tuple/array/array-repeat/f-string literals
/// (arena_alloc'd), match (codegen detail), `or` (the fallible
/// machinery allocs), and anything not explicitly enumerated.
/// Global interprocedural facts for the allocation classifier, computed
/// once by `nonalloc_free_fns` before any fn is lowered.
struct AllocCtx<'a> {
    /// Free fns proven to allocate nothing — their body, INCLUDING every fn
    /// they call, is non-allocating. A call to one of these allocates
    /// nothing, so it no longer forces the caller's per-call scratch arena
    /// (the interprocedural step — modular helper-calls-helper code stops
    /// paying a malloc/free per call).
    pub nonalloc: &'a BTreeSet<String>,
    /// Of `nonalloc`, the fns whose declared return is a non-allocating
    /// numeric scalar — so `helper(x) + 1` (a call result inside an `Add`)
    /// classifies as arithmetic.
    pub numeric_ret: &'a BTreeSet<String>,
    /// Method-elidability only: `self` fields of a non-allocating numeric
    /// scalar type (Int / U64 / Float / Duration), so `self.x + 1` is
    /// arithmetic. EMPTY on the free-fn / locus-arena paths (no `self`).
    pub numeric_self_fields: &'a BTreeSet<String>,
    /// Method-elidability only: scalar (by-value, non-heap) `self` fields —
    /// the numeric set PLUS `Bool`. A write to one of these stores by value
    /// (no deep-copy), so it's non-allocating. EMPTY off the method path.
    pub scalar_self_fields: &'a BTreeSet<String>,
    /// Method-elidability only (stage 2, 2026-06-28): fn-methods of the
    /// CURRENT locus proven elidable — their scratch is skippable, which is
    /// EXACTLY the property that a call `self.m(args)` allocates nothing
    /// (non-allocating body + scalar/Unit return ⇒ no return deep-copy). So a
    /// `self.m(args)` call with non-allocating args allocates nothing. EMPTY
    /// off the method path (free-fn / locus-arena fixpoints).
    pub elidable_self_methods: &'a BTreeSet<String>,
    /// Of `elidable_self_methods`, the subset whose declared return is a
    /// numeric scalar — so `self.helper(x) + 1` classifies as arithmetic.
    /// EMPTY off the method path.
    pub numeric_ret_self_methods: &'a BTreeSet<String>,
    /// Scalar-param-field reads (2026-06-30): a map from an in-scope
    /// PARAM/LOCAL name → the set of that variable's numeric-scalar
    /// (Int/U64/Float/Duration) field names, resolved from the variable's
    /// declared struct/`type` shape. Lets `s.value` (a scalar field of a
    /// flat struct param `s`) classify as a non-allocating numeric scalar,
    /// so an enclosing `Add` like `self.sum + s.value` is arithmetic rather
    /// than possible String concat. Only numeric-scalar fields are listed —
    /// String/Bytes/Vec/nested-struct/interface fields are deliberately
    /// absent (a read of one is still non-allocating, but it is NOT a
    /// numeric scalar, so it can't make an `Add` arithmetic). DEFAULT-EMPTY
    /// when no param/local type is resolvable — a missing entry just leaves
    /// the read possibly-allocating (the safe default; a false
    /// non-allocating would leak).
    pub param_field_numeric: &'a BTreeMap<String, BTreeSet<String>>,
    /// Fn-pointer PARAMS with a numeric-scalar declared return
    /// (2026-07-02, fn-call protocol shave): a call through one of
    /// these allocates nothing FROM THE CALLER'S PERSPECTIVE — the
    /// callee opens/destroys its own scratch off the threaded
    /// caller arena, and a scalar return means no deep-copy lands
    /// in the caller's arena. (If the callee publishes, the cells
    /// wait for the enclosing cell's next drain point — fn exit is
    /// not a spec-required yield point.) Lets callback-style code
    /// (`fn outer(x: Int, g: fn(Int) -> Int)`) stay elidable
    /// instead of paying subregion + drain per call.
    pub fnptr_numeric_ret: &'a BTreeSet<String>,
    /// GH #2163, [`caller_arena_untouched_free_fns`] only: the locals the
    /// fn binds to an empty literal of a scalar `@form(vec)` locus
    /// ([`scalar_vec_loci`]), each mapped to that locus and whether its
    /// elements are numeric. Such a local's arena is its own and its
    /// buffer the system allocator's, so making it and calling its
    /// synthesized `push`, `get`, `len` and the rest allocates nothing in
    /// the arena the fn runs in. EMPTY everywhere else.
    pub vec_locals: &'a BTreeMap<String, (String, bool)>,
}

/// `Int` / `U64` / `Float` / `Duration` — the scalar types whose `+` is
/// arithmetic (never String concat) and which never allocate.
fn type_expr_is_numeric_scalar(ty: &TypeExpr) -> bool {
    matches!(
        ty,
        TypeExpr::Primitive(
            PrimType::Int | PrimType::U64 | PrimType::I32 | PrimType::U32 | PrimType::I16 | PrimType::U16 | PrimType::I8 | PrimType::U8 | PrimType::Float | PrimType::Duration,
            _,
        )
    )
}

/// Build, from the whole program AST, a map `user-type name → its
/// numeric-scalar field names` (Int/U64/Float/Duration). Used to recognize
/// `s.value` (a scalar field of a flat-struct param/local `s`) as a
/// non-allocating numeric scalar in the allocation classifier. Walks plain
/// `type T { ... }` data records (the only shape whose field is read with a
/// statically known scalar type by a `.field` GEP+load) and recurses into
/// modules. Non-struct types (aliases, enums) contribute nothing; their
/// fields are never numeric-scalar field reads in this sense.
fn struct_numeric_field_map(
    items: &[TopDecl],
) -> BTreeMap<String, BTreeSet<String>> {
    let mut out: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    fn walk(items: &[TopDecl], out: &mut BTreeMap<String, BTreeSet<String>>) {
        for it in items {
            match it {
                TopDecl::Type(td) => {
                    if let TypeDeclBody::Struct(fields) = &td.body {
                        let nf: BTreeSet<String> = fields
                            .iter()
                            .filter(|f| type_expr_is_numeric_scalar(&f.ty))
                            .map(|f| f.name.name.clone())
                            .collect();
                        if !nf.is_empty() {
                            out.insert(td.name.name.clone(), nf);
                        }
                    }
                }
                _ => {}
            }
        }
    }
    walk(items, &mut out);
    out
}

/// Map a fn/method's params to `param name → numeric-scalar field names of
/// its struct type`, consulting the precomputed `structs` map. Only params
/// whose declared type is a single-segment `Named` referring to a known
/// struct contribute an entry; everything else (primitive, generic, array,
/// tuple, unresolved path) is omitted — a missing entry leaves a `param.field`
/// read possibly-allocating (the conservative default). Locals are not tracked
/// here (params are the resolvable surface); an unascribed `let s = mk()`
/// field read therefore stays conservative.
fn param_field_numeric_map(
    params: &[Param],
    structs: &BTreeMap<String, BTreeSet<String>>,
) -> BTreeMap<String, BTreeSet<String>> {
    let mut out: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for p in params {
        if let TypeExpr::Named { path, generic_args, .. } = &p.ty {
            // Only a bare (non-generic) SINGLE-SEGMENT name maps to a flat
            // user struct — matching how codegen keys `user_types` (by short
            // name). A generic instantiation could be a collection; a
            // path-qualified name could alias a same-named local struct, so
            // both are conservatively skipped (the read stays
            // possibly-allocating).
            if generic_args.is_empty() && path.segments.len() == 1 {
                if let Some(nf) = structs.get(&path.segments[0].name) {
                    out.insert(p.name.name.clone(), nf.clone());
                }
            }
        }
    }
    out
}

/// Compute, by a greatest-fixpoint over the call graph, the set of free fns
/// that allocate nothing (and the subset returning a numeric scalar).
///
/// Candidates are non-fallible (the `fail` path allocs a payload) and
/// non-FFI (opaque C). Start optimistic — assume every candidate is
/// non-allocating — then demote any whose body provably allocates GIVEN the
/// current assumptions, until stable. Optimism lets mutually-recursive
/// numeric fns converge to non-allocating; it's sound because at the
/// fixpoint every remaining fn's body is non-allocating with all of ITS
/// callees non-allocating, so the set contains no allocator.
/// Fn-pointer params whose declared return is a numeric scalar —
/// `g: fn(Int) -> Int` — for the classifier's fnptr_numeric_ret set
/// (2026-07-02 fn-call protocol shave).
fn fnptr_numeric_param_set(params: &[Param]) -> BTreeSet<String> {
    params
        .iter()
        .filter(|p| {
            matches!(
                &p.ty,
                TypeExpr::Function { ret: Some(r), .. }
                    if type_expr_is_numeric_scalar(r)
            )
        })
        .map(|p| p.name.name.clone())
        .collect()
}

fn nonalloc_free_fns(
    items: &[TopDecl],
) -> (BTreeSet<String>, BTreeSet<String>) {
    let fns: Vec<&FnDecl> = items.iter()
        .filter_map(|it| match it {
            // GH #1951: a fn returning a `bounded` list copies it into its
            // caller's arena, an allocation whatever its body does.
            TopDecl::Fn(f)
                if f.fallible.is_none() && f.ffi.is_none() && !matches!(f.ret, Some(TypeExpr::Bounded { .. })) =>
            {
                Some(f)
            }
            _ => None,
        })
        .collect();
    let numeric_ret_of = |nonalloc: &BTreeSet<String>| -> BTreeSet<String> {
        fns.iter()
            .filter(|f| {
                nonalloc.contains(&f.name.name)
                    && f.ret.as_ref().is_some_and(|t| type_expr_is_numeric_scalar(t))
            })
            .map(|f| f.name.name.clone())
            .collect()
    };
    let structs = struct_numeric_field_map(items);
    let mut nonalloc: BTreeSet<String> =
        fns.iter().map(|f| f.name.name.clone()).collect();
    loop {
        let numeric_ret = numeric_ret_of(&nonalloc);
        let empty_self = BTreeSet::new();
        let demote: Vec<String> = fns
            .iter()
            .filter(|f| nonalloc.contains(&f.name.name))
            .filter(|f| {
                // Per-fn scalar-param-field facts: which of this fn's
                // struct-typed params' fields are numeric scalars.
                let param_field_numeric =
                    param_field_numeric_map(&f.params, &structs);
                let fnptr_numeric_ret = fnptr_numeric_param_set(&f.params);
                let ctx = AllocCtx {
                    nonalloc: &nonalloc,
                    numeric_ret: &numeric_ret,
                    numeric_self_fields: &empty_self,
                    scalar_self_fields: &empty_self,
                    elidable_self_methods: &empty_self,
                    numeric_ret_self_methods: &empty_self,
                    param_field_numeric: &param_field_numeric,
                    fnptr_numeric_ret: &fnptr_numeric_ret,
                    vec_locals: &BTreeMap::new(),
                };
                // Seed with the fn's numeric scalar params.
                let seed: BTreeSet<String> = f
                    .params
                    .iter()
                    .filter(|p| type_expr_is_numeric_scalar(&p.ty))
                    .map(|p| p.name.name.clone())
                    .collect();
                !fn_body_definitely_non_allocating(&f.body.stmts, &ctx, &seed)
            })
            .map(|f| f.name.name.clone())
            .collect();
        if demote.is_empty() {
            let numeric_ret = numeric_ret_of(&nonalloc);
            return (nonalloc, numeric_ret);
        }
        for n in demote {
            nonalloc.remove(&n);
        }
    }
}

/// GH #2163: the synthesized ops of a scalar `@form(vec)` a fn may call on
/// a local of one without touching any arena: each reads or writes the
/// vec's buffer, which the system allocator holds (grown by `realloc`,
/// freed at the locus's dissolve), and nothing else. `sort` and its kin
/// take a closure and stay out.
const SCALAR_VEC_OPS: &[&str] = &["push", "get", "pop", "len", "is_empty", "clear", "truncate"];

/// The locus `e` is an empty literal of (`IntVec { }`), by its bare name.
fn empty_literal_of(e: &Expr) -> Option<&str> {
    match e {
        Expr::Struct { path, inits, .. } if inits.is_empty() && path.segments.len() == 1 => {
            Some(path.segments[0].name.as_str())
        }
        _ => None,
    }
}

/// Whether `e` names a scalar-vec local ([`AllocCtx::vec_locals`]), and if
/// so whether its elements are numeric.
fn vec_local(e: &Expr, ctx: &AllocCtx) -> Option<bool> {
    match e {
        Expr::Ident(id) => ctx.vec_locals.get(&id.name).map(|(_, numeric)| *numeric),
        _ => None,
    }
}

/// A call of a synthesized op on a scalar-vec local: the op's name, and
/// whether the local's elements are numeric.
fn scalar_vec_call<'e>(e: &'e Expr, ctx: &AllocCtx) -> Option<(&'e str, bool)> {
    match e {
        Expr::Call { callee, .. } => match callee.as_ref() {
            Expr::Field { receiver, name, .. } if SCALAR_VEC_OPS.contains(&name.name.as_str()) => {
                vec_local(receiver, ctx).map(|numeric| (name.name.as_str(), numeric))
            }
            _ => None,
        },
        _ => None,
    }
}

/// GH #2163: the scalar `@form(vec)` loci, by name, each mapped to whether
/// its elements are numeric. A non-generic, unannotated `@form(vec)` whose
/// every member is a capacity block of plain `heap` slots of a scalar (a
/// numeric primitive or `Bool`): no params, hooks (but the empty `run` the
/// desugar adds), methods, bus or closure, so making one runs no code of
/// its own; a capacity slot keeps its arena its own
/// ([`locus_arena_elidable`]); and its elements are copied by value into
/// the buffer the system allocator holds.
fn scalar_vec_loci(items: &[TopDecl]) -> BTreeMap<String, bool> {
    items
        .iter()
        .filter_map(|it| match it {
            TopDecl::Locus(l)
                if l.generics.is_empty()
                    && !l.is_main
                    && !l.export
                    && l.annotations.is_empty()
                    && l.form.as_ref().is_some_and(|f| f.name.name == "vec" && f.args.is_empty()) =>
            {
                let mut numeric = true;
                let mut slots = 0;
                for m in &l.members {
                    let c = match m {
                        LocusMember::Capacity(c) => c,
                        // The empty `run` desugar gives a locus that
                        // declares none (GH #735): codegen elides it.
                        LocusMember::Lifecycle(d)
                            if d.synthesized
                                && d.kind == LifecycleKind::Run
                                && d.body.stmts.is_empty()
                                && d.body.tail.is_none() =>
                        {
                            continue;
                        }
                        _ => return None,
                    };
                    slots += c.slots.len();
                    for slot in &c.slots {
                        let plain = matches!(slot.kind, CapacitySlotKind::Heap)
                            && slot.as_parent_for.is_none()
                            && slot.indexed_by.is_none()
                            && slot.ordered_by.is_none();
                        if !plain || !ret_is_scalar_or_unit(Some(&slot.elem_ty)) {
                            return None;
                        }
                        numeric &= type_expr_is_numeric_scalar(&slot.elem_ty);
                    }
                }
                (slots > 0).then(|| (l.name.name.clone(), numeric))
            }
            _ => None,
        })
        .collect()
}

/// The locals `stmts` bind with `let` to an empty literal of a scalar vec
/// (`vecs`), with the locus and its element flag: a name bound to two
/// different loci, or named by a parameter, is left out, so its `let`s are
/// then refused as the struct literals they are.
fn scalar_vec_lets(stmts: &[Stmt], vecs: &BTreeMap<String, bool>, params: &[Param]) -> BTreeMap<String, (String, bool)> {
    fn walk(stmts: &[Stmt], vecs: &BTreeMap<String, bool>, out: &mut BTreeMap<String, Option<(String, bool)>>) {
        for s in stmts {
            match s {
                Stmt::Let { name, value, .. } => {
                    if let Some((locus, numeric)) = empty_literal_of(value).and_then(|l| vecs.get_key_value(l)) {
                        let seen = out.entry(name.name.clone()).or_insert_with(|| Some((locus.clone(), *numeric)));
                        if seen.as_ref().is_some_and(|(l, _)| l != locus) {
                            *seen = None;
                        }
                    }
                }
                Stmt::If(i) => walk_if(i, vecs, out),
                Stmt::While { body, .. } => walk(&body.stmts, vecs, out),
                Stmt::Block(b) => walk(&b.stmts, vecs, out),
                _ => {}
            }
        }
    }
    fn walk_if(i: &IfStmt, vecs: &BTreeMap<String, bool>, out: &mut BTreeMap<String, Option<(String, bool)>>) {
        walk(&i.then_block.stmts, vecs, out);
        match i.else_block.as_deref() {
            None => {}
            Some(ElseBranch::Else(b)) => walk(&b.stmts, vecs, out),
            Some(ElseBranch::ElseIf(inner)) => walk_if(inner, vecs, out),
        }
    }
    let mut out = BTreeMap::new();
    walk(stmts, vecs, &mut out);
    out.into_iter()
        .filter(|(name, _)| !params.iter().any(|p| p.name.name == *name))
        .filter_map(|(name, v)| v.map(|v| (name, v)))
        .collect()
}

/// Whether no block in `b` ends in a tail expression. The non-allocating
/// walk reads a block's statements, so [`caller_arena_untouched_free_fns`]
/// takes only bodies whose every value is a statement it reads.
fn tailless(b: &Block) -> bool {
    fn stmt(s: &Stmt) -> bool {
        match s {
            Stmt::Let { value, .. } | Stmt::Expr(value) => expr(value),
            Stmt::Return(e, _) => e.as_ref().map_or(true, expr),
            Stmt::Assign { value, .. } => expr(value),
            Stmt::If(i) => if_(i),
            Stmt::While { cond, body, .. } => expr(cond) && tailless(body),
            Stmt::Block(b) => tailless(b),
            _ => true,
        }
    }
    fn if_(i: &IfStmt) -> bool {
        expr(&i.cond)
            && tailless(&i.then_block)
            && match i.else_block.as_deref() {
                None => true,
                Some(ElseBranch::Else(b)) => tailless(b),
                Some(ElseBranch::ElseIf(inner)) => if_(inner),
            }
    }
    fn expr(e: &Expr) -> bool {
        match e {
            Expr::Block(b) => tailless(b),
            Expr::If(i) => if_(i),
            Expr::Field { receiver, .. } => expr(receiver),
            Expr::Index { receiver, index, .. } => expr(receiver) && expr(index),
            Expr::Unary { operand, .. } => expr(operand),
            Expr::Binary { left, right, .. } => expr(left) && expr(right),
            Expr::Call { callee, args, .. } => expr(callee) && args.iter().all(expr),
            Expr::Tuple(parts, _) => parts.iter().all(expr),
            Expr::Or { inner, .. } => expr(inner),
            _ => true,
        }
    }
    b.tail.is_none() && b.stmts.iter().all(stmt)
}

/// GH #2163: the free fns a call of which leaves nothing in the arena it
/// is handed, so a loop whose body only calls them (`total = total +
/// do_work(n)`) gains nothing from a per-iteration arena and opens none
/// (`Cx::callee_arena` hands such a call the frame's arena instead).
///
/// A free fn that is not scratch-local allocates into its caller's arena,
/// which is what lets a loop's iteration arena reclaim a helper's records
/// (GH #2094). One whose body allocates nothing there leaves that arena
/// as it found it: an infallible fn taking and returning only scalars,
/// whose body passes the non-allocating walk once two things are admitted
/// beside it. A local bound to an empty literal of a scalar `@form(vec)`
/// ([`scalar_vec_loci`]) is made in an arena of its own, its buffer the
/// system allocator's, and dissolved at return; and its synthesized ops
/// ([`SCALAR_VEC_OPS`]), `or raise` included, whose error payload is made
/// only on the way to the panic an infallible fn's raise is.
///
/// A greatest fixpoint over the calls between such fns, as the
/// non-allocating set's, seeded with every candidate: a call of a member
/// leaves nothing in the arena the caller runs in. Handing a callee the
/// frame's arena is safe whatever the callee does (it outlives the
/// iteration), so a wrong member costs reclaim, never a lifetime.
fn caller_arena_untouched_free_fns(
    items: &[TopDecl],
    nonalloc: &BTreeSet<String>,
    nonalloc_numeric_ret: &BTreeSet<String>,
) -> BTreeSet<String> {
    let vecs = scalar_vec_loci(items);
    let fns: Vec<(&FnDecl, BTreeMap<String, (String, bool)>)> = items
        .iter()
        .filter_map(|it| match it {
            TopDecl::Fn(f)
                if f.fallible.is_none()
                    && f.ffi.is_none()
                    && !f.export
                    && f.generics.is_empty()
                    && ret_is_scalar_or_unit(f.ret.as_ref())
                    && f.params.iter().all(|p| ret_is_scalar_or_unit(Some(&p.ty)))
                    && tailless(&f.body) =>
            {
                Some((f, scalar_vec_lets(&f.body.stmts, &vecs, &f.params)))
            }
            _ => None,
        })
        .collect();
    let mut set: BTreeSet<String> = fns.iter().map(|(f, _)| f.name.name.clone()).collect();
    let empty = BTreeSet::new();
    let empty_pf = BTreeMap::new();
    loop {
        let calls: BTreeSet<String> = nonalloc.union(&set).cloned().collect();
        let numeric_ret: BTreeSet<String> = nonalloc_numeric_ret
            .iter()
            .cloned()
            .chain(
                fns.iter()
                    .filter(|(f, _)| set.contains(&f.name.name))
                    .filter(|(f, _)| f.ret.as_ref().is_some_and(type_expr_is_numeric_scalar))
                    .map(|(f, _)| f.name.name.clone()),
            )
            .collect();
        let demote: Vec<String> = fns
            .iter()
            .filter(|(f, _)| set.contains(&f.name.name))
            .filter(|(f, vec_locals)| {
                let ctx = AllocCtx {
                    nonalloc: &calls,
                    numeric_ret: &numeric_ret,
                    numeric_self_fields: &empty,
                    scalar_self_fields: &empty,
                    elidable_self_methods: &empty,
                    numeric_ret_self_methods: &empty,
                    param_field_numeric: &empty_pf,
                    fnptr_numeric_ret: &empty,
                    vec_locals,
                };
                let seed: BTreeSet<String> = f
                    .params
                    .iter()
                    .filter(|p| type_expr_is_numeric_scalar(&p.ty))
                    .map(|p| p.name.name.clone())
                    .collect();
                !fn_body_definitely_non_allocating(&f.body.stmts, &ctx, &seed)
            })
            .map(|(f, _)| f.name.name.clone())
            .collect();
        if demote.is_empty() {
            return set;
        }
        for n in demote {
            set.remove(&n);
        }
    }
}

fn fn_body_definitely_non_allocating(
    stmts: &[Stmt],
    ctx: &AllocCtx,
    num: &BTreeSet<String>,
) -> bool {
    // `num` is the set of in-scope locals known to hold a non-allocating
    // numeric scalar (Int / U64 / Float / Duration) — seeded by the
    // caller (a free fn's numeric params) and extended by numeric `let`s
    // as we walk. It's read by the type-aware `Add` classification: `a + b`
    // allocates only as String concat, so when both operands are provably
    // such scalars the `+` is arithmetic and allocates nothing. `ctx`
    // carries the interprocedural facts (which free fns / calls are
    // non-allocating). (2026-06-28 — closes the "factoring out a function
    // costs a malloc/free" penalty: first the type-aware `+`, then calls to
    // proven-non-allocating fns.)
    let mut scope = num.clone();
    for s in stmts {
        if !stmt_definitely_non_allocating(s, ctx, &scope) {
            return false;
        }
        if let Stmt::Let { name, ty, value, .. } = s {
            if let_binds_nonalloc_numeric(ty.as_ref(), value, ctx, &scope) {
                scope.insert(name.name.clone());
            }
        }
    }
    true
}

/// True iff `e` provably has a non-allocating numeric scalar type (Int /
/// U64 / Float / Duration), so an enclosing `Add` is arithmetic, not
/// String concatenation. Conservative — anything not resolvable to a
/// numeric literal, a known-numeric local (in `num`), or numeric
/// arithmetic over those is `false`, leaving the `Add` classified as
/// allocating (the safe default).
fn expr_is_nonalloc_numeric(
    e: &Expr,
    ctx: &AllocCtx,
    num: &BTreeSet<String>,
) -> bool {
    match e {
        Expr::Literal(Literal::Int(_), _)
        | Expr::Literal(Literal::Float(_), _)
        | Expr::Literal(Literal::Quantity { .. }, _) => true,
        Expr::Ident(id) => num.contains(&id.name),
        // Method-elidability: `self.x` where `x` is a numeric scalar self
        // field is itself a numeric scalar — so `self.x + 1` is arithmetic.
        Expr::Field { receiver, name, .. }
            if matches!(receiver.as_ref(), Expr::KwSelf(_)) =>
        {
            ctx.numeric_self_fields.contains(&name.name)
        }
        // Scalar-param-field read (2026-06-30): `s.value` where `s` is a
        // PARAM/LOCAL of a flat struct type and `value` is one of that
        // struct's numeric-scalar (Int/U64/Float/Duration) fields is itself
        // a numeric scalar — so `self.sum + s.value` is arithmetic, not
        // String concat. A scalar field load (GEP+load) never allocates, so
        // this only ever REMOVES a false "possibly-allocating" signal. If the
        // variable's type or the field's type is unresolvable, there's no
        // map entry and the read stays possibly-allocating (the safe default).
        Expr::Field { receiver, name, .. } => match receiver.as_ref() {
            Expr::Ident(id) => ctx
                .param_field_numeric
                .get(&id.name)
                .is_some_and(|nf| nf.contains(&name.name)),
            _ => false,
        },
        Expr::Unary { operand, .. } => {
            expr_is_nonalloc_numeric(operand, ctx, num)
        }
        Expr::Binary { op, left, right, .. } => {
            matches!(
                op,
                BinOp::Add | BinOp::Sub | BinOp::Mul | BinOp::Div | BinOp::Mod
            ) && expr_is_nonalloc_numeric(left, ctx, num)
                && expr_is_nonalloc_numeric(right, ctx, num)
        }
        // GH #2163: a scalar `@form(vec)` local's `len()`.
        Expr::Call { .. } if matches!(scalar_vec_call(e, ctx), Some(("len", _))) => {
            expr_definitely_non_allocating(e, ctx, num)
        }
        // A call to a proven-non-allocating fn returning a numeric scalar
        // (with non-allocating args) yields a numeric scalar — so
        // `helper(x) + 1` is arithmetic. Both a free fn (`numeric_ret`) and,
        // stage 2, a same-locus `self.m()` whose method is elidable and
        // returns a numeric scalar (`numeric_ret_self_methods`).
        Expr::Call { callee, args, .. } => {
            let callee_numeric = match callee.as_ref() {
                Expr::Ident(id) => {
                    ctx.numeric_ret.contains(&id.name)
                        // 2026-07-02: numeric-scalar-returning
                        // fn-pointer param — see fnptr_numeric_ret.
                        || ctx.fnptr_numeric_ret.contains(&id.name)
                }
                Expr::Field { receiver, name, .. }
                    if matches!(receiver.as_ref(), Expr::KwSelf(_)) =>
                {
                    ctx.numeric_ret_self_methods.contains(&name.name)
                }
                _ => false,
            };
            callee_numeric
                && args
                    .iter()
                    .all(|a| expr_definitely_non_allocating(a, ctx, num))
        }
        // Parenthesized single value `( e )`.
        Expr::Tuple(parts, _) if parts.len() == 1 => {
            expr_is_nonalloc_numeric(&parts[0], ctx, num)
        }
        // GH #2163: `get` / `pop` with `or raise` on a scalar `@form(vec)`
        // local answers an element, numeric when the vec's elements are.
        Expr::Or { inner, disposition: OrDisposition::Raise(_), .. } => {
            matches!(scalar_vec_call(inner, ctx), Some(("get" | "pop", true)))
                && expr_definitely_non_allocating(inner, ctx, num)
        }
        _ => false,
    }
}

/// A numeric-scalar `let` binding — an explicit Int/U64/Float/Duration
/// ascription, or a RHS that's provably numeric. Its name then joins the
/// numeric scope so later `Add`s over it classify correctly. (Typecheck
/// guarantees the RHS matches an ascription, so trusting the ascription is
/// sound even when the RHS is opaque, e.g. `let n: Int = f();`.)
fn let_binds_nonalloc_numeric(
    ty: Option<&TypeExpr>,
    value: &Expr,
    ctx: &AllocCtx,
    num: &BTreeSet<String>,
) -> bool {
    if let Some(t) = ty {
        if type_expr_is_numeric_scalar(t) {
            return true;
        }
    }
    expr_is_nonalloc_numeric(value, ctx, num)
}

fn stmt_definitely_non_allocating(
    s: &Stmt,
    ctx: &AllocCtx,
    num: &BTreeSet<String>,
) -> bool {
    match s {
        // GH #2163: a local of a scalar `@form(vec)` is bound to an empty
        // literal of one, and nothing else ([`caller_arena_untouched_free_fns`]).
        Stmt::Let { name, value, .. } if ctx.vec_locals.contains_key(&name.name) => {
            let locus = &ctx.vec_locals[&name.name].0;
            empty_literal_of(value).is_some_and(|l| l == locus)
        }
        Stmt::Let { value, .. } => expr_definitely_non_allocating(value, ctx, num),
        Stmt::Return(Some(e), _) => expr_definitely_non_allocating(e, ctx, num),
        Stmt::Return(None, _) => true,
        Stmt::Assign { target, value, .. } => {
            // The target gates allocation independently of the value:
            //  - a bare local (`x = …`, no tail) stores by value;
            //  - a scalar `self` field (`self.f = …`, f a by-value field)
            //    stores by value — no deep-copy;
            //  - anything else (a heap `self` field deep-copies; an index
            //    or nested write may touch heap) is conservatively
            //    allocating.
            let target_ok = if target.head.name == "self" {
                matches!(
                    target.tail.as_slice(),
                    [LValueSeg::Field(f)] if ctx.scalar_self_fields.contains(&f.name)
                )
            } else {
                target.tail.is_empty() && !ctx.vec_locals.contains_key(&target.head.name)
            };
            target_ok && expr_definitely_non_allocating(value, ctx, num)
        }
        Stmt::Expr(e) => expr_definitely_non_allocating(e, ctx, num),
        Stmt::If(IfStmt {
            cond,
            then_block,
            else_block,
            ..
        }) => {
            expr_definitely_non_allocating(cond, ctx, num)
                && fn_body_definitely_non_allocating(&then_block.stmts, ctx, num)
                && match else_block.as_deref() {
                    None => true,
                    Some(ElseBranch::Else(b)) => {
                        fn_body_definitely_non_allocating(&b.stmts, ctx, num)
                    }
                    Some(ElseBranch::ElseIf(if_stmt)) => {
                        stmt_definitely_non_allocating(
                            &Stmt::If(if_stmt.clone()),
                            ctx,
                            num,
                        )
                    }
                }
        }
        Stmt::While { cond, body, .. } => {
            expr_definitely_non_allocating(cond, ctx, num)
                && fn_body_definitely_non_allocating(&body.stmts, ctx, num)
        }
        Stmt::Block(b) => fn_body_definitely_non_allocating(&b.stmts, ctx, num),
        Stmt::Break(_) | Stmt::Continue(_) => true,
        // A payload-less `violate` allocates one fixed-size
        // `ClosureViolation` record and leaves the invocation. In a
        // body that keeps its scratch the record lands there; in one
        // that does not, it lands in `self.__arena` — the same record,
        // living until the locus dissolves instead of until the call
        // returns, made once per failure (the violation latches the
        // locus failed), never once per call. Counting it allocating
        // kept a scratch subregion, and its create, destroy and exit
        // drain, around every call of every method that guards a
        // primitive with `violate` — `BytesBuilder.append_u8` paid
        // ~60 ns a byte for it in a threaded program.
        Stmt::Violate { payload: None, .. } => true,
        // Conservative: for-loops, match, recovery, send, fail,
        // yield, let-tuple all touch machinery that may alloc.
        _ => false,
    }
}

/// GH #720 — stdlib path calls the FORM-3 classifier may treat as
/// non-allocating. Deliberately a hand-verified allowlist rather
/// than "anything PURE": `std::str::substring` is pure and
/// allocates, so purity is the wrong predicate. Each entry below
/// returns a numeric scalar and touches no arena, which is what
/// the subregion exists to manage:
///
///   - `byte_at_unchecked` lowers to a GEP + load;
///   - `byte_at` is `__str_byte_at` — a compare against the view's
///     `n` plus that same load;
///   - the `std::bytes::builder::__*` writers and `__len` answer a
///     status or a count and touch only the builder's own malloc'd
///     buffer (grown by realloc, freed at the `BytesBuilder`'s
///     dissolve) — never an arena. They are what `BytesBuilder`'s
///     `append*` methods wrap, so a method that calls one and
///     violates on failure drops its per-call scratch.
///   - `std::crypto::__sha256_update` absorbs into the `Sha256`
///     locus's malloc'd context (freed at its dissolve) and answers
///     a status, so `Sha256.update` keeps no per-call scratch either.
///
/// A wrong entry does not dangle — an elided body's allocations
/// route to the caller's arena rather than being freed at return —
/// but they then live as long as the CALLER's arena instead of the
/// call, so a hot loop would grow instead of reusing. Add only
/// scalar-returning, arena-free calls.
const NONALLOC_STDLIB_PATHS: &[&[&str]] = &[
    &["std", "str", "byte_at_unchecked"],
    &["std", "str", "byte_at"],
    &["std", "bytes", "builder", "__append"],
    &["std", "bytes", "builder", "__append_f32"],
    &["std", "bytes", "builder", "__append_f64"],
    &["std", "bytes", "builder", "__append_pad"],
    &["std", "bytes", "builder", "__append_scalar"],
    &["std", "bytes", "builder", "__append_slice"],
    &["std", "bytes", "builder", "__append_str"],
    &["std", "bytes", "builder", "__clear"],
    &["std", "bytes", "builder", "__len"],
    &["std", "bytes", "builder", "__shift_front"],
    &["std", "bytes", "builder", "__truncate"],
    &["std", "bytes", "builder", "__xor_mask_into"],
    &["std", "crypto", "__sha256_update"],
];

fn path_call_is_nonalloc(q: &hale_syntax::ast::QualifiedName) -> bool {
    let segs: Vec<&str> =
        q.segments.iter().map(|s| s.name.as_str()).collect();
    NONALLOC_STDLIB_PATHS.iter().any(|p| *p == segs.as_slice())
}

fn expr_definitely_non_allocating(
    e: &Expr,
    ctx: &AllocCtx,
    num: &BTreeSet<String>,
) -> bool {
    match e {
        Expr::Literal(_, _) => true,
        Expr::Ident(_) => true,
        Expr::KwSelf(_) => true,
        Expr::Field { receiver, .. } => {
            expr_definitely_non_allocating(receiver, ctx, num)
        }
        Expr::Index { receiver, index, .. } => {
            // Index on a String with a Range is a slice (allocates).
            // The cheap conservative cut: reject any Range-typed
            // index, accept simple integer indices.
            if matches!(index.as_ref(), Expr::Range { .. }) {
                false
            } else {
                expr_definitely_non_allocating(receiver, ctx, num)
                    && expr_definitely_non_allocating(index, ctx, num)
            }
        }
        Expr::Unary { operand, .. } => {
            expr_definitely_non_allocating(operand, ctx, num)
        }
        Expr::Binary { op, left, right, .. } => match op {
            // `+` allocates only as String concat. When both operands are
            // provably non-allocating numeric scalars it's arithmetic and
            // allocates nothing — the type-aware Add classification
            // (2026-06-28). Otherwise (String, or an operand whose type we
            // can't resolve) stay conservative and treat it as allocating.
            BinOp::Add => {
                expr_is_nonalloc_numeric(left, ctx, num)
                    && expr_is_nonalloc_numeric(right, ctx, num)
            }
            // All other BinOps are numeric / bool / bitwise; non-allocating
            // when their operands are.
            BinOp::Sub
            | BinOp::Mul
            | BinOp::Div
            | BinOp::Mod
            | BinOp::Eq
            | BinOp::NotEq
            | BinOp::Lt
            | BinOp::Gt
            | BinOp::LtEq
            | BinOp::GtEq
            | BinOp::And
            | BinOp::Or
            | BinOp::BitAnd
            | BinOp::BitOr
            | BinOp::BitXor
            | BinOp::Shl
            | BinOp::Shr => {
                expr_definitely_non_allocating(left, ctx, num)
                    && expr_definitely_non_allocating(right, ctx, num)
            }
        },
        // A direct call to a proven-non-allocating free fn, with every
        // argument non-allocating, allocates nothing (the callee's body
        // allocates nothing and returns a scalar). Stage 2 (2026-06-28) adds
        // same-locus `self.m(args)` where `m` is a proven-elidable fn-method
        // of the current locus — its body allocates nothing and its
        // scalar/Unit return needs no deep-copy, so the call allocates
        // nothing. A call on any OTHER receiver (`x.m()`, cross-locus) stays
        // conservative (needs type resolution — that's stage 3); std builtins
        // / unresolved callees likewise.
        Expr::Call { callee, args, .. } => {
            let callee_nonalloc = match callee.as_ref() {
                Expr::Ident(id) => {
                    ctx.nonalloc.contains(&id.name)
                        // 2026-07-02: numeric-scalar-returning
                        // fn-pointer param — the callee scratches off
                        // the threaded caller arena and a scalar
                        // return leaves nothing behind. See
                        // fnptr_numeric_ret.
                        || ctx.fnptr_numeric_ret.contains(&id.name)
                }
                // GH #720: a stdlib path call from the
                // non-allocating allowlist. Without this, ANY helper
                // fn that inspects a byte — the shape every parser
                // has — was classified allocating, so each call paid
                // a subregion create/destroy that the inlined body
                // then never used (measured: ~15ns per call, 24ms vs
                // 2ms over a 1 MiB scan).
                Expr::Path(q) => path_call_is_nonalloc(q),
                Expr::Field { receiver, name, .. }
                    if matches!(receiver.as_ref(), Expr::KwSelf(_)) =>
                {
                    ctx.elidable_self_methods.contains(&name.name)
                }
                // GH #2163: a synthesized op of a scalar `@form(vec)`
                // local touches its buffer and nothing else.
                Expr::Field { receiver, name, .. } if vec_local(receiver, ctx).is_some() => {
                    SCALAR_VEC_OPS.contains(&name.name.as_str())
                }
                _ => false,
            };
            callee_nonalloc
                && args
                    .iter()
                    .all(|a| expr_definitely_non_allocating(a, ctx, num))
        }
        Expr::If(if_stmt) => {
            expr_definitely_non_allocating(&if_stmt.cond, ctx, num)
                && fn_body_definitely_non_allocating(
                    &if_stmt.then_block.stmts,
                    ctx,
                    num,
                )
                && match if_stmt.else_block.as_deref() {
                    None => true,
                    Some(ElseBranch::Else(b)) => {
                        fn_body_definitely_non_allocating(&b.stmts, ctx, num)
                    }
                    Some(ElseBranch::ElseIf(inner)) => {
                        expr_definitely_non_allocating(
                            &Expr::If(Box::new(inner.clone())),
                            ctx,
                            num,
                        )
                    }
                }
        }
        Expr::Block(b) => fn_body_definitely_non_allocating(&b.stmts, ctx, num),
        // GH #2163: `v.get(i) or raise` on a scalar `@form(vec)` local.
        // Its error payload is made only on the way out of the process: the
        // fns that bind such locals are infallible, so the raise is a panic.
        Expr::Or { inner, disposition: OrDisposition::Raise(_), .. }
            if scalar_vec_call(inner, ctx).is_some() =>
        {
            expr_definitely_non_allocating(inner, ctx, num)
        }
        // Empty tuple = Unit value, no alloc. Single-elem tuple
        // is parenthesized expression; non-empty multi-elem
        // tuples allocate a tuple struct.
        Expr::Tuple(parts, _) if parts.is_empty() => true,
        Expr::Tuple(parts, _) if parts.len() == 1 => {
            expr_definitely_non_allocating(&parts[0], ctx, num)
        }
        // Conservative for everything else: Path, Path2, Struct,
        // multi-Tuple, Array, ArrayRepeat, Match, Or, Sum, Prod, Approx,
        // Range, FString (Literal::FString).
        _ => false,
    }
}

/// Gate 1 for method-scratch elision (stage 2's, [`elidable_methods`];
/// stage 1, [`member_scratch_elidable`], spells the same gate inline): a
/// method is elision-eligible only if its declared return is `None` (Unit)
/// or a by-value scalar primitive (Int / U64 / Float / Bool / Duration).
/// Any heap return (String / Bytes / struct / array) keeps the scratch —
/// eliding would dangle the return alias, and as a CALL TARGET its result
/// would be a fresh heap value the caller can't treat as non-allocating.
fn ret_is_scalar_or_unit(ret: Option<&TypeExpr>) -> bool {
    matches!(
        ret,
        None | Some(TypeExpr::Primitive(
            PrimType::Int
                | PrimType::U64
                | PrimType::I32
                | PrimType::U32
                | PrimType::I16
                | PrimType::U16
                | PrimType::I8
                | PrimType::U8
                | PrimType::Float
                | PrimType::Bool
                | PrimType::Duration,
            _,
        ))
    )
}

/// Stage 2 (2026-06-28): compute, per locus, the set of `fn` methods whose
/// scratch is elidable — i.e. whose body allocates nothing AND whose return
/// is a by-value scalar/Unit (no return deep-copy). That property is exactly
/// "a call `self.m(args)` allocates nothing", so this set feeds the
/// classifier's `self.m()` Call arm, letting a method that factors work into
/// sibling self-methods drop its own per-call scratch too.
///
/// A greatest fixpoint, mirroring the non-allocating free-fn fixpoint
/// (`hale_types::alloc_routing`) but scoped to one locus's `self.m()`
/// graph: start with every candidate (gate-1-eligible,
/// non-fallible, non-FFI) optimistically elidable, then demote any whose body
/// provably allocates GIVEN the current elidable set, until stable. Optimism
/// lets mutually-recursive numeric self-methods converge; it's sound because
/// at the fixpoint every remaining method's body is non-allocating with all
/// of ITS `self.*` callees non-allocating, so the set contains no allocator.
///
/// `free_nonalloc` / `free_numeric_ret` are the already-computed free-fn
/// facts (a self-method may also call proven-cheap free fns). Returns a map
/// `locus name → (elidable fn-method names, the numeric-scalar-returning
/// subset)`.
fn elidable_methods(
    items: &[TopDecl],
    free_nonalloc: &BTreeSet<String>,
    free_numeric_ret: &BTreeSet<String>,
) -> BTreeMap<String, (BTreeSet<String>, BTreeSet<String>)> {
    let mut out: BTreeMap<String, (BTreeSet<String>, BTreeSet<String>)> =
        BTreeMap::new();
    // Program-wide `type` struct numeric-scalar field map — lets a method's
    // `s.value` (scalar field of a struct param) classify as numeric.
    let structs = &struct_numeric_field_map(items);
    for it in items.iter() {
        let TopDecl::Locus(l) = it else { continue };
        // Candidates: gate-1-eligible (scalar/Unit return), non-fallible,
        // non-FFI `fn` methods. Heap-returning methods are never elidable and
        // never a non-allocating call target.
        let fns: Vec<(&str, &[Param], Option<&TypeExpr>, &Block)> = l
            .members
            .iter()
            .filter_map(|m| match m {
                LocusMember::Fn(fd)
                    if fd.fallible.is_none()
                        && fd.ffi.is_none()
                        && ret_is_scalar_or_unit(fd.ret.as_ref()) =>
                {
                    Some((
                        fd.name.name.as_str(),
                        fd.params.as_slice(),
                        fd.ret.as_ref(),
                        &fd.body,
                    ))
                }
                _ => None,
            })
            .collect();
        if fns.is_empty() {
            continue;
        }
        // Self-field sets from the locus's `params { }` block, by ascription
        // only: numeric scalar fields make `self.x + 1` arithmetic; scalar
        // (numeric + Bool) fields make `self.x = ...` a by-value store.
        // Stage 1 (`self_field_classes`) also types a field by its literal
        // default and through aliases, so the two can disagree (`n = 0` is
        // numeric to stage 1, not here): moved as it was.
        let mut numeric_self_fields: BTreeSet<String> = BTreeSet::new();
        let mut scalar_self_fields: BTreeSet<String> = BTreeSet::new();
        for m in &l.members {
            if let LocusMember::Params(pb) = m {
                for p in &pb.params {
                    match p.ty.as_ref() {
                        Some(TypeExpr::Primitive(
                            PrimType::Int
                            | PrimType::U64
                            | PrimType::I32
                            | PrimType::U32
                            | PrimType::I16
                            | PrimType::U16
                            | PrimType::I8
                            | PrimType::U8
                            | PrimType::Float
                            | PrimType::Duration,
                            _,
                        )) => {
                            numeric_self_fields.insert(p.name.name.clone());
                            scalar_self_fields.insert(p.name.name.clone());
                        }
                        Some(TypeExpr::Primitive(PrimType::Bool, _)) => {
                            scalar_self_fields.insert(p.name.name.clone());
                        }
                        _ => {}
                    }
                }
            }
        }
        let numeric_ret_of = |elidable: &BTreeSet<String>| -> BTreeSet<String> {
            fns.iter()
                .filter(|(name, _, ret, _)| {
                    elidable.contains(*name)
                        && ret.is_some_and(|t| type_expr_is_numeric_scalar(t))
                })
                .map(|(name, _, _, _)| name.to_string())
                .collect()
        };
        let mut elidable: BTreeSet<String> =
            fns.iter().map(|(name, _, _, _)| name.to_string()).collect();
        loop {
            let numeric_ret_self = numeric_ret_of(&elidable);
            let demote: Vec<String> = fns
                .iter()
                .filter(|(name, _, _, _)| elidable.contains(*name))
                .filter(|(_, params, _, body)| {
                    // Per-method scalar-param-field facts (e.g. `s.value` for
                    // a `Sample` param) — `self.sum + s.value` is arithmetic.
                    let param_field_numeric =
                        param_field_numeric_map(params, structs);
                    let fnptr_numeric_ret =
                        fnptr_numeric_param_set(params);
                    let ctx = AllocCtx {
                        nonalloc: free_nonalloc,
                        numeric_ret: free_numeric_ret,
                        numeric_self_fields: &numeric_self_fields,
                        scalar_self_fields: &scalar_self_fields,
                        elidable_self_methods: &elidable,
                        numeric_ret_self_methods: &numeric_ret_self,
                        param_field_numeric: &param_field_numeric,
                        fnptr_numeric_ret: &fnptr_numeric_ret,
                        vec_locals: &BTreeMap::new(),
                    };
                    // Seed with the method's numeric scalar params.
                    let seed: BTreeSet<String> = params
                        .iter()
                        .filter(|p| type_expr_is_numeric_scalar(&p.ty))
                        .map(|p| p.name.name.clone())
                        .collect();
                    !fn_body_definitely_non_allocating(&body.stmts, &ctx, &seed)
                })
                .map(|(name, _, _, _)| name.to_string())
                .collect();
            if demote.is_empty() {
                let numeric_ret_self = numeric_ret_of(&elidable);
                out.insert(l.name.name.clone(), (elidable, numeric_ret_self));
                break;
            }
            for n in demote {
                elidable.remove(&n);
            }
        }
    }
    out
}

/// True iff `l`'s arena can be elided at instantiation —
/// `__arena` points at the caller's current arena instead of a
/// fresh `lotus_arena_create()`, and dissolve skips
/// `lotus_arena_destroy`. Mirror of the FORM-3 fn-elision: when
/// nothing in the locus's lifecycle or methods allocates, the
/// per-locus arena is dead substrate, and the
/// `malloc(arena_struct) + malloc(chunk) + ... + free` pair is
/// pure overhead.
///
/// Conservative — rejects on any structural arena consumer
/// (capacity slots, bus subscriptions, closures, failure
/// handlers) or any method body that doesn't pass the FORM-3
/// non-allocating predicate. The `Empty { }` shape passes;
/// loci with bodies that do real work generally won't.
///
/// Applies to both `AcquireStrategy::Fresh` and
/// `AcquireStrategy::Subregion` instantiations — the structural
/// predicate (body non-allocating, no slots, no bus, no closures,
/// no failure handler) holds independently of how `__arena` is
/// acquired. RecpoolFixed/RecpoolSlab children stay on the
/// original path (recpool slots have their own pre-allocated
/// lifecycle).
fn locus_arena_elidable(l: &LocusDecl) -> bool {
    // Structural disqualifiers — these consume arena at
    // instantiation regardless of method-body content.
    for m in &l.members {
        match m {
            LocusMember::Capacity(c) if !c.slots.is_empty() => return false,
            LocusMember::Bus(b) if !b.members.is_empty() => return false,
            LocusMember::Closure(_) => return false,
            LocusMember::Failure(_) => return false,
            _ => {}
        }
    }
    // Empty interprocedural context — this locus-arena classifier doesn't
    // (yet) consult the free-fn non-allocating set, so a call in a method
    // body stays conservative. The type-aware `Add` + numeric `let`s still
    // apply via the local scope.
    let empty = BTreeSet::new();
    let empty_pf = BTreeMap::new();
    let ec = AllocCtx {
        nonalloc: &empty,
        numeric_ret: &empty,
        numeric_self_fields: &empty,
        scalar_self_fields: &empty,
        elidable_self_methods: &empty,
        numeric_ret_self_methods: &empty,
        param_field_numeric: &empty_pf,
        fnptr_numeric_ret: &empty,
        vec_locals: &BTreeMap::new(),
    };
    // All method-like bodies non-allocating.
    for m in &l.members {
        let body = match m {
            LocusMember::Lifecycle(lc) => &lc.body,
            LocusMember::Fn(fd) => &fd.body,
            _ => continue,
        };
        if !fn_body_definitely_non_allocating(&body.stmts, &ec, &BTreeSet::new()) {
            return false;
        }
    }
    // All param-default expressions non-allocating.
    for m in &l.members {
        if let LocusMember::Params(p) = m {
            for param in &p.params {
                if let ParamInit::Value(expr) = &param.init {
                    if !expr_definitely_non_allocating(expr, &ec, &BTreeSet::new()) {
                        return false;
                    }
                }
            }
        }
    }
    true
}
