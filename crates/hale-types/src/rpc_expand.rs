//! GH #1417 (R2a): `api::serve` builds an exposure.
//!
//! A serve site is read by the check as the call it is (`surfaces.rs`
//! names it, the serve-site laws judge it); this pass, which runs in the
//! desugar sequence before the check (`desugar_sequence`), is what makes
//! a program that holds one buildable. For each well-formed site it adds,
//! as `api_gen` does for the structural path, source the compiler writes:
//!
//! - the exposure param itself (GH #1565: `web: api::Exposure =
//!   api::serve(…);`, a param of the locus that holds it) gets the
//!   exposure as its init, `std::api::Exposure { … }` built from the site
//!   (its surface, digest, bound, transport instance, the rows adapter
//!   below, the bearer and role sources copied from the transport's
//!   fields); the call as written is kept beside it (`ParamDecl::serve`)
//!   for the serve-site laws and the description;
//! - for a socket transport, its listener: a param of the main locus,
//!   born just before the exposure when main holds it, just after the
//!   param a server below main sits under otherwise (reading its address
//!   off the server as built, `address_for_main`), placed by the
//!   exposure's own row when the
//!   main locus holds it, by the row of the param that holds its holder
//!   otherwise, when either puts it on a pool `where async_io`, and on the
//!   transport's shared pool (`__api_http`, `__api_unix`, `__api_grpc`)
//!   when neither does; and, for a main locus that writes no `run()`, the
//!   run that waits until its exposures stop;
//! - a top-level locus `__RpcSurface_<n>` implementing
//!   `std::api::Surface`: the rows as if-chains (member lookup, `requires`,
//!   receiver slot, decoding by shape, the roles that confer a role);
//! - on each receiver type, the plumbing of spec/api.md § Receiver
//!   failure and generations: a number per exposure that binds it (a
//!   param, written into the literal that builds the bound instance), an
//!   incarnation stamp set at every `birth()`, a keyed subscription to the
//!   exposure's calls and hello, and the thunk that runs a call through
//!   the fallible ABI and publishes the outcome;
//! - once, the five topics the runtime's wire subjects name, and the JSON
//!   codecs of the types the rows carry.
//!
//! The pass is idempotent (a site whose param is there is left alone) and
//! conservative: a site it cannot resolve is left as written, for the
//! serve-site laws to report.

use std::collections::{BTreeMap, BTreeSet};

use hale_syntax::api_names::API_SYNTH_BASE;
use hale_syntax::ast::{
    Block, Expr, Ident, LifecycleKind, Literal, LocusDecl, LocusMember, ParamDecl, ParamInit,
    Program, Stmt, StructInit, TopDecl, TypeExpr,
};
use hale_syntax::json_gen::Conv;
use hale_syntax::{parse_source_at, Span};

use crate::topic_identity::{shape_hash, ShapeForm, Shapes, TypeClass};

/// What the pass made of one serve site.
#[derive(Debug, Clone)]
pub struct Expansion {
    /// The exposure's number: unique in the program, from 1.
    pub id: i64,
    /// `as:`.
    pub name: String,
    pub surface: String,
    pub digest: u64,
    /// The locus whose body holds the site.
    pub serving: String,
    /// The param of the serving locus that is the exposure.
    pub param: String,
}

/// One row of a surface, as the pass reads it (and the client binding,
/// `client_expand`, which calls a row as this pass serves it).
#[derive(Debug, Clone)]
pub(crate) struct Row {
    pub(crate) member: String,
    pub(crate) locus: String,
    pub(crate) method: String,
    pub(crate) requires: Vec<String>,
    written_at: usize,
    takes_ctx: bool,
    served_ctx: bool,
    pub(crate) request: Option<TypeExpr>,
    /// GH #2109: the request parameter's name, which the description gives
    /// a request that is no record (`"param"`), as `surface_doc::member` does.
    pub(crate) request_param: Option<String>,
    pub(crate) response: Option<TypeExpr>,
    pub(crate) error: Option<TypeExpr>,
    pub(crate) server_error: bool,
    /// Where `http::Rest` serves the row (`at "METHOD /path"`).
    pub(crate) route: Option<hale_syntax::ast::RpcRoute>,
    /// GH #1674: the row's doc comment, or its handler's, and the request
    /// parameter's, which the served description carries as the compiler's
    /// does.
    pub(crate) doc: Option<String>,
    pub(crate) request_doc: Option<String>,
}

/// A serve site, owned.
struct Site {
    program: usize,
    serving: String,
    /// The exposure param that declares it.
    param: String,
    surface: String,
    transport: Option<Expr>,
    name: String,
    bound: i64,
    /// `on_full: wait` (the in-process transport's, GH #2534).
    wait_full: bool,
    /// For a holder that is not a main locus and serves over a socket: each
    /// main locus that holds it, the chain, and the listener's address as
    /// that main locus evaluates it.
    chains: Vec<(Chain, Expr)>,
}

fn lit_int(n: i64, span: Span) -> Expr {
    Expr::Literal(Literal::Int(n), span)
}

fn fresh(e: &Expr) -> Expr {
    let mut e = e.clone();
    hale_syntax::sites::clear_ids_in_expr(&mut e);
    e
}

fn locus_param_ty(l: &LocusDecl, field: &str) -> Option<String> {
    crate::surfaces::param_types(l).get(field).cloned()
}

fn q(s: &str) -> String {
    format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\""))
}

/// The rows of `surface`: the members `surfaces::select_members` selects
/// (the one rule, shared with `surface_rows`), read as the adapter needs
/// them. A free fn is no receiver's; an `@rpc` row the pass cannot read is
/// left out; an `api` row it cannot read leaves the whole surface
/// unexpanded (the admission law reports it). In canonical order: member
/// as bytes, then as written.
pub(crate) fn rows_of_surface(
    programs: &[&Program],
    surface: &str,
    renames: &[(Vec<String>, String)],
    default_surface: &str,
) -> Vec<Row> {
    let mut loci: BTreeMap<&str, &LocusDecl> = BTreeMap::new();
    for p in programs {
        for d in p.items.iter() {
            match d {
                TopDecl::Locus(l) => {
                    loci.insert(l.name.name.as_str(), l);
                }
                _ => {}
            }
        }
    }
    let row_of = |member: String,
                  locus: &str,
                  method: &str,
                  requires: Vec<String>,
                  at: usize,
                  route: Option<hale_syntax::ast::RpcRoute>,
                  doc: Option<String>|
     -> Option<Row> {
        let l = loci.get(locus)?;
        let f = l.members.iter().find_map(|m| match m {
            LocusMember::Fn(f) if f.name.name == method => Some(f),
            _ => None,
        })?;
        let served_ctx = f.params.last().is_some_and(|p| hale_syntax::api_names::is_served_context_type(&p.ty));
        let takes_ctx = served_ctx || f.params.last().is_some_and(|p| hale_syntax::api_names::is_context_type(&p.ty));
        let value: Vec<&hale_syntax::ast::Param> =
            f.params.iter().take(f.params.len() - usize::from(takes_ctx)).collect();
        if value.len() > 1 {
            return None;
        }
        let response = match &f.ret {
            None => None,
            Some(TypeExpr::Tuple(parts, _)) if parts.is_empty() => None,
            Some(t) => Some(t.clone()),
        };
        let server_error = matches!(&f.fallible, Some(TypeExpr::Named { path, .. })
            if path.segments.last().is_some_and(|s| s.name == "ClosureViolation"));
        Some(Row {
            member,
            locus: locus.to_string(),
            method: method.to_string(),
            requires,
            written_at: at,
            takes_ctx,
            served_ctx,
            request: value.first().map(|p| p.ty.clone()),
            request_param: value.first().map(|p| p.name.name.clone()),
            response,
            error: f.fallible.clone(),
            server_error,
            route,
            doc: doc.or_else(|| f.doc.0.clone()),
            request_doc: value.first().and_then(|p| p.doc.0.clone()),
        })
    };
    let mut rows: Vec<Row> = Vec::new();
    for m in crate::surfaces::select_members(programs, Some(surface), renames, default_surface) {
        if m.locus.is_empty() {
            continue;
        }
        let requires = m.requires.iter().map(|(n, _)| n.clone()).collect();
        match row_of(m.member, &m.locus, &m.method, requires, m.written_at, m.route, m.doc) {
            Some(row) => rows.push(row),
            None if m.origin == crate::surfaces::MemberOrigin::Block => return Vec::new(),
            None => {}
        }
    }
    rows.sort_by(|a, b| (a.member.as_bytes(), a.written_at).cmp(&(b.member.as_bytes(), b.written_at)));
    rows
}

/// The members and the contract digest of `surface`, as the adapter a
/// serve site of it is built from reads them: the pass's own selection,
/// for the agreement law with `surfaces::surface_rows` to pin.
pub fn selection(
    programs: &[&Program],
    surface: &str,
    renames: &[(Vec<String>, String)],
    default_surface: &str,
) -> (Vec<String>, u64) {
    let rows = rows_of_surface(programs, surface, renames, default_surface);
    let slices: Vec<&[TopDecl]> = programs.iter().map(|p| p.items.as_slice()).collect();
    let shapes = Shapes::of_all(&slices);
    (rows.iter().map(|r| r.member.clone()).collect(), digest_of(&shapes, &rows))
}

/// Each row's member digest (spec/api.md § The contract digest), as
/// `fnv1a64:…`: what a client built against that member alone names.
pub(crate) fn member_digests(shapes: &Shapes<'_>, rows: &[Row]) -> Vec<String> {
    let hash = |te: &TypeExpr| shape_hash(&shapes.shape(te, ShapeForm::Contract).unwrap_or_default());
    rows.iter()
        .map(|r| {
            hale_model::surface::digest_text(hale_model::surface::member_digest(&hale_model::surface::DigestLine {
                member: &r.member,
                request: r.request.as_ref().map(hash),
                response: r.response.as_ref().map(hash),
                error: r.error.as_ref().map(hash),
                requires: &r.requires,
                route: canonical(r).as_deref(),
            }))
        })
        .collect()
}

/// A row's route as the digest writes it (`Row::canonical_route`).
fn canonical(r: &Row) -> Option<String> {
    let t = r.route.as_ref()?;
    Some(match crate::rest_routes::parse(t) {
        Ok(p) => format!("{} {} {}", p.method, p.pattern(), p.status),
        Err(_) => t.text.clone(),
    })
}

fn digest_of(shapes: &Shapes<'_>, rows: &[Row]) -> u64 {
    let hash = |te: &TypeExpr| shape_hash(&shapes.shape(te, ShapeForm::Contract).unwrap_or_default());
    let reqs: Vec<&Vec<String>> = rows.iter().map(|r| &r.requires).collect();
    let routes: Vec<Option<String>> = rows.iter().map(canonical).collect();
    let lines: Vec<hale_model::surface::DigestLine<'_>> = rows
        .iter()
        .zip(&reqs)
        .enumerate()
        .map(|(i, (r, req))| hale_model::surface::DigestLine {
            member: &r.member,
            request: r.request.as_ref().map(hash),
            response: r.response.as_ref().map(hash),
            error: r.error.as_ref().map(hash),
            requires: req,
            route: routes[i].as_deref(),
        })
        .collect();
    hale_model::surface::surface_digest(&lines)
}

/// The roles that confer `role`: itself and every role that includes it,
/// transitively (`role owner includes support;`).
pub fn conferring(programs: &[&Program]) -> BTreeMap<String, Vec<String>> {
    let mut includes: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for p in programs {
        for d in p.items.iter() {
            if let TopDecl::Role(r) = d {
                includes.entry(r.name.name.clone()).or_default().extend(r.includes.iter().map(|i| i.name.clone()));
            }
        }
    }
    let mut out: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for role in includes.keys() {
        let mut set: BTreeSet<String> = BTreeSet::new();
        let mut stack = vec![role.clone()];
        while let Some(r) = stack.pop() {
            if !set.insert(r.clone()) {
                continue;
            }
            for (holder, inc) in &includes {
                if inc.contains(&r) {
                    stack.push(holder.clone());
                }
            }
        }
        out.insert(role.clone(), set.into_iter().collect());
    }
    out
}

/// The struct names a type reaches, for the codecs: declared structs, and
/// builtin records (`IndexError`, …) with the primitive fields the schema
/// and the contract shape give them (`Shapes::builtin_fields`).
pub(crate) fn struct_closure(
    shapes: &Shapes<'_>,
    te: &TypeExpr,
    out: &mut BTreeSet<String>,
    builtins: &mut BTreeMap<String, Vec<(String, hale_syntax::ast::PrimType)>>,
) {
    let te = shapes.dealias(te);
    // a list reaches what its elements reach
    if let Some((elem, _, _)) = hale_syntax::json_gen::wire_list(&te) {
        struct_closure(shapes, elem, out, builtins);
        return;
    }
    match shapes.classify(&te) {
        TypeClass::Struct { name, fields } => {
            if out.insert(name.to_string()) {
                for f in fields {
                    struct_closure(shapes, &f.ty, out, builtins);
                }
            }
        }
        // an enum's codecs are generated beside the records', and its values
        // reach what they reach
        TypeClass::Enum { name, variants } => {
            if out.insert(name.to_string()) {
                for v in variants {
                    for t in &v.fields {
                        struct_closure(shapes, t, out, builtins);
                    }
                }
            }
        }
        TypeClass::Builtin(name) => {
            if out.insert(name.to_string()) {
                let fields = shapes
                    .builtin_fields(&te)
                    .into_iter()
                    .filter_map(|(f, ty)| match ty {
                        TypeExpr::Primitive(p, _) => Some((f, p)),
                        _ => None,
                    })
                    .collect();
                builtins.insert(name.to_string(), fields);
            }
        }
        _ => {}
    }
}

/// How a row's value crosses the wire at the top level: the expression
/// that renders `v` as JSON, and what decodes `body`.
pub(crate) struct Codec<'a> {
    shapes: &'a Shapes<'a>,
    convs: &'a BTreeMap<String, Conv>,
}

impl<'a> Codec<'a> {
    pub(crate) fn new(shapes: &'a Shapes<'a>, convs: &'a BTreeMap<String, Conv>) -> Self {
        Codec { shapes, convs }
    }

    /// The Hale expression rendering `v` (of type `te`) as JSON text.
    pub(crate) fn encode(&self, te: &TypeExpr, v: &str) -> String {
        use hale_syntax::ast::PrimType;
        let te = &self.shapes.dealias(te);
        match self.shapes.classify(te) {
            TypeClass::Prim(PrimType::String) => format!("\"\\\"\" + std::json::escape_string({v}) + \"\\\"\""),
            TypeClass::Prim(PrimType::Time) => format!("\"\\\"\" + std::time::iso8601({v}) + \"\\\"\""),
            TypeClass::Prim(PrimType::Duration) => format!("to_string({v} / 1ns)"),
            // the shortest text that reads back as the same double
            TypeClass::Prim(PrimType::Float) => format!("std::str::__float_text({v})"),
            TypeClass::Prim(_) => format!("to_string({v})"),
            TypeClass::Struct { name, .. } | TypeClass::Builtin(name) | TypeClass::Enum { name, .. } => {
                format!("__api_encode_{name}({v})")
            }
            TypeClass::Named { name, base, .. } => match self.convs.get(name) {
                Some(c) => format!("to_string({})", c.to_int(v)),
                None if base == PrimType::String => format!("\"\\\"\" + std::json::escape_string({v}) + \"\\\"\""),
                None if base == PrimType::Float => format!("std::str::__float_text({v})"),
                None => format!("to_string({v})"),
            },
            _ => "\"null\"".to_string(),
        }
    }

    /// Statements that decode `body` as `te` into `let <var>`, running
    /// `bail` (a statement list ending in `return`) when it does not.
    pub(crate) fn decode(&self, te: &TypeExpr, body: &str, var: &str, bail: &str) -> String {
        use hale_syntax::ast::PrimType;
        // a plain alias decodes as what it stands for
        let te = &self.shapes.dealias(te);
        match self.shapes.classify(te) {
            TypeClass::Struct { name, .. } | TypeClass::Builtin(name) => {
                format!("let {var} = __api_decode_{name}({body}) or {{ {bail} }};\n")
            }
            // an enum's decoder names the field it reads: a row's is the payload
            TypeClass::Enum { name, .. } => {
                format!("let {var} = __api_decode_{name}({body}, \"payload\") or {{ {bail} }};\n")
            }
            // a scalar payload is its complete JSON token of the type's kind
            // (the runtime's `__api_json_is_*`), checked before it is converted
            TypeClass::Prim(PrimType::Int) => format!(
                "if !__api_json_is_int(std::str::trim({body})) {{ {bail} }}\nlet {var} = std::str::parse_int(std::str::trim({body})) or {{ {bail} }};\n"
            ),
            TypeClass::Prim(PrimType::Float) => format!(
                "if !__api_json_is_float(std::str::trim({body})) {{ {bail} }}\nlet {var} = std::str::parse_float(std::str::trim({body})) or {{ {bail} }};\n"
            ),
            TypeClass::Prim(PrimType::Bool) => format!(
                "if !__api_json_is_bool(std::str::trim({body})) {{ {bail} }}\nlet {var} = std::str::trim({body}) == \"true\";\n"
            ),
            TypeClass::Prim(PrimType::String) => format!(
                "let __t_{var} = std::str::trim({body});\nif !__api_json_is_string(__t_{var}) {{ {bail} }}\nlet {var} = std::json::unescape_string(__t_{var}[1..(len(__t_{var}) - 1)]);\n"
            ),
            // an instant is one string, RFC 3339 in UTC: the `Z` required, an
            // instant outside `Time`'s range refused by `parse_time`
            TypeClass::Prim(PrimType::Time) => format!(
                "let __t_{var} = std::str::trim({body});\nif !__api_json_is_string(__t_{var}) {{ {bail} }}\nlet __u_{var} = std::json::unescape_string(__t_{var}[1..(len(__t_{var}) - 1)]);\nif !std::str::ends_with(__u_{var}, \"Z\") {{ {bail} }}\nlet {var} = std::time::parse_time(__u_{var}) or {{ {bail} }};\n"
            ),
            TypeClass::Prim(PrimType::Duration) => format!(
                "if !__api_json_is_int(std::str::trim({body})) {{ {bail} }}\nlet __n_{var} = std::str::parse_int(std::str::trim({body})) or {{ {bail} }};\nlet {var} = __n_{var} * 1ns;\n"
            ),
            TypeClass::Named { name, .. } if self.convs.get(name).is_some_and(|c| c.int() == PrimType::Int) => {
                let c = &self.convs[name];
                let n = format!("__n_{var}");
                let ins = format!(
                    "if !__api_json_is_int(std::str::trim({body})) {{ {bail} }}\nlet {n} = std::str::parse_int(std::str::trim({body})) or {{ {bail} }};\n"
                );
                match c {
                    Conv::Range(..) => format!("{ins}let {var} = {name}({n}) or {{ {bail} }};\n"),
                    Conv::Identity(..) => format!("{ins}let {var} = {name}({n});\n"),
                    Conv::Quantity(m, u, _) => format!("{ins}let {var} = {n} * {m}{u};\n"),
                }
            }
            _ => format!("let {var} = {body};\n"),
        }
    }
}

/// How a row's value crosses a gRPC exposure as protobuf (R8b): the
/// expression that writes `v` as the message `<T>` or the one-field message
/// of a scalar (`<rpc>Request`, …, `value = 1`), and what reads `bytes` as
/// one. The records are `json_gen`'s `__api_pb_*` codecs.
#[derive(Clone, Copy)]
pub(crate) struct PbCodec<'a> {
    shapes: &'a Shapes<'a>,
    convs: &'a BTreeMap<String, Conv>,
    schemas: &'a crate::surfaces::Schemas<'a>,
    /// The surface whose file names the messages (`proto_gen::message_name`).
    surface: &'a str,
}

impl PbCodec<'_> {
    /// The Hale expression (of type `Bytes`) that writes `v` (of type `te`).
    pub(crate) fn encode(&self, te: &TypeExpr, v: &str) -> String {
        use hale_syntax::ast::PrimType;
        let te = &self.shapes.dealias(te);
        let put = |p: PrimType, v: &str| match p {
            PrimType::Int => format!("__api_pb_put_int(1, {v})"),
            PrimType::Float => format!("__api_pb_put_f64(1, {v})"),
            PrimType::Bool => format!("__api_pb_put_bool(1, {v})"),
            _ => format!("__api_pb_put_str(1, {v})"),
        };
        match self.shapes.classify(te) {
            TypeClass::Struct { name, .. } | TypeClass::Builtin(name) => format!("__api_pb_encode_{name}({v})"),
            // an enum with payloads is its message; a payload-free one is
            // its number, in the one-field message a scalar row has
            TypeClass::Enum { name, variants } if variants.iter().any(|v| !v.fields.is_empty()) => {
                format!("__api_pb_encode_{name}({v})")
            }
            TypeClass::Enum { name, .. } => format!("__api_pb_put_int(1, __api_pb_enum_no_{name}({v}))"),
            // an instant is its nanoseconds since the epoch, a `Duration` its count of them
            TypeClass::Prim(PrimType::Time) => format!("__api_pb_put_int(1, std::time::nanos({v}))"),
            TypeClass::Prim(PrimType::Duration) => format!("__api_pb_put_int(1, {v} / 1ns)"),
            TypeClass::Prim(p) => put(p, v),
            TypeClass::Named { name, base, .. } => match self.convs.get(name).filter(|c| c.int() == PrimType::Int) {
                Some(c) => format!("__api_pb_put_int(1, {})", c.to_int(v)),
                None => put(base, v),
            },
            _ => "std::bytes::from_string(\"\")".to_string(),
        }
    }

    /// Statements that decode `bytes` (a `Bytes`) as `te` into `let <var>`,
    /// running `bail` (a statement list ending in `return`) when it does not.
    pub(crate) fn decode(&self, te: &TypeExpr, bytes: &str, var: &str, bail: &str) -> String {
        use hale_syntax::ast::PrimType;
        let te = &self.shapes.dealias(te);
        let boxed = |p: PrimType| match p {
            PrimType::Int => "__api_pb_box_int",
            PrimType::Float => "__api_pb_box_float",
            PrimType::Bool => "__api_pb_box_bool",
            _ => "__api_pb_box_str",
        };
        match self.shapes.classify(te) {
            TypeClass::Struct { name, .. } | TypeClass::Builtin(name) => {
                format!("let {var} = __api_pb_decode_{name}({bytes}) or {{ {bail} }};\n")
            }
            TypeClass::Enum { name, variants } if variants.iter().any(|v| !v.fields.is_empty()) => {
                format!("let {var} = __api_pb_decode_{name}({bytes}, \"payload\") or {{ {bail} }};\n")
            }
            TypeClass::Enum { name, .. } => format!(
                "let __n_{var} = __api_pb_box_int({bytes}) or {{ {bail} }};\nlet {var} = __api_pb_enum_{name}(__n_{var}, \"payload\") or {{ {bail} }};\n"
            ),
            TypeClass::Prim(PrimType::Time) => {
                format!("let __n_{var} = __api_pb_box_int({bytes}) or {{ {bail} }};\nlet {var} = std::time::from_nanos(__n_{var});\n")
            }
            TypeClass::Prim(PrimType::Duration) => {
                format!("let __n_{var} = __api_pb_box_int({bytes}) or {{ {bail} }};\nlet {var} = __n_{var} * 1ns;\n")
            }
            TypeClass::Prim(p) => format!("let {var} = {}({bytes}) or {{ {bail} }};\n", boxed(p)),
            TypeClass::Named { name, .. } if self.convs.get(name).is_some_and(|c| c.int() == PrimType::Int) => {
                let c = &self.convs[name];
                let n = format!("__n_{var}");
                let ins = format!("let {n} = __api_pb_box_int({bytes}) or {{ {bail} }};\n");
                match c {
                    Conv::Range(..) => format!("{ins}let {var} = {name}({n}) or {{ {bail} }};\n"),
                    Conv::Identity(..) => format!("{ins}let {var} = {name}({n});\n"),
                    Conv::Quantity(m, u, _) => format!("{ins}let {var} = {n} * {m}{u};\n"),
                }
            }
            TypeClass::Named { base, .. } => format!("let {var} = {}({bytes}) or {{ {bail} }};\n", boxed(base)),
            _ => format!("let {var} = {bytes};\n"),
        }
    }

    /// The message that carries `te`, as the `.proto` names it.
    pub(crate) fn message(&self, member: &str, what: &str, te: &TypeExpr) -> String {
        let mut scratch = BTreeMap::new();
        match self.schemas.type_ref(te, &mut scratch) {
            crate::surfaces::FieldSchema::Ref(n) => crate::proto_gen::message_name(&n, self.surface),
            crate::surfaces::FieldSchema::Enum { name, variants, .. } if variants.iter().any(|(_, v)| !v.is_empty()) => {
                crate::proto_gen::message_name(&name, self.surface)
            }
            _ => crate::proto_gen::wrapper_name(member, what),
        }
    }
}

/// The descriptors a gRPC exposure reflects, one file a line: its name, the
/// symbols it declares (comma separated) and its `FileDescriptorProto` in
/// base64, tab separated. The surface's file is the one `hale api export`
/// writes (`proto_gen::from_model`); the other two are the reserved
/// description method's and the reflection service's own. Empty when a row
/// has no proto3 encoding (the export refuses it by name).
fn grpc_files(rows: &[Row], schemas: &crate::surfaces::Schemas<'_>, surface: &str, digest: u64) -> String {
    use crate::surface_doc::{ClientError, ClientMember, ClientModel};
    let mut types = BTreeMap::new();
    let members: Vec<ClientMember> = rows
        .iter()
        .map(|r| ClientMember {
            name: r.member.clone(),
            digest: String::new(),
            request: r.request.as_ref().map(|te| schemas.type_ref(te, &mut types)),
            response: r.response.as_ref().map(|te| schemas.type_ref(te, &mut types)),
            error: match (&r.error, r.server_error) {
                (_, true) => ClientError::Server,
                (Some(e), false) => ClientError::Type(schemas.type_ref(e, &mut types)),
                (None, false) => ClientError::None,
            },
            requires: r.requires.clone(),
            // a descriptor carries no comment
            doc: None,
        })
        .collect();
    let model = ClientModel {
        surface: surface.to_string(),
        digest: hale_model::surface::digest_text(digest),
        members,
        types,
        streams: Vec::new(),
        docs: BTreeMap::new(),
    };
    let Ok(file) = crate::proto_gen::from_model(&model) else { return String::new() };
    let mut out = String::new();
    for f in [file, crate::proto_gen::description_file(), crate::proto_gen::reflection_file()] {
        out.push_str(&format!("{}\t{}\t{}\n", f.name, f.symbols().join(","), crate::proto_gen::base64(&f.descriptor())));
    }
    out
}

/// The radix of a receiver's key: the exposure `id`'s receiver at `slot`
/// subscribes under `id * SLOT_RADIX + slot`, as the runtime's
/// `__StdApiRpcExposure::key_of` computes it (`api_rpc.hl`).
pub const SLOT_RADIX: i64 = 100;

/// The receiver types one exposure dispatches to at most (GH #1946): a
/// slot is numbered within its key (`SLOT_RADIX`), and the runtime's
/// exposure holds one entry per slot in arrays of this length
/// (`slot_state: [Int; 100]`, …). A serve site whose rows name more is
/// refused at the check (`surfaces::serve_laws`), at its `receivers:`;
/// before, 16 was the length, and a 17th receiver passed the check, left
/// the call unexpanded, and failed the build.
pub const MAX_RECEIVERS: usize = SLOT_RADIX as usize;

/// What of `std::api` the runtime declares (`hale_stdlib::API_RUNTIME_SOURCE`).
const RUNTIME_NAMES: &[&str] = &[
    "Grants",
    "RevisedRoleSource",
    "RevisedStaticRoles",
    "ServedContext",
    "Revision",
    "ExpiringBearerSource",
    "Request",
    "Outcome",
    "ErrorClass",
    "Rpc",
    "Handle",
    "Surface",
    "Exposure",
    "RpcIngress",
    "RpcLost",
    "RpcCall",
    "RpcHello",
    "RpcEvent",
    "test",
    "intra_process",
    "unix",
    "http",
    "mcp",
    "grpc",
];

/// Whether the programs serve a surface (`api::serve`) or spell a name of
/// the runtime (`std::api::Request`, `std::api::test::Rpc`, …): the
/// runtime joins a program only then.
fn mentions_runtime(programs: &[&mut Program]) -> bool {
    spells(programs, &|w| {
        (w[2] == "api" && w[3] == "serve")
            || (w[1] == "std" && w[2] == "api" && RUNTIME_NAMES.contains(&w[3]))
            || (w[0] == "std" && w[1] == "io" && w[2] == "h2" && H2_NAMES.contains(&w[3]))
    })
}

/// The names of `std::io::h2` a program may spell: its listener, its
/// connection and the two messages between a connection and a transport.
const H2_NAMES: &[&str] = &["Listener", "Conn", "Event", "Cmd"];

/// Whether any name sequence the programs spell satisfies `pred`, given the
/// last four names of the walk, the oldest first.
fn spells(programs: &[&mut Program], pred: &dyn Fn(&[&str; 4]) -> bool) -> bool {
    programs.iter().any(|p| p.items.iter().any(|item| item_spells(item, pred)))
}

/// [`spells`], over one item.
fn item_spells(item: &TopDecl, pred: &dyn Fn(&[&str; 4]) -> bool) -> bool {
    use hale_syntax::names::{for_each_spelled_in_item, Spelled};
    let mut found = false;
    let mut window: [&str; 4] = ["", "", "", ""];
    for_each_spelled_in_item(item, &mut |s| {
        if let Spelled::Name(n) = s {
            window = [window[1], window[2], window[3], n];
            if pred(&window) {
                found = true;
            }
        }
    });
    found
}

/// Whether the programs need the HTTP/2 server: a `grpc::Rpc` transport (at
/// a serve site, or held as a param), or a name of `std::io::h2`.
fn mentions_h2(programs: &[&mut Program]) -> bool {
    spells(programs, &|w| {
        (w[2] == "grpc" && w[3] == "Rpc") || (w[0] == "std" && w[1] == "io" && w[2] == "h2" && H2_NAMES.contains(&w[3]))
    })
}

/// Where the appended runtime parses: its own window of the generated
/// space, from here up to the topics'.
pub(crate) const RUNTIME_BASE: u32 = API_SYNTH_BASE + 0x0400_0000;

/// Whether an offset is in the appended runtime's source. The runtime is
/// stdlib source in every judgment (the analysis copy's rows are not the
/// program's own); this is how a pass that partitions program from stdlib
/// knows it.
pub fn is_runtime_pos(pos: u32) -> bool {
    (RUNTIME_BASE..API_SYNTH_BASE + 0x0500_0000).contains(&pos)
}

/// The stdlib file an offset of the appended runtime lies in: the file's
/// name as `crates/hale-stdlib/hl/` spells it, its text, and the offset
/// within it. Each of the runtime's files parses in a window of its
/// own ([`inject_runtime`], [`inject_hub`], [`inject_h2`],
/// [`inject_grpc`], [`inject_tcp_serve`], [`inject_tcp_listener`], the
/// observe backends' and the client binding's, `client_expand`);
/// `None` outside them.
pub fn runtime_source_at(pos: u32) -> Option<(&'static str, &'static str, usize)> {
    RUNTIME_FILES.iter().find_map(|(base, name, src)| {
        let local = pos.checked_sub(*base)? as usize;
        (local < src.len()).then_some((*name, *src, local))
    })
}

/// The stdlib files appended on demand, each in a window of its own: its
/// base offset, its name as `crates/hale-stdlib/hl/` spells it, and its
/// text. A program carries one only when it names what the file
/// declares, so the bundled stdlib ([`hale_stdlib::AP_SOURCE`]) holds
/// none of them; a stdlib module's declarations
/// ([`crate::stdlib_modules`]) read them here, so `std::io::tcp::*`
/// holds `std::io::tcp::Listener` (GH #2218).
pub const RUNTIME_FILES: [(u32, &str, &str); 19] = [
    (RUNTIME_BASE, "api_rpc.hl", hale_stdlib::API_RUNTIME_SOURCE),
    (REST_FALLBACK_BASE, "api_rest_fallback.hl", hale_stdlib::API_REST_FALLBACK_SOURCE),
    (crate::client_expand::CLIENT_RUNTIME_BASE, "api_client.hl", hale_stdlib::API_CLIENT_SOURCE),
    (crate::client_expand::INTRA_RUNTIME_BASE, "api_intra_client.hl", hale_stdlib::API_INTRA_CLIENT_SOURCE),
    (RUNTIME_BASE + 0x0080_0000, "api_hub.hl", hale_stdlib::API_HUB_SOURCE),
    (RUNTIME_BASE + 0x00C0_0000, "io_h2.hl", hale_stdlib::API_H2_SOURCE),
    (RUNTIME_BASE + 0x00E0_0000, "api_grpc.hl", hale_stdlib::API_GRPC_SOURCE),
    (TCP_SERVE_BASE, "io_tcp_serve.hl", hale_stdlib::TCP_SERVE_SOURCE),
    (TCP_LISTENER_BASE, "io_tcp_listener.hl", hale_stdlib::TCP_LISTENER_SOURCE),
    (OBSERVE_BASE, "observe.hl", hale_stdlib::OBSERVE_SOURCE),
    (HTTP_READ_BASE, "http_read.hl", hale_stdlib::HTTP_READ_SOURCE),
    (SHA256_BASE, "crypto_sha256.hl", hale_stdlib::SHA256_SOURCE),
    (PQC_BASE, "crypto_pqc.hl", hale_stdlib::PQC_SOURCE),
    (MONOCYPHER_BASE, "crypto_monocypher.hl", hale_stdlib::MONOCYPHER_SOURCE),
    (SLHDSA_BASE, "crypto_slhdsa.hl", hale_stdlib::SLHDSA_SOURCE),
    (HYBRID_BASE, "crypto_hybrid.hl", hale_stdlib::HYBRID_SOURCE),
    (LMS_BASE, "crypto_lms.hl", hale_stdlib::LMS_SOURCE),
    (CREDENTIAL_KEY_BASE, "crypto_credential_key.hl", hale_stdlib::CREDENTIAL_KEY_SOURCE),
    (IO_TLS_BASE, "io_tls.hl", hale_stdlib::IO_TLS_SOURCE),
];

/// Where `api_rest_fallback.hl` parses: past the client binding's runtime,
/// before the hub's.
const REST_FALLBACK_BASE: u32 = RUNTIME_BASE + 0x0070_0000;

/// The `http::Rest` fallback's server, once, for a program whose REST
/// transport gives a `fallback:` (`hale_stdlib::API_REST_FALLBACK_SOURCE`).
fn inject_rest_fallback(programs: &mut [&mut Program]) {
    let have = programs.iter().any(|p| {
        p.items.iter().any(|d| matches!(d, TopDecl::Fn(f) if f.name.name == "__api_rest_fallback_serve"))
    });
    if have || programs.is_empty() {
        return;
    }
    match parse_source_at(hale_stdlib::API_REST_FALLBACK_SOURCE, REST_FALLBACK_BASE) {
        Ok(rt) => programs[0].items.extend(rt.items),
        Err(ds) => eprintln!(
            "rpc_expand: the REST fallback's server did not parse: {}",
            ds.iter().map(|d| d.message.clone()).collect::<Vec<_>>().join("; ")
        ),
    }
}

/// Append the runtime to the first program, once.
fn inject_runtime(programs: &mut [&mut Program]) {
    let have = programs.iter().any(|p| {
        p.items.iter().any(|d| matches!(d, TopDecl::Locus(l) if l.name.name == "__StdApiExposure"))
    });
    if have || programs.is_empty() {
        return;
    }
    match parse_source_at(hale_stdlib::API_RUNTIME_SOURCE, RUNTIME_BASE) {
        Ok(rt) => {
            for mut item in rt.items {
                if let TopDecl::Type(t) = &mut item {
                    t.synthetic = true;
                }
                programs[0].items.push(item);
            }
        }
        Err(ds) => eprintln!(
            "rpc_expand: the runtime did not parse: {}",
            ds.iter().map(|d| d.message.clone()).collect::<Vec<_>>().join("; ")
        ),
    }
}

/// The five topics the runtime's wire subjects name, once: a keyed topic's
/// routing (and the `or` of a send whose delivery no subscriber took)
/// belongs to the program's topic rows, and the runtime's sends are by
/// subject.
fn inject_topics(programs: &mut [&mut Program]) {
    let have = programs
        .iter()
        .any(|p| p.items.iter().any(|d| matches!(d, TopDecl::Topic(t) if t.name.name == "__ApiRpcCallT")));
    if have || programs.is_empty() {
        return;
    }
    match parse_source_at(TOPICS_SRC, API_SYNTH_BASE + 0x0500_0000) {
        Ok(t) => programs[0].items.extend(t.items),
        Err(ds) => eprintln!(
            "rpc_expand: the runtime's topics did not parse: {}",
            ds.iter().map(|d| d.message.clone()).collect::<Vec<_>>().join("; ")
        ),
    }
}

/// The hub's runtime and its three topics, once, for a program that binds a
/// topic to a hub: kept out of `API_RUNTIME_SOURCE` so a program that serves
/// a surface and binds no hub carries neither.
fn inject_hub(programs: &mut [&mut Program]) {
    let have = programs
        .iter()
        .any(|p| p.items.iter().any(|d| matches!(d, TopDecl::Locus(l) if l.name.name == "__StdApiWsHub")));
    if have || programs.is_empty() {
        return;
    }
    match parse_source_at(hale_stdlib::API_HUB_SOURCE, RUNTIME_BASE + 0x0080_0000) {
        Ok(rt) => {
            for mut item in rt.items {
                if let TopDecl::Type(t) = &mut item {
                    t.synthetic = true;
                }
                programs[0].items.push(item);
            }
        }
        Err(ds) => eprintln!(
            "rpc_expand: the hub runtime did not parse: {}",
            ds.iter().map(|d| d.message.clone()).collect::<Vec<_>>().join("; ")
        ),
    }
    match parse_source_at(HUB_TOPICS_SRC, API_SYNTH_BASE + 0x0500_0000 + 0x0010_0000) {
        Ok(t) => programs[0].items.extend(t.items),
        Err(ds) => eprintln!(
            "rpc_expand: the hub's topics did not parse: {}",
            ds.iter().map(|d| d.message.clone()).collect::<Vec<_>>().join("; ")
        ),
    }
}

/// The HTTP/2 server's loci and its two topics, once, for a program that
/// serves over `grpc::Rpc` or names a type of `std::io::h2`: kept out of
/// `API_RUNTIME_SOURCE` so a program that serves a surface over another
/// transport carries no HTTP/2.
fn inject_h2(programs: &mut [&mut Program]) {
    let have = programs
        .iter()
        .any(|p| p.items.iter().any(|d| matches!(d, TopDecl::Locus(l) if l.name.name == "__StdIoH2Conn")));
    if have || programs.is_empty() {
        return;
    }
    match parse_source_at(hale_stdlib::API_H2_SOURCE, RUNTIME_BASE + 0x00C0_0000) {
        Ok(rt) => {
            for mut item in rt.items {
                if let TopDecl::Type(t) = &mut item {
                    t.synthetic = true;
                }
                programs[0].items.push(item);
            }
        }
        Err(ds) => eprintln!(
            "rpc_expand: the HTTP/2 server did not parse: {}",
            ds.iter().map(|d| d.message.clone()).collect::<Vec<_>>().join("; ")
        ),
    }
    match parse_source_at(H2_TOPICS_SRC, API_SYNTH_BASE + 0x0500_0000 + 0x0020_0000) {
        Ok(t) => programs[0].items.extend(t.items),
        Err(ds) => eprintln!(
            "rpc_expand: the HTTP/2 server's topics did not parse: {}",
            ds.iter().map(|d| d.message.clone()).collect::<Vec<_>>().join("; ")
        ),
    }
}

/// Whether the programs name the gRPC transport (`grpc::Rpc` at a serve
/// site, held as a param, or by its stdlib path).
fn mentions_grpc(programs: &[&mut Program]) -> bool {
    spells(programs, &|w| w[2] == "grpc" && w[3] == "Rpc")
}

/// The gRPC transport's locus, once, for a program that names `grpc::Rpc`:
/// it speaks to the HTTP/2 server of [`inject_h2`], which is injected first.
fn inject_grpc(programs: &mut [&mut Program]) {
    let have = programs
        .iter()
        .any(|p| p.items.iter().any(|d| matches!(d, TopDecl::Locus(l) if l.name.name == "__StdApiGrpcRpc")));
    if have || programs.is_empty() {
        return;
    }
    match parse_source_at(hale_stdlib::API_GRPC_SOURCE, RUNTIME_BASE + 0x00E0_0000) {
        Ok(rt) => {
            for mut item in rt.items {
                if let TopDecl::Type(t) = &mut item {
                    t.synthetic = true;
                }
                programs[0].items.push(item);
            }
        }
        Err(ds) => eprintln!(
            "rpc_expand: the gRPC transport did not parse: {}",
            ds.iter().map(|d| d.message.clone()).collect::<Vec<_>>().join("; ")
        ),
    }
}

const H2_TOPICS_SRC: &str = "topic __ApiH2EventT { payload: __StdIoH2Event; subject: \"__api.h2.event\"; keyed_by key; }
topic __ApiH2CmdT { payload: __StdIoH2Cmd; subject: \"__api.h2.cmd\"; keyed_by key; }
";

const HUB_TOPICS_SRC: &str = "topic __ApiHubEventT { payload: __StdApiHubEvent; subject: \"__api.hub.event\"; keyed_by key; }
topic __ApiHubUpT { payload: __StdApiHubUp; subject: \"__api.hub.up\"; keyed_by key; }
topic __ApiHubOutT { payload: __StdApiHubOut; subject: \"__api.hub.out\"; keyed_by key; }
";

/// The names of the TCP connection substrate a program may spell under
/// `std::io::tcp`.
const TCP_SERVE_NAMES: &[&str] = &["Listener", "Acceptor", "Connections", "Accepted", "ConnHandler"];

/// Whether a name sequence names the TCP connection substrate:
/// `std::http::Server` (or `std::http::Responder`), or one of
/// `std::io::tcp`'s substrate names (its `Listener` among them).
fn names_tcp_serve(w: &[&str; 4]) -> bool {
    (w[1] == "std" && w[2] == "http" && (w[3] == "Server" || w[3] == "Responder"))
        || (w[0] == "std" && w[1] == "io" && w[2] == "tcp" && TCP_SERVE_NAMES.contains(&w[3]))
}

/// Whether the programs name the TCP connection substrate.
fn mentions_tcp_serve(programs: &[&mut Program]) -> bool {
    spells(programs, &names_tcp_serve)
}

/// Whether a declaration names the TCP connection substrate: one that
/// brings it into the program, so the substrate's declarations
/// ([`is_tcp_serve_appended_pos`]) are there because it, or another
/// declaration that names it, is.
pub fn item_names_tcp_serve(item: &TopDecl) -> bool {
    item_spells(item, &names_tcp_serve)
}

/// The api codec a program calls itself (spec/api.md § Codecs): for each
/// `T::api_decode(text)` / `T::api_encode(value)` whose `T` is a record or
/// an enum the JSON codec carries (law 5's classification, as for a row's
/// whole request), the codecs of `T` and what it reaches, into the first program
/// that asks, and the calls rewritten to them. A call of a type the codec
/// does not carry is left as written; the checker refuses it.
fn expose_api_codecs(programs: &mut [&mut Program], renames: &[(Vec<String>, String)]) {
    hale_syntax::json_gen::canonicalize_api_codec_paths(programs, renames);
    let targets = hale_syntax::json_gen::api_codec_targets(programs);
    if targets.is_empty() {
        return;
    }
    let mut names = BTreeSet::new();
    let mut builtins = BTreeMap::new();
    let mut carried: std::collections::HashSet<String> = std::collections::HashSet::new();
    let mut enums: std::collections::HashSet<String> = std::collections::HashSet::new();
    {
        let ro: Vec<&Program> = programs.iter().map(|p| &**p).collect();
        let slices: Vec<&[TopDecl]> = ro.iter().map(|p| p.items.as_slice()).collect();
        let shapes = Shapes::of_all(&slices);
        for (_, t) in &targets {
            let te = TypeExpr::Named {
                path: hale_syntax::ast::QualifiedName { segments: vec![Ident::new(t.clone(), Span::new(0, 0))], span: Span::new(0, 0) },
                generic_args: Vec::new(),
                span: Span::new(0, 0),
            };
            let class = shapes.classify(&te);
            let enum_ = matches!(class, TypeClass::Enum { .. });
            let record = enum_ || matches!(class, TypeClass::Struct { .. } | TypeClass::Builtin(_));
            if record && crate::surfaces::codec_refusal(&shapes, &te).is_none() {
                struct_closure(&shapes, &te, &mut names, &mut builtins);
                carried.insert(t.clone());
                if enum_ {
                    enums.insert(t.clone());
                }
            }
        }
    }
    if carried.is_empty() {
        return;
    }
    let names: Vec<String> = names.into_iter().collect();
    let builtins: Vec<(String, Vec<(String, hale_syntax::ast::PrimType)>)> = builtins.into_iter().collect();
    hale_syntax::json_gen::generate_rpc_codecs(programs, targets[0].0, &names, &builtins);
    hale_syntax::json_gen::rewrite_api_codec_calls(programs, &carried, &enums);
}

/// Where the substrate parses: the last window of the runtime's space.
pub const TCP_SERVE_BASE: u32 = RUNTIME_BASE + 0x00F0_0000;

/// Where `std::io::tcp::Listener` parses: past the substrate, in the same
/// last window of the runtime's space.
const TCP_LISTENER_BASE: u32 = TCP_SERVE_BASE + 0x0008_0000;

/// Where `observe.hl` parses (GH #1592): past the Listener, at the end of
/// the runtime's space.
pub const OBSERVE_BASE: u32 = TCP_SERVE_BASE + 0x000C_0000;

/// Where `http_read.hl` parses (GH #1698): past the observe backends, in
/// the same last window of the runtime's space.
pub const HTTP_READ_BASE: u32 = TCP_SERVE_BASE + 0x000E_0000;

/// Where `crypto_sha256.hl` parses: past the streamed body readers, in the
/// same last window of the runtime's space.
pub const SHA256_BASE: u32 = TCP_SERVE_BASE + 0x000F_0000;

/// Whether an offset is in the incremental SHA-256's appended source.
pub fn is_sha256_pos(pos: u32) -> bool {
    (SHA256_BASE..SHA256_BASE + hale_stdlib::SHA256_SOURCE.len() as u32).contains(&pos)
}

/// The window of spec/crypto.md's larger appended files: 2 MiB of the
/// runtime's space between the hub's file (`RUNTIME_BASE + 0x80_0000`)
/// and HTTP/2's (`+ 0xC0_0000`), in 256 KiB windows, one a file. The
/// space past the incremental SHA-256 holds `crypto_monocypher.hl` and
/// ends there: the RPC topics start at `API_SYNTH_BASE + 0x0500_0000`,
/// and a file parsed past it would be judged the program's own code.
pub const CRYPTO_BASE: u32 = RUNTIME_BASE + 0x00A0_0000;

/// Where `crypto_pqc.hl` parses (spec/crypto.md, F.67): the crypto
/// region's first window.
pub const PQC_BASE: u32 = CRYPTO_BASE;

/// Where `crypto_slhdsa.hl` parses (spec/crypto.md, SLH-DSA): the crypto
/// region's second 256 KiB window, inside the runtime's space
/// (`is_runtime_pos`), so its declarations are stdlib source in every
/// judgment.
pub const SLHDSA_BASE: u32 = CRYPTO_BASE + 0x0004_0000;

/// Whether an offset is in the appended source of spec/crypto.md's
/// SLH-DSA.
pub fn is_slhdsa_pos(pos: u32) -> bool {
    (SLHDSA_BASE..SLHDSA_BASE + hale_stdlib::SLHDSA_SOURCE.len() as u32).contains(&pos)
}

/// Where `crypto_hybrid.hl` parses: the crypto region's third window.
pub const HYBRID_BASE: u32 = CRYPTO_BASE + 0x0008_0000;

/// Where `crypto_lms.hl` parses: the crypto region's fourth window.
pub const LMS_BASE: u32 = CRYPTO_BASE + 0x000C_0000;

/// Where `crypto_credential_key.hl` parses: the crypto region's fifth
/// window.
pub const CREDENTIAL_KEY_BASE: u32 = CRYPTO_BASE + 0x0010_0000;

/// Whether an offset is in the appended source of
/// `xchacha20poly1305::credential_key`.
pub fn is_credential_key_pos(pos: u32) -> bool {
    (CREDENTIAL_KEY_BASE..CREDENTIAL_KEY_BASE + hale_stdlib::CREDENTIAL_KEY_SOURCE.len() as u32).contains(&pos)
}

/// Whether an offset is in the appended source of spec/crypto.md's
/// hybrids.
pub fn is_hybrid_pos(pos: u32) -> bool {
    (HYBRID_BASE..HYBRID_BASE + hale_stdlib::HYBRID_SOURCE.len() as u32).contains(&pos)
}

/// Whether an offset is in the appended source of spec/crypto.md's LMS
/// and HSS verification.
pub fn is_lms_pos(pos: u32) -> bool {
    (LMS_BASE..LMS_BASE + hale_stdlib::LMS_SOURCE.len() as u32).contains(&pos)
}

/// Whether an offset is in the appended source of spec/crypto.md's
/// ML-KEM, ML-DSA and profile.
pub fn is_pqc_pos(pos: u32) -> bool {
    (PQC_BASE..PQC_BASE + hale_stdlib::PQC_SOURCE.len() as u32).contains(&pos)
}

/// Where `crypto_monocypher.hl` parses (spec/crypto.md, F.68): past the
/// incremental SHA-256, whose 16 KiB it leaves room for, up to the end of
/// the runtime's space (48 KiB).
pub const MONOCYPHER_BASE: u32 = SHA256_BASE + 0x0000_4000;

/// Whether an offset is in the appended source of spec/crypto.md's AEAD,
/// BLAKE2b, key derivations and X25519.
pub fn is_monocypher_pos(pos: u32) -> bool {
    (MONOCYPHER_BASE..MONOCYPHER_BASE + hale_stdlib::MONOCYPHER_SOURCE.len() as u32).contains(&pos)
}

/// Where `io_tls.hl` parses (`std::io::tls::Options`): in the free half
/// window past the client binding's runtime (`api_client.hl`, at
/// `RUNTIME_BASE + 0x60_0000`) and before the REST fallback's (`+
/// 0x70_0000`), 512 KiB of its own.
pub const IO_TLS_BASE: u32 = RUNTIME_BASE + 0x0068_0000;

/// Whether an offset is in the appended source of `std::io::tls::Options`
/// and the calls that take one.
pub fn is_io_tls_pos(pos: u32) -> bool {
    (IO_TLS_BASE..IO_TLS_BASE + hale_stdlib::IO_TLS_SOURCE.len() as u32).contains(&pos)
}

/// Whether an offset is in the streamed body readers' appended source.
pub fn is_http_read_pos(pos: u32) -> bool {
    (HTTP_READ_BASE..HTTP_READ_BASE + hale_stdlib::HTTP_READ_SOURCE.len() as u32).contains(&pos)
}

/// Whether an offset is in the observe backends' appended source.
pub fn is_observe_pos(pos: u32) -> bool {
    (OBSERVE_BASE..OBSERVE_BASE + hale_stdlib::OBSERVE_SOURCE.len() as u32).contains(&pos)
}

/// Whether an offset is in stdlib source appended to the program because
/// it names it, and not in the stdlib copy: the TCP substrate's, the
/// observe backends', the client binding's (`client_expand`), the
/// streamed body readers', the incremental SHA-256's, spec/crypto.md's
/// AEAD, hashes, key derivations and X25519's, the post-quantum half of
/// std::crypto's, or `std::io::tls::Options`'. A `std::` path to one of
/// its loci names the program's declaration.
pub fn is_appended_stdlib_pos(pos: u32) -> bool {
    is_tcp_serve_pos(pos)
        || is_observe_pos(pos)
        || crate::client_expand::is_client_runtime_pos(pos)
        || is_http_read_pos(pos)
        || is_sha256_pos(pos)
        || is_pqc_pos(pos)
        || is_monocypher_pos(pos)
        || is_slhdsa_pos(pos)
        || is_hybrid_pos(pos)
        || is_lms_pos(pos)
        || is_credential_key_pos(pos)
        || is_io_tls_pos(pos)
}

/// The backends of `std::observe`, once, for a program whose main locus
/// holds one (`hale_stdlib::OBSERVE_SOURCE`, `observe_expand`): a program
/// that observes nothing carries none of them.
pub(crate) fn inject_observe(programs: &mut [&mut Program]) {
    let have = programs
        .iter()
        .any(|p| p.items.iter().any(|d| matches!(d, TopDecl::Locus(l) if l.name.name == "__StdObserveScrape")));
    if have || programs.is_empty() {
        return;
    }
    match parse_source_at(hale_stdlib::OBSERVE_SOURCE, OBSERVE_BASE) {
        Ok(rt) => programs[0].items.extend(rt.items),
        Err(ds) => eprintln!(
            "observe_expand: the backends did not parse: {}",
            ds.iter().map(|d| d.message.clone()).collect::<Vec<_>>().join("; ")
        ),
    }
}

/// Whether an offset is in the TCP substrate's appended source, or the
/// `std::io::tcp::Listener` built on it.
pub fn is_tcp_serve_pos(pos: u32) -> bool {
    (TCP_SERVE_BASE..TCP_SERVE_BASE + hale_stdlib::TCP_SERVE_SOURCE.len() as u32).contains(&pos)
        || (TCP_LISTENER_BASE..TCP_LISTENER_BASE + hale_stdlib::TCP_LISTENER_SOURCE.len() as u32).contains(&pos)
}

/// The TCP substrate's declarations in the programs, by name: its loci and
/// its free fns, and `io_tls.hl`'s, appended with it (its consumers take a
/// `std::io::tls::ServerOptions`) or for a program that names
/// `std::io::tls`'s options. Appended to the program's own seed, they are
/// stdlib source the program names by its paths (`std::io::tcp::Listener`,
/// `std::http::Server`, `std::io::tls::connect_with`); a judgment that
/// leaves the stdlib out leaves them out too: what their bodies call is
/// the program's at the literal or the call that reaches them (#2312: the
/// TLS primitives `io_tls.hl`'s bodies call were refused under wasm32 as if
/// the program had written them, at no line of its own).
#[derive(Debug, Default, Clone)]
pub struct TcpServeDecls {
    pub loci: BTreeSet<String>,
    pub fns: BTreeSet<String>,
}

impl TcpServeDecls {
    pub fn of(programs: &[&Program]) -> Self {
        let mut out = TcpServeDecls::default();
        for p in programs {
            for item in p.items.iter() {
                match item {
                    TopDecl::Locus(l) if Self::appended(l.name.span.start.0) => {
                        out.loci.insert(l.name.name.clone());
                    }
                    TopDecl::Fn(f) if Self::appended(f.name.span.start.0) => {
                        out.fns.insert(f.name.name.clone());
                    }
                    _ => {}
                }
            }
        }
        out
    }

    /// Whether an offset is in the substrate's source or `io_tls.hl`'s.
    fn appended(pos: u32) -> bool {
        is_tcp_serve_pos(pos) || is_io_tls_pos(pos)
    }

    /// Whether a fn row (`locus` its locus, `None` for a free fn) is one of
    /// the substrate's.
    pub fn holds(&self, locus: Option<&str>, fn_name: &str) -> bool {
        match locus {
            Some(l) => self.loci.contains(l),
            None => self.fns.contains(fn_name),
        }
    }
}

/// Where the substrate's topic parses.
pub const TCP_TOPICS_BASE: u32 = API_SYNTH_BASE + 0x0500_0000 + 0x0030_0000;

/// Whether an offset is in the TCP substrate's appended source or its
/// topic's: a declaration [`inject_tcp_serve`] appended.
pub fn is_tcp_serve_appended_pos(pos: u32) -> bool {
    is_tcp_serve_pos(pos) || (TCP_TOPICS_BASE..TCP_TOPICS_BASE + TCP_TOPICS_SRC.len() as u32).contains(&pos)
}

const TCP_TOPICS_SRC: &str = "topic __TcpAcceptedT { payload: __StdIoTcpAccepted; subject: \"__tcp.accepted\"; keyed_by route; on_unmatched: fallback; }
";

/// The TCP connection substrate and its topic, once, for a program that
/// names it (`hale_stdlib::TCP_SERVE_SOURCE`). Independent of the api
/// runtime: a program with a `std::http::Server` and no `api::serve`
/// carries the substrate alone.
fn inject_tcp_serve(programs: &mut [&mut Program]) {
    let have = programs
        .iter()
        .any(|p| p.items.iter().any(|d| matches!(d, TopDecl::Locus(l) if l.name.name == "__StdIoTcpRelay")));
    if have || programs.is_empty() {
        return;
    }
    match parse_source_at(hale_stdlib::TCP_SERVE_SOURCE, TCP_SERVE_BASE) {
        Ok(rt) => {
            for mut item in rt.items {
                if let TopDecl::Type(t) = &mut item {
                    t.synthetic = true;
                }
                programs[0].items.push(item);
            }
        }
        Err(ds) => eprintln!(
            "rpc_expand: the TCP substrate did not parse: {}",
            ds.iter().map(|d| d.message.clone()).collect::<Vec<_>>().join("; ")
        ),
    }
    match parse_source_at(TCP_TOPICS_SRC, TCP_TOPICS_BASE) {
        Ok(t) => programs[0].items.extend(t.items),
        Err(ds) => eprintln!(
            "rpc_expand: the TCP substrate's topic did not parse: {}",
            ds.iter().map(|d| d.message.clone()).collect::<Vec<_>>().join("; ")
        ),
    }
    // the consumers' TLS option (`std::io::tls::ServerOptions`) and its
    // server handshake are io_tls.hl's
    inject_io_tls(programs);
}

/// Whether the programs name `std::http::BodyReader` or `std::http::SseReader`.
fn mentions_http_read(programs: &[&mut Program]) -> bool {
    spells(programs, &|w| w[1] == "std" && w[2] == "http" && (w[3] == "BodyReader" || w[3] == "SseReader"))
}

/// The streamed body readers, once, for a program that names one
/// (`hale_stdlib::HTTP_READ_SOURCE`): a program that reads no stream
/// carries none of them.
fn inject_http_read(programs: &mut [&mut Program]) {
    let have = programs
        .iter()
        .any(|p| p.items.iter().any(|d| matches!(d, TopDecl::Locus(l) if l.name.name == "__StdHttpBodyReader")));
    if have || programs.is_empty() {
        return;
    }
    match parse_source_at(hale_stdlib::HTTP_READ_SOURCE, HTTP_READ_BASE) {
        Ok(rt) => {
            for mut item in rt.items {
                if let TopDecl::Type(t) = &mut item {
                    t.synthetic = true;
                }
                programs[0].items.push(item);
            }
        }
        Err(ds) => eprintln!(
            "rpc_expand: the streamed body readers did not parse: {}",
            ds.iter().map(|d| d.message.clone()).collect::<Vec<_>>().join("; ")
        ),
    }
}

/// Whether the programs name `std::crypto::Sha256`.
fn mentions_sha256(programs: &[&mut Program]) -> bool {
    spells(programs, &|w| w[1] == "std" && w[2] == "crypto" && w[3] == "Sha256")
}

/// The incremental SHA-256, once, for a program that names it
/// (`hale_stdlib::SHA256_SOURCE`): a program that hashes no stream carries
/// none of it.
fn inject_sha256(programs: &mut [&mut Program]) {
    let have = programs
        .iter()
        .any(|p| p.items.iter().any(|d| matches!(d, TopDecl::Locus(l) if l.name.name == "__StdCryptoSha256")));
    if have || programs.is_empty() {
        return;
    }
    match parse_source_at(hale_stdlib::SHA256_SOURCE, SHA256_BASE) {
        Ok(rt) => programs[0].items.extend(rt.items),
        Err(ds) => eprintln!(
            "rpc_expand: the incremental SHA-256 did not parse: {}",
            ds.iter().map(|d| d.message.clone()).collect::<Vec<_>>().join("; ")
        ),
    }
}

/// Whether the programs name a path of `crypto_pqc.hl`:
/// `std::crypto::mlkem::…`, `std::crypto::mldsa::…` or
/// `std::crypto::Profile`.
fn mentions_pqc(programs: &[&mut Program]) -> bool {
    spells(programs, &|w| w[1] == "std" && w[2] == "crypto" && matches!(w[3], "mlkem" | "mldsa" | "Profile"))
}

/// ML-KEM, ML-DSA and the profile, once, for a program that names one of
/// them (`hale_stdlib::PQC_SOURCE`): a program that uses none carries none
/// of it.
fn inject_pqc(programs: &mut [&mut Program]) {
    let have = programs.iter().any(|p| {
        p.items.iter().any(|d| matches!(d, TopDecl::Locus(l) if l.name.name == "__StdCryptoMlkemDecapsKey"))
    });
    if have || programs.is_empty() {
        return;
    }
    match parse_source_at(hale_stdlib::PQC_SOURCE, PQC_BASE) {
        Ok(rt) => programs[0].items.extend(rt.items),
        Err(ds) => eprintln!(
            "rpc_expand: std::crypto's post-quantum half did not parse: {}",
            ds.iter().map(|d| d.message.clone()).collect::<Vec<_>>().join("; ")
        ),
    }
}

/// Whether the programs name a path of `crypto_slhdsa.hl`:
/// `std::crypto::slhdsa::…`.
fn mentions_slhdsa(programs: &[&mut Program]) -> bool {
    spells(programs, &|w| w[1] == "std" && w[2] == "crypto" && w[3] == "slhdsa")
}

/// SLH-DSA, once, for a program that names it
/// (`hale_stdlib::SLHDSA_SOURCE`): a program that uses none carries none
/// of it.
fn inject_slhdsa(programs: &mut [&mut Program]) {
    let have = programs.iter().any(|p| {
        p.items.iter().any(|d| matches!(d, TopDecl::Locus(l) if l.name.name == "__StdCryptoSlhdsaSigningKey"))
    });
    if have || programs.is_empty() {
        return;
    }
    match parse_source_at(hale_stdlib::SLHDSA_SOURCE, SLHDSA_BASE) {
        Ok(rt) => programs[0].items.extend(rt.items),
        Err(ds) => eprintln!(
            "rpc_expand: std::crypto::slhdsa did not parse: {}",
            ds.iter().map(|d| d.message.clone()).collect::<Vec<_>>().join("; ")
        ),
    }
}

/// Whether the programs name `std::crypto::hybrid::…`.
fn mentions_hybrid(programs: &[&mut Program]) -> bool {
    spells(programs, &|w| w[1] == "std" && w[2] == "crypto" && w[3] == "hybrid")
}

/// `std::crypto::aead::xchacha20poly1305::derive_key_mlkem` (GH #2443).
fn mentions_derive_key_mlkem(programs: &[&mut Program]) -> bool {
    spells(programs, &|w| w[2] == "xchacha20poly1305" && w[3] == "derive_key_mlkem")
}

/// spec/crypto.md's hybrids, once, for a program that names them
/// (`hale_stdlib::HYBRID_SOURCE`).
fn inject_hybrid(programs: &mut [&mut Program]) {
    let have = programs.iter().any(|p| {
        p.items
            .iter()
            .any(|d| matches!(d, TopDecl::Locus(l) if l.name.name == "__StdCryptoHybridX25519Mlkem768DecapsKey"))
    });
    if have || programs.is_empty() {
        return;
    }
    match parse_source_at(hale_stdlib::HYBRID_SOURCE, HYBRID_BASE) {
        Ok(rt) => programs[0].items.extend(rt.items),
        Err(ds) => eprintln!(
            "rpc_expand: std::crypto's hybrids did not parse: {}",
            ds.iter().map(|d| d.message.clone()).collect::<Vec<_>>().join("; ")
        ),
    }
}

/// Whether the programs name `std::crypto::lms::…`.
fn mentions_lms(programs: &[&mut Program]) -> bool {
    spells(programs, &|w| w[1] == "std" && w[2] == "crypto" && w[3] == "lms")
}

/// LMS and HSS verification, once, for a program that names it
/// (`hale_stdlib::LMS_SOURCE`).
fn inject_lms(programs: &mut [&mut Program]) {
    let have = programs
        .iter()
        .any(|p| p.items.iter().any(|d| matches!(d, TopDecl::Fn(f) if f.name.name == "__std_crypto_lms_verify")));
    if have || programs.is_empty() {
        return;
    }
    match parse_source_at(hale_stdlib::LMS_SOURCE, LMS_BASE) {
        Ok(rt) => programs[0].items.extend(rt.items),
        Err(ds) => eprintln!(
            "rpc_expand: std::crypto::lms did not parse: {}",
            ds.iter().map(|d| d.message.clone()).collect::<Vec<_>>().join("; ")
        ),
    }
}

/// The names under `std::crypto` that `crypto_monocypher.hl` declares or
/// opens: its two namespaces and its functions and locus at the top.
const MONOCYPHER_NAMES: &[&str] = &[
    "aead",
    "x25519",
    "argon2id",
    "argon2id_with",
    "blake2b",
    "blake2b_keyed",
    "constant_time_eq",
    "hkdf_sha256",
    "hkdf_sha256_expand",
    "hkdf_sha256_extract",
    "SharedSecret",
];

/// Whether the programs name a path of `crypto_monocypher.hl`:
/// `std::crypto::aead::…`, `std::crypto::x25519::…` or one of its
/// functions or loci under `std::crypto`.
fn mentions_monocypher(programs: &[&mut Program]) -> bool {
    spells(programs, &|w| w[1] == "std" && w[2] == "crypto" && MONOCYPHER_NAMES.contains(&w[3]))
}

/// spec/crypto.md's AEAD, BLAKE2b, key derivations and X25519, once, for a
/// program that names one of them (`hale_stdlib::MONOCYPHER_SOURCE`): a
/// program that uses none carries none of it.
fn inject_monocypher(programs: &mut [&mut Program]) {
    let have = programs
        .iter()
        .any(|p| p.items.iter().any(|d| matches!(d, TopDecl::Locus(l) if l.name.name == "__StdCryptoSharedSecret")));
    if have || programs.is_empty() {
        return;
    }
    match parse_source_at(hale_stdlib::MONOCYPHER_SOURCE, MONOCYPHER_BASE) {
        Ok(rt) => programs[0].items.extend(rt.items),
        Err(ds) => eprintln!(
            "rpc_expand: spec/crypto.md's primitives did not parse: {}",
            ds.iter().map(|d| d.message.clone()).collect::<Vec<_>>().join("; ")
        ),
    }
}

/// Whether the programs name `std::crypto::aead::xchacha20poly1305::
/// credential_key`, the one path of `crypto_credential_key.hl`.
fn mentions_credential_key(programs: &[&mut Program]) -> bool {
    spells(programs, &|w| w[0] == "crypto" && w[1] == "aead" && w[2] == "xchacha20poly1305" && w[3] == "credential_key")
}

/// `xchacha20poly1305::credential_key`, once, for a program that names it
/// (`hale_stdlib::CREDENTIAL_KEY_SOURCE`); it stands on
/// `crypto_monocypher.hl`, appended with it.
fn inject_credential_key(programs: &mut [&mut Program]) {
    let have = programs.iter().any(|p| {
        p.items
            .iter()
            .any(|d| matches!(d, TopDecl::Fn(f) if f.name.name == "__std_crypto_xchacha20poly1305_credential_key"))
    });
    if have || programs.is_empty() {
        return;
    }
    match parse_source_at(hale_stdlib::CREDENTIAL_KEY_SOURCE, CREDENTIAL_KEY_BASE) {
        Ok(rt) => programs[0].items.extend(rt.items),
        Err(ds) => eprintln!(
            "rpc_expand: std::crypto's credential_key did not parse: {}",
            ds.iter().map(|d| d.message.clone()).collect::<Vec<_>>().join("; ")
        ),
    }
}

/// The names under `std::io::tls` that `io_tls.hl` declares.
const IO_TLS_NAMES: &[&str] = &[
    "Options",
    "ServerOptions",
    "alpn_selected",
    "connect_with",
    "connect_within_with",
    "peer_cert_sha256",
    "upgrade_with",
];

/// Whether the programs name a path of `io_tls.hl`.
fn mentions_io_tls(programs: &[&mut Program]) -> bool {
    spells(programs, &names_io_tls)
}

fn names_io_tls(w: &[&str; 4]) -> bool {
    w[0] == "std" && w[1] == "io" && w[2] == "tls" && IO_TLS_NAMES.contains(&w[3])
}

/// Whether a declaration names a path of `io_tls.hl` itself, so the file
/// is appended because it, or another declaration that names one, is (the
/// substrate appends it as well: [`item_names_tcp_serve`]).
pub fn item_names_io_tls(item: &TopDecl) -> bool {
    item_spells(item, &names_io_tls)
}

/// `std::io::tls::Options` and the calls that take one, once, for a program
/// that names one of them (`hale_stdlib::IO_TLS_SOURCE`), or that carries
/// the TCP connection substrate, whose consumers take a
/// `std::io::tls::ServerOptions` (`inject_tcp_serve`): a program that
/// connects with the defaults carries none of it.
fn inject_io_tls(programs: &mut [&mut Program]) {
    let have = programs
        .iter()
        .any(|p| p.items.iter().any(|d| matches!(d, TopDecl::Type(t) if t.name.name == "__StdIoTlsOptions")));
    if have || programs.is_empty() {
        return;
    }
    match parse_source_at(hale_stdlib::IO_TLS_SOURCE, IO_TLS_BASE) {
        Ok(rt) => programs[0].items.extend(rt.items),
        Err(ds) => eprintln!(
            "rpc_expand: std::io::tls's options did not parse: {}",
            ds.iter().map(|d| d.message.clone()).collect::<Vec<_>>().join("; ")
        ),
    }
}

/// Whether the programs name `std::io::tcp::Listener`.
fn mentions_tcp_listener(programs: &[&mut Program]) -> bool {
    spells(programs, &|w| w[0] == "std" && w[1] == "io" && w[2] == "tcp" && w[3] == "Listener")
}

/// `std::io::tcp::Listener`, once, for a program that names it
/// (`hale_stdlib::TCP_LISTENER_SOURCE`): built on the substrate of
/// [`inject_tcp_serve`], which is injected first.
fn inject_tcp_listener(programs: &mut [&mut Program]) {
    let have = programs
        .iter()
        .any(|p| p.items.iter().any(|d| matches!(d, TopDecl::Locus(l) if l.name.name == "__StdIoTcpListener")));
    if have || programs.is_empty() {
        return;
    }
    match parse_source_at(hale_stdlib::TCP_LISTENER_SOURCE, TCP_LISTENER_BASE) {
        Ok(rt) => programs[0].items.extend(rt.items),
        Err(ds) => eprintln!(
            "rpc_expand: the TCP Listener did not parse: {}",
            ds.iter().map(|d| d.message.clone()).collect::<Vec<_>>().join("; ")
        ),
    }
}

/// The surface `alias::name` names: the block the import table's row for
/// `alias::api:name` identifies. A surface keeps its name through the
/// mangler (it is the description's), so its row lives in the surfaces'
/// own namespace (`mangle::API_KEY`), apart from a same-named locus or type
/// of the seed, and maps to the identity the loader stamps on the block
/// (`ApiDecl::origin`, `mangle::api_origin`). The row is the provenance: a
/// block of another seed, the importer's own among them, has another
/// origin or none, so the alias never reaches it.
pub(crate) fn imported_surface(programs: &[&Program], renames: &[(Vec<String>, String)], alias: &str, name: &str) -> Option<String> {
    let key = format!("{}{name}", crate::mangle::API_KEY);
    let (_, origin) = renames.iter().find(|(path, _)| path.len() == 2 && path[0] == alias && path[1] == key)?;
    programs.iter().flat_map(|p| p.items.iter()).find_map(|d| match d {
        TopDecl::Api(a) if a.name.name == name && a.origin.as_ref() == Some(origin) => Some(a.name.name.clone()),
        _ => None,
    })
}

/// A serve site whose surface is written `alias::Name`, for a surface the
/// imported seed `alias` declares, names the surface as declared (`Name`),
/// so every reader of the site (the serve-site laws, this pass, the
/// description) reads one spelling. No rename pass reaches it: the surface
/// argument is a value-position path. A path that names no surface of the
/// aliased seed is left as written, for the laws to refuse in the author's
/// spelling.
fn resolve_imported_surfaces(programs: &mut [&mut Program], renames: &[(Vec<String>, String)]) {
    let mut resolved: BTreeMap<(String, String), String> = BTreeMap::new();
    {
        let ro: Vec<&Program> = programs.iter().map(|p| &**p).collect();
        for p in &ro {
            for d in p.items.iter() {
                let TopDecl::Locus(l) = d else { continue };
                for (_, site) in crate::surfaces::locus_serve_sites(l) {
                    let Expr::Path(qn) = site.surface else { continue };
                    let [alias, name] = qn.segments.as_slice() else { continue };
                    if let Some(s) = imported_surface(&ro, renames, &alias.name, &name.name) {
                        resolved.insert((alias.name.clone(), name.name.clone()), s);
                    }
                }
            }
        }
    }
    if resolved.is_empty() {
        return;
    }
    let mut rewrite = |e: &mut Expr| {
        let Expr::Path(qn) = e else { return };
        let [alias, name] = qn.segments.as_slice() else { return };
        if let Some(s) = resolved.get(&(alias.name.clone(), name.name.clone())) {
            *e = Expr::Ident(Ident { name: s.clone(), span: qn.span, id: hale_syntax::ast::NodeId::NONE });
        }
    };
    for p in programs.iter_mut() {
        p.items.iter_mut().for_each(|d| {
            let TopDecl::Locus(l) = d else { return };
            for m in &mut l.members {
                if let LocusMember::Params(pb) = m {
                    for p in &mut pb.params {
                        if let ParamInit::Value(e) = &mut p.init {
                            crate::surfaces::serve_surface_mut(e, &mut rewrite);
                        }
                    }
                }
            }
        });
    }
}

/// An exposure param is typed `api::Exposure` as its author writes it, the
/// runtime's `std::api::Exposure`: spelled so here, whether or not the site
/// is built, so a site the laws refuse is refused for what it is.
fn type_exposure_params(programs: &mut [&mut Program]) {
    for p in programs.iter_mut() {
        p.items.iter_mut().for_each(|d| {
            let TopDecl::Locus(l) = d else { return };
            for m in &mut l.members {
                let LocusMember::Params(pb) = m else { continue };
                for p in &mut pb.params {
                    if crate::surfaces::param_serve_site(p).is_none() {
                        continue;
                    }
                    if let Some(TypeExpr::Named { path, .. }) = &mut p.ty {
                        let short = path.segments.len() == 2 && path.segments[0].name == "api" && path.segments[1].name == "Exposure";
                        if short {
                            let sp = path.segments[0].span;
                            path.segments.insert(0, Ident::new("std", sp));
                        }
                    }
                }
            }
        });
    }
}

/// Run the pass over a bundle's programs.
pub fn expand(
    programs: &mut [&mut Program],
    renames: &[(Vec<String>, String)],
    default_surface: &str,
) -> Vec<Expansion> {
    resolve_imported_surfaces(programs, renames);
    type_exposure_params(programs);
    expose_api_codecs(programs, renames);
    if mentions_tcp_serve(programs) {
        inject_tcp_serve(programs);
    }
    if mentions_tcp_listener(programs) {
        inject_tcp_listener(programs);
    }
    if mentions_http_read(programs) {
        inject_http_read(programs);
    }
    if mentions_sha256(programs) {
        inject_sha256(programs);
    }
    if mentions_pqc(programs) {
        inject_pqc(programs);
    }
    if mentions_monocypher(programs) {
        inject_monocypher(programs);
    }
    if mentions_credential_key(programs) {
        inject_monocypher(programs);
        inject_credential_key(programs);
    }
    if mentions_slhdsa(programs) {
        inject_slhdsa(programs);
    }
    // the hybrids stand on both families' primitives and answer
    // `crypto_monocypher.hl`'s sealed shared secret
    if mentions_hybrid(programs) {
        inject_pqc(programs);
        inject_monocypher(programs);
        inject_hybrid(programs);
    }
    // GH #2443: the bridge from an ML-KEM secret into the AEAD names both
    // families' sealed types, so it is the hybrid unit's, loaded with both
    if mentions_derive_key_mlkem(programs) {
        inject_pqc(programs);
        inject_monocypher(programs);
        inject_hybrid(programs);
    }
    if mentions_lms(programs) {
        inject_lms(programs);
    }
    if mentions_io_tls(programs) {
        inject_io_tls(programs);
    }
    let hubs = crate::hub_expand::declares_a_hub(programs);
    if !mentions_runtime(programs) && !hubs {
        return Vec::new();
    }
    inject_runtime(programs);
    inject_topics(programs);
    // the runtime's socket listeners (`http::Rpc`, `mcp::Rpc`, `unix::Rpc`)
    // are listeners of the TCP connection substrate: the runtime carries it
    inject_tcp_serve(programs);
    if mentions_h2(programs) {
        inject_h2(programs);
    }
    if mentions_grpc(programs) {
        inject_grpc(programs);
    }
    let mut hub_rows: Vec<crate::hub_expand::HubExpansion> = Vec::new();
    if hubs {
        inject_hub(programs);
        hub_rows = crate::hub_expand::expand(programs);
    }
    // ---- the immutable phase: rows, digests, sites ----
    struct Plan {
        site: Site,
        rows: Vec<Row>,
        digest: u64,
        slots: Vec<String>,
        /// per slot: the instance's field of the serving locus.
        fields: Vec<String>,
        principals: Option<Expr>,
        roles: Option<Expr>,
        expiring: bool,
        revised: bool,
        /// served over `grpc::Rpc`: its rows get protobuf codecs beside the JSON ones.
        grpc: bool,
        /// a gRPC exposure's descriptors for server reflection (see `grpc_files`).
        files: String,
        /// an `http::Rest` exposure's route table (`rest_routes::table`).
        routes: String,
        /// an `http::Rest` exposure's `fallback:`, the handler its listener's
        /// connections give a request no row's path matches.
        fallback: Option<Expr>,
        /// an `http::Rest` exposure's `hubs:` (GH #1780): each mounted hub's
        /// path and number, and its streams, which the exposure describes.
        mounts: Vec<(String, i64)>,
        /// for a holder below main, its mounts per chain (`site.chains`)
        chain_mounts: Vec<Vec<(String, i64)>>,
        mounted_streams: Vec<crate::hub_expand::DescribedStream>,
    }
    let mut plans: Vec<Plan> = Vec::new();
    let confer;
    let convs;
    let all_names: BTreeSet<String>;
    let all_builtins;
    let pb_names: BTreeSet<String>;
    let pb_builtins;
    {
        let ro: Vec<&Program> = programs.iter().map(|p| &**p).collect();
        let slices: Vec<&[TopDecl]> = ro.iter().map(|p| p.items.as_slice()).collect();
        let shapes = Shapes::of_all(&slices);
        confer = conferring(&ro);
        convs = hale_syntax::json_gen::scalar_convs(&ro);
        let mut names = BTreeSet::new();
        let mut builtins = BTreeMap::new();
        let mut names_pb = BTreeSet::new();
        let mut builtins_pb = BTreeMap::new();
        let schemas = crate::surfaces::Schemas::of(&ro);
        let mut loci: BTreeMap<&str, &LocusDecl> = BTreeMap::new();
        for p in &ro {
            for d in p.items.iter() {
                if let TopDecl::Locus(l) = d {
                    loci.insert(l.name.name.as_str(), l);
                }
            }
        }
        let mut seen_names: BTreeSet<String> = BTreeSet::new();
        for (pi, p) in ro.iter().enumerate() {
            for d in p.items.iter() {
                let TopDecl::Locus(l) = d else { continue };
                for (param, site) in crate::surfaces::locus_serve_sites(l) {
                    let surface = match site.surface {
                        Expr::Ident(i) => i.name.clone(),
                        Expr::Path(qn) => qn.segments.iter().map(|s| s.name.as_str()).collect::<Vec<_>>().join("::"),
                        _ => continue,
                    };
                    let Some(Expr::Literal(Literal::String(name), _)) = site.option("as") else { continue };
                    let Some(Expr::Literal(Literal::Int(bound), _)) = site.option("bound") else { continue };
                    let intra = matches!(site.transport, Some(Expr::Struct { path, .. }) if is_intra_rpc(path));
                    // `wait` is the in-process transport's alone (GH #2534)
                    let wait_full = intra && matches!(site.option("on_full"), Some(Expr::Ident(i)) if i.name == "wait");
                    if !wait_full && !matches!(site.option("on_full"), Some(Expr::Ident(i)) if i.name == "refuse") {
                        continue;
                    }
                    let Some(transport) = site.transport else { continue };
                    // a transport the pass can build: a locus the program or
                    // the standard library declares, or an instance the
                    // serving locus holds (`http::Rpc` and the socket
                    // transports follow in R2b and R3)
                    let buildable = match transport {
                        Expr::Struct { path, .. } => {
                            let segs: Vec<&str> = path.segments.iter().map(|s| s.name.as_str()).collect();
                            segs.first() == Some(&"std") || is_unix_rpc(path) || is_http_rpc(path) || is_mcp_rpc(path) || is_grpc_rpc(path) || is_intra_rpc(path) || loci.contains_key(segs.join("::").as_str())
                        }
                        e => crate::surfaces::self_field(e).is_some(),
                    };
                    if !buildable {
                        continue;
                    }
                    // the exposure is named once; a second site of the name is the law's
                    if !seen_names.insert(name.clone()) {
                        continue;
                    }
                    // built already (the sequence runs again over its own output)
                    if param.serve.is_some() {
                        continue;
                    }
                    // the param is the exposure: typed as one, or the law says so
                    let typed = match &param.ty {
                        None => true,
                        Some(TypeExpr::Named { path, .. }) => {
                            let segs: Vec<&str> = path.segments.iter().map(|s| s.name.as_str()).collect();
                            segs == ["std", "api", "Exposure"]
                        }
                        Some(_) => false,
                    };
                    if !typed {
                        continue;
                    }
                    let rows = rows_of_surface(&ro, &surface, renames, default_surface);
                    if rows.is_empty() {
                        continue;
                    }
                    // the receivers: each locus type the rows name, once, in
                    // the order the rows were written
                    let mut by_written: Vec<&Row> = rows.iter().collect();
                    by_written.sort_by_key(|r| r.written_at);
                    let mut slots: Vec<String> = Vec::new();
                    for r in by_written {
                        if !slots.contains(&r.locus) {
                            slots.push(r.locus.clone());
                        }
                    }
                    // past the runtime's slots: the law refuses the site
                    // (`surfaces::serve_laws`), at its `receivers:`
                    if slots.len() > MAX_RECEIVERS {
                        continue;
                    }
                    let params = crate::surfaces::param_types(l);
                    let mut fields: Vec<String> = Vec::new();
                    let mut ok = true;
                    let literal_param = |f: &str| {
                        l.members.iter().any(|m| {
                            matches!(m, LocusMember::Params(pb) if pb.params.iter().any(|p|
                                p.name.name == f && matches!(&p.init, ParamInit::Value(Expr::Struct { .. }))))
                        })
                    };
                    // GH #2534: a list of receivers of one type (over the
                    // in-process transport alone; the law refuses it over any
                    // other) takes a slot per receiver, in the list's order
                    let is_intra = site.transport.is_some_and(|t| matches!(t, Expr::Struct { path, .. } if is_intra_rpc(path)));
                    let mut typed: Vec<String> = Vec::new();
                    for ty in &slots {
                        let bound_here = site.receivers().iter().find(|i| crate::surfaces::binds_type(i, ty, &params));
                        if let Some(Expr::Array(items, _)) = bound_here.map(|i| &i.value) {
                            let listed: Vec<Option<&str>> = items.iter().map(crate::surfaces::self_field).collect();
                            let of_ty = |f: &str| params.get(f).is_some_and(|t| t == ty);
                            if items.is_empty()
                                || !is_intra
                                || listed.iter().any(|f| !f.is_some_and(|f| literal_param(f) && of_ty(f)))
                            {
                                ok = false;
                                break;
                            }
                            for f in listed.into_iter().flatten() {
                                fields.push(f.to_string());
                                typed.push(ty.clone());
                            }
                            continue;
                        }
                        typed.push(ty.clone());
                        let field = match bound_here {
                            Some(i) => crate::surfaces::self_field(&i.value).map(str::to_string),
                            None => {
                                let holders: Vec<&String> =
                                    params.iter().filter(|(_, t)| t.as_str() == ty).map(|(n, _)| n).collect();
                                match holders.as_slice() {
                                    [one] => Some((*one).clone()),
                                    _ => None,
                                }
                            }
                        };
                        // the instance is a param of the serving locus built
                        // by a literal: the number rides in the literal
                        let literal = field.as_ref().is_some_and(|f| {
                            l.members.iter().any(|m| {
                                matches!(m, LocusMember::Params(pb) if pb.params.iter().any(|p|
                                    p.name.name == *f && matches!(&p.init, ParamInit::Value(Expr::Struct { .. }))))
                            })
                        });
                        match field {
                            Some(f) if literal => fields.push(f),
                            _ => {
                                ok = false;
                                break;
                            }
                        }
                    }
                    if !ok || typed.len() > MAX_RECEIVERS || {
                        let mut seen = BTreeSet::new();
                        !fields.iter().all(|f| seen.insert(f.as_str()))
                    } {
                        continue;
                    }
                    let slots = typed;
                    // the exposure is born after the receivers it binds: each
                    // is a param declared before it (the law reports one after)
                    let order: Vec<&str> = params_in_order(l).into_iter().map(|(p, _)| p.name.name.as_str()).collect();
                    let at = |f: &str| order.iter().position(|p| *p == f);
                    let me = at(&param.name.name);
                    if fields.iter().any(|f| at(f) >= me) {
                        continue;
                    }
                    // a socket's listener is the main locus's: a holder that is
                    // not one is held by exactly one chain of params from each
                    // main locus that holds it, its address readable there
                    let mut chains: Vec<(Chain, Expr)> = Vec::new();
                    if !l.is_main && has_listener(l, Some(transport)) {
                        let found = holder_chains(&loci, &l.name.name);
                        let mains: BTreeSet<&str> = found.iter().map(|c| c.main.as_str()).collect();
                        let once = mains.len() == found.len()
                            && found.iter().all(|c| {
                                loci.get(c.main.as_str())
                                    .and_then(|m| placement_entry(m, &c.fields[0].1))
                                    .is_none_or(|e| entry_replicas(e) <= 1)
                            });
                        if found.is_empty() || !once {
                            continue;
                        }
                        let Some(addr) = listener_address(l, Some(transport)) else { continue };
                        let mut ok = true;
                        for c in found {
                            match address_for_main(&c, &addr) {
                                Ok(a) => chains.push((c, a)),
                                Err(_) => ok = false,
                            }
                        }
                        if !ok {
                            continue;
                        }
                    }
                    // the sources: the transport literal's fields, or the
                    // literal of the param the transport names
                    let source_of = |field: &str| -> Option<Expr> {
                        let lit: Option<&Expr> = match transport {
                            Expr::Struct { .. } => Some(transport),
                            e => crate::surfaces::self_field(e).and_then(|f| {
                                l.members.iter().find_map(|m| match m {
                                    LocusMember::Params(pb) => pb.params.iter().find_map(|p| {
                                        (p.name.name == f).then_some(match &p.init {
                                            ParamInit::Value(v) => Some(v),
                                            _ => None,
                                        })
                                    }),
                                    _ => None,
                                })
                                .flatten()
                            }),
                        };
                        match lit {
                            Some(Expr::Struct { inits, .. }) => inits.iter().find(|i| i.name.name == field).map(|i| fresh(&i.value)),
                            _ => None,
                        }
                    };
                    let principals = source_of("principals");
                    let roles = source_of("roles");
                    let has_fn = |src: &Option<Expr>, want: &str| -> bool {
                        let Some(e) = src else { return false };
                        let ty = match e {
                            Expr::Struct { path, .. } => path.segments.iter().map(|s| s.name.as_str()).collect::<Vec<_>>().join("::"),
                            e => match crate::surfaces::self_field(e).and_then(|f| locus_param_ty(l, f)) {
                                Some(t) => t,
                                None => return false,
                            },
                        };
                        loci.get(ty.as_str()).is_some_and(|d| {
                            d.members.iter().any(|m| matches!(m, LocusMember::Fn(f) if f.name.name == want))
                        })
                    };
                    let expiring = has_fn(&principals, "expiry");
                    let revised = has_fn(&roles, "grants");
                    let digest = digest_of(&shapes, &rows);
                    let grpc = is_grpc_site(l, Some(transport));
                    for r in &rows {
                        for te in r.request.iter().chain(r.response.iter()).chain(r.error.iter().filter(|_| !r.server_error)) {
                            struct_closure(&shapes, te, &mut names, &mut builtins);
                            if grpc {
                                struct_closure(&shapes, te, &mut names_pb, &mut builtins_pb);
                            }
                        }
                    }
                    let files = if grpc { grpc_files(&rows, &schemas, &surface, digest) } else { String::new() };
                    let routes = if site_literal_is(l, Some(transport), is_http_rest) {
                        let entries: Vec<crate::rest_routes::Entry<'_>> = rows
                            .iter()
                            .map(|r| crate::rest_routes::Entry { member: &r.member, route: r.route.as_ref(), request: r.request.as_ref() })
                            .collect();
                        crate::rest_routes::table(&shapes, &entries)
                    } else {
                        String::new()
                    };
                    // the hubs it mounts: each a hub of the main locus the
                    // hub expansion built (the laws refuse any other), this
                    // one's, or for a holder below main (GH #1818) the one
                    // each chain's constructions pass down to the param the
                    // mount names, per chain (each chain is a listener)
                    let mut mounts: Vec<(String, i64)> = Vec::new();
                    let mut chain_mounts: Vec<Vec<(String, i64)>> = Vec::new();
                    let mut mounted_streams = Vec::new();
                    if !routes.is_empty() {
                        if let Some(Ok(ms)) = source_of("hubs").map(|e| mounts_of(&e)) {
                            let mut table = |main: &str, hub_of: &dyn Fn(&str) -> Option<String>, streams: bool| {
                                let mut out: Vec<(String, i64)> = Vec::new();
                                for m in &ms {
                                    let Some(field) = hub_of(&m.field) else { continue };
                                    let Some(h) = hub_rows.iter().find(|h| h.mounted && h.locus == main && h.param == field)
                                    else {
                                        continue;
                                    };
                                    if out.iter().any(|(p, id)| *p == m.path || *id == h.id) {
                                        continue;
                                    }
                                    out.push((m.path.clone(), h.id));
                                    if streams {
                                        mounted_streams.extend(h.streams.iter().cloned());
                                    }
                                }
                                out
                            };
                            if l.is_main {
                                mounts = table(&l.name.name, &|f| Some(f.to_string()), true);
                            } else {
                                for (i, (c, _)) in chains.iter().enumerate() {
                                    chain_mounts.push(table(&c.main, &|f| passed_from_main(&loci, c, f), i == 0));
                                }
                            }
                        }
                    }
                    plans.push(Plan {
                        site: Site {
                            program: pi,
                            serving: l.name.name.clone(),
                            param: param.name.name.clone(),
                            surface,
                            transport: Some(fresh(transport)),
                            name: name.clone(),
                            bound: *bound,
                            wait_full,
                            chains,
                        },
                        rows,
                        digest,
                        slots,
                        fields,
                        principals,
                        roles,
                        expiring,
                        revised,
                        grpc,
                        files,
                        fallback: if routes.is_empty() { None } else { source_of("fallback") },
                        routes,
                        mounts,
                        chain_mounts,
                        mounted_streams,
                    });
                }
            }
        }
        all_names = names;
        all_builtins = builtins;
        pb_names = names_pb;
        pb_builtins = builtins_pb;
    }
    if plans.is_empty() {
        return Vec::new();
    }

    // ---- the codecs of what the rows carry ----
    {
        let names: Vec<String> = all_names.iter().cloned().collect();
        let first = plans[0].site.program;
        let builtins: Vec<(String, Vec<(String, hale_syntax::ast::PrimType)>)> =
            all_builtins.iter().map(|(n, f)| (n.clone(), f.clone())).collect();
        hale_syntax::json_gen::generate_rpc_codecs(programs, first, &names, &builtins);
        // a gRPC exposure's rows are also carried as protobuf
        if plans.iter().any(|p| p.grpc) {
            let names: Vec<String> = pb_names.iter().cloned().collect();
            let builtins: Vec<(String, Vec<(String, hale_syntax::ast::PrimType)>)> =
                pb_builtins.iter().map(|(n, f)| (n.clone(), f.clone())).collect();
            hale_syntax::json_gen::generate_rpc_pb_codecs(programs, first, &names, &builtins);
        }
    }

    // ---- per exposure ----
    // GH #2534: the holders the main locus holds more than once
    let instanced: BTreeMap<String, Vec<String>> = {
        let ro: Vec<&Program> = programs.iter().map(|p| &**p).collect();
        instanced_holders(&ro, renames)
    };
    let mut out: Vec<Expansion> = Vec::new();
    let mut generated = String::new();
    let mut bindings: BTreeMap<String, Vec<Binding>> = BTreeMap::new();
    let ro_snapshot: Vec<Program> = programs.iter().map(|p| (**p).clone()).collect();
    let ro_refs: Vec<&Program> = ro_snapshot.iter().collect();
    let slices: Vec<&[TopDecl]> = ro_refs.iter().map(|p| p.items.as_slice()).collect();
    let shapes = Shapes::of_all(&slices);
    let codec = Codec { shapes: &shapes, convs: &convs };
    let schemas = crate::surfaces::Schemas::of(&ro_refs);
    let pb = PbCodec { shapes: &shapes, convs: &convs, schemas: &schemas, surface: "" };
    for (i, plan) in plans.iter().enumerate() {
        let id = i as i64 + 1;
        let site = &plan.site;
        let pb = PbCodec { surface: &site.surface, ..pb };
        generated.push_str(&surface_src(
            id,
            &plan.rows,
            &plan.mounted_streams,
            &plan.slots,
            &confer,
            &codec,
            plan.grpc.then_some(&pb),
            &schemas,
        ));
        for (slot, ty) in plan.slots.iter().enumerate() {
            // a list of receivers of one type is one binding, at its first slot
            if plan.slots[..slot].contains(ty) {
                continue;
            }
            let width = plan.slots.iter().filter(|t| *t == ty).count();
            let members: Vec<(usize, &Row)> = plan
                .rows
                .iter()
                .enumerate()
                .filter(|(_, r)| &r.locus == ty)
                .collect();
            bindings.entry(ty.clone()).or_default().push(Binding {
                exposure: id,
                slot,
                width,
                instanced: instanced.contains_key(&site.serving)
                    && site.transport.as_ref().is_some_and(|t| matches!(t, Expr::Struct { path, .. } if is_intra_rpc(path)))
                    && id < 1000,
                members: members.iter().map(|(m, r)| (*m, (*r).clone())).collect(),
                grpc: plan.grpc,
                surface: site.surface.clone(),
            });
        }
        out.push(Expansion {
            id,
            name: site.name.clone(),
            surface: site.surface.clone(),
            digest: plan.digest,
            serving: site.serving.clone(),
            param: site.param.clone(),
        });
    }

    // ---- the REST fallback's server, for a program that gives one ----
    if plans.iter().any(|p| p.fallback.is_some()) {
        inject_rest_fallback(programs);
    }

    // ---- mutate: the holders ----
    // the main loci a listener was added to, each with the exposures (by
    // their path from it) a main that writes no `run()` serves until stopped
    let mut waits: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for (i, plan) in plans.iter().enumerate() {
        let id = i as i64 + 1;
        let site = &plan.site;
        let exposure = out[i].clone();
        let program = &mut *programs[site.program];
        let Some(l) = find_locus_mut(&mut program.items, &site.serving) else { continue };
        let span = l.name.span;
        let transport = site.transport.as_ref();
        let unix_path = unix_path_of(l, transport);
        let http_bind = if unix_path.is_none() { http_bind_of(l, transport) } else { None };
        let grpc = is_grpc_site(l, transport);
        let mcp = is_mcp_site(l, transport);
        let is_main = l.is_main;
        // GH #2534: one exposure per instance of a holder the main locus
        // holds more than once, numbered and named by the instance
        let instanced = instanced.contains_key(&site.serving)
            && transport.is_some_and(|t| matches!(t, Expr::Struct { path, .. } if is_intra_rpc(path)))
            && id < 1000;
        if instanced {
            let src = format!(
                "locus __Tmp {{ params {{ __rpc_inst_{id}: Int = 0; __rpc_path_{id}: String = \"\"; }} }}\n"
            );
            let added: Vec<ParamDecl> = parse_members(&src)
                .into_iter()
                .filter_map(|m| match m {
                    LocusMember::Params(pb) => Some(pb.params),
                    _ => None,
                })
                .flatten()
                .collect();
            if let Some(LocusMember::Params(pb)) = l.members.iter_mut().find(|m| matches!(m, LocusMember::Params(_))) {
                for (k, a) in added.into_iter().enumerate() {
                    if !pb.params.iter().any(|p| p.name.name == a.name.name) {
                        pb.params.insert(k, a);
                    }
                }
            }
        }
        // A TCP listener the compiler adds (over http / mcp / grpc) states
        // the address it was bound to, its name, `host:<bound port>`, so a
        // `bind:` of port 0 is described by the port the kernel gave it. The
        // main locus's own exposure reads it off its listener, born before
        // it. A holder below main is built before its listener (the listener
        // reads the address off the holder as built), so its exposure starts
        // from the `bind:` as written and is told the bound name by its
        // transport when the listener first asks for it (`RpcEvent` kind 7).
        // A Unix path is bound as written.
        let kind = if grpc { "g" } else { "h" };
        let bound_listener =
            (http_bind.is_some() && is_main).then(|| format!(", address: std::str::clone(self.__rpc_{kind}_{id}.listener)"));
        // the exposure: the param as declared, its init the exposure it builds
        let src = format!(
            "main locus __Tmp {{ params {{ {param}: std::api::Exposure = {literal} {{ id: {id_expr}, name: {name}, surface: {surface}, digest: {digest}, bound: {bound}, rows: __RpcSurface_{id} {{ }}{address} }}; }} }}\n",
            // an instance's exposure: its own number, and its path for a name
            id_expr = if instanced { format!("{id} + 1000 * self.__rpc_inst_{id}") } else { id.to_string() },
            // GH #2534: an in-process exposure the main locus holds is placed
            // by a row (its receivers', below), so its literal names the
            // runtime's locus, which the placement table resolves
            literal = if is_main && transport.is_some_and(|t| matches!(t, Expr::Struct { path, .. } if is_intra_rpc(path))) {
                "__StdApiExposure"
            } else {
                "std::api::Exposure"
            },
            address = bound_listener.as_deref().unwrap_or(""),
            param = exposure.param,
            id = id,
            name = if instanced { format!("self.__rpc_path_{id} + {}", q(&format!(".{}", site.name))) } else { q(&site.name) },
            surface = q(&site.surface),
            digest = q(&hale_model::surface::digest_text(plan.digest)),
            bound = site.bound,
        );
        let Some(mut generated) = parse_params(&src, id) else { continue };
        if let ParamInit::Value(Expr::Struct { inits, .. }) = &mut generated.init {
            let mut push = |name: &str, value: Expr| {
                inits.push(StructInit { name: Ident::new(name, span), value, span });
            };
            if let Some(t) = transport {
                if matches!(t, Expr::Struct { path, .. } if is_intra_rpc(path)) {
                    // GH #2534: the in-process transport, by its stdlib
                    // path, told the name a client asks it by
                    let mut e = fresh(t);
                    if let Expr::Struct { path, inits, .. } = &mut e {
                        path.segments = ["std", "api", "intra_process", "Rpc"].iter().map(|n| Ident::new(*n, span)).collect();
                        inits.retain(|i| i.name.name != "name");
                        let value = if instanced {
                            Expr::Binary {
                                op: hale_syntax::ast::BinOp::Add,
                                left: Box::new(Expr::Field {
                                    receiver: Box::new(Expr::KwSelf(span)),
                                    name: Ident::new(&format!("__rpc_path_{id}"), span),
                                    span,
                                }),
                                right: Box::new(Expr::Literal(Literal::String(format!(".{}", site.name)), span)),
                                span,
                            }
                        } else {
                            Expr::Literal(Literal::String(site.name.clone()), span)
                        };
                        inits.push(StructInit { name: Ident::new("name", span), value, span });
                    }
                    push("transport", e);
                    if site.wait_full {
                        push("wait_full", Expr::Literal(Literal::Bool(true), span));
                    }
                } else {
                push("transport", as_stdlib_unix(t, id, &site.surface, &plan.files, &plan.routes));
                if bound_listener.is_none() {
                    if let Some(addr) = unix_path.clone().or_else(|| http_bind.clone()) {
                        push("address", addr);
                    }
                }
                }
            }
            if let Some(p) = &plan.principals {
                push("bearer", p.clone());
                if plan.expiring {
                    push("expiring", p.clone());
                    push("has_expiry", Expr::Literal(Literal::Bool(true), span));
                }
            }
            if let Some(r) = &plan.roles {
                push("roles", r.clone());
                if plan.revised {
                    push("revised", r.clone());
                    push("has_revised", Expr::Literal(Literal::Bool(true), span));
                }
            }
        }
        for m in l.members.iter_mut() {
            let LocusMember::Params(pb) = m else { continue };
            for p in pb.params.iter_mut().filter(|p| p.name.name == exposure.param) {
                let ParamInit::Value(call) = std::mem::replace(&mut p.init, generated.init.clone()) else { continue };
                p.serve = Some(Box::new(call));
                p.ty = generated.ty.clone();
            }
        }
        // the listener of a socket transport: a param of the main locus,
        // born after the authored params its address may read and before
        // what serves through it (so it is subscribed when the exposure
        // attaches), on the pool its placement row names
        let listener_for = |bind: Expr, fallback: Option<Expr>, mounts: &[(String, i64)]| -> Option<(ParamDecl, hale_syntax::ast::PlacementEntry)> {
            match (&unix_path, &http_bind) {
                (Some(_), _) => parse_unix_listener(id, bind, span),
                (None, Some(_)) if grpc => parse_grpc_listener(id, bind, span),
                (None, Some(_)) => parse_http_listener(id, bind, mcp, &plan.routes, fallback, mounts, span),
                (None, None) => None,
            }
        };
        let field_of = |lp: &ParamDecl| lp.name.name.clone();
        if is_main {
            if let Some((lp, default_entry)) =
                unix_path.clone().or_else(|| http_bind.clone()).and_then(|b| listener_for(b, plan.fallback.clone(), &plan.mounts))
            {
                let field = field_of(&lp);
                insert_param_before(l, lp, &exposure.param);
                // the exposure's own row places its listener (and the
                // connections it starts); the exposure stays with its
                // holder, beside the sources it calls. A row that cannot
                // host a listener is left for the law to refuse.
                let row = take_listener_row(l, &exposure.param);
                push_placement(l, rename_entry(row, &field).unwrap_or(default_entry), span);
                waits.entry(l.name.name.clone()).or_default().push(exposure.param.clone());
            }
        }
        // GH #2534: an in-process exposure runs with its receivers, on their
        // thread (spec/api.md § The in-process transport). The main locus
        // places each of its params, so an exposure it holds takes its
        // receivers' row; receivers on two threads, or `pinned`, are refused
        // at the check (`surfaces::serve_laws`).
        if is_main && transport.is_some_and(|t| matches!(t, Expr::Struct { path, .. } if is_intra_rpc(path))) {
            if let Some(row) = receivers_row(l, &plan.fields).filter(|_| placement_entry(l, &exposure.param).is_none()) {
                if let Some(row) = rename_entry(Some(row), &exposure.param) {
                    push_placement(l, row, span);
                }
            }
        }
        // a Unix transport the serving locus holds as a param is numbered
        // in the literal that builds it, as one written in the call is
        if let Some(f) = transport.and_then(|t| crate::surfaces::self_field(t)) {
            for m in l.members.iter_mut() {
                if let LocusMember::Params(pb) = m {
                    for p in pb.params.iter_mut().filter(|p| p.name.name == f) {
                        if let ParamInit::Value(e) = &mut p.init {
                            if matches!(e, Expr::Struct { path, .. } if is_unix_rpc(path) || is_http_rpc(path) || is_mcp_rpc(path) || is_grpc_rpc(path)) {
                                *e = as_stdlib_unix(e, id, &site.surface, &plan.files, &plan.routes);
                            }
                        }
                    }
                }
            }
        }
        // the receivers' numbers, written into the literals that build them
        for (slot, field) in plan.fields.iter().enumerate() {
            let key = id * SLOT_RADIX + slot as i64;
            let key_param = format!("__rpc_s_{id}");
            inject_key(l, field, &key_param, key, span);
            // an instance's receivers key under its exposure's number
            if instanced {
                offset_key(l, field, &key_param, id, span);
            }
        }
        // a holder below a main locus: each main locus that holds it gets
        // the listener, after the param the chain starts at (so its address
        // is read off the holder as every construction built it), on the
        // pool that param's row names when a listener can run there, else
        // the transport's shared pool
        for (ci, (chain, addr)) in site.chains.iter().enumerate() {
            // the fallback as this main locus reaches it, as the address is;
            // one that cannot be read there is refused by the serve-site laws
            // (`surfaces`), never served as no fallback
            let fallback = match plan.fallback.as_ref().map(|f| fallback_for_main(chain, f)) {
                Some(Ok(f)) => Some(f),
                Some(Err(_)) => continue,
                None => None,
            };
            let mounts = plan.chain_mounts.get(ci).map(Vec::as_slice).unwrap_or(&[]);
            let Some((lp, default_entry)) = listener_for(addr.clone(), fallback, mounts) else { continue };
            let field = field_of(&lp);
            let root = chain.fields[0].1.clone();
            let mut placed = false;
            for p in programs.iter_mut() {
                let Some(main) = find_locus_mut(&mut p.items, &chain.main) else { continue };
                let entry = placement_entry(main, &root)
                    .filter(|e| hosts_listener(e))
                    .and_then(|e| rename_entry(Some(e.clone()), &field))
                    .unwrap_or(default_entry.clone());
                // as early in main's birth as the address allows: before the
                // param the server sits under when the address reads nothing
                // of the server (no run of a child born before it can hold
                // it back), just after it when it reads the server as built
                // the fallback is read off the server too: a listener whose
                // fallback reads it is born after it, whatever its address
                if reads_holder(addr) || plan.fallback.as_ref().is_some_and(reads_holder) {
                    insert_param_after(main, lp.clone(), &root);
                } else {
                    insert_param_before(main, lp.clone(), &root);
                }
                let mspan = main.name.span;
                push_placement(main, entry, mspan);
                placed = true;
                break;
            }
            if placed {
                let path = format!("{}.{}", chain.path(), exposure.param);
                waits.entry(chain.main.clone()).or_default().push(path);
            }
        }
    }

    // ---- a main locus that writes no `run()` serves until its exposures stop ----
    // (spec/api.md § Serving): the run it is given waits, as `h.wait()` does,
    // until every exposure whose listener it holds has stopped or the
    // process drains
    for (main, paths) in &waits {
        for p in programs.iter_mut() {
            let Some(m) = find_locus_mut(&mut p.items, main) else { continue };
            let has_run = m.members.iter().any(|x| matches!(x, LocusMember::Lifecycle(lc) if lc.kind == LifecycleKind::Run));
            if !has_run {
                let open: Vec<String> = paths.iter().map(|x| format!("!self.{x}.stopped")).collect();
                let src = format!(
                    "main locus __Tmp {{ run() {{ while !self.draining && ({}) {{ std::time::__idle_wait(100ms); }} }} }}\n",
                    open.join(" || ")
                );
                m.members.extend(parse_members(&src));
            }
            break;
        }
    }

    // ---- GH #2534: each instance of a holder held more than once, its number and path ----
    // (a literal may build it by an import's path or a local alias)
    let renames: Vec<(Vec<String>, String)> = {
        let ro: Vec<&Program> = programs.iter().map(|p| &**p).collect();
        let mut r = renames.to_vec();
        r.extend(locus_aliases(&ro));
        r
    };
    let renames = renames.as_slice();
    for (i, plan) in plans.iter().enumerate() {
        let id = i as i64 + 1;
        let Some(fields) = instanced.get(&plan.site.serving) else { continue };
        if id >= 1000 || !plan.site.transport.as_ref().is_some_and(|t| matches!(t, Expr::Struct { path, .. } if is_intra_rpc(path))) {
            continue;
        }
        for p in programs.iter_mut() {
            for d in p.items.iter_mut() {
                let TopDecl::Locus(m) = d else { continue };
                if !m.is_main {
                    continue;
                }
                for mem in m.members.iter_mut() {
                    let LocusMember::Params(pb) = mem else { continue };
                    for param in pb.params.iter_mut() {
                        let Some(k) = fields.iter().position(|f| *f == param.name.name) else { continue };
                        let field = param.name.name.clone();
                        let ParamInit::Value(v) = &mut param.init else { continue };
                        number_instance(v, &plan.site.serving, renames, id, k, &field);
                    }
                }
            }
        }
        // (#2589 review) a literal of the main locus that supplies an
        // instance in place of its default writes the instance's number and
        // path as well
        let serving = plan.site.serving.clone();
        let mains: Vec<String> = programs
            .iter()
            .flat_map(|p| p.items.iter())
            .filter_map(|d| match d {
                TopDecl::Locus(m) if m.is_main => Some(m.name.name.clone()),
                _ => None,
            })
            .collect();
        for p in programs.iter_mut() {
            walk_items_exprs_mut(&mut p.items, &mut |e| {
                let Expr::Struct { path, inits, .. } = e else { return };
                // the main locus, by its name or an alias of it
                if !path.segments.last().is_some_and(|s| mains.contains(&s.name)) && !mains.contains(&resolve_locus_path(path, renames)) {
                    return;
                }
                for i in inits.iter_mut() {
                    let Some(k) = fields.iter().position(|f| *f == i.name.name) else { continue };
                    let field = i.name.name.clone();
                    number_instance(&mut i.value, &serving, renames, id, k, &field);
                }
            });
        }
    }

    // ---- the receivers, numbered where a literal of the serving locus builds them ----
    for (i, plan) in plans.iter().enumerate() {
        let id = i as i64 + 1;
        for (slot, field) in plan.fields.iter().enumerate() {
            let key = id * SLOT_RADIX + slot as i64;
            let key_param = format!("__rpc_s_{id}");
            for p in programs.iter_mut() {
                number_constructions(&mut p.items, &plan.site.serving, renames, field, &key_param, key);
            }
        }
    }

    // ---- mutate: the receiver types ----
    for (ty, bs) in &bindings {
        for p in programs.iter_mut() {
            if let Some(l) = find_locus_mut(&mut p.items, ty) {
                let types = extend_receiver(l, bs, &codec, &pb);
                // the mirror's declarations, beside the receiver
                if !types.is_empty() {
                    match parse_source_at(&types, MIRROR_BASE) {
                        Ok(g) => p.items.extend(g.items),
                        Err(ds) => eprintln!(
                            "rpc_expand: the generated mirror did not parse: {}\n{}",
                            ds.iter().map(|d| d.message.clone()).collect::<Vec<_>>().join("; "),
                            types
                        ),
                    }
                }
                break;
            }
        }
    }

    // ---- the generated top-level items, beside the first serving locus ----
    let first = plans[0].site.program;
    match parse_source_at(&generated, API_SYNTH_BASE + 0x0100_0000) {
        Ok(g) => programs[first].items.extend(g.items),
        Err(ds) => eprintln!(
            "rpc_expand: generated source did not parse: {}\n{}",
            ds.iter().map(|d| d.message.clone()).collect::<Vec<_>>().join("; "),
            generated
        ),
    }
    out
}

/// A receiver type's binding to one exposure.
#[derive(Clone)]
struct Binding {
    exposure: i64,
    slot: usize,
    /// GH #2534: how many receivers of the type a list binds (1 for one
    /// instance); in a list each reads its slot off the key it was given.
    width: usize,
    /// GH #2534: the exposure is an instance's, numbered by it: a receiver
    /// reads the exposure's number and its slot off its key.
    instanced: bool,
    /// (member index in the surface's canonical order, the row).
    members: Vec<(usize, Row)>,
    /// the exposure is served over `grpc::Rpc`: its calls may arrive as protobuf.
    grpc: bool,
    /// the exposure's surface, whose `.proto` names the messages.
    surface: String,
}

/// Whether a transport literal's path is the stdlib's Unix transport,
/// spelled `unix::Rpc` (the serve site's spelling) or `std::api::unix::Rpc`.
pub(crate) fn is_unix_rpc(path: &hale_syntax::ast::QualifiedName) -> bool {
    let segs: Vec<&str> = path.segments.iter().map(|s| s.name.as_str()).collect();
    matches!(segs.as_slice(), ["unix", "Rpc"] | ["std", "api", "unix", "Rpc"])
}

/// Whether a transport literal's path is the stdlib's in-process transport,
/// spelled `intra_process::Rpc` or `std::api::intra_process::Rpc` (GH #2534).
pub(crate) fn is_intra_rpc(path: &hale_syntax::ast::QualifiedName) -> bool {
    let segs: Vec<&str> = path.segments.iter().map(|s| s.name.as_str()).collect();
    matches!(segs.as_slice(), ["intra_process", "Rpc"] | ["std", "api", "intra_process", "Rpc"])
}

/// Whether a transport literal's path is the stdlib's HTTP transport,
/// spelled `http::Rpc` (the serve site's spelling) or `std::api::http::Rpc`.
/// `http::Rest` is the same transport family (its listener, connections and
/// sources), so every socket-transport question answers yes for it too;
/// [`is_http_rest`] tells the two apart.
pub(crate) fn is_http_rpc(path: &hale_syntax::ast::QualifiedName) -> bool {
    let segs: Vec<&str> = path.segments.iter().map(|s| s.name.as_str()).collect();
    matches!(segs.as_slice(), ["http", "Rpc"] | ["std", "api", "http", "Rpc"]) || is_http_rest(path)
}

/// Whether a transport literal's path is the stdlib's REST transport,
/// spelled `http::Rest` or `std::api::http::Rest`.
pub(crate) fn is_http_rest(path: &hale_syntax::ast::QualifiedName) -> bool {
    let segs: Vec<&str> = path.segments.iter().map(|s| s.name.as_str()).collect();
    matches!(segs.as_slice(), ["http", "Rest"] | ["std", "api", "http", "Rest"])
}

/// Whether a transport literal's path is the stdlib's MCP transport,
/// spelled `mcp::Rpc` (the serve site's spelling) or `std::api::mcp::Rpc`.
pub(crate) fn is_mcp_rpc(path: &hale_syntax::ast::QualifiedName) -> bool {
    let segs: Vec<&str> = path.segments.iter().map(|s| s.name.as_str()).collect();
    matches!(segs.as_slice(), ["mcp", "Rpc"] | ["std", "api", "mcp", "Rpc"])
}

/// Whether a transport literal's path is the stdlib's gRPC transport,
/// spelled `grpc::Rpc` (the serve site's spelling) or `std::api::grpc::Rpc`.
pub(crate) fn is_grpc_rpc(path: &hale_syntax::ast::QualifiedName) -> bool {
    let segs: Vec<&str> = path.segments.iter().map(|s| s.name.as_str()).collect();
    matches!(segs.as_slice(), ["grpc", "Rpc"] | ["std", "api", "grpc", "Rpc"])
}

/// The transport literal as the exposure holds it: a socket transport is
/// spelled by its stdlib path and carries the number of the exposure it
/// serves (`tid`), which keys the bus subjects its connections share. The
/// HTTP transport's `codec: json` is the one codec v1 has, and is not a
/// field of the locus (nor is the gRPC transport's). The gRPC transport
/// also carries the name of the surface it serves, which a call's path names.
fn as_stdlib_unix(t: &Expr, id: i64, surface: &str, files: &str, routes: &str) -> Expr {
    let mut e = fresh(t);
    if let Expr::Struct { path, inits, span, .. } = &mut e {
        let kind = if is_unix_rpc(path) {
            Some("unix")
        } else if is_http_rpc(path) {
            Some("http")
        } else if is_mcp_rpc(path) {
            Some("mcp")
        } else if is_grpc_rpc(path) {
            Some("grpc")
        } else {
            None
        };
        if let Some(kind) = kind {
            let sp = *span;
            let rest = is_http_rest(path);
            let word = if rest { "Rest" } else { "Rpc" };
            path.segments = ["std", "api", kind, word].iter().map(|n| Ident::new(*n, sp)).collect();
            inits.retain(|i| {
                i.name.name != "tid"
                    && i.name.name != "routes"
                    // an `http::Rest` fallback is its listener's, which
                    // runs where the handler does; the transport stays
                    // with the exposure (parse_http_listener)
                    && !(rest && i.name.name == "fallback")
                    // its `hubs:` too: the listener takes the upgrades
                    && !(rest && i.name.name == "hubs")
                    && i.name.name != "surface"
                    && i.name.name != "files"
                    && !((kind == "http" || kind == "grpc") && i.name.name == "codec" && matches!(&i.value, Expr::Ident(c) if c.name == "json"))
            });
            inits.push(StructInit { name: Ident::new("tid", sp), value: lit_int(id, sp), span: sp });
            if rest {
                inits.push(StructInit { name: Ident::new("routes", sp), value: Expr::Literal(Literal::String(routes.to_string()), sp), span: sp });
            }
            if kind == "grpc" {
                inits.push(StructInit { name: Ident::new("surface", sp), value: Expr::Literal(Literal::String(surface.to_string()), sp), span: sp });
                inits.push(StructInit { name: Ident::new("files", sp), value: Expr::Literal(Literal::String(files.to_string()), sp), span: sp });
            }
        }
    }
    e
}

/// The `path:` a Unix transport is built with, at a serve site or in the
/// param the site names; `None` for any other transport.
fn unix_path_of(l: &LocusDecl, transport: Option<&Expr>) -> Option<Expr> {
    let lit: &Expr = match transport? {
        e @ Expr::Struct { .. } => e,
        e => {
            let f = crate::surfaces::self_field(e)?;
            l.members.iter().find_map(|m| match m {
                LocusMember::Params(pb) => pb.params.iter().find_map(|p| match &p.init {
                    ParamInit::Value(v) if p.name.name == f => Some(v),
                    _ => None,
                }),
                _ => None,
            })?
        }
    };
    match lit {
        Expr::Struct { path, inits, .. } if is_unix_rpc(path) => {
            inits.iter().find(|i| i.name.name == "path").map(|i| fresh(&i.value))
        }
        _ => None,
    }
}

/// The `bind:` an HTTP transport is built with, at a serve site or in the
/// param the site names; `None` for any other transport.
fn http_bind_of(l: &LocusDecl, transport: Option<&Expr>) -> Option<Expr> {
    let lit: &Expr = match transport? {
        e @ Expr::Struct { .. } => e,
        e => {
            let f = crate::surfaces::self_field(e)?;
            l.members.iter().find_map(|m| match m {
                LocusMember::Params(pb) => pb.params.iter().find_map(|p| match &p.init {
                    ParamInit::Value(v) if p.name.name == f => Some(v),
                    _ => None,
                }),
                _ => None,
            })?
        }
    };
    match lit {
        Expr::Struct { path, inits, .. } if is_http_rpc(path) || is_mcp_rpc(path) || is_grpc_rpc(path) => {
            inits.iter().find(|i| i.name.name == "bind").map(|i| fresh(&i.value))
        }
        _ => None,
    }
}

/// Whether the transport a serve site names is `mcp::Rpc`, written at the
/// site or held as a param of the serving locus.
fn is_mcp_site(l: &LocusDecl, transport: Option<&Expr>) -> bool {
    site_literal_is(l, transport, is_mcp_rpc)
}

/// Whether the transport a serve site names is `grpc::Rpc`, written at the
/// site or held as a param of the serving locus.
fn is_grpc_site(l: &LocusDecl, transport: Option<&Expr>) -> bool {
    site_literal_is(l, transport, is_grpc_rpc)
}

fn site_literal_is(l: &LocusDecl, transport: Option<&Expr>, is: fn(&hale_syntax::ast::QualifiedName) -> bool) -> bool {
    let lit: Option<&Expr> = match transport {
        Some(e @ Expr::Struct { .. }) => Some(e),
        Some(e) => crate::surfaces::self_field(e).and_then(|f| {
            l.members.iter().find_map(|m| match m {
                LocusMember::Params(pb) => pb.params.iter().find_map(|p| match &p.init {
                    ParamInit::Value(v) if p.name.name == f => Some(v),
                    _ => None,
                }),
                _ => None,
            })
        }),
        None => None,
    };
    matches!(lit, Some(Expr::Struct { path, .. }) if is(path))
}

/// The listener of gRPC exposure `id` and its placement: the HTTP/2
/// server's (`std::io::h2`), a param of the serving main locus on an
/// `async_io` pool of its own that every gRPC exposure of the program shares.
fn parse_grpc_listener(id: i64, bind: Expr, span: Span) -> Option<(ParamDecl, hale_syntax::ast::PlacementEntry)> {
    let field = format!("__rpc_g_{id}");
    let src = format!(
        "main locus __Tmp {{ params {{ {field}: __StdIoH2Listener = __StdIoH2Listener {{ tid: {id}, what: \"grpc::Rpc\" }}; }} placement {{ {field}: cooperative(pool = __api_grpc) where async_io; }} }}\n"
    );
    let prog = parse_source_at(&src, API_SYNTH_BASE + 0x0800_0000 + id as u32 * 0x100).ok()?;
    let mut param = None;
    let mut entry = None;
    for item in prog.items {
        if let TopDecl::Locus(l) = item {
            for m in l.members {
                match m {
                    LocusMember::Params(pb) => param = pb.params.into_iter().next(),
                    LocusMember::Placement(pl) => entry = pl.entries.into_iter().next(),
                    _ => {}
                }
            }
        }
    }
    let mut param = param?;
    if let ParamInit::Value(Expr::Struct { inits, .. }) = &mut param.init {
        inits.push(StructInit { name: Ident::new("bind", span), value: bind, span });
    }
    Some((param, entry?))
}

/// The listener of HTTP exposure `id` and its placement: as the Unix one,
/// a param of the serving main locus on a pool of its own.
fn parse_http_listener(
    id: i64,
    bind: Expr,
    mcp: bool,
    routes: &str,
    fallback: Option<Expr>,
    mounts: &[(String, i64)],
    span: Span,
) -> Option<(ParamDecl, hale_syntax::ast::PlacementEntry)> {
    let field = format!("__rpc_h_{id}");
    // the hubs it mounts (GH #1780): a WebSocket upgrade at a mount's path
    // is handed to the hubs' connections, which the listener holds
    let mounted = if mounts.is_empty() {
        String::new()
    } else {
        // `<path> <hub>` per mount, joined by `,` (a mount's path is
        // letters, digits, `-._~` and `/`: the laws refuse any other)
        let table = mounts.iter().map(|(p, n)| format!("{p} {n}")).collect::<Vec<_>>().join(",");
        format!(", hubs: {}, mounts: __StdApiWsConns {{ }}, serve_mount: __api_rest_mount_serve", q(&table))
    };
    let src = format!(
        "main locus __Tmp {{ params {{ {field}: __StdApiHttpListener = __StdApiHttpListener {{ tid: {id}{mounted} }}; }} placement {{ {field}: cooperative(pool = __api_http) where async_io; }} }}\n"
    );
    let prog = parse_source_at(&src, API_SYNTH_BASE + 0x0700_0000 + id as u32 * 0x100).ok()?;
    let mut param = None;
    let mut entry = None;
    for item in prog.items {
        if let TopDecl::Locus(l) = item {
            for m in l.members {
                match m {
                    LocusMember::Params(pb) => param = pb.params.into_iter().next(),
                    LocusMember::Placement(pl) => entry = pl.entries.into_iter().next(),
                    _ => {}
                }
            }
        }
    }
    let mut param = param?;
    if let ParamInit::Value(Expr::Struct { inits, .. }) = &mut param.init {
        inits.push(StructInit { name: Ident::new("bind", span), value: bind, span });
        if mcp {
            let what = Expr::Literal(Literal::String("mcp::Rpc".to_string()), span);
            inits.push(StructInit { name: Ident::new("what", span), value: what, span });
        }
        // an `http::Rest` fallback: its connections match a request's path
        // against the route table and give one no row serves to the handler
        if let Some(f) = fallback {
            let table = Expr::Literal(Literal::String(routes.to_string()), span);
            inits.push(StructInit { name: Ident::new("routes", span), value: table, span });
            inits.push(StructInit { name: Ident::new("has_fallback", span), value: Expr::Literal(Literal::Bool(true), span), span });
            inits.push(StructInit { name: Ident::new("fallback", span), value: f, span });
            let serve = Expr::Ident(Ident::new("__api_rest_fallback_serve", span));
            inits.push(StructInit { name: Ident::new("serve_fallback", span), value: serve, span });
        }

    }
    Some((param, entry?))
}

/// The listener of Unix exposure `id` and its placement: a param of the
/// serving locus on a pool of its own (a socket's accept parks a
/// coroutine, so it needs an `async_io` pool, which only the main locus
/// places).
fn parse_unix_listener(id: i64, path: Expr, span: Span) -> Option<(ParamDecl, hale_syntax::ast::PlacementEntry)> {
    let field = format!("__rpc_u_{id}");
    let src = format!(
        "main locus __Tmp {{ params {{ {field}: __StdApiUnixListener = __StdApiUnixListener {{ tid: {id} }}; }} placement {{ {field}: cooperative(pool = __api_unix) where async_io; }} }}\n"
    );
    let prog = parse_source_at(&src, API_SYNTH_BASE + 0x0600_0000 + id as u32 * 0x100).ok()?;
    let mut param = None;
    let mut entry = None;
    for item in prog.items {
        if let TopDecl::Locus(l) = item {
            for m in l.members {
                match m {
                    LocusMember::Params(pb) => param = pb.params.into_iter().next(),
                    LocusMember::Placement(pl) => entry = pl.entries.into_iter().next(),
                    _ => {}
                }
            }
        }
    }
    let mut param = param?;
    if let ParamInit::Value(Expr::Struct { inits, .. }) = &mut param.init {
        inits.push(StructInit { name: Ident::new("path", span), value: path, span });
    }
    Some((param, entry?))
}

/// Insert `param` into `l`'s params at the param `at` names, in whichever
/// of the locus's params blocks declares it (offset 0 before it, 1 after
/// it), or at the end of the first block when none does.
fn insert_param_at(l: &mut LocusDecl, param: ParamDecl, name: &str, offset: usize) {
    let span = l.name.span;
    let holder = l.members.iter().position(|m| matches!(m, LocusMember::Params(pb) if pb.params.iter().any(|p| p.name.name == name)));
    let first = l.members.iter().position(|m| matches!(m, LocusMember::Params(_)));
    match holder.or(first) {
        Some(i) => {
            let LocusMember::Params(pb) = &mut l.members[i] else { return };
            let at = pb.params.iter().position(|p| p.name.name == name).map_or(pb.params.len(), |i| i + offset);
            pb.params.insert(at, param);
        }
        None => l.members.push(LocusMember::Params(hale_syntax::ast::ParamsBlock { params: vec![param], span })),
    }
}

/// Insert `param` into `l`'s params just before the param `before`.
fn insert_param_before(l: &mut LocusDecl, param: ParamDecl, before: &str) {
    insert_param_at(l, param, before, 0);
}

/// Insert `param` into `l`'s params just after the param `after`.
fn insert_param_after(l: &mut LocusDecl, param: ParamDecl, after: &str) {
    insert_param_at(l, param, after, 1);
}

/// Take `field`'s placement row out of `l`'s placement block when it puts
/// the field where a listener can run; a row that cannot is left for the
/// serve-site law to refuse.
fn take_listener_row(l: &mut LocusDecl, field: &str) -> Option<hale_syntax::ast::PlacementEntry> {
    for m in l.members.iter_mut() {
        let LocusMember::Placement(pb) = m else { continue };
        let at = pb.entries.iter().position(|e| e.field.name == field && hosts_listener(e))?;
        return Some(pb.entries.remove(at));
    }
    None
}

/// GH #2534: the holders of an in-process exposure a main locus holds more
/// than once, each in a param built by a literal of its own: holder ->
/// those params, in declaration order. Each instance's exposure is its own,
/// numbered by the instance and named by its path (`live.stored`), so a
/// library ships a service locus that a program holds as often as it needs.
pub(crate) fn instanced_holders(programs: &[&Program], renames: &[(Vec<String>, String)]) -> BTreeMap<String, Vec<String>> {
    let mut holders: BTreeSet<String> = BTreeSet::new();
    for p in programs {
        for d in p.items.iter() {
            let TopDecl::Locus(l) = d else { continue };
            if crate::surfaces::locus_serve_sites(l)
                .iter()
                .any(|(_, site)| matches!(site.transport, Some(Expr::Struct { path, .. }) if is_intra_rpc(path)))
            {
                holders.insert(l.name.name.clone());
            }
        }
    }
    let mut renames: Vec<(Vec<String>, String)> = renames.to_vec();
    renames.extend(locus_aliases(programs));
    let mut out: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for p in programs {
        for d in p.items.iter() {
            let TopDecl::Locus(m) = d else { continue };
            if !m.is_main {
                continue;
            }
            for (param, _) in params_in_order(m) {
                let ParamInit::Value(Expr::Struct { path, .. }) = &param.init else { continue };
                let named = resolve_locus_path(path, &renames);
                if holders.contains(&named) {
                    out.entry(named).or_default().push(param.name.name.clone());
                }
            }
        }
    }
    out.retain(|_, fields| fields.len() > 1);
    out
}

/// The thread a main locus's param runs on, by its placement row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum RowThread {
    /// No row, or a cooperative one on pool `main`.
    Main,
    /// A named cooperative pool's one thread.
    Pool(String),
    /// The param's own thread, placed `pinned`.
    Pinned(String),
}

impl RowThread {
    pub(crate) fn say(&self) -> String {
        match self {
            RowThread::Main => "main".to_string(),
            RowThread::Pool(p) => format!("pool `{p}`"),
            RowThread::Pinned(f) => format!("the pinned thread of `{f}`"),
        }
    }
}

pub(crate) fn row_thread(main: &LocusDecl, field: &str) -> RowThread {
    match placement_entry(main, field).map(|e| &e.spec) {
        None => RowThread::Main,
        Some(hale_syntax::ast::PlacementSpec::Cooperative { pool, .. }) => match pool.as_ref().map(|p| p.name.as_str()) {
            None | Some("main") => RowThread::Main,
            Some(p) => RowThread::Pool(p.to_string()),
        },
        Some(hale_syntax::ast::PlacementSpec::Pinned { .. }) => RowThread::Pinned(field.to_string()),
    }
}

/// The row an in-process exposure the main locus holds takes: its
/// receivers', when they share one cooperative pool other than main. None
/// when they run on main (the exposure's default), or on two threads, or
/// pinned (which the check refuses).
fn receivers_row(main: &LocusDecl, fields: &[String]) -> Option<hale_syntax::ast::PlacementEntry> {
    let first = fields.first()?;
    let thread = row_thread(main, first);
    if !matches!(thread, RowThread::Pool(_)) || fields.iter().any(|f| row_thread(main, f) != thread) {
        return None;
    }
    let row = placement_entry(main, first)?;
    matches!(row.spec, hale_syntax::ast::PlacementSpec::Cooperative { .. }).then(|| row.clone())
}

/// A placement row moved to another field: its spec and constraints, the
/// field's name.
fn rename_entry(e: Option<hale_syntax::ast::PlacementEntry>, field: &str) -> Option<hale_syntax::ast::PlacementEntry> {
    let mut e = e?;
    e.field = Ident::new(field, e.field.span);
    e.id = hale_syntax::ast::NodeId::NONE;
    Some(e)
}

/// Append a placement row to `l`'s placement block, making one if it has none.
fn push_placement(l: &mut LocusDecl, entry: hale_syntax::ast::PlacementEntry, span: Span) {
    if let Some(LocusMember::Placement(pl)) = l.members.iter_mut().find(|m| matches!(m, LocusMember::Placement(_))) {
        pl.entries.push(entry);
    } else {
        l.members.push(LocusMember::Placement(hale_syntax::ast::PlacementBlock { entries: vec![entry], span }));
    }
}

/// The param `src` declares, parsed for the exposure `id` at a range of
/// its own (GH #2111): two exposures' params are the same text but for
/// their names, and at one span their literals (`__RpcSurface_<id> { }`)
/// were one row key with two types.
fn parse_params(src: &str, id: i64) -> Option<ParamDecl> {
    let prog = parse_source_at(src, API_SYNTH_BASE + 0x0200_0000 + id as u32 * 0x1_0000).ok()?;
    for item in prog.items {
        if let TopDecl::Locus(l) = item {
            for m in l.members {
                if let LocusMember::Params(pb) = m {
                    return pb.params.into_iter().next();
                }
            }
        }
    }
    None
}

fn parse_members(src: &str) -> Vec<LocusMember> {
    match parse_source_at(src, API_SYNTH_BASE + 0x0300_0000) {
        Ok(prog) => {
            for item in prog.items {
                if let TopDecl::Locus(l) = item {
                    return l.members;
                }
            }
            Vec::new()
        }
        Err(ds) => {
            eprintln!(
                "rpc_expand: generated receiver source did not parse: {}\n{}",
                ds.iter().map(|d| d.message.clone()).collect::<Vec<_>>().join("; "),
                src
            );
            Vec::new()
        }
    }
}

fn find_locus_mut<'a>(items: &'a mut [TopDecl], name: &str) -> Option<&'a mut LocusDecl> {
    for item in items {
        match item {
            TopDecl::Locus(l) if l.name.name == name => return Some(l),
            _ => {}
        }
    }
    None
}

/// Write `key_param: key` into the literal that builds `self.<field>`: the
/// param's own, and the right-hand side of each `self.<field> = T { … }`.
/// GH #2534 (#2589 review): the program's own aliases of a locus (`type
/// LiveServer = Server;`), as renames: a literal may build a locus by an
/// alias, and the passes that number an instance run before the aliases are
/// resolved.
pub(crate) fn locus_aliases(programs: &[&Program]) -> Vec<(Vec<String>, String)> {
    let mut out = Vec::new();
    for p in programs {
        for d in p.items.iter() {
            let TopDecl::Type(t) = d else { continue };
            if let hale_syntax::ast::TypeDeclBody::Alias(TypeExpr::Named { path, generic_args, .. }) = &t.body {
                if generic_args.is_empty() {
                    let to = path.segments.iter().map(|s| s.name.as_str()).collect::<Vec<_>>().join("::");
                    out.push((vec![t.name.name.clone()], to));
                }
            }
        }
    }
    out
}

/// Whether a literal's path names the locus declared `name`: as written
/// (`Server`), or through an import's rename (`pq::Server`, whose
/// declaration a merged program names by its mangled name).
fn names_locus(path: &hale_syntax::ast::QualifiedName, name: &str, renames: &[(Vec<String>, String)]) -> bool {
    resolve_locus_path(path, renames) == name
}

/// The declaration a written locus path names: an import's rename or a local
/// alias followed, each in turn (`type Second = LiveServer;` and `type
/// LiveServer = Server;` both reach `Server`), as far as one goes.
pub(crate) fn resolve_locus_path(path: &hale_syntax::ast::QualifiedName, renames: &[(Vec<String>, String)]) -> String {
    let mut segs: Vec<String> = path.segments.iter().map(|s| s.name.clone()).collect();
    for _ in 0..16 {
        match renames.iter().find(|(p, _)| *p == segs) {
            Some((_, to)) => segs = to.split("::").map(str::to_string).collect(),
            None => break,
        }
    }
    segs.join("::")
}

/// GH #2534: the instance `k` (0-based) of `holder` at the main locus's field
/// `field`: every literal of the holder the field's value may be (the value
/// itself, an `if`'s or a `match`'s arms) states the instance's number and
/// path, which name its exposure.
fn number_instance(value: &mut Expr, holder: &str, renames: &[(Vec<String>, String)], id: i64, k: usize, field: &str) {
    walk_expr_mut(value, &mut |e| {
        let Expr::Struct { path, inits, span, .. } = e else { return };
        if !names_locus(path, holder, renames) {
            return;
        }
        let sp = *span;
        for (name, v) in [
            (format!("__rpc_inst_{id}"), lit_int(k as i64 + 1, sp)),
            (format!("__rpc_path_{id}"), Expr::Literal(Literal::String(field.to_string()), sp)),
        ] {
            if !inits.iter().any(|x| x.name.name == name) {
                inits.push(StructInit { name: Ident::new(&name, sp), value: v, span: sp });
            }
        }
    });
}

/// GH #2534: a receiver of an instance's exposure keys under the instance's
/// number: `key + self.__rpc_inst_<id> * 100000` (`SLOT_RADIX` times the
/// exposure's `1000 * inst`), in the literals of the holder that build it.
fn offset_key(l: &mut LocusDecl, field: &str, key_param: &str, id: i64, span: Span) {
    let offset = |inits: &mut Vec<StructInit>| {
        for i in inits.iter_mut().filter(|i| i.name.name == key_param) {
            if matches!(i.value, Expr::Literal(Literal::Int(_), _)) {
                let base = i.value.clone();
                i.value = Expr::Binary {
                    op: hale_syntax::ast::BinOp::Add,
                    left: Box::new(base),
                    right: Box::new(Expr::Binary {
                        op: hale_syntax::ast::BinOp::Mul,
                        left: Box::new(Expr::Field {
                            receiver: Box::new(Expr::KwSelf(span)),
                            name: Ident::new(&format!("__rpc_inst_{id}"), span),
                            span,
                        }),
                        right: Box::new(lit_int(1000 * SLOT_RADIX, span)),
                        span,
                    }),
                    span,
                };
            }
        }
    };
    // the holder's own literals of the receiver: its param's, and a
    // replacement its bodies build (`self.store = Store { … }` in an
    // `on_failure`: #2589 review), as `inject_key` numbers them
    for m in &mut l.members {
        match m {
            LocusMember::Params(pb) => {
                for p in &mut pb.params {
                    if p.name.name == field {
                        if let ParamInit::Value(Expr::Struct { inits, .. }) = &mut p.init {
                            offset(inits);
                        }
                    }
                }
            }
            LocusMember::Lifecycle(lc) => inject_block(&mut lc.body, field, &offset),
            LocusMember::Failure(fd) => inject_block(&mut fd.body, field, &offset),
            LocusMember::Fn(f) => inject_block(&mut f.body, field, &offset),
            _ => {}
        }
    }
}

fn inject_key(l: &mut LocusDecl, field: &str, key_param: &str, key: i64, span: Span) {
    let init = |inits: &mut Vec<StructInit>| {
        if !inits.iter().any(|i| i.name.name == key_param) {
            inits.push(StructInit { name: Ident::new(key_param, span), value: lit_int(key, span), span });
        }
    };
    for m in &mut l.members {
        match m {
            LocusMember::Params(pb) => {
                for p in &mut pb.params {
                    if p.name.name == field {
                        if let ParamInit::Value(Expr::Struct { inits, .. }) = &mut p.init {
                            init(inits);
                        }
                    }
                }
            }
            LocusMember::Lifecycle(lc) => inject_block(&mut lc.body, field, &init),
            LocusMember::Failure(fd) => inject_block(&mut fd.body, field, &init),
            LocusMember::Fn(f) => inject_block(&mut f.body, field, &init),
            _ => {}
        }
    }
}

fn inject_block(b: &mut Block, field: &str, init: &dyn Fn(&mut Vec<StructInit>)) {
    for s in &mut b.stmts {
        match s {
            Stmt::Assign { target, value, .. } => {
                let is_field = target.head.name == "self"
                    && matches!(target.tail.as_slice(), [hale_syntax::ast::LValueSeg::Field(f)] if f.name == field);
                if is_field {
                    if let Expr::Struct { inits, .. } = value {
                        init(inits);
                    }
                }
            }
            Stmt::If(i) => inject_if(i, field, init),
            Stmt::For { body, .. } | Stmt::While { body, .. } => inject_block(body, field, init),
            Stmt::Block(b) => inject_block(b, field, init),
            // a `match`'s arms, a statement or an expression statement's
            // (#2589 review: a replacement built in an arm went unkeyed)
            Stmt::Match(m) => inject_match(m, field, init),
            Stmt::Expr(Expr::Match(m)) => inject_match(m, field, init),
            Stmt::Expr(Expr::If(i)) => inject_if(i, field, init),
            Stmt::Expr(Expr::Block(b)) => inject_block(b, field, init),
            _ => {}
        }
    }
}

fn inject_match(m: &mut hale_syntax::ast::MatchStmt, field: &str, init: &dyn Fn(&mut Vec<StructInit>)) {
    for arm in m.arms.iter_mut() {
        match &mut arm.body {
            hale_syntax::ast::MatchArmBody::Block(b) => inject_block(b, field, init),
            hale_syntax::ast::MatchArmBody::Expr(Expr::Block(b)) => inject_block(b, field, init),
            hale_syntax::ast::MatchArmBody::Expr(_) => {}
        }
    }
}

fn inject_if(i: &mut hale_syntax::ast::IfStmt, field: &str, init: &dyn Fn(&mut Vec<StructInit>)) {
    inject_block(&mut i.then_block, field, init);
    match i.else_block.as_deref_mut() {
        Some(hale_syntax::ast::ElseBranch::Else(b)) => inject_block(b, field, init),
        Some(hale_syntax::ast::ElseBranch::ElseIf(e)) => inject_if(e, field, init),
        None => {}
    }
}

const TOPICS_SRC: &str = "topic __ApiRpcIngressT { payload: __StdApiRpcIngress; subject: \"__api.rpc.ingress\"; keyed_by exposure; }
topic __ApiRpcLostT { payload: __StdApiRpcLost; subject: \"__api.rpc.lost\"; keyed_by exposure; }
topic __ApiRpcCallT { payload: __StdApiRpcCall; subject: \"__api.rpc.call\"; keyed_by key; on_unmatched: fail; }
topic __ApiRpcHelloT { payload: __StdApiRpcHello; subject: \"__api.rpc.hello\"; keyed_by key; on_unmatched: fail; }
topic __ApiRpcEventT { payload: __StdApiRpcEvent; subject: \"__api.rpc.event\"; keyed_by exposure; }
topic __ApiUnixOutT { payload: __StdApiUnixOut; subject: \"__api.unix.out\"; keyed_by key; }
topic __ApiHttpOutT { payload: __StdApiHttpOut; subject: \"__api.http.out\"; keyed_by key; }
";

/// The rows adapter of exposure `id`.
#[allow(clippy::too_many_arguments)]
fn surface_src(
    id: i64,
    rows: &[Row],
    streams: &[crate::hub_expand::DescribedStream],
    slots: &[String],
    confer: &BTreeMap<String, Vec<String>>,
    codec: &Codec<'_>,
    pb: Option<&PbCodec<'_>>,
    schemas: &crate::surfaces::Schemas<'_>,
) -> String {
    let mut s = String::new();
    s.push_str(&format!("locus __RpcSurface_{id} {{\n"));
    s.push_str(&format!("    fn count() -> Int {{ return {}; }}\n", rows.len()));
    s.push_str(&format!("    fn slots() -> Int {{ return {}; }}\n", slots.len()));
    s.push_str("    fn member(name: String) -> Int {\n");
    for (i, r) in rows.iter().enumerate() {
        s.push_str(&format!("        if name == {} {{ return {i}; }}\n", q(&r.member)));
    }
    s.push_str("        return -1;\n    }\n    fn name_of(i: Int) -> String {\n");
    for (i, r) in rows.iter().enumerate() {
        s.push_str(&format!("        if i == {i} {{ return {}; }}\n", q(&r.member)));
    }
    // a member's digest, which admission accepts beside the surface's
    let digests = member_digests(codec.shapes, rows);
    s.push_str("        return \"\";\n    }\n    fn member_digest(i: Int) -> String {\n");
    for (i, d) in digests.iter().enumerate() {
        s.push_str(&format!("        if i == {i} {{ return {}; }}\n", q(d)));
    }
    s.push_str("        return \"\";\n    }\n    fn requires(i: Int) -> String {\n");
    for (i, r) in rows.iter().enumerate() {
        if !r.requires.is_empty() {
            s.push_str(&format!("        if i == {i} {{ return {}; }}\n", q(&r.requires.join(","))));
        }
    }
    s.push_str("        return \"\";\n    }\n    fn receiver(i: Int) -> Int {\n");
    for (i, r) in rows.iter().enumerate() {
        let slot = slots.iter().position(|t| t == &r.locus).unwrap_or(0);
        if slot != 0 {
            s.push_str(&format!("        if i == {i} {{ return {slot}; }}\n"));
        }
    }
    // GH #2534: a list of receivers of one type is a group of slots, from
    // the first; a call is accepted by the group and handed to a free one
    s.push_str("        return 0;\n    }\n    fn group(slot: Int) -> Int {\n");
    for (k, t) in slots.iter().enumerate() {
        let base = slots.iter().position(|u| u == t).unwrap_or(k);
        if base != k {
            s.push_str(&format!("        if slot == {k} {{ return {base}; }}\n"));
        }
    }
    s.push_str("        return slot;\n    }\n    fn width(slot: Int) -> Int {\n");
    for (k, t) in slots.iter().enumerate() {
        let w = slots.iter().filter(|u| *u == t).count();
        if w > 1 && slots.iter().position(|u| u == t) == Some(k) {
            s.push_str(&format!("        if slot == {k} {{ return {w}; }}\n"));
        }
    }
    s.push_str("        return 1;\n    }\n    fn check(i: Int, body: String) -> String {\n");
    for (i, r) in rows.iter().enumerate() {
        if let Some(te) = &r.request {
            let bail = "return \"wrong_type: payload\";";
            let is_struct = matches!(
                codec.shapes.classify(&codec.shapes.dealias(te)),
                TypeClass::Struct { .. } | TypeClass::Builtin(_)
            );
            let bail = if is_struct { "return err.kind + \": \" + err.field;" } else { bail };
            // a protobuf call (`pb::` and the message in base64) is checked by
            // its own codec: the same words for the same faults
            let pb_check = pb.map_or(String::new(), |pb| {
                format!(
                    "            if std::str::starts_with(body, \"pb:\") {{\n                let __raw = std::text::base64::decode(body[4..len(body)]);\n                {}                return \"\";\n            }}\n",
                    pb.decode(te, "__raw", "__v", bail)
                )
            });
            s.push_str(&format!(
                "        if i == {i} {{\n{pb_check}            {}            return \"\";\n        }}\n",
                codec.decode(te, "body", "__v", bail)
            ));
        }
    }
    s.push_str("        return \"\";\n    }\n    fn grants(role: String) -> String {\n");
    for (role, who) in confer {
        if who.len() > 1 {
            s.push_str(&format!("        if role == {} {{ return {}; }}\n", q(role), q(&who.join(","))));
        }
    }
    s.push_str("        return role;\n    }\n");
    s.push_str(&description_src(rows, streams, schemas, &digests));
    s.push_str("}\n");
    s
}

/// A string as a JSON string, compact.
fn jstr(v: &str) -> String {
    // escaped as every document escapes (a doc comment may hold a tab)
    crate::surface_doc::J::Str(v.to_string()).compact()
}

/// A schema as compact JSON: the form `hale check --api` prints pretty,
/// rendered by the one renderer (`surface_doc`), so a served description's
/// schemas are the compiler's, doc comments included (GH #1674).
fn field_json(f: &crate::surfaces::FieldSchema, schemas: &crate::surfaces::Schemas<'_>) -> String {
    crate::surface_doc::field_schema(f, "#/schemas/", schemas).compact()
}

fn type_json(name: &str, t: &crate::surfaces::TypeSchema, schemas: &crate::surfaces::Schemas<'_>) -> String {
    crate::surface_doc::type_schema(name, t, "#/schemas/", schemas).compact()
}

/// The static parts of a description (the rows adapter's `member_doc`,
/// `refs`, `stream_*`, `schema_*` and `roles`): each member as a JSON
/// object, the schemas it reaches by name, the streams of the hubs an
/// `http::Rest` mounts (GH #1780) the same way, the schemas of the surface
/// and of those streams in name order and the roles they require. The
/// runtime filters these by caller.
fn description_src(
    rows: &[Row],
    streams: &[crate::hub_expand::DescribedStream],
    schemas: &crate::surfaces::Schemas<'_>,
    digests: &[String],
) -> String {
    let mut all: BTreeMap<String, crate::surfaces::TypeSchema> = BTreeMap::new();
    let mut docs: Vec<String> = Vec::new();
    let mut refs: Vec<String> = Vec::new();
    for (r, digest) in rows.iter().zip(digests) {
        let mut mine: BTreeMap<String, crate::surfaces::TypeSchema> = BTreeMap::new();
        let mut ty = |t: &Option<TypeExpr>| match t {
            Some(te) => field_json(&schemas.type_ref(te, &mut mine), schemas),
            None => "null".to_string(),
        };
        let mut request = ty(&r.request);
        // GH #1674: the request parameter's doc, as `surface_doc::member` writes it
        if let (Some(d), true) = (&r.request_doc, request.ends_with('}')) {
            request.pop();
            if !request.ends_with('{') {
                request.push(',');
            }
            request.push_str(&format!("\"description\":{}}}", jstr(d)));
        }
        let response = ty(&r.response);
        let error = if r.server_error { jstr("ClosureViolation") } else { ty(&r.error) };
        // GH #2109: a request that is no record names its parameter
        let param = match &r.request {
            Some(te) if !matches!(schemas.type_ref(te, &mut BTreeMap::new()), crate::surfaces::FieldSchema::Ref(_)) => {
                format!(",\"param\":{}", jstr(r.request_param.as_deref().unwrap_or("request")))
            }
            _ => String::new(),
        };
        let req: Vec<String> = r.requires.iter().map(|x| jstr(x)).collect();
        // a routed row states its route (`METHOD /path/:param STATUS`)
        let route = canonical(r).map_or(String::new(), |c| format!(",\"route\":{}", jstr(&c)));
        let doc = r.doc.as_ref().map_or(String::new(), |d| format!(",\"description\":{}", jstr(d)));
        docs.push(format!(
            "{{\"name\":{},\"digest\":{},\"request\":{request}{param},\"response\":{response},\"error\":{error},\"requires\":[{}]{route}{doc}}}",
            jstr(&r.member),
            jstr(digest),
            req.join(",")
        ));
        refs.push(mine.keys().cloned().collect::<Vec<_>>().join(","));
        all.extend(mine);
    }
    let mut stream_refs: Vec<String> = Vec::new();
    for st in streams {
        let mut mine: BTreeMap<String, crate::surfaces::TypeSchema> = BTreeMap::new();
        let _ = schemas.type_ref(&st.payload, &mut mine);
        stream_refs.push(mine.keys().cloned().collect::<Vec<_>>().join(","));
        all.extend(mine);
    }
    let roles: BTreeSet<&str> = rows
        .iter()
        .flat_map(|r| r.requires.iter().map(String::as_str))
        .chain(streams.iter().flat_map(|st| st.requires.iter().map(String::as_str)))
        .collect();
    let mut s = String::new();
    s.push_str(&format!("    fn stream_count() -> Int {{ return {}; }}\n", streams.len()));
    s.push_str("    fn stream_doc(i: Int) -> String {\n");
    for (i, st) in streams.iter().enumerate() {
        s.push_str(&format!("        if i == {i} {{ return {}; }}\n", q(&st.doc)));
    }
    s.push_str("        return \"\";\n    }\n    fn stream_requires(i: Int) -> String {\n");
    for (i, st) in streams.iter().enumerate() {
        if !st.requires.is_empty() {
            s.push_str(&format!("        if i == {i} {{ return {}; }}\n", q(&st.requires.join(","))));
        }
    }
    s.push_str("        return \"\";\n    }\n    fn stream_refs(i: Int) -> String {\n");
    for (i, r) in stream_refs.iter().enumerate() {
        if !r.is_empty() {
            s.push_str(&format!("        if i == {i} {{ return {}; }}\n", q(r)));
        }
    }
    s.push_str("        return \"\";\n    }\n");
    s.push_str("    fn member_doc(i: Int) -> String {\n");
    for (i, d) in docs.iter().enumerate() {
        s.push_str(&format!("        if i == {i} {{ return {}; }}\n", q(d)));
    }
    s.push_str("        return \"\";\n    }\n    fn refs(i: Int) -> String {\n");
    for (i, r) in refs.iter().enumerate() {
        if !r.is_empty() {
            s.push_str(&format!("        if i == {i} {{ return {}; }}\n", q(r)));
        }
    }
    s.push_str(&format!("        return \"\";\n    }}\n    fn schema_count() -> Int {{ return {}; }}\n", all.len()));
    s.push_str("    fn schema_name(k: Int) -> String {\n");
    for (k, name) in all.keys().enumerate() {
        s.push_str(&format!("        if k == {k} {{ return {}; }}\n", q(name)));
    }
    s.push_str("        return \"\";\n    }\n    fn schema_doc(k: Int) -> String {\n");
    for (k, (name, t)) in all.iter().enumerate() {
        s.push_str(&format!("        if k == {k} {{ return {}; }}\n", q(&type_json(name, t, schemas))));
    }
    s.push_str(&format!(
        "        return \"\";\n    }}\n    fn roles() -> String {{ return {}; }}\n",
        q(&roles.into_iter().collect::<Vec<_>>().join(","))
    ));
    s
}

/// Add the plumbing of spec/api.md § Receiver failure and generations to a
/// receiver type, for each exposure that binds it.
fn extend_receiver(l: &mut LocusDecl, bs: &[Binding], codec: &Codec<'_>, pb: &PbCodec<'_>) -> String {
    let span = l.name.span;
    if l.members.iter().any(|m| {
        matches!(m, LocusMember::Fn(f) if f.name.name == "__rpc_ev")
    }) {
        return String::new();
    }
    let mut types = String::new();
    let mut params = String::from("__rpc_stamp: Int = 0;\n");
    let mut bus = String::from("publish __ApiRpcEventT;\n");
    let mut fns = String::from(
        "fn __rpc_ev(exposure: Int, rid: Int, slot: Int, kind: Int, body: String) {\n    __ApiRpcEventT <- std::api::RpcEvent { exposure: exposure, rid: rid, slot: slot, kind: kind, stamp: self.__rpc_stamp, body: body };\n}\n",
    );
    let mut birth = String::from("self.__rpc_stamp = std::time::monotonic_ns();\n");
    let mut dissolve = String::new();
    for b in bs {
        let n = b.exposure;
        let slot = if b.instanced {
            format!("(self.__rpc_s_{n} % {SLOT_RADIX})")
        } else if b.width > 1 {
            format!("(self.__rpc_s_{n} - {})", n * SLOT_RADIX)
        } else {
            b.slot.to_string()
        };
        // an instance's exposure is numbered by the instance: read off the key
        let ex = if b.instanced { format!("(self.__rpc_s_{n} / {SLOT_RADIX})") } else { n.to_string() };
        params.push_str(&format!("__rpc_s_{n}: Int = 0;\n"));
        bus.push_str(&format!(
            "subscribe __ApiRpcCallT as __rpc_call_{n} where key == self.__rpc_s_{n};\nsubscribe __ApiRpcHelloT as __rpc_hello_{n} where key == self.__rpc_s_{n};\n"
        ));
        birth.push_str(&format!(
            "if self.__rpc_s_{n} != 0 {{ self.__rpc_ev({ex}, 0, {slot}, 5, \"\"); }}\n"
        ));
        dissolve.push_str(&format!(
            "if self.__rpc_s_{n} != 0 {{ self.__rpc_ev({ex}, 0, {slot}, 6, \"\"); }}\n"
        ));
        fns.push_str(&format!(
            "fn __rpc_hello_{n}(h: std::api::RpcHello) {{ self.__rpc_ev(h.exposure, 0, h.slot, 5, \"\"); }}\n"
        ));
        // GH #1530 step 3: the call is a seam on the receiver. The decoder
        // makes the row's mirror member (its request and context, the
        // user never writes them), the receiver's per-row eater unpacks
        // it into the handler's arguments, and the encoder answers each
        // outcome: a seam through `self`, whose dispatch is the
        // generator's. A body neither codec reads ends the seam, and the
        // call is `malformed`.
        let (src, ty) = mirror_seam(n, &l.name.name, &slot, b, codec, pb);
        fns.push_str(&src);
        types.push_str(&ty);
        fns.push_str(&format!(
            "fn __rpc_call_{n}(c: std::api::RpcCall) {{\n    if c.stamp != self.__rpc_stamp {{\n        self.__rpc_ev(c.exposure, c.rid, {slot}, 3, \"\");\n        return;\n    }}\n    if c.corr != 0 && std::api::__rv_start(c.corr) == 0 {{\n        self.__rpc_ev(c.exposure, c.rid, {slot}, 3, \"\");\n        return;\n    }}\n    self.__rpc_ev(c.exposure, c.rid, {slot}, 4, \"\");\n    self.__rpc_seam_{n}(c) or {{ self.__rpc_ev(c.exposure, c.rid, {slot}, 3, \"\"); }};\n}}\n"
        ));
    }
    // a handler error of a classed error type carries its class
    // (spec/api.md § Error classes); a receiver with none has no such fn
    let classed = bs.iter().flat_map(|b| b.members.iter()).any(|(_, row)| {
        !row.server_error && row.error.as_ref().is_some_and(|e| Wire::Json(codec).class_steps(e).is_some())
    });
    if classed {
        fns.push_str(
            "fn __rpc_err(exposure: Int, rid: Int, slot: Int, class: Int, body: String) {\n    __ApiRpcEventT <- std::api::RpcEvent { exposure: exposure, rid: rid, slot: slot, kind: 1, stamp: self.__rpc_stamp, body: body, class: class };\n}\n",
        );
    }
    // GH #2098: the compiler calls `__on_stop` when a failure stops the
    // receiver, or a quarantine ends it, while it is live. Its queued
    // cells are dropped unrun from then on (a call handed over and not
    // started among them), so each exposure is told what `dissolve()`
    // tells it: this incarnation is gone. A restart is a `birth()`, which
    // announces the next.
    fns.push_str(&format!("fn __on_stop() {{\n{dissolve}}}\n"));
    let src = format!(
        "locus __Tmp {{\n params {{ {params} }}\n bus {{ {bus} }}\n {fns}\n birth() {{ {birth} }}\n dissolve() {{ {dissolve} }}\n}}\n"
    );
    let parsed = parse_members(&src);
    for m in parsed {
        match m {
            LocusMember::Params(pb) => {
                if let Some(LocusMember::Params(have)) = l.members.iter_mut().find(|m| matches!(m, LocusMember::Params(_))) {
                    have.params.extend(pb.params);
                } else {
                    l.members.push(LocusMember::Params(pb));
                }
            }
            LocusMember::Bus(bb) => {
                if let Some(LocusMember::Bus(have)) = l.members.iter_mut().find(|m| matches!(m, LocusMember::Bus(_))) {
                    for member in bb.members {
                        let dup = matches!(&member, hale_syntax::ast::BusMember::Publish { subject, .. }
                            if have.members.iter().any(|h| matches!(h, hale_syntax::ast::BusMember::Publish { subject: s, .. } if s.canonical() == subject.canonical())));
                        if !dup {
                            have.members.push(member);
                        }
                    }
                } else {
                    l.members.push(LocusMember::Bus(bb));
                }
            }
            LocusMember::Lifecycle(lc) if matches!(lc.kind, LifecycleKind::Birth | LifecycleKind::Dissolve) => {
                let existing = l.members.iter_mut().find_map(|m| match m {
                    LocusMember::Lifecycle(have) if have.kind == lc.kind => Some(have),
                    _ => None,
                });
                match existing {
                    Some(have) => {
                        // the plumbing first: the stamp is set and the
                        // announcement made before the author's body runs
                        let mut stmts = lc.body.stmts;
                        stmts.extend(std::mem::take(&mut have.body.stmts));
                        have.body.stmts = stmts;
                    }
                    None => l.members.push(LocusMember::Lifecycle(lc)),
                }
            }
            other => l.members.push(other),
        }
    }
    let _ = span;
    types
}

/// Where the generated mirrors parse (GH #1530 step 3).
const MIRROR_BASE: u32 = API_SYNTH_BASE + 0x0D00_0000;

/// GH #1530 step 3: one exposure's calls as a seam on its receiver, and the
/// declarations it reads. For the binding `n`:
///
/// - the mirror: per row `k`, `__RpcIn_<n>_<k> { at; req; ctx; }`, its
///   request and context as the decoder read them, and the set of them,
///   `__RpcIn_<n>` (the row itself when there is one); `__RpcAt_<n>`, the
///   call's identity carried beside the value (its exposure, its request
///   id, and whether it arrived as protobuf);
/// - the outcomes: per row `__RpcOk_<n>_<k>` and, for a declared error,
///   `__RpcErr_<n>_<k>`, and `__RpcServerError_<n>` (a handler that
///   violated), the set `__RpcOut_<n>`;
/// - on the receiver, `__rpc_decode_<n>` (one decoder hop: JSON, or
///   protobuf for a body that says `pb:`), an eater per row,
///   `__rpc_row_<n>_<k>`, which unpacks its member into the handler's
///   arguments (the context last), and `__rpc_encode_<n>`, which publishes
///   each outcome;
/// - the seam, `__rpc_seam_<n>(c) { c -> self.__rpc_decode_<n> -> self ->
///   self.__rpc_encode_<n>; or end; }`, which `seam_expand` stitches: the
///   locus hop on `self` is the dispatch, one row to one eater.
///
/// These are the generator's own forms: no description, digest, export or
/// client names them.
fn mirror_seam(n: i64, receiver: &str, slot: &str, b: &Binding, codec: &Codec<'_>, pb: &PbCodec<'_>) -> (String, String) {
    // the types are the program's, so they name the receiver as well as the exposure
    let t = format!("{n}_{receiver}");
    let pbc = PbCodec { surface: &b.surface, ..*pb };
    let mut types = format!("type __RpcAt_{t} {{ exposure: Int; rid: Int; pb: Bool; }}\ntype __RpcBad_{t} {{ }}\n");
    let mut ins: Vec<String> = Vec::new();
    let mut outs: Vec<String> = Vec::new();
    let mut fns = String::new();
    let mut decode = format!(
        "fn __rpc_decode_{n}(c: std::api::RpcCall) -> __RpcIn_{t} fallible(__RpcBad_{t}) {{\n    let __at = __RpcAt_{t} {{ exposure: c.exposure, rid: c.rid, pb: {} }};\n",
        if b.grpc { "std::str::starts_with(c.body, \"pb:\")" } else { "false" }
    );
    let mut encode = format!("fn __rpc_encode_{n}(o: __RpcOut_{t}) {{\n    match o {{\n");
    let bail = format!("fail __RpcBad_{t} {{ }};");
    let ctx_ty = |row: &Row| if row.served_ctx { "std::api::ServedContext" } else { "std::api::Context" };
    for (k, row) in &b.members {
        let inn = format!("__RpcIn_{t}_{k}");
        ins.push(inn.clone());
        let mut fields = format!("at: __RpcAt_{t};");
        if let Some(te) = &row.request {
            fields.push_str(&format!(" req: {};", crate::surfaces::type_text(te)));
        }
        if row.takes_ctx {
            fields.push_str(&format!(" ctx: {};", ctx_ty(row)));
        }
        types.push_str(&format!("type {inn} {{ {fields} }}\n"));
        // the decoder's arm for the row
        decode.push_str(&format!("    if c.member == {k} {{\n"));
        if row.served_ctx {
            decode.push_str("        let __ctx = std::api::ServedContext { caller: c.caller, role: c.role, request_id: c.rid, via: c.via, exposure: c.exposure_name, generation: c.generation };\n");
        } else if row.takes_ctx {
            decode.push_str("        let __ctx = std::api::Context { caller: c.caller, role: c.role, request_id: c.rid, via: c.via };\n");
        }
        let build = {
            let mut inits = vec!["at: __at".to_string()];
            if row.request.is_some() {
                inits.push("req: __req".to_string());
            }
            if row.takes_ctx {
                inits.push("ctx: __ctx".to_string());
            }
            format!("return {inn} {{ {} }};\n", inits.join(", "))
        };
        if let Some(te) = &row.request {
            if b.grpc {
                decode.push_str("        if __at.pb {\n");
                decode.push_str(&Wire::Pb(&pbc).decode(row, te, &bail));
                decode.push_str(&format!("        {build}        }}\n"));
            }
            decode.push_str(&Wire::Json(codec).decode(row, te, &bail));
        }
        decode.push_str(&format!("        {build}    }}\n"));
        // the row's eater: the member unpacked into the handler's arguments
        let mut args: Vec<&str> = Vec::new();
        if row.request.is_some() {
            args.push("x.req");
        }
        if row.takes_ctx {
            args.push("x.ctx");
        }
        let call = format!("self.{}({})", row.method, args.join(", "));
        let ok = format!("__RpcOk_{t}_{k}");
        outs.push(ok.clone());
        types.push_str(&format!(
            "type {ok} {{ at: __RpcAt_{t};{} }}\n",
            row.response.as_ref().map_or(String::new(), |r| format!(" v: {};", crate::surfaces::type_text(r)))
        ));
        let on_fail = match (&row.error, row.server_error) {
            (None, _) => None,
            (Some(_), true) => Some(format!("return __RpcServerError_{t} {{ at: x.at }};")),
            (Some(e), false) => {
                let er = format!("__RpcErr_{t}_{k}");
                outs.push(er.clone());
                types.push_str(&format!("type {er} {{ at: __RpcAt_{t}; e: {}; }}\n", crate::surfaces::type_text(e)));
                Some(format!("return {er} {{ at: x.at, e: err }};"))
            }
        };
        let or = on_fail.map(|f| format!(" or {{ {f} }}")).unwrap_or_default();
        fns.push_str(&format!("fn __rpc_row_{n}_{k}(x: {inn}) -> __RpcOut_{t} {{\n"));
        match &row.response {
            Some(_) => {
                fns.push_str(&format!("    let __v = {call}{or};\n"));
                fns.push_str(&format!("    return {ok} {{ at: x.at, v: __v }};\n}}\n"));
            }
            None => {
                fns.push_str(&format!("    {call}{or};\n"));
                fns.push_str(&format!("    return {ok} {{ at: x.at }};\n}}\n"));
            }
        }
        // the encoder's arms for the row's outcomes
        let publish = |kind: u8, body: String| format!("self.__rpc_ev(r.at.exposure, r.at.rid, {slot}, {kind}, {body});");
        let ok_body = |w: Wire<'_>| match &row.response {
            Some(r) => w.ok(r, "r.v"),
            None => w.null().to_string(),
        };
        let both = |json: String, pbs: String| {
            if b.grpc {
                format!("if r.at.pb {{ {pbs} }} else {{ {json} }}")
            } else {
                json
            }
        };
        encode.push_str(&format!(
            "        {ok}(r) -> {{ {} }},\n",
            both(publish(0, ok_body(Wire::Json(codec))), publish(0, ok_body(Wire::Pb(&pbc))))
        ));
        if let (Some(e), false) = (&row.error, row.server_error) {
            // a classed error type's handler error carries the class its
            // variant declares (spec/api.md § Error classes): the encoder
            // numbers it from the `__RpcErr` member's error and publishes
            // through `__rpc_err`; any other publishes as it always has
            let err_event = |w: Wire<'_>| match Wire::Json(codec).class_steps(e) {
                Some(steps) => format!("{steps}self.__rpc_err(r.at.exposure, r.at.rid, {slot}, __class, {});", w.err(row, e)),
                None => publish(1, w.err(row, e)),
            };
            encode.push_str(&format!(
                "        __RpcErr_{t}_{k}(r) -> {{ let err = r.e; {} }},\n",
                both(err_event(Wire::Json(codec)), err_event(Wire::Pb(&pbc)))
            ));
        }
    }
    decode.push_str(&format!("    {bail}\n}}\n"));
    outs.push(format!("__RpcServerError_{t}"));
    types.push_str(&format!("type __RpcServerError_{t} {{ at: __RpcAt_{t}; }}\n"));
    encode.push_str(&format!(
        "        __RpcServerError_{t}(r) -> {{ self.__rpc_ev(r.at.exposure, r.at.rid, {slot}, 2, \"\"); }},\n    }}\n}}\n"
    ));
    // a set of one is its member
    let set = |name: String, members: &[String]| match members {
        [one] => format!("type {name} = {one};\n"),
        many => format!("type {name} = {};\n", many.join(" | ")),
    };
    types.push_str(&set(format!("__RpcIn_{t}"), &ins));
    types.push_str(&set(format!("__RpcOut_{t}"), &outs));
    fns.push_str(&decode);
    fns.push_str(&encode);
    fns.push_str(&format!(
        "seam __rpc_seam_{n}(c: std::api::RpcCall) {{\n    c -> self.__rpc_decode_{n} -> self -> self.__rpc_encode_{n};\n    or end;\n}}\n"
    ));
    (fns, types)
}

/// Which codec a call crosses by: the row's JSON, or its protobuf.
#[derive(Clone, Copy)]
enum Wire<'a> {
    Json(&'a Codec<'a>),
    Pb(&'a PbCodec<'a>),
}

impl Wire<'_> {
    /// Statements that decode the call's body as the request into `__req`.
    fn decode(&self, row: &Row, te: &TypeExpr, bail: &str) -> String {
        let _ = row;
        match self {
            Wire::Json(c) => c.decode(te, "c.body", "__req", bail),
            Wire::Pb(p) => format!(
                "let __raw = std::text::base64::decode(c.body[4..len(c.body)]);\n{}",
                p.decode(te, "__raw", "__req", bail)
            ),
        }
    }
    /// The text of a result body.
    fn ok(&self, te: &TypeExpr, v: &str) -> String {
        match self {
            Wire::Json(c) => c.encode(te, v),
            Wire::Pb(p) => format!("\"pb::\" + std::text::base64::encode({})", p.encode(te, v)),
        }
    }
    /// The body of a result of nothing.
    fn null(&self) -> &'static str {
        match self {
            Wire::Json(_) => "\"null\"",
            Wire::Pb(_) => "\"pb::\"",
        }
    }
    fn shapes(&self) -> &Shapes<'_> {
        match self {
            Wire::Json(c) => c.shapes,
            Wire::Pb(p) => p.shapes,
        }
    }
    /// For an error type whose variants declare error classes (spec/api.md
    /// § Error classes), the statements that number `err`'s class into
    /// `__class` (`crate::surfaces::ERROR_CLASSES`' order from 1, 0 for a
    /// variant declaring none); `None` for any other error type, whose
    /// handler error is unclassed.
    fn class_steps(&self, te: &TypeExpr) -> Option<String> {
        let shapes = self.shapes();
        let te = shapes.dealias(te);
        let TypeClass::Enum { name, variants } = shapes.classify(&te) else { return None };
        if variants.iter().all(|v| v.class.is_none()) {
            return None;
        }
        let mut arms = String::new();
        for v in variants {
            let Some(c) = &v.class else { continue };
            let n = crate::surfaces::ERROR_CLASSES.iter().position(|r| r.word == c.name)? + 1;
            let pat = if v.fields.is_empty() {
                format!("{name}::{}", v.name.name)
            } else {
                format!("{name}::{}({})", v.name.name, vec!["_"; v.fields.len()].join(", "))
            };
            arms.push_str(&format!("{pat} -> {{ __class = {n}; }}, "));
        }
        Some(format!("let mut __class = 0; match err {{ {arms}_ -> {{ }}, }} "))
    }
    /// The text of a handler error's body: a protobuf one names its message.
    fn err(&self, row: &Row, te: &TypeExpr) -> String {
        match self {
            Wire::Json(c) => c.encode(te, "err"),
            Wire::Pb(p) => format!(
                "\"pb:{}:\" + std::text::base64::encode({})",
                p.message(&row.member, "Error", te),
                p.encode(te, "err")
            ),
        }
    }
}

// ---- the holder of an exposure, and the main locus that places its listener (GH #1565) ----

/// One way a main locus holds a locus: the params from the main locus down
/// to it, each the locus that declares the param and the param.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Chain {
    pub main: String,
    /// `(owner, field)`, the main locus's first; the last field is the held
    /// locus.
    pub fields: Vec<(String, String)>,
}

impl Chain {
    /// The fields as a path from the main locus: `admin.server`.
    pub(crate) fn path(&self) -> String {
        self.fields.iter().map(|(_, f)| f.as_str()).collect::<Vec<_>>().join(".")
    }
}

/// Every locus the programs declare, by name.
pub(crate) fn loci_by_name<'a>(programs: &[&'a Program]) -> BTreeMap<&'a str, &'a LocusDecl> {
    let mut loci = BTreeMap::new();
    for p in programs {
        for d in p.items.iter() {
            if let TopDecl::Locus(l) = d {
                loci.insert(l.name.name.as_str(), l);
            }
        }
    }
    loci
}

/// The params of a locus in declaration order, each its name and its type
/// as written (the declared type, or the path of its literal).
fn params_in_order(l: &LocusDecl) -> Vec<(&ParamDecl, Option<String>)> {
    let types = crate::surfaces::param_types(l);
    l.members
        .iter()
        .filter_map(|m| match m {
            LocusMember::Params(pb) => Some(pb.params.iter()),
            _ => None,
        })
        .flatten()
        .map(|p| (p, types.get(&p.name.name).cloned()))
        .collect()
}

/// Every chain by which a main locus holds `holder` through its params and
/// theirs: the placed tree, which only a main locus roots.
pub(crate) fn holder_chains(loci: &BTreeMap<&str, &LocusDecl>, holder: &str) -> Vec<Chain> {
    fn walk<'a>(
        loci: &BTreeMap<&str, &'a LocusDecl>,
        l: &'a LocusDecl,
        holder: &str,
        main: &str,
        path: &mut Vec<(String, String)>,
        on: &mut BTreeSet<String>,
        out: &mut Vec<Chain>,
    ) {
        if path.len() >= 16 {
            return;
        }
        for (p, ty) in params_in_order(l) {
            let Some(ty) = ty else { continue };
            path.push((l.name.name.clone(), p.name.name.clone()));
            if ty == holder {
                out.push(Chain { main: main.to_string(), fields: path.clone() });
            } else if let Some(child) = loci.get(ty.as_str()) {
                if !child.is_main && on.insert(ty.clone()) {
                    walk(loci, child, holder, main, path, on, out);
                    on.remove(&ty);
                }
            }
            path.pop();
        }
    }
    let mut out = Vec::new();
    for (name, l) in loci {
        if !l.is_main || *name == holder {
            continue;
        }
        let mut on = BTreeSet::from([name.to_string()]);
        walk(loci, l, holder, name, &mut Vec::new(), &mut on, &mut out);
    }
    out
}

/// The placement entry a main locus writes for `field`.
pub(crate) fn placement_entry<'a>(main: &'a LocusDecl, field: &str) -> Option<&'a hale_syntax::ast::PlacementEntry> {
    main.members.iter().find_map(|m| match m {
        LocusMember::Placement(pb) => pb.entries.iter().find(|e| e.field.name == field),
        _ => None,
    })
}

/// Whether a placement entry puts its field where a listener can run: a
/// named cooperative pool `where async_io`, the one place an accept or a
/// read parks a coroutine instead of the thread.
pub(crate) fn hosts_listener(e: &hale_syntax::ast::PlacementEntry) -> bool {
    use hale_syntax::ast::{PlacementConstraint, PlacementSpec};
    matches!(&e.spec, PlacementSpec::Cooperative { pool: Some(p), .. } if p.name != "main")
        && e.constraints.iter().any(|c| matches!(c.kind, PlacementConstraint::AsyncIo))
}

/// How many instances a placement entry fans its field into.
pub(crate) fn entry_replicas(e: &hale_syntax::ast::PlacementEntry) -> i64 {
    match &e.spec {
        hale_syntax::ast::PlacementSpec::Pinned { replicas: Some(k), .. } => *k,
        _ => 1,
    }
}

/// Whether an address written in a holder reads the holder (`self.bind`):
/// then the main locus can read it only once the holder is built.
pub(crate) fn reads_holder(e: &Expr) -> bool {
    let mut e = e.clone();
    let mut found = false;
    walk_expr_mut(&mut e, &mut |x| {
        if matches!(x, Expr::KwSelf(_)) {
            found = true;
        }
    });
    found
}

/// An exposure's listener address (`bind:`, `path:`), written in its
/// holder, as the main locus reads it: the listener is a param of the main
/// locus born after the param the chain starts at, so each `self.<param>`
/// the address reads is the holder's field as its construction built it,
/// read down the chain (`self.server.bind`), whatever literal built it (a
/// default, or an override at a construction of the main locus). A method
/// of `self` or `self` itself cannot be read there; the error names it.
pub(crate) fn address_for_main(chain: &Chain, e: &Expr) -> Result<Expr, String> {
    rebase_for_main(chain, e, false)
}

/// An `http::Rest` exposure's `fallback:`, written in its holder, as the
/// main locus reaches it, as its address is (`address_for_main`): the
/// listener reads it off the holder as built. `self` itself is the holder
/// (a holder that is its own handler), read down the chain
/// (`self.server`); a method of the holder cannot be read there, and the
/// error names it.
pub(crate) fn fallback_for_main(chain: &Chain, e: &Expr) -> Result<Expr, String> {
    rebase_for_main(chain, e, true)
}

fn rebase_for_main(chain: &Chain, e: &Expr, whole_self: bool) -> Result<Expr, String> {
    const MAIN_SELF: &str = "__rpc_main_self";
    let mut out = fresh(e);
    let mut err: Option<String> = None;
    walk_expr_mut(&mut out, &mut |x| {
        if err.is_some() {
            return;
        }
        match x {
            Expr::Call { callee, .. } if matches!(callee.as_ref(), Expr::Field { receiver, .. } if matches!(receiver.as_ref(), Expr::KwSelf(_))) => {
                if let Expr::Field { name, .. } = callee.as_ref() {
                    err = Some(format!("`self.{}(…)`, a method of the holder", name.name));
                }
            }
            Expr::Field { receiver, .. } if matches!(receiver.as_ref(), Expr::KwSelf(_)) => {
                let sp = receiver.span();
                let mut base = Expr::Ident(Ident::new(MAIN_SELF, sp));
                for (_, f) in &chain.fields {
                    base = Expr::Field { receiver: Box::new(base), name: Ident::new(f, sp), span: sp };
                }
                *receiver = Box::new(base);
            }
            Expr::KwSelf(sp) if whole_self => {
                let sp = *sp;
                let mut base = Expr::Ident(Ident::new(MAIN_SELF, sp));
                for (_, f) in &chain.fields {
                    base = Expr::Field { receiver: Box::new(base), name: Ident::new(f, sp), span: sp };
                }
                *x = base;
            }
            Expr::KwSelf(_) => err = Some("`self` itself".to_string()),
            _ => {}
        }
    });
    if let Some(e) = err {
        return Err(e);
    }
    walk_expr_mut(&mut out, &mut |x| {
        if let Expr::Ident(i) = x {
            if i.name == MAIN_SELF {
                *x = Expr::KwSelf(i.span);
            }
        }
    });
    Ok(out)
}

/// Whether a serve site's transport has a listener the compiler adds: a
/// socket transport (`unix::Rpc`, `http::Rpc`, `mcp::Rpc`, `grpc::Rpc`),
/// written at the site or held as a param of the holder.
pub(crate) fn has_listener(l: &LocusDecl, transport: Option<&Expr>) -> bool {
    unix_path_of(l, transport).is_some() || http_bind_of(l, transport).is_some()
}

/// The address a site's listener binds, as written in its holder.
pub(crate) fn listener_address(l: &LocusDecl, transport: Option<&Expr>) -> Option<Expr> {
    unix_path_of(l, transport).or_else(|| http_bind_of(l, transport))
}

/// An `http::Rest` transport's `fallback:`, written at the serve site or
/// in the param that holds the transport.
pub(crate) fn rest_fallback_of(l: &LocusDecl, transport: Option<&Expr>) -> Option<Expr> {
    let lit: &Expr = match transport? {
        e @ Expr::Struct { .. } => e,
        e => {
            let f = crate::surfaces::self_field(e)?;
            l.members.iter().find_map(|m| match m {
                LocusMember::Params(pb) => pb.params.iter().find_map(|p| match &p.init {
                    ParamInit::Value(v) if p.name.name == f => Some(v),
                    _ => None,
                }),
                _ => None,
            })?
        }
    };
    match lit {
        Expr::Struct { path, inits, .. } if is_http_rest(path) => {
            inits.iter().find(|i| i.name.name == "fallback").map(|i| fresh(&i.value))
        }
        _ => None,
    }
}

/// An `http::Rest` transport's `hubs:` (GH #1780), written at the serve
/// site or in the param that holds the transport, as written.
pub(crate) fn rest_hubs_of(l: &LocusDecl, transport: Option<&Expr>) -> Option<Expr> {
    let lit: &Expr = match transport? {
        e @ Expr::Struct { .. } => e,
        e => {
            let f = crate::surfaces::self_field(e)?;
            l.members.iter().find_map(|m| match m {
                LocusMember::Params(pb) => pb.params.iter().find_map(|p| match &p.init {
                    ParamInit::Value(v) if p.name.name == f => Some(v),
                    _ => None,
                }),
                _ => None,
            })?
        }
    };
    match lit {
        Expr::Struct { path, inits, .. } if is_http_rest(path) => {
            inits.iter().find(|i| i.name.name == "hubs").map(|i| fresh(&i.value))
        }
        _ => None,
    }
}

/// One hub an `http::Rest` mounts: the path its WebSocket upgrade is
/// taken at, and the main locus's param that is the hub.
#[derive(Debug, Clone)]
pub(crate) struct Mount {
    pub path: String,
    pub field: String,
    pub span: Span,
}

/// `hubs: [("/path", self.hub), …]` as mounts, or the span of the first
/// entry that is not a string literal and a `self.<param>` (the whole value
/// when it is not an array literal).
pub(crate) fn mounts_of(e: &Expr) -> Result<Vec<Mount>, Span> {
    let Expr::Array(items, _) = e else { return Err(e.span()) };
    let mut out = Vec::new();
    for it in items {
        let Expr::Tuple(parts, sp) = it else { return Err(it.span()) };
        match parts.as_slice() {
            [Expr::Literal(Literal::String(path), _), hub] => match crate::surfaces::self_field(hub) {
                Some(f) => out.push(Mount { path: path.clone(), field: f.to_string(), span: *sp }),
                None => return Err(hub.span()),
            },
            _ => return Err(*sp),
        }
    }
    Ok(out)
}

/// The mounts a main locus's `http::Rest` exposures declare, each with
/// the serve site's address as written (`bind:`) and its exposure's name
/// (`as:`), in the order written.
pub(crate) fn locus_mounts(l: &LocusDecl) -> Vec<(Mount, Option<Expr>, Option<String>)> {
    let mut out = Vec::new();
    for (_, site) in crate::surfaces::locus_serve_sites(l) {
        let Some(hubs) = rest_hubs_of(l, site.transport) else { continue };
        let Ok(ms) = mounts_of(&hubs) else { continue };
        let addr = http_bind_of(l, site.transport);
        let name = match site.option("as") {
            Some(Expr::Literal(Literal::String(n), _)) => Some(n.clone()),
            _ => None,
        };
        for m in ms {
            out.push((m, addr.clone(), name.clone()));
        }
    }
    out
}

/// The param of the main locus at the top of `chain` that the
/// constructions down the chain hand to `field`, a param of the locus the
/// chain ends at (GH #1818): each literal on the way supplies the field
/// below it from a `self.<param>` of its own (`Front { hub: self.hub }`).
/// `None` when some construction on the chain does not.
pub(crate) fn passed_from_main(loci: &BTreeMap<&str, &LocusDecl>, chain: &Chain, field: &str) -> Option<String> {
    passed_down(loci, chain, field).map(|(hub, _)| hub)
}

/// [`passed_from_main`]'s param of the main locus, and every param it is
/// forwarded through on the way down, `(locus, param)`, the holder's
/// `field` first: each one below the main locus (GH #1818: each is a
/// `ws::Hub` param the hub expansion types as the standard library's).
pub(crate) fn passed_down(
    loci: &BTreeMap<&str, &LocusDecl>,
    chain: &Chain,
    field: &str,
) -> Option<(String, Vec<(String, String)>)> {
    let mut want = field.to_string();
    let mut via: Vec<(String, String)> = Vec::new();
    // the locus the chain ends at: its last field's type
    let (last_owner, last_field) = chain.fields.last()?;
    let mut below = locus_param_ty(loci.get(last_owner.as_str())?, last_field)?;
    for (owner, f) in chain.fields.iter().rev() {
        via.push((below.clone(), want.clone()));
        let l = loci.get(owner.as_str())?;
        let inits = l.members.iter().find_map(|m| match m {
            LocusMember::Params(pb) => pb.params.iter().find_map(|p| match &p.init {
                ParamInit::Value(Expr::Struct { inits, .. }) if p.name.name == *f => Some(inits),
                _ => None,
            }),
            _ => None,
        })?;
        let value = &inits.iter().find(|i| i.name.name == want)?.value;
        want = crate::surfaces::self_field(value)?.to_string();
        below = owner.clone();
    }
    Some((want, via))
}

/// A mount an `http::Rest` held below a main locus declares (GH #1818):
/// the holder, the mount as written there (its field the holder's param),
/// and the main locus's hub the constructions pass to that param.
#[derive(Debug, Clone)]
pub(crate) struct HeldMount {
    pub holder: String,
    pub mount: Mount,
    pub hub: String,
    /// The params below the main locus the hub is passed through, the
    /// holder's first ([`passed_down`]).
    pub via: Vec<(String, String)>,
    pub addr: Option<Expr>,
    pub name: Option<String>,
}

/// The mounts of the `http::Rest` exposures the loci below main locus `l`
/// hold, each reaching a param of `l` down a chain of constructions
/// ([`passed_from_main`]), one per chain; a mount that reaches none is left
/// out, for the mount laws to refuse. A held exposure's address is kept
/// only when it is a string as written, the one form the hub's description
/// states (the main locus cannot read the holder's fields there).
pub(crate) fn held_mounts(loci: &BTreeMap<&str, &LocusDecl>, l: &LocusDecl) -> Vec<HeldMount> {
    let mut out = Vec::new();
    if !l.is_main {
        return out;
    }
    for holder in loci.values().filter(|h| !h.is_main) {
        let held = locus_mounts(holder);
        if held.is_empty() {
            continue;
        }
        for chain in holder_chains(loci, &holder.name.name).iter().filter(|c| c.main == l.name.name) {
            for (m, addr, name) in &held {
                let Some((hub, via)) = passed_down(loci, chain, &m.field) else { continue };
                out.push(HeldMount {
                    holder: holder.name.name.clone(),
                    mount: m.clone(),
                    hub,
                    via,
                    addr: addr.clone().filter(|a| matches!(a, Expr::Literal(Literal::String(_), _))),
                    name: name.clone(),
                });
            }
        }
    }
    out
}

/// Every mount of a main locus's hubs (GH #1780, #1818): those its own
/// `http::Rest` exposures declare ([`locus_mounts`]), then those held below
/// it ([`held_mounts`]), each mount's field the main locus's hub.
pub(crate) fn main_mounts(
    loci: &BTreeMap<&str, &LocusDecl>,
    l: &LocusDecl,
) -> Vec<(Mount, Option<Expr>, Option<String>)> {
    let mut out = locus_mounts(l);
    for h in held_mounts(loci, l) {
        out.push((Mount { field: h.hub, ..h.mount }, h.addr, h.name));
    }
    out
}

// ---- the literals that build a serving locus (a construction site) ----

/// Every expression of `e`, pre-order, `f` first on each.
pub(crate) fn walk_expr_mut(e: &mut Expr, f: &mut dyn FnMut(&mut Expr)) {
    f(e);
    match e {
        Expr::Binary { left, right, .. } => {
            walk_expr_mut(left, f);
            walk_expr_mut(right, f);
        }
        Expr::Unary { operand, .. } => walk_expr_mut(operand, f),
        Expr::Call { callee, args, .. } => {
            walk_expr_mut(callee, f);
            args.iter_mut().for_each(|a| walk_expr_mut(a, f));
        }
        Expr::Field { receiver, .. } | Expr::Path2 { receiver, .. } => walk_expr_mut(receiver, f),
        Expr::Index { receiver, index, .. } => {
            walk_expr_mut(receiver, f);
            walk_expr_mut(index, f);
        }
        Expr::Tuple(es, _) | Expr::Array(es, _) => es.iter_mut().for_each(|a| walk_expr_mut(a, f)),
        Expr::Struct { inits, .. } => inits.iter_mut().for_each(|i| walk_expr_mut(&mut i.value, f)),
        Expr::Block(b) => walk_block_mut(b, f),
        Expr::If(i) => walk_if_mut(i, f),
        Expr::Match(m) => walk_match_mut(m, f),
        Expr::Sum(a, _) | Expr::Prod(a, _) => walk_expr_mut(a, f),
        Expr::Approx { left, right, tolerance, .. } => {
            walk_expr_mut(left, f);
            walk_expr_mut(right, f);
            walk_expr_mut(tolerance, f);
        }
        Expr::Range { lo, hi, .. } => {
            walk_expr_mut(lo, f);
            walk_expr_mut(hi, f);
        }
        Expr::ArrayRepeat { val, .. } => walk_expr_mut(val, f),
        Expr::Or { inner, disposition, .. } => {
            walk_expr_mut(inner, f);
            match disposition {
                hale_syntax::ast::OrDisposition::Substitute(s) | hale_syntax::ast::OrDisposition::Fail(s, _) => walk_expr_mut(s, f),
                _ => {}
            }
        }
        Expr::Literal(..) | Expr::Ident(_) | Expr::Path(_) | Expr::KwSelf(_) => {}
    }
}

fn walk_if_mut(i: &mut hale_syntax::ast::IfStmt, f: &mut dyn FnMut(&mut Expr)) {
    walk_expr_mut(&mut i.cond, f);
    walk_block_mut(&mut i.then_block, f);
    match i.else_block.as_deref_mut() {
        Some(hale_syntax::ast::ElseBranch::Else(b)) => walk_block_mut(b, f),
        Some(hale_syntax::ast::ElseBranch::ElseIf(e)) => walk_if_mut(e, f),
        None => {}
    }
}

fn walk_match_mut(m: &mut hale_syntax::ast::MatchStmt, f: &mut dyn FnMut(&mut Expr)) {
    walk_expr_mut(&mut m.scrutinee, f);
    for arm in &mut m.arms {
        if let Some(g) = &mut arm.guard {
            walk_expr_mut(g, f);
        }
        match &mut arm.body {
            hale_syntax::ast::MatchArmBody::Expr(e) => walk_expr_mut(e, f),
            hale_syntax::ast::MatchArmBody::Block(b) => walk_block_mut(b, f),
        }
    }
}

pub(crate) fn walk_block_mut(b: &mut Block, f: &mut dyn FnMut(&mut Expr)) {
    for s in &mut b.stmts {
        match s {
            Stmt::Let { value, .. } | Stmt::LetTuple { value, .. } | Stmt::Assign { value, .. } => walk_expr_mut(value, f),
            Stmt::If(i) => walk_if_mut(i, f),
            Stmt::Match(m) => walk_match_mut(m, f),
            Stmt::For { iter, body, .. } => {
                walk_expr_mut(iter, f);
                walk_block_mut(body, f);
            }
            Stmt::While { cond, body, .. } => {
                walk_expr_mut(cond, f);
                walk_block_mut(body, f);
            }
            Stmt::Return(Some(e), _) => walk_expr_mut(e, f),
            Stmt::Fail { value, .. } => walk_expr_mut(value, f),
            Stmt::Block(b) => walk_block_mut(b, f),
            Stmt::Recovery { args, .. } => args.iter_mut().for_each(|a| walk_expr_mut(a, f)),
            Stmt::Violate { payload: Some(p), .. } => walk_expr_mut(p, f),
            Stmt::Send { subject, value, .. } => {
                walk_expr_mut(subject, f);
                walk_expr_mut(value, f);
            }
            Stmt::ShmWrite { max, body, .. } => {
                walk_expr_mut(max, f);
                walk_block_mut(body, f);
            }
            Stmt::Expr(e) => walk_expr_mut(e, f),
            _ => {}
        }
    }
    if let Some(t) = &mut b.tail {
        walk_expr_mut(t, f);
    }
}

fn walk_items_exprs_mut(items: &mut [TopDecl], f: &mut dyn FnMut(&mut Expr)) {
    for d in items {
        match d {
            TopDecl::Fn(func) => walk_block_mut(&mut func.body, f),
            TopDecl::Const(c) => walk_expr_mut(&mut c.value, f),
            TopDecl::Locus(l) => {
                for m in &mut l.members {
                    match m {
                        LocusMember::Params(pb) => {
                            for p in &mut pb.params {
                                if let ParamInit::Value(e) = &mut p.init {
                                    walk_expr_mut(e, f);
                                }
                            }
                        }
                        LocusMember::Lifecycle(lc) => walk_block_mut(&mut lc.body, f),
                        LocusMember::Failure(fd) => walk_block_mut(&mut fd.body, f),
                        LocusMember::Fn(func) => walk_block_mut(&mut func.body, f),
                        _ => {}
                    }
                }
            }
            _ => {}
        }
    }
}

/// Write `key_param: key` into the literal that builds `field` wherever a
/// literal of the serving locus `serving` is written: a program that
/// builds its serving locus from another fn (`Head { commands: Commands {
/// … } }`) overrides the param's default literal, and the instance is
/// numbered in the one that builds it.
/// The struct literals an expression's value may be: itself, or the tails
/// of an `if`'s and a `match`'s arms and of a block, followed in turn; no
/// literal nested inside another's fields.
fn result_literals_mut(e: &mut Expr, f: &mut dyn FnMut(&mut Vec<StructInit>, Span)) {
    match e {
        Expr::Struct { inits, span, .. } => {
            let sp = *span;
            f(inits, sp)
        }
        Expr::Block(b) => {
            if let Some(t) = b.tail.as_deref_mut() {
                result_literals_mut(t, f);
            }
        }
        Expr::If(i) => result_literals_if(i, f),
        Expr::Match(m) => {
            for arm in m.arms.iter_mut() {
                match &mut arm.body {
                    hale_syntax::ast::MatchArmBody::Expr(x) => result_literals_mut(x, f),
                    hale_syntax::ast::MatchArmBody::Block(b) => {
                        if let Some(t) = b.tail.as_deref_mut() {
                            result_literals_mut(t, f);
                        }
                    }
                }
            }
        }
        _ => {}
    }
}

fn result_literals_if(i: &mut hale_syntax::ast::IfStmt, f: &mut dyn FnMut(&mut Vec<StructInit>, Span)) {
    if let Some(t) = i.then_block.tail.as_deref_mut() {
        result_literals_mut(t, f);
    }
    match i.else_block.as_deref_mut() {
        Some(hale_syntax::ast::ElseBranch::Else(b)) => {
            if let Some(t) = b.tail.as_deref_mut() {
                result_literals_mut(t, f);
            }
        }
        Some(hale_syntax::ast::ElseBranch::ElseIf(ei)) => result_literals_if(ei, f),
        None => {}
    }
}

fn number_constructions(items: &mut [TopDecl], serving: &str, renames: &[(Vec<String>, String)], field: &str, key_param: &str, key: i64) {
    walk_items_exprs_mut(items, &mut |e| {
        let Expr::Struct { path, inits, .. } = e else { return };
        if path.segments.last().map(|s| s.name.as_str()) != Some(serving) && !names_locus(path, serving, renames) {
            return;
        }
        // GH #2534: an instance's literal states its number (above): its
        // receivers key under it
        let inst = key_param.strip_prefix("__rpc_s_").and_then(|id| {
            inits.iter().find(|i| i.name.name == format!("__rpc_inst_{id}")).and_then(|i| match i.value {
                Expr::Literal(Literal::Int(n), _) => Some(n),
                _ => None,
            })
        });
        let key = key + inst.unwrap_or(0) * 1000 * SLOT_RADIX;
        for i in inits.iter_mut().filter(|i| i.name.name == field) {
            // the literal the field's value is, or each one it may end in
            // (an `if`'s or a `match`'s arms: #2589 review)
            result_literals_mut(&mut i.value, &mut |inner, sp| {
                if !inner.iter().any(|x| x.name.name == key_param) {
                    inner.push(StructInit { name: Ident::new(key_param, sp), value: lit_int(key, sp), span: sp });
                }
            });
        }
    });
}

#[cfg(test)]
mod receiver_slots {
    /// GH #1946: the runtime holds a slot per receiver in arrays of
    /// `MAX_RECEIVERS`, and keys a slot as `SLOT_RADIX` does; the check's
    /// limit is only as true as the runtime's arrays.
    #[test]
    fn the_runtime_holds_max_receivers_slots() {
        let src = hale_stdlib::API_RUNTIME_SOURCE;
        for array in ["slot_state", "slot_stamp", "slot_gen", "slot_busy", "hello_sent"] {
            let decl = format!("{array}: [Int; {n}] = [0; {n}];", n = super::MAX_RECEIVERS);
            assert!(src.contains(&decl), "api_rpc.hl declares `{decl}`");
        }
        assert!(src.contains(&format!("return self.id * {} + slot;", super::SLOT_RADIX)), "key_of keys by SLOT_RADIX");
        assert!(super::MAX_RECEIVERS as i64 <= super::SLOT_RADIX, "a slot fits within its key");
    }
}

#[cfg(test)]
mod runtime_windows {
    use super::{is_runtime_pos, runtime_source_at, RUNTIME_FILES};

    /// Every file appended on demand parses wholly inside the runtime's
    /// space, so every judgment reads it as stdlib source and never as the
    /// program's own (a window past `is_runtime_pos`'s end put
    /// `crypto_pqc.hl`'s functions in a program's effects manifest), and no
    /// two files' windows overlap.
    #[test]
    fn every_appended_file_is_inside_the_runtime_space_and_alone() {
        for (base, name, src) in RUNTIME_FILES {
            let last = base + src.len() as u32 - 1;
            assert!(is_runtime_pos(base) && is_runtime_pos(last), "{name} [{base:#x}, {last:#x}] is not inside the runtime's space");
            assert_eq!(runtime_source_at(base).map(|f| f.0), Some(name), "{name}'s first byte is another file's");
            assert_eq!(runtime_source_at(last).map(|f| f.0), Some(name), "{name}'s last byte is another file's");
        }
        for (i, (a, an, asrc)) in RUNTIME_FILES.iter().enumerate() {
            for (b, bn, bsrc) in RUNTIME_FILES.iter().skip(i + 1) {
                let (a_end, b_end) = (a + asrc.len() as u32, b + bsrc.len() as u32);
                assert!(a_end <= *b || b_end <= *a, "{an} and {bn} overlap");
            }
        }
    }
}
