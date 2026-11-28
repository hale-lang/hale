//! The one desugar sequence before the check (F.40 phase 2.1b).
//!
//! [`desugar_before_check`] is what every entry point runs over the
//! program it loaded, after its own prefix passes and before it mints
//! the snapshot: the declaration-shaping rewrites that change how a
//! declaration is spelled without erasing a reference the checker's
//! laws read. The checker, the model and lowering then see one program
//! shape, so no consumer has to know the second spelling.
//!
//! In order:
//!
//! 0. optional zeros: a declared optional field (`x?: T`) with no
//!    default takes its type's zero as one
//!    ([`crate::optional_fields::fill_optional_zeros`]), so a literal
//!    that leaves it out builds it absent.
//! 1. JSON parsers: `json_gen` synthesizes `__json_parse_<T>` and
//!    rewrites `T::from_json` (per program), then `alias::T::from_json`
//!    through the rename table (bundle-wide).
//! 2. serve sites: `client_expand` turns an `api::client` param into a
//!    client of its surface, then `rpc_expand` turns an `api::serve` into an exposure,
//!    its surface's rows into an adapter and its receivers' plumbing
//!    (bundle-wide).
//!    2b. seams: `seam_expand` turns a `seam` into the methods it means,
//!    a closed flow the locus's `run` (bundle-wide: a hop's locus may be
//!    another file's).
//! 3. unit returns: `-> ()` is "no return type" on every fn-shaped
//!    declaration.
//!    3b. tail returns: in a body with a declared return type, a trailing
//!    `match`, `if` or block carries the value down to its leaves, each a
//!    `return` (GH #1940, `hale_syntax::desugar::desugar_tail_returns`).
//!    3c. text sources: `for part in std::str::split(s, sep)`, `lines(s)`
//!    and `words(s)` become one `while` over a view of `s`
//!    (GH #1995 S2, `hale_syntax::str_sources`).
//! 4. construction aliases: a struct literal, variant path or
//!    constructor pattern spelled with a type alias names the
//!    declaration the alias chain ends at
//!    ([`crate::mangle::resolve_construction_aliases`]), over the
//!    whole bundle at once.
//!    4a. enum names (RFC #1995 E1): `E::name(v)`, `E::parse(s)`,
//!    `E::variants` and `E::index(v)` call the functions
//!    [`hale_syntax::enum_names`] writes for `E` into the program that
//!    declares it; a use they do not apply to stays as written, for the
//!    checker to refuse with the reason.
//!    4b. qualified bus subjects: `subscribe alias::Topic`,
//!    `publish alias::Topic`, `alias::Topic <- v` and a `bindings`
//!    entry name the single-segment topic the imported declaration
//!    ends up at ([`crate::qualified_subjects`]), so the checker and
//!    lowering read one resolution of the path.
//! 5. the omitted `run`: a locus that declares no `run` gets an empty
//!    one (GH #735, spec `semantics.md` § `run()`: the two spellings
//!    are the same program), carrying its locus's span, so the checker
//!    and the model see the program lowering lowers.
//! 6. repr accessors: `L2::price(v)` / `L2::set_price(w, x)` on a
//!    `repr:`-tagged wire type become the `std::bytes::read_*` /
//!    `write_*` calls they mean, with the layout's offsets (bundle-wide:
//!    the type in one file, the accessor in another). An accessor the
//!    pass refuses (no such field, the wrong arity) stays as written,
//!    for the checker to report.
//! 7. shadowed callees: a call whose bare callee names a binding in
//!    scope and also one of the program's fns calls the binding, as a
//!    value (`{ f }(x)`, [`crate::shadowed_callees`]), so no pass that
//!    resolves a bare callee by name reaches the fn instead.
//!
//! The first two (and 2b) generate declarations; everything after them sees the
//! generated ones too. The bundled stdlib goes through the passes that
//! shape a declaration (3 onward, [`bundled_stdlib`]) before the
//! resolved program appends it; it spells no `from_json` and no serve.

use std::sync::OnceLock;

use hale_syntax::ast::{LocusMember, Program, TopDecl, TypeExpr};

/// What the sequence is run with: the inputs its passes read besides
/// the programs themselves.
pub struct Sequence<'a> {
    /// The build's cross-seed rename table (`alias::Name` → mangled).
    pub import_renames: &'a [(Vec<String>, String)],
    /// The seed's default surface name (`surfaces::default_surface_name`
    /// over the bundle's files): the surface the seed's own `@rpc`
    /// handlers feed, which a serve site's rows are selected for.
    pub default_surface: &'a str,
}

/// Run the sequence over every program of a bundle, in place.
///
/// Idempotent: a program the sequence already shaped comes back
/// unchanged, so a caller that cannot tell whether its program went
/// through it (the test harness) may run it again.
pub fn desugar_before_check(programs: &mut [&mut Program], seq: &Sequence<'_>) {
    // GH #1951 item 3 (F.52): an optional field with no default takes its
    // type's zero as one, before the JSON parsers read the defaults
    // (`optional_fields`).
    crate::optional_fields::fill_optional_zeros(programs, bundled_stdlib().ok().as_slice());
    // B7 / G19: an all-defaulted record param with no value is `T { }`,
    // after the zeros above (an optional field's is its default)
    fill_record_param_defaults(programs, bundled_stdlib().ok().as_slice());
    // Each program's parsers in their own parse space, past every file and
    // every other program's (`JSON_SYNTH_BASE`).
    hale_syntax::json_gen::generate_json_parsers_in(programs, seq.import_renames);
    // GH #1417 (R2a): a serve site becomes an exposure, its surface's rows
    // an adapter and its receivers' plumbing (`rpc_expand`).
    // GH #1592 S3: the main locus's observe backends as hidden params.
    crate::observe_expand::expand(programs);
    // A client param (`api::client(…)`) becomes a locus with a method per
    // row (`client_expand`), before the serve expansion, whose codec pass
    // gives the rows' types the api codecs those methods call.
    crate::client_expand::expand(programs, seq.import_renames, seq.default_surface);
    // GH #1530: the state classes a `@repo(T)` locus declares (`repo`).
    crate::repo::expand(programs);
    crate::rpc_expand::expand(programs, seq.import_renames, seq.default_surface);
    // The bundled stdlib is what a bundle-wide pass reads besides the
    // bundle: the declarations an alias may end at. A stdlib that does
    // not parse is reported where it is appended (`resolve_rewritten`);
    // here the passes run without it.
    let stdlib = bundled_stdlib().ok();
    // GH #1530 step 2: a seam becomes the methods it means.
    crate::seam_expand::expand(programs, stdlib.as_slice());
    shape(programs, seq, stdlib.as_slice());
}

/// B7 / G19 (spec/types.md § Locus params): a locus param typed as a
/// record whose every field has a default, given no value, has `T { }` as
/// its default. Written before the check, so the check accepts a literal
/// that leaves the param out and types the default as any other, and
/// lowering lowers it as one (GH #2111: lowering wrote it after the check,
/// which refused the literal and typed nothing of the `T { }`). `context`
/// (the bundled stdlib) is read for the records a param may name.
/// Idempotent: a param with a value is left as it is.
fn fill_record_param_defaults(programs: &mut [&mut Program], context: &[&Program]) {
    use hale_syntax::ast::{Expr, NodeId, ParamInit, TypeDeclBody};
    let mut defaulted = std::collections::BTreeSet::new();
    for p in context.iter().copied().chain(programs.iter().map(|p| &**p)) {
        for item in &p.items {
            let TopDecl::Type(t) = item else { continue };
            let TypeDeclBody::Struct(fields) = &t.body else { continue };
            if t.generics.is_empty() && !fields.is_empty() && fields.iter().all(|f| f.default.is_some()) {
                defaulted.insert(t.name.name.clone());
            }
        }
    }
    for p in programs.iter_mut() {
        for item in p.items.iter_mut() {
            let TopDecl::Locus(l) = item else { continue };
            for m in l.members.iter_mut() {
                let LocusMember::Params(pb) = m else { continue };
                for param in pb.params.iter_mut() {
                    let Some(TypeExpr::Named { path, generic_args, .. }) = &param.ty else { continue };
                    let named = matches!(path.segments.as_slice(), [n] if defaulted.contains(&n.name));
                    if matches!(param.init, ParamInit::Inferred) && generic_args.is_empty() && named {
                        let literal = Expr::Struct { id: NodeId::NONE, path: path.clone(), inits: Vec::new(), span: param.name.span };
                        param.init = ParamInit::Value(literal);
                    }
                }
            }
        }
    }
}

/// The passes that shape a declaration, in order. `context` is read and
/// never rewritten.
fn shape(programs: &mut [&mut Program], seq: &Sequence<'_>, context: &[&Program]) {
    for p in programs.iter_mut() {
        normalize_unit_return_annotations(&mut p.items);
        // After the unit returns: a `-> ()` body returns nothing, so its
        // last statement is no value.
        hale_syntax::desugar::desugar_tail_returns(p);
        // GH #1995 S2: a loop over a text source is one `while`.
        hale_syntax::str_sources::desugar_str_sources(p);
    }
    crate::mangle::resolve_construction_aliases(programs, context, seq.import_renames);
    // RFC #1995 E1: `E::name(v)`, `E::parse(s)`, `E::variants` and
    // `E::index(v)` call the functions the pass writes for `E`, after the
    // aliases, so `type C2 = Color; C2::name(c)` names `Color`'s.
    hale_syntax::enum_names::generate_enum_names_in(programs, seq.import_renames);
    // RFC #2035 (F.54): each `@display` template's rendering function, and
    // `T::display` where a program names it, after the aliases as well.
    hale_syntax::display::generate_displays_in(programs, seq.import_renames);
    for p in programs.iter_mut() {
        crate::qualified_subjects::resolve_qualified_bus_subjects(p, seq.import_renames);
    }
    for p in programs.iter_mut() {
        hale_syntax::desugar::desugar_omitted_run(p);
    }
    hale_syntax::desugar::desugar_repr_accessors(programs);
    crate::shadowed_callees::rewrite_shadowed_callees(programs, context);
}

/// The bundled stdlib, parsed once and put through the passes that
/// shape a declaration: what the resolved program appends, and what the
/// checker's analyses read as the stdlib's bodies and declarations
/// ([`crate::stdlib_bodies::program`]), so both see one shape. Its own
/// declarations only: no rename table reaches it. The error is the
/// parse failure, rendered.
pub fn bundled_stdlib() -> Result<&'static Program, String> {
    static SHAPED: OnceLock<Result<Program, String>> = OnceLock::new();
    SHAPED
        .get_or_init(|| {
            let mut stdlib =
                hale_syntax::parse_source(hale_stdlib::AP_SOURCE).map_err(|diags| {
                    let summary = diags
                        .iter()
                        .map(|d| format!("{:?}", d))
                        .collect::<Vec<_>>()
                        .join("; ");
                    format!("stdlib parse: {}", summary)
                })?;
            let seq = Sequence { import_renames: &[], default_surface: "" };
            shape(&mut [&mut stdlib], &seq, &[]);
            // F.66: its lists' operations, written as the calls a
            // program's snapshot writes for its own (no check decides
            // the stdlib's calls).
            crate::receiver_calls::rewrite_stdlib_bounded(&mut stdlib);
            Ok(stdlib)
        })
        .as_ref()
        .map_err(Clone::clone)
}

/// `-> ()` is spelled unit: rewrite an empty-tuple return annotation to
/// "no return type" on every fn-shaped declaration, so no signature
/// consumer (the checker's, lowering's) ever sees a 0-element tuple in
/// a return position. A `()` elsewhere (a fn TYPE's return, a type
/// argument) is still a type the checker resolves to `Unit`.
fn normalize_unit_return_annotations(items: &mut [TopDecl]) {
    fn norm(ret: &mut Option<TypeExpr>) {
        if matches!(ret, Some(TypeExpr::Tuple(parts, _)) if parts.is_empty()) {
            *ret = None;
        }
    }
    for item in items {
        match item {
            TopDecl::Fn(f) => norm(&mut f.ret),
            TopDecl::Interface(i) => {
                for m in &mut i.methods {
                    norm(&mut m.ret);
                }
            }
            TopDecl::Locus(l) => {
                for member in &mut l.members {
                    match member {
                        LocusMember::Fn(f) => norm(&mut f.ret),
                        LocusMember::Lifecycle(lc) => norm(&mut lc.ret),
                        _ => {}
                    }
                }
            }
            _ => {}
        }
    }
}
