//! GH #1417 (R1): the `surface` family — the program's API as rows
//! (spec/api.md § Surfaces and their rows).
//!
//! An `api` block's `rpc` lines and the `@rpc` handlers are one row
//! family: the surface, the member as a caller names it, the handler's
//! request, response and error types with their contract shape hashes
//! (`spec/model.md` § The shape of a type), the pools its locus runs on,
//! and the roles a caller must hold. Each surface's contract digest is
//! folded over its rows (`hale_model::surface::surface_digest`). Nothing
//! else about a locus is read: not its subscriptions, not its `expose`
//! members, not its position in the tree.
//!
//! The serve sites (`api::serve(…)`) and the topic bindings to a hub are
//! NAMED here, as far as a description needs them (the surface, the
//! transport's kind, listener, codec and sources, `as:`, the receivers,
//! `bound:` and `on_full:`; a hub's `as:` and its stream rows), and
//! neither checked nor lowered: their laws and their runtime are R2's
//! and R5's, and a build refuses them ([`unserved_sites`]).
//!
//! One producer ([`surface_rows`]), demanded once per snapshot
//! (`Snapshot::demand_surface_rows`): the check's surface laws read it
//! (`CheckInputs::surfaces`), the model projects its surfaces and rows,
//! and `hale check --api` renders the inventory and the descriptions
//! from it.

use std::collections::{BTreeMap, BTreeSet};

use hale_syntax::ast::{
    Block, ElseBranch, Expr, FnDecl, LifecycleKind, LocusDecl, LocusMember, MatchArmBody,
    ParamDecl, ParamInit, Program, ServeSite, Stmt, TopDecl, TypeDeclBody, TypeExpr,
};
use hale_syntax::{Diag, Span};

use crate::alloc_summary::{DeclId, FnKey};
use crate::placement::{DomainKind, PlacementTable};
use crate::symbol::Bundle;
use crate::topic_identity::{ShapeForm, Shapes, TopicRows};

/// The error classes a variant of a handler's error type may declare
/// (`@not_found Missing`, spec/api.md § Error classes), in the order of
/// `std::api::ErrorClass` after its `Unclassed`, each with the HTTP status
/// and the gRPC code a transport answers it with. A handler error of an
/// unclassed variant (or of a record) keeps HTTP 422 and gRPC
/// `FAILED_PRECONDITION` (9).
pub const ERROR_CLASSES: &[ErrorClassRow] = &[
    ErrorClassRow { word: "not_found", variant: "NotFound", http: 404, grpc: 5 },
    ErrorClassRow { word: "conflict", variant: "Conflict", http: 409, grpc: 10 },
    ErrorClassRow { word: "invalid", variant: "Invalid", http: 422, grpc: 3 },
    ErrorClassRow { word: "forbidden", variant: "Forbidden", http: 403, grpc: 7 },
    ErrorClassRow { word: "unavailable", variant: "Unavailable", http: 503, grpc: 14 },
];

/// One row of [`ERROR_CLASSES`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ErrorClassRow {
    /// The class as a variant declares it, and as a description names it.
    pub word: &'static str,
    /// Its `std::api::ErrorClass` variant.
    pub variant: &'static str,
    pub http: u16,
    pub grpc: u8,
}

/// The class `word` names, if it is one.
pub fn error_class(word: &str) -> Option<&'static ErrorClassRow> {
    ERROR_CLASSES.iter().find(|c| c.word == word)
}

/// The `surface` family of one bundle.
#[derive(Debug, Clone, Default)]
pub struct SurfaceRows {
    /// Every surface, by name.
    pub surfaces: Vec<Surface>,
    /// Every row, by surface and member as bytes; two rows of one member
    /// in one surface (law 3) are both kept, in declaration order.
    pub rows: Vec<Row>,
    /// The serve sites, in declaration order.
    pub serves: Vec<Serve>,
    /// The hubs the topic bindings name, in declaration order.
    pub hubs: Vec<Hub>,
    /// The entry's name: the inventory's `app`.
    pub app: Option<String>,
    /// The named faces the entry's main locus declares (`dna::Face`
    /// params), in declaration order.
    pub faces: Vec<Face>,
}

/// A named face: a `dna::Face` param of the main locus (spec/dna.md §
/// Faces). Read as written: the application's seed path, the roles it
/// acts under, the surfaces it consumes and the port it is served on.
#[derive(Debug, Clone)]
pub struct Face {
    /// The param's name: the face's (`admin`, `product`).
    pub name: String,
    pub app: String,
    pub roles: Vec<String>,
    pub consumes: Vec<String>,
    pub port: i64,
    pub span: Span,
}

/// The declaration of the DNA core's `Face` (`dna/core/face.hl`), as the
/// cross-seed rename mangles it.
const FACE_DECL_SUFFIX: &str = "___face__Face";

/// The text of the DNA core's `face` module: what the toolchain embeds, and
/// what `vendor/dna` is materialized from (`hale dna upgrade`).
const CORE_FACE_SOURCE: &str = include_str!("../../../dna/core/face.hl");

/// Whether a path names the DNA core's `Face`, by what it resolves to and
/// not by how the import spells it: the path's mangled name (the bundle's
/// import renames) is a type declared in a source file that is the core's
/// own `face` module, byte for byte (the load records each file's digest),
/// so a user library's `face.hl` is not it, however it is named or
/// accompanied.
fn is_face_path(
    path: &hale_syntax::ast::QualifiedName,
    renames: &[(Vec<String>, String)],
    declared_in_core: &BTreeSet<&str>,
) -> bool {
    let segs: Vec<String> = path.segments.iter().map(|s| s.name.clone()).collect();
    match renames.iter().find(|(k, _)| *k == segs) {
        Some((_, m)) => m.ends_with(FACE_DECL_SUFFIX) && declared_in_core.contains(m.as_str()),
        None => false,
    }
}

/// The faces a locus declares: its params of type `dna::Face`, built by
/// the literal `dna::Face { app: "…", roles: "a b", consumes: "S T",
/// port: N }` (the lists are space-separated names).
pub fn locus_faces(l: &LocusDecl, renames: &[(Vec<String>, String)], core_types: &BTreeSet<&str>) -> Vec<Face> {
    use hale_syntax::ast::Literal;
    let text = |e: &Expr| match e {
        Expr::Literal(Literal::String(s), _) => Some(s.clone()),
        _ => None,
    };
    let list = |e: &Expr| text(e).map(|t| t.split_whitespace().map(str::to_string).collect()).unwrap_or_default();
    let mut out = Vec::new();
    for m in &l.members {
        let LocusMember::Params(pb) = m else { continue };
        for p in &pb.params {
            let literal = match &p.init {
                ParamInit::Value(e @ Expr::Struct { path, .. }) if is_face_path(path, renames, core_types) => e,
                _ => continue,
            };
            let Expr::Struct { inits, .. } = literal else { continue };
            let field = |n: &str| inits.iter().find(|i| i.name.name == n).map(|i| &i.value);
            out.push(Face {
                name: p.name.name.clone(),
                app: field("app").and_then(text).unwrap_or_default(),
                roles: field("roles").map(list).unwrap_or_default(),
                consumes: field("consumes").map(list).unwrap_or_default(),
                port: match field("port") {
                    Some(Expr::Literal(Literal::Int(n), _)) => *n,
                    _ => 0,
                },
                span: p.name.span,
            });
        }
    }
    out
}

/// A surface: an `api` block (two blocks of one name are one surface),
/// or the seed's default surface, which its `@rpc` handlers feed.
#[derive(Debug, Clone)]
pub struct Surface {
    pub name: String,
    /// The first `api` block of the name, or the first `@rpc` of a
    /// default surface.
    pub span: Span,
    /// The contract digest over the surface's rows.
    pub digest: u64,
    /// GH #1674: the doc comment of the first `api` block of the name that
    /// has one; none for a default surface. Not part of the digest.
    pub doc: Option<String>,
}

/// One row: an `rpc` line, or an `@rpc` handler.
#[derive(Debug, Clone)]
pub struct Row {
    pub surface: String,
    /// The handler as a caller names it: `Locus::fn`, the locus as the
    /// row's author wrote it (`lib::Orders::cancel`).
    pub member: String,
    /// The locus declaration the row names, by its post-merge name.
    pub locus: String,
    pub method: String,
    /// The roles a caller must hold, as written.
    pub requires: Vec<(String, Span)>,
    /// The `rpc` line, or the `@rpc` attribute.
    pub span: Span,
    /// From `@rpc` rather than an `api` block.
    pub from_attr: bool,
    /// A signature row: it names its shape and no handler (spec/api.md §
    /// Imported surfaces).
    pub signature: bool,
    /// The route the row is served at over `http::Rest`, as written
    /// (`at "METHOD /path" status: N`); not part of the digest.
    pub route: Option<hale_syntax::ast::RpcRoute>,
    /// The row's position among the bundle's rows as written: a
    /// surface's rows in the order its author wrote them.
    pub written_at: usize,
    pub handler: Handled,
    /// GH #1674: the row's doc comment, or its handler's when the row has
    /// none (an `@rpc` row's is its handler's). Not part of the digest.
    pub doc: Option<String>,
}

/// What a row's `Locus::fn` resolves to.
#[derive(Debug, Clone)]
pub enum Handled {
    /// A member fn of a declared locus.
    Fn(Handler),
    /// No locus of the name is declared; the declared loci, for a
    /// did-you-mean.
    NoLocus { loci: Vec<String> },
    /// The locus declares no fn of the name; its fns, for a
    /// did-you-mean.
    NoFn { fns: Vec<String> },
    /// The name is the locus's lifecycle method, mode or `on_failure`.
    NotAHandler { kind: &'static str },
    /// `@rpc` on a free fn.
    FreeFn,
}

/// A handler's signature, as the rows read it.
#[derive(Debug, Clone)]
pub struct Handler {
    /// The summary's key for the fn: the may-violate judgment's join.
    /// `None` for a signature row, which names no fn.
    pub key: Option<FnKey>,
    pub name_span: Span,
    /// The value parameters, a trailing `ctx: std::api::Context`
    /// excluded: each its name, type and span.
    pub params: Vec<(String, TypeExpr, Span)>,
    /// The first value parameter's type.
    pub request: Option<RowTy>,
    /// The return type; `None` for `()`.
    pub response: Option<RowTy>,
    /// `E` of `fallible(E)`.
    pub error: Option<RowTy>,
    /// The error type is `ClosureViolation`.
    pub server_error: bool,
    /// Every pool an instance of the locus runs on, sorted.
    pub pools: Vec<String>,
    /// GH #1674: the handler fn's doc comment.
    pub doc: Option<String>,
    /// GH #1674: the doc comment of the request's parameter, which a
    /// document states for the request in place of its type's.
    pub request_doc: Option<String>,
}

/// A type a row names.
#[derive(Debug, Clone)]
pub struct RowTy {
    pub te: TypeExpr,
    /// As the signature writes it.
    pub display: String,
    /// Its contract shape and that shape's hash.
    pub shape: String,
    pub hash: u64,
}

/// A transport instance's source, as the program names it: the param
/// (`self.bearer`) and its locus type; `kernel` for the Unix
/// transport's peer credentials, which has no type.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Source {
    pub source: String,
    pub ty: Option<String>,
}

/// What a transport instance's literal says: its kind (`http`, `unix`,
/// `ws`, … the path's namespace), its address (`bind:` or `path:`), its
/// codec (`codec:`, `json` when it names none), its bearer source
/// (`principals:`) and its role source (`roles:`).
#[derive(Debug, Clone)]
pub struct Transport {
    pub kind: String,
    pub address: Option<String>,
    pub codec: String,
    pub principals: Option<Source>,
    pub roles: Option<Source>,
    /// `as:` on the literal: a hub's exposure name.
    pub name: Option<String>,
}

/// A serve site, named: `api::serve(SURFACE, TRANSPORT, as: NAME,
/// receivers: { TYPE: INSTANCE, … }, bound: N, on_full: POLICY)`.
#[derive(Debug, Clone)]
pub struct Serve {
    /// The surface as written.
    pub surface: Option<String>,
    pub transport: Option<Transport>,
    /// `as:`.
    pub name: Option<String>,
    /// The receivers: the bound ones as written, then each locus type
    /// the surface's rows name that the serving locus holds exactly one
    /// of, inferred.
    pub receivers: Vec<Receiver>,
    pub bound: Option<i64>,
    pub on_full: Option<String>,
    /// The locus whose body holds the site.
    pub serving_locus: String,
    pub span: Span,
}

/// One receiver of a serve site.
#[derive(Debug, Clone)]
pub struct Receiver {
    /// The locus type, as written.
    pub ty: String,
    /// The instance, as written (`self.orders`).
    pub instance: String,
    /// Bound in `receivers:` rather than inferred.
    pub explicit: bool,
    /// The pool the instance runs on, when the placement table places it.
    pub pool: Option<String>,
}

/// A hub: a param of a transport type the program binds topics to.
#[derive(Debug, Clone)]
pub struct Hub {
    /// `self.<param>`.
    pub instance: String,
    pub transport: Transport,
    pub streams: Vec<Stream>,
    pub span: Span,
    /// The exposure whose `http::Rest` mounts it (`hubs:`, GH #1780), whose
    /// description lists its streams.
    pub mounted_on: Option<String>,
}

/// One stream row of a hub: a topic binding to it.
#[derive(Debug, Clone)]
pub struct Stream {
    pub topic: String,
    /// The topic's wire subject.
    pub subject: String,
    /// `out` for a topic the program publishes, `in` otherwise.
    pub direction: &'static str,
    pub payload: Option<RowTy>,
    pub codec: String,
    pub bound: Option<u64>,
    pub on_full: Option<String>,
    /// A hub binding provides no replay in v1.
    pub replay: bool,
    pub requires: Vec<(String, Span)>,
    pub span: Span,
}

impl Row {
    /// The route as the digest and the description write it: `METHOD
    /// /path/:param STATUS`, or the text as written when it is malformed
    /// (law 9 refuses it). `None` for a row with no route.
    pub fn canonical_route(&self) -> Option<String> {
        let r = self.route.as_ref()?;
        Some(match crate::rest_routes::parse(r) {
            Ok(p) => format!("{} {} {}", p.method, p.pattern(), p.status),
            Err(_) => r.text.clone(),
        })
    }

    /// The member's digest (spec/api.md § The contract digest): its row's
    /// line alone, so adding a member leaves every other member's as it is.
    pub fn member_digest(&self) -> u64 {
        let h = match &self.handler {
            Handled::Fn(h) => Some(h),
            _ => None,
        };
        let requires: Vec<String> = self.requires.iter().map(|(n, _)| n.clone()).collect();
        hale_model::surface::member_digest(&hale_model::surface::DigestLine {
            member: &self.member,
            request: h.and_then(|h| h.request.as_ref()).map(|t| t.hash),
            response: h.and_then(|h| h.response.as_ref()).map(|t| t.hash),
            error: h.and_then(|h| h.error.as_ref()).map(|t| t.hash),
            requires: &requires,
            route: self.canonical_route().as_deref(),
        })
    }
}

impl SurfaceRows {
    /// The rows of `surface`, by member.
    pub fn rows_of<'s>(&'s self, surface: &'s str) -> impl Iterator<Item = &'s Row> + 's {
        self.rows.iter().filter(move |r| r.surface == surface)
    }

    pub fn surface(&self, name: &str) -> Option<&Surface> {
        self.surfaces.iter().find(|s| s.name == name)
    }

    /// Whether the bundle declares any surface, serve site or hub.
    pub fn is_empty(&self) -> bool {
        self.surfaces.is_empty() && self.serves.is_empty() && self.hubs.is_empty()
    }
}

impl Hub {
    /// The hub's stream digest over its stream rows.
    pub fn digest(&self) -> u64 {
        let reqs: Vec<Vec<String>> =
            self.streams.iter().map(|s| s.requires.iter().map(|(r, _)| r.clone()).collect()).collect();
        let lines: Vec<hale_model::surface::StreamLine<'_>> = self
            .streams
            .iter()
            .zip(&reqs)
            .map(|(s, r)| hale_model::surface::StreamLine {
                topic: &s.topic,
                payload: s.payload.as_ref().map_or(0, |p| p.hash),
                direction: s.direction,
                codec: &s.codec,
                bound: s.bound.unwrap_or(0),
                on_full: s.on_full.as_deref().unwrap_or("-"),
                replay: s.replay,
                requires: r,
            })
            .collect();
        hale_model::surface::stream_digest(&lines)
    }
}

/// A type as its declaration writes it.
pub fn type_text(te: &TypeExpr) -> String {
    match te {
        TypeExpr::Primitive(p, _) => crate::ty::prim_name(*p).to_string(),
        TypeExpr::Named { path, generic_args, .. } => {
            let base = path.segments.iter().map(|s| s.name.as_str()).collect::<Vec<_>>().join("::");
            if generic_args.is_empty() {
                base
            } else {
                format!("{base}<{}>", generic_args.iter().map(type_text).collect::<Vec<_>>().join(", "))
            }
        }
        TypeExpr::Array { elem, size: None, .. } => format!("[{}]", type_text(elem)),
        TypeExpr::Array { elem, size: Some(hale_syntax::ast::Expr::Literal(hale_syntax::ast::Literal::Int(n), _)), .. } => {
            format!("[{}; {n}]", type_text(elem))
        }
        TypeExpr::Array { elem, size: Some(_), .. } => format!("[{}; …]", type_text(elem)),
        TypeExpr::Bounded { elem, cap, .. } => format!("bounded[{}; {cap}]", type_text(elem)),
        TypeExpr::Tuple(parts, _) => format!("({})", parts.iter().map(type_text).collect::<Vec<_>>().join(", ")),
        TypeExpr::Function { .. } => "fn".to_string(),
        TypeExpr::Projection { .. } => "projection".to_string(),
    }
}

/// A pool as a row and a receiver name it: `main`, a pool's name,
/// `pinned:<path>`.
fn pool_label(table: &PlacementTable, id: crate::placement::DomainId) -> String {
    match &table.domain(id).kind {
        DomainKind::Main => "main".to_string(),
        DomainKind::Pool { name, .. } => name.clone(),
        DomainKind::Pinned { anchor, .. } => format!("pinned:{}", table.path_of(anchor)),
    }
}

/// The seed a bundle is: its program's file stem, or its directory's
/// name; the default surface of its `@rpc` handlers is named after it.
pub(crate) fn seed_name(bundle: &Bundle<'_>) -> String {
    let keys: Vec<&str> = bundle.programs.keys().map(String::as_str).collect();
    default_surface_name(&keys)
}

/// The seed's default surface name from the bundle's file keys, in key
/// order: the file's stem for one file, else its directory's name. The
/// desugar sequence runs before a bundle exists and is given this name.
pub fn default_surface_name(keys: &[&str]) -> String {
    let stem = |k: &str| {
        std::path::Path::new(k).file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_else(|| k.to_string())
    };
    match keys {
        [one] => stem(one),
        [first, ..] => std::path::Path::new(first)
            .parent()
            .and_then(|p| p.file_name())
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_else(|| stem(first)),
        [] => String::new(),
    }
}

/// The value parameters of a handler: a trailing `ctx:
/// std::api::Context` is not part of the request.
fn value_params(f: &FnDecl) -> Vec<(String, TypeExpr, Span)> {
    let mut ps: Vec<(String, TypeExpr, Span)> =
        f.params.iter().map(|p| (p.name.name.clone(), p.ty.clone(), p.span)).collect();
    if ps.last().is_some_and(|(_, t, _)| hale_syntax::api_names::is_context_type(t) || hale_syntax::api_names::is_served_context_type(t)) {
        ps.pop();
    }
    ps
}

fn lifecycle_name(k: &LifecycleKind) -> &'static str {
    match k {
        LifecycleKind::Birth => "birth",
        LifecycleKind::Accept => "accept",
        LifecycleKind::Release => "release",
        LifecycleKind::Run => "run",
        LifecycleKind::Drain => "drain",
        LifecycleKind::Dissolve => "dissolve",
        #[allow(unreachable_patterns)]
        _ => "lifecycle",
    }
}

/// `self.<field>` as written, and the field.
pub(crate) fn self_field(e: &Expr) -> Option<&str> {
    match e {
        Expr::Field { receiver, name, .. } if matches!(receiver.as_ref(), Expr::KwSelf(_)) => Some(name.name.as_str()),
        _ => None,
    }
}

/// A transport's `principals:` or `roles:` as the inventory names it: the
/// param it reads (`self.bearer`) and that param's type, or, for a source
/// written in place (`principals: Tokens { … }`), `literal` and the locus it
/// builds. `None` for any other expression.
pub(crate) fn source_of(e: &Expr, params: &BTreeMap<String, String>) -> Option<Source> {
    if let Expr::Struct { path, .. } = e {
        let ty = path.segments.iter().map(|s| s.name.as_str()).collect::<Vec<_>>().join("::");
        return Some(Source { source: "literal".to_string(), ty: Some(ty) });
    }
    let f = self_field(e)?;
    Some(Source { source: format!("self.{f}"), ty: params.get(f).cloned() })
}

/// The name each topic of one hub has in the hub's contract (its frames,
/// descriptions, digest and clients), by the merged name its row binds
/// (spec/api.md § Streams): the name the topic is declared with, an
/// imported topic's included, unless two rows of the hub bind topics
/// declared with one name; then the imported one is named by the path its
/// importer writes, joined with `.` (`lib.Ticks`), and by a count after it
/// when that path names two (`lib.Ticks.2`), in the order of their merged
/// names. The program's own topic keeps its bare name. This is
/// `topic_identity::Shapes::display_name`'s rule, over the hub's rows:
/// a merged name embeds the library's location, which is the checkout's.
pub(crate) fn hub_topic_names(rows: &[(&str, Option<&str>)]) -> BTreeMap<String, String> {
    // merged name → (declared name, its importer's path, `None` for the program's own)
    let topics: BTreeMap<&str, (String, Option<&str>)> = rows
        .iter()
        .map(|(merged, display)| {
            let declared = crate::mangle::declared_name(merged)
                .or_else(|| display.map(|d| d.rsplit("::").next().unwrap_or(d).to_string()));
            let path = declared.as_ref().map(|_| display.unwrap_or(merged));
            (*merged, (declared.unwrap_or_else(|| merged.to_string()), path))
        })
        .collect();
    let mut count: BTreeMap<&str, usize> = BTreeMap::new();
    for (declared, _) in topics.values() {
        *count.entry(declared).or_default() += 1;
    }
    let mut taken: BTreeMap<String, usize> = BTreeMap::new();
    topics
        .iter()
        .map(|(merged, (declared, path))| {
            let name = match path {
                Some(path) if count[declared.as_str()] > 1 => {
                    let qualified = path.replace("::", ".");
                    let n = taken.entry(qualified.clone()).or_default();
                    *n += 1;
                    if *n == 1 { qualified } else { format!("{qualified}.{n}") }
                }
                _ => declared.clone(),
            };
            (merged.to_string(), name)
        })
        .collect()
}

/// A topic's wire subject as a description shows it: a segment the topic
/// declares no `subject:` for is its declared name, not the merged one.
pub(crate) fn shown_subject(wire: &str) -> String {
    wire.split('.')
        .map(|seg| crate::mangle::declared_name(seg).unwrap_or_else(|| seg.to_string()))
        .collect::<Vec<_>>()
        .join(".")
}

/// A locus's params, by name, with each one's type as written: the
/// declared type, or the path of the literal that initializes it.
pub(crate) fn param_types(l: &LocusDecl) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    for m in &l.members {
        if let LocusMember::Params(pb) = m {
            for p in &pb.params {
                let ty = match (&p.ty, &p.init) {
                    (Some(t), _) => Some(type_text(t)),
                    (None, ParamInit::Value(Expr::Struct { path, .. })) => {
                        Some(path.segments.iter().map(|s| s.name.as_str()).collect::<Vec<_>>().join("::"))
                    }
                    _ => None,
                };
                if let Some(t) = ty {
                    out.insert(p.name.name.clone(), t);
                }
            }
        }
    }
    out
}

/// What a transport instance's literal says, its sources typed by the
/// params of the locus that holds them.
fn transport_of(e: &Expr, params: &BTreeMap<String, String>) -> Option<Transport> {
    let Expr::Struct { path, inits, .. } = e else { return None };
    let segs: Vec<&str> = path.segments.iter().map(|s| s.name.as_str()).collect();
    let kind = match segs.as_slice() {
        [.., ns, _] => ns.to_string(),
        [one] => one.to_lowercase(),
        [] => return None,
    };
    let field = |n: &str| inits.iter().find(|i| i.name.name == n).map(|i| &i.value);
    let text = |e: Option<&Expr>| match e {
        Some(Expr::Literal(hale_syntax::ast::Literal::String(s), _)) => Some(s.clone()),
        _ => None,
    };
    let source = |e: Option<&Expr>| source_of(e?, params);
    let codec = match field("codec") {
        Some(Expr::Ident(i)) => i.name.clone(),
        Some(Expr::Path(qn)) => qn.segments.iter().map(|s| s.name.as_str()).collect::<Vec<_>>().join("::"),
        _ => "json".to_string(),
    };
    Some(Transport {
        kind,
        address: text(field("bind")).or_else(|| text(field("path"))),
        codec,
        principals: source(field("principals")),
        roles: source(field("roles")),
        name: text(field("as")).or_else(|| text(field("name"))),
    })
}

/// Every serve site in a block, in order.
pub(crate) fn serve_sites_in<'a>(b: &'a Block, out: &mut Vec<ServeSite<'a>>) {
    for s in &b.stmts {
        match s {
            Stmt::Let { value, .. } | Stmt::LetTuple { value, .. } | Stmt::Assign { value, .. } => expr_sites(value, out),
            Stmt::Expr(e) => expr_sites(e, out),
            Stmt::If(i) => if_sites(i, out),
            Stmt::Match(m) => {
                for arm in &m.arms {
                    match &arm.body {
                        MatchArmBody::Expr(e) => expr_sites(e, out),
                        MatchArmBody::Block(b) => serve_sites_in(b, out),
                    }
                }
            }
            Stmt::For { body, .. } | Stmt::While { body, .. } => serve_sites_in(body, out),
            Stmt::Block(b) => serve_sites_in(b, out),
            _ => {}
        }
    }
    if let Some(t) = &b.tail {
        expr_sites(t, out);
    }
}

fn if_sites<'a>(i: &'a hale_syntax::ast::IfStmt, out: &mut Vec<ServeSite<'a>>) {
    serve_sites_in(&i.then_block, out);
    match i.else_block.as_deref() {
        Some(ElseBranch::Else(b)) => serve_sites_in(b, out),
        Some(ElseBranch::ElseIf(e)) => if_sites(e, out),
        None => {}
    }
}

/// The surface argument of a serve site, mutably: `e` when it is one.
pub(crate) fn serve_surface_mut(e: &mut Expr, f: &mut dyn FnMut(&mut Expr)) {
    if ServeSite::of(e).is_none() {
        return;
    }
    if let Expr::Call { args, .. } = e {
        if let Some(first) = args.first_mut() {
            f(first);
        }
    }
}

fn expr_sites<'a>(e: &'a Expr, out: &mut Vec<ServeSite<'a>>) {
    if let Some(s) = ServeSite::of(e) {
        out.push(s);
    }
}

/// The serve sites a locus's bodies hold: the form GH #1565 retired (an
/// exposure is a param), read only to refuse it with the param to write.
pub(crate) fn body_serve_sites(l: &LocusDecl) -> Vec<ServeSite<'_>> {
    let mut out = Vec::new();
    for m in &l.members {
        match m {
            LocusMember::Lifecycle(lc) => serve_sites_in(&lc.body, &mut out),
            LocusMember::Fn(f) => serve_sites_in(&f.body, &mut out),
            _ => {}
        }
    }
    out
}

/// GH #1565: the serve site an exposure param declares (`web:
/// api::Exposure = api::serve(…);`): the call the expansion kept once it
/// built the exposure (`ParamDecl::serve`), or the param's init as written
/// when it has not.
pub fn param_serve_site(p: &ParamDecl) -> Option<ServeSite<'_>> {
    match (&p.serve, &p.init) {
        (Some(call), _) => ServeSite::of(call),
        (None, ParamInit::Value(e)) => ServeSite::of(e),
        _ => None,
    }
}

/// The serve sites a locus holds: its exposure params, each with the site
/// it declares, in declaration order.
pub(crate) fn locus_serve_sites(l: &LocusDecl) -> Vec<(&ParamDecl, ServeSite<'_>)> {
    let mut out = Vec::new();
    for m in &l.members {
        if let LocusMember::Params(pb) = m {
            for p in &pb.params {
                if let Some(site) = param_serve_site(p) {
                    out.push((p, site));
                }
            }
        }
    }
    out
}

/// Where a selected member was written.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MemberOrigin {
    /// A row of an `api` block.
    Block,
    /// An `@rpc` handler.
    Rpc,
    /// A signature row of an imported surface: it names a shape and no
    /// handler (spec/api.md § Imported surfaces).
    Signature,
}

/// One member a surface holds, by names alone: no typed snapshot.
#[derive(Debug, Clone)]
pub struct SelectedMember {
    pub surface: String,
    /// The member as its author spelled it (`Echo::echo`, `toy::Echo::echo`,
    /// a free fn's bare name).
    pub member: String,
    /// The locus; empty for a free fn.
    pub locus: String,
    pub method: String,
    pub requires: Vec<(String, Span)>,
    pub route: Option<hale_syntax::ast::RpcRoute>,
    pub span: Span,
    /// The span the surface takes from this member: the block's, or the
    /// `@rpc` attribute's.
    pub surface_span: Span,
    pub origin: MemberOrigin,
    /// The import alias of the seed that declares the locus, when it is
    /// another seed's.
    pub alias: Option<String>,
    /// The position among the members selected, in source order.
    pub written_at: usize,
    /// GH #1674: an `api` block row's own doc comment.
    pub doc: Option<String>,
}

/// The one selection rule of the `surface` family, shared by
/// [`surface_rows`] (which types and hashes what it selects) and the
/// `@rpc` adapter (`rpc_expand`, which expands it): which members belong
/// to which surface. An `api` block's rows belong to the block's name. An
/// `@rpc` handler of a locus another seed declares (`renames` names those
/// loci) belongs to that seed's default surface, named by its import
/// alias; one of the seed's own loci, or a free fn, belongs to the seed's
/// default surface (`default_surface`). Rows that share a name are one
/// surface, all kept, whatever the name equals. `surface` limits the
/// result to one surface; `None` selects every surface's members.
pub fn select_members(
    programs: &[&Program],
    surface: Option<&str>,
    renames: &[(Vec<String>, String)],
    default_surface: &str,
) -> Vec<SelectedMember> {
    let mut out: Vec<SelectedMember> = Vec::new();
    let mut push = |m: SelectedMember| {
        if surface.is_none_or(|s| s == m.surface) {
            out.push(SelectedMember { written_at: out.len(), ..m });
        }
    };
    for p in programs {
        for d in p.items.iter() {
            match d {
                TopDecl::Api(a) => {
                    for r in &a.rows {
                        let signature = r.signature.is_some();
                        push(SelectedMember {
                            surface: a.name.name.clone(),
                            member: if signature {
                                r.method.name.clone()
                            } else {
                                format!("{}::{}", r.written, r.method.name)
                            },
                            locus: r.locus.name.clone(),
                            method: r.method.name.clone(),
                            requires: r.requires.iter().map(|i| (i.name.clone(), i.span)).collect(),
                            route: r.route.clone(),
                            span: r.span,
                            surface_span: a.span,
                            origin: if signature { MemberOrigin::Signature } else { MemberOrigin::Block },
                            alias: None,
                            written_at: 0,
                            doc: r.doc.0.clone(),
                        });
                    }
                }
                TopDecl::Locus(l) => {
                    for m in &l.members {
                        let LocusMember::Fn(f) = m else { continue };
                        let Some(attr) = &f.rpc else { continue };
                        let (surface, written, alias) = match renames.iter().find(|(_, m)| *m == l.name.name) {
                            Some((path, _)) => (path[0].clone(), path.join("::"), Some(path[0].clone())),
                            None => (default_surface.to_string(), l.name.name.clone(), None),
                        };
                        push(SelectedMember {
                            surface,
                            member: format!("{written}::{}", f.name.name),
                            locus: l.name.name.clone(),
                            method: f.name.name.clone(),
                            requires: attr.requires.iter().map(|i| (i.name.clone(), i.span)).collect(),
                            route: None,
                            span: attr.span,
                            surface_span: attr.span,
                            origin: MemberOrigin::Rpc,
                            alias,
                            written_at: 0,
                            doc: None,
                        });
                    }
                }
                TopDecl::Fn(f) => {
                    let Some(attr) = &f.rpc else { continue };
                    push(SelectedMember {
                        surface: default_surface.to_string(),
                        member: f.name.name.clone(),
                        locus: String::new(),
                        method: f.name.name.clone(),
                        requires: attr.requires.iter().map(|i| (i.name.clone(), i.span)).collect(),
                        route: None,
                        span: attr.span,
                        surface_span: attr.span,
                        origin: MemberOrigin::Rpc,
                        alias: None,
                        written_at: 0,
                        doc: None,
                    });
                }
                _ => {}
            }
        }
    }
    out
}

/// What a `role R` group member names (docs/src/claims.md § `group`): the
/// handlers of every member, over every surface, that a caller holding
/// `R` may call. A caller holds `R` and every role `R` includes, so a
/// member is callable when each role it requires is `R` or reached by
/// `R`'s `includes`; a member that requires nothing is callable by all.
/// The same reading admission has (spec/api.md § The admission order).
#[derive(Debug, Clone, Default)]
pub struct RoleHandlers {
    /// Every declared role, sorted: the did-you-mean's vocabulary.
    pub declared: Vec<String>,
    /// `R` is declared.
    pub is_declared: bool,
    /// Some surface row names `R` in its `requires`.
    pub required: bool,
    /// The handlers: (locus, method), the locus empty for a free fn;
    /// sorted, once each however many surfaces hold them.
    pub handlers: Vec<(String, String)>,
}

/// The one reading of `role R` for claims: selection (diagnostics,
/// vacuity) and the model's group rows both call it.
pub fn role_handlers(programs: &[&Program], renames: &[(Vec<String>, String)], role: &str) -> RoleHandlers {
    let confer = crate::rpc_expand::conferring(programs);
    let mut out = RoleHandlers {
        declared: confer.keys().cloned().collect(),
        is_declared: confer.contains_key(role),
        ..RoleHandlers::default()
    };
    let mut handlers: BTreeSet<(String, String)> = BTreeSet::new();
    for m in select_members(programs, None, renames, "") {
        out.required |= m.requires.iter().any(|(r, _)| r == role);
        // a signature row names no handler for a group to hold
        if m.origin == MemberOrigin::Signature {
            continue;
        }
        let callable = m.requires.iter().all(|(r, _)| confer.get(r).is_some_and(|c| c.iter().any(|h| h == role)));
        if callable {
            handlers.insert((m.locus, m.method));
        }
    }
    out.handlers = handlers.into_iter().collect();
    out
}

/// The `surface` family of `bundle` (spec/api.md § Surfaces and their
/// rows): every row an `api` block or an `@rpc` handler declares,
/// resolved against the loci it names; each surface's digest; the serve
/// sites and hubs, named. `placement` answers the pools; `topics` the
/// wire subjects of the hubs' streams.
pub fn surface_rows(
    bundle: &Bundle<'_>,
    entry: &crate::entry::EntryRow,
    placement: &PlacementTable,
    topics: &TopicRows,
) -> SurfaceRows {
    let programs: Vec<&Program> = bundle.programs.values().copied().collect();
    let slices: Vec<&[TopDecl]> = programs.iter().map(|p| p.items.as_slice()).collect();
    let shapes = Shapes::of_all(&slices);
    let row_ty = |te: &TypeExpr| {
        let shape = shapes.shape(te, ShapeForm::Contract).unwrap_or_default();
        RowTy { te: te.clone(), display: type_text(te), hash: crate::topic_identity::shape_hash(&shape), shape }
    };

    let mut loci: BTreeMap<&str, &LocusDecl> = BTreeMap::new();
    // the path the program writes for an imported topic (`lib::Ticks`)
    let mut topic_displays: BTreeMap<&str, &str> = BTreeMap::new();
    for p in &programs {
        for d in p.items.iter() {
            match d {
                TopDecl::Locus(l) => {
                    loci.insert(l.name.name.as_str(), l);
                }
                TopDecl::Topic(t) => {
                    if let Some(d) = &t.display {
                        topic_displays.insert(t.name.name.as_str(), d.as_str());
                    }
                }
                _ => {}
            }
        }
    }
    let handed_off = placement.handed_off();
    let pools_of = |locus: &str| -> Vec<String> {
        let set: BTreeSet<String> = placement
            .instances
            .iter()
            .filter(|(k, r)| !handed_off.contains(k) && r.realizes.as_ref().is_some_and(|d| d.lowered == locus))
            .map(|(_, r)| pool_label(placement, r.domain))
            .collect();
        set.into_iter().collect()
    };
    let resolve = |locus: &str, method: &str| -> Handled {
        let Some(l) = loci.get(locus) else {
            return Handled::NoLocus { loci: loci.keys().map(|k| k.to_string()).collect() };
        };
        for m in &l.members {
            match m {
                LocusMember::Fn(f) if f.name.name == method => {
                    let params = value_params(f);
                    let response = match &f.ret {
                        None => None,
                        Some(TypeExpr::Tuple(parts, _)) if parts.is_empty() => None,
                        Some(t) => Some(row_ty(t)),
                    };
                    let server_error = matches!(&f.fallible, Some(TypeExpr::Named { path, .. })
                        if path.segments.last().is_some_and(|s| s.name == "ClosureViolation"));
                    let request_doc = f
                        .params
                        .iter()
                        .find(|p| params.first().is_some_and(|(n, _, _)| *n == p.name.name))
                        .and_then(|p| p.doc.0.clone());
                    return Handled::Fn(Handler {
                        key: Some(FnKey::method(DeclId::user(f.id), l.name.name.clone(), f.name.name.clone())),
                        name_span: f.name.span,
                        doc: f.doc.0.clone(),
                        request_doc,
                        request: params.first().map(|(_, t, _)| row_ty(t)),
                        params,
                        response,
                        error: f.fallible.as_ref().map(row_ty),
                        server_error,
                        pools: pools_of(locus),
                    });
                }
                LocusMember::Lifecycle(lc) if lifecycle_name(&lc.kind) == method => {
                    return Handled::NotAHandler { kind: "lifecycle method" };
                }
                LocusMember::Failure(_) if method == "on_failure" => {
                    return Handled::NotAHandler { kind: "failure handler" };
                }
                _ => {}
            }
        }
        let fns = l
            .members
            .iter()
            .filter_map(|m| match m {
                LocusMember::Fn(f) => Some(f.name.name.clone()),
                _ => None,
            })
            .collect();
        Handled::NoFn { fns }
    };

    // A signature row's shape, by surface and name: its request and
    // response as the row writes them (spec/api.md § Imported surfaces).
    let mut signatures: BTreeMap<(String, String), (Span, &hale_syntax::ast::RpcSignature)> = BTreeMap::new();
    for p in &programs {
        for d in p.items.iter() {
            if let TopDecl::Api(a) = d {
                for r in &a.rows {
                    if let Some(sig) = &r.signature {
                        signatures.entry((a.name.name.clone(), r.method.name.clone())).or_insert((r.method.span, sig));
                    }
                }
            }
        }
    }
    let signature = |surface: &str, name: &str| -> Handled {
        let Some((span, sig)) = signatures.get(&(surface.to_string(), name.to_string())) else {
            return Handled::FreeFn;
        };
        let response = match &sig.response {
            None => None,
            Some(TypeExpr::Tuple(parts, _)) if parts.is_empty() => None,
            Some(t) => Some(row_ty(t)),
        };
        Handled::Fn(Handler {
            key: None,
            name_span: *span,
            params: sig.request.iter().map(|t| ("request".to_string(), t.clone(), *span)).collect(),
            request: sig.request.as_ref().map(row_ty),
            response,
            error: None,
            server_error: false,
            pools: Vec::new(),
            doc: None,
            request_doc: None,
        })
    };

    // ---- the rows, as written ----
    let default_surface = seed_name(bundle);
    let mut surface_spans: BTreeMap<String, Span> = BTreeMap::new();
    let mut rows: Vec<Row> = Vec::new();
    for m in select_members(&programs, None, &bundle.import_renames, &default_surface) {
        surface_spans.entry(m.surface.clone()).or_insert(m.surface_span);
        let handler = if m.origin == MemberOrigin::Signature {
            signature(&m.surface, &m.method)
        } else if m.locus.is_empty() {
            Handled::FreeFn
        } else {
            resolve(&m.locus, &m.method)
        };
        let doc = m.doc.clone().or_else(|| match &handler {
            Handled::Fn(h) => h.doc.clone(),
            _ => None,
        });
        rows.push(Row {
            handler,
            doc,
            surface: m.surface,
            member: m.member,
            locus: m.locus,
            method: m.method,
            requires: m.requires,
            span: m.span,
            from_attr: m.origin == MemberOrigin::Rpc,
            signature: m.origin == MemberOrigin::Signature,
            route: m.route,
            written_at: m.written_at,
        });
    }
    // a block with no rows is still a surface
    let mut surface_docs: BTreeMap<String, String> = BTreeMap::new();
    for p in &programs {
        for d in p.items.iter() {
            if let TopDecl::Api(a) = d {
                surface_spans.entry(a.name.name.clone()).or_insert(a.span);
                if let Some(doc) = a.doc.text() {
                    surface_docs.entry(a.name.name.clone()).or_insert_with(|| doc.to_string());
                }
            }
        }
    }
    // Canonical order: by surface, then member as bytes; a member's two
    // rows in one surface in the order written.
    rows.sort_by(|a, b| {
        (a.surface.as_bytes(), a.member.as_bytes(), a.written_at).cmp(&(b.surface.as_bytes(), b.member.as_bytes(), b.written_at))
    });

    // ---- the surfaces and their digests ----
    let routes_of: BTreeMap<(&str, &str, usize), Option<String>> =
        rows.iter().map(|r| ((r.surface.as_str(), r.member.as_str(), r.written_at), r.canonical_route())).collect();
    let mut surfaces: Vec<Surface> = surface_spans
        .iter()
        .map(|(name, span)| {
            let reqs: Vec<(String, Vec<String>)> = rows
                .iter()
                .filter(|r| &r.surface == name)
                .map(|r| (r.member.clone(), r.requires.iter().map(|(n, _)| n.clone()).collect()))
                .collect();
            let lines: Vec<hale_model::surface::DigestLine<'_>> = rows
                .iter()
                .filter(|r| &r.surface == name)
                .zip(&reqs)
                .map(|(r, (_, req))| {
                    let h = match &r.handler {
                        Handled::Fn(h) => Some(h),
                        _ => None,
                    };
                    hale_model::surface::DigestLine {
                        member: &r.member,
                        request: h.and_then(|h| h.request.as_ref()).map(|t| t.hash),
                        response: h.and_then(|h| h.response.as_ref()).map(|t| t.hash),
                        error: h.and_then(|h| h.error.as_ref()).map(|t| t.hash),
                        requires: req,
                        route: routes_of[&(r.surface.as_str(), r.member.as_str(), r.written_at)].as_deref(),
                    }
                })
                .collect();
            Surface {
                name: name.clone(),
                span: *span,
                digest: hale_model::surface::surface_digest(&lines),
                doc: surface_docs.get(name).cloned(),
            }
        })
        .collect();
    surfaces.sort_by(|a, b| a.name.as_bytes().cmp(b.name.as_bytes()));

    // ---- serve sites and hubs, named ----
    let mut serves = Vec::new();
    let mut hubs: Vec<Hub> = Vec::new();
    let publishes: BTreeSet<String> = programs
        .iter()
        .flat_map(|p| p.items.iter())
        .filter_map(|d| match d {
            TopDecl::Locus(l) => Some(l),
            _ => None,
        })
        .flat_map(|l| l.members.iter())
        .filter_map(|m| match m {
            LocusMember::Bus(b) => Some(b),
            _ => None,
        })
        .flat_map(|b| b.members.iter())
        .filter_map(|m| match m {
            hale_syntax::ast::BusMember::Publish { subject: hale_syntax::ast::BusSubject::Topic(t), .. } => {
                Some(t.name.clone())
            }
            _ => None,
        })
        .collect();
    for p in &programs {
        for d in p.items.iter() {
            let TopDecl::Locus(l) = d else { continue };
            let params = param_types(l);
            let sites = locus_serve_sites(l);
            // where the holder sits in the placed tree: the main locus, or
            // the params from a main locus down to it (GH #1565)
            let prefix: Vec<String> = if l.is_main || sites.is_empty() {
                Vec::new()
            } else {
                crate::rpc_expand::holder_chains(&loci, &l.name.name)
                    .into_iter()
                    .next()
                    .map(|c| c.fields.into_iter().map(|(_, f)| f).collect())
                    .unwrap_or_default()
            };
            for (_, site) in sites {
                let surface = match site.surface {
                    Expr::Ident(i) => Some(i.name.clone()),
                    Expr::Path(qn) => Some(qn.segments.iter().map(|s| s.name.as_str()).collect::<Vec<_>>().join("::")),
                    _ => None,
                };
                let instance_pool = |field: &str| -> Option<String> {
                    placement
                        .instances
                        .iter()
                        .find(|(k, r)| {
                            k.replica.is_none()
                                && k.path.len() == prefix.len() + 1
                                && k.path.iter().zip(prefix.iter().map(String::as_str).chain([field])).all(|(a, b)| a.field == b)
                                && r.owner.as_ref().is_some_and(|o| o.path.len() == prefix.len())
                        })
                        .map(|(_, r)| pool_label(placement, r.domain))
                };
                // GH #2534: a list of receivers of one type is a receiver each
                let mut receivers: Vec<Receiver> = site
                    .receivers()
                    .iter()
                    .flat_map(|i| {
                        let values: Vec<&Expr> = match &i.value {
                            Expr::Array(items, _) => items.iter().collect(),
                            v => vec![v],
                        };
                        values
                            .into_iter()
                            .map(|v| {
                                let field = self_field(v);
                                Receiver {
                                    ty: i.name.name.clone(),
                                    instance: field.map_or_else(|| "?".to_string(), |f| format!("self.{f}")),
                                    explicit: true,
                                    pool: field.and_then(instance_pool),
                                }
                            })
                            .collect::<Vec<_>>()
                    })
                    .collect();
                // The types the surface's rows name, in the order its
                // rows were written, each the serving locus holds exactly
                // one of, inferred.
                let mut named: Vec<(usize, &str)> = rows
                    .iter()
                    .filter(|r| Some(&r.surface) == surface.as_ref() && !r.locus.is_empty())
                    .map(|r| (r.written_at, r.locus.as_str()))
                    .collect();
                named.sort();
                let mut seen: BTreeSet<String> = receivers.iter().map(|r| r.ty.clone()).collect();
                for (_, ty) in named {
                    if !seen.insert(ty.to_string()) {
                        continue;
                    }
                    let holders: Vec<&String> = params.iter().filter(|(_, t)| t.as_str() == ty).map(|(n, _)| n).collect();
                    if let [one] = holders.as_slice() {
                        receivers.push(Receiver {
                            ty: ty.to_string(),
                            instance: format!("self.{one}"),
                            explicit: false,
                            pool: instance_pool(one),
                        });
                    }
                }
                let int = |e: Option<&Expr>| match e {
                    Some(Expr::Literal(hale_syntax::ast::Literal::Int(n), _)) => Some(*n),
                    _ => None,
                };
                serves.push(Serve {
                    surface,
                    transport: site.transport.and_then(|t| transport_of(t, &params)),
                    name: match site.option("as") {
                        Some(Expr::Literal(hale_syntax::ast::Literal::String(s), _)) => Some(s.clone()),
                        _ => None,
                    },
                    receivers,
                    bound: int(site.option("bound")),
                    on_full: match site.option("on_full") {
                        Some(Expr::Ident(i)) => Some(i.name.clone()),
                        _ => None,
                    },
                    serving_locus: l.name.name.clone(),
                    span: site.span,
                });
            }
            // The hubs this locus binds topics to: each a param whose
            // literal is a transport instance.
            for m in &l.members {
                let LocusMember::Bindings(bb) = m else { continue };
                for hb in &bb.hubs {
                    let instance = format!("self.{}", hb.instance.name);
                    // over every `bindings` block's rows for the hub, as the
                    // hub is built (`hub_expand`), not this block's alone
                    let names = hub_topic_names(
                        &l.members
                            .iter()
                            .filter_map(|m| match m {
                                LocusMember::Bindings(b) => Some(&b.hubs),
                                _ => None,
                            })
                            .flatten()
                            .filter(|o| o.instance.name == hb.instance.name)
                            .map(|o| (o.topic.name.as_str(), topic_displays.get(o.topic.name.as_str()).copied()))
                            .collect::<Vec<_>>(),
                    );
                    let topic = topics.named(&hb.topic.name);
                    let stream = Stream {
                        topic: names[&hb.topic.name].clone(),
                        subject: shown_subject(topic.map_or(hb.topic.name.as_str(), |t| t.wire.as_str())),
                        direction: if publishes.contains(&hb.topic.name) { "out" } else { "in" },
                        payload: topic.map(|t| row_ty(&t.payload)),
                        codec: String::new(),
                        bound: hb.bound.map(|(n, _)| n),
                        on_full: hb.on_full.as_ref().map(|i| i.name.clone()),
                        replay: false,
                        requires: hb.requires.iter().map(|i| (i.name.clone(), i.span)).collect(),
                        span: hb.span,
                    };
                    match hubs.iter_mut().find(|h| h.instance == instance) {
                        Some(h) => h.streams.push(Stream { codec: h.transport.codec.clone(), ..stream }),
                        None => {
                            let literal = l.members.iter().find_map(|m| match m {
                                LocusMember::Params(pb) => pb.params.iter().find(|p| p.name.name == hb.instance.name),
                                _ => None,
                            });
                            let transport = match literal.map(|p| &p.init) {
                                Some(ParamInit::Value(e)) => transport_of(e, &params),
                                _ => None,
                            }
                            .unwrap_or(Transport {
                                kind: String::new(),
                                address: None,
                                codec: "json".to_string(),
                                principals: None,
                                roles: None,
                                name: None,
                            });
                            // a hub an `http::Rest` mounts (`hubs:`, GH #1780) is
                            // reached at that listener's address
                            let mut transport = transport;
                            let mount = crate::rpc_expand::main_mounts(&loci, l).into_iter().find(|(m, _, _)| m.field == hb.instance.name);
                            if transport.address.is_none() {
                                transport.address = mount.as_ref().and_then(|(_, a, _)| match a {
                                    Some(Expr::Literal(hale_syntax::ast::Literal::String(a), _)) => Some(a.clone()),
                                    _ => None,
                                });
                            }
                            let codec = transport.codec.clone();
                            hubs.push(Hub {
                                instance,
                                transport,
                                streams: vec![Stream { codec, ..stream }],
                                span: hb.span,
                                mounted_on: mount.and_then(|(_, _, n)| n),
                            });
                        }
                    }
                }
            }
        }
    }
    let app = entry.entry().map(|m| m.name.clone());
    // the types declared in a source file that is the core's own `face` module
    let core_digest = format!("{:016x}", crate::topology::fnv1a64(CORE_FACE_SOURCE.as_bytes()));
    let type_names: BTreeSet<&str> = programs
        .iter()
        .flat_map(|p| p.items.iter())
        .filter_map(|d| match d {
            TopDecl::Type(t) => Some((t.name.name.as_str(), t.span.start.0)),
            _ => None,
        })
        .filter(|(_, at)| {
            bundle.sources.iter().any(|f| *at >= f.base && *at < f.base + f.len && f.digest == core_digest)
        })
        .map(|(n, _)| n)
        .collect();
    let faces = app
        .as_deref()
        .and_then(|a| loci.get(a))
        .map(|l| locus_faces(l, &bundle.import_renames, &type_names))
        .unwrap_or_default();
    SurfaceRows { surfaces, rows, serves, hubs, app, faces }
}

/// The socket transport a serve site names (`"unix::Rpc"`, `"http::Rpc"`, `"grpc::Rpc"`,
/// `"mcp::Rpc"`, `"ws::Hub"` or `"udp::Hub"`): a literal written at the
/// site, or a param the locus holds (`self.rpc`) whose declared type, or
/// whose literal default, is one of them.
fn socket_transport(l: &LocusDecl, transport: Option<&Expr>) -> Option<&'static str> {
    let kind_of = |path: &hale_syntax::ast::QualifiedName| {
        if crate::rpc_expand::is_unix_rpc(path) {
            Some("unix::Rpc")
        } else if crate::rpc_expand::is_http_rpc(path) {
            Some("http::Rpc")
        } else if crate::rpc_expand::is_mcp_rpc(path) {
            Some("mcp::Rpc")
        } else if crate::rpc_expand::is_grpc_rpc(path) {
            Some("grpc::Rpc")
        } else if crate::hub_expand::is_ws_hub(path) {
            Some("ws::Hub")
        } else if crate::hub_expand::is_udp_hub(path) {
            Some("udp::Hub")
        } else {
            None
        }
    };
    let t = transport?;
    if let Expr::Struct { path, .. } = t {
        return kind_of(path);
    }
    let f = self_field(t)?;
    l.members.iter().find_map(|m| match m {
        LocusMember::Params(pb) => pb.params.iter().find(|p| p.name.name == f).and_then(|p| {
            match (&p.ty, &p.init) {
                (Some(TypeExpr::Named { path, .. }), _) if kind_of(path).is_some() => kind_of(path),
                (_, ParamInit::Value(Expr::Struct { path, .. })) => kind_of(path),
                _ => None,
            }
        }),
        _ => None,
    })
}

/// What a build refuses: a topic bound to a hub is named and described
/// (spec/api.md § Streams) and served by nothing until R5, so a build that
/// lowered the program would drop it silently. (A serve site is served
/// from R2a: `rpc_expand` builds its exposure.) A surface nobody serves
/// builds: it is a table nobody reads.
pub fn unserved_sites(programs: &[&Program]) -> Vec<Diag> {
    let mut diags = Vec::new();
    for p in programs {
        for d in p.items.iter() {
            let TopDecl::Locus(l) = d else { continue };
            // A serve site whose exposure the expansion could not build:
            // over a transport this compiler does not ship yet.
            for (param, site) in locus_serve_sites(l) {
                if param.serve.is_some() || !matches!(site.option("as"), Some(Expr::Literal(hale_syntax::ast::Literal::String(_), _))) {
                    continue;
                }
                // a socket transport the expansion left unbuilt is one a
                // serve-site law refuses (its holder, its address, its
                // receivers' order), not one this compiler lacks
                if socket_transport(l, site.transport).is_some() {
                    continue;
                }
                let transport = match site.transport {
                    Some(Expr::Struct { path, .. }) => {
                        path.segments.iter().map(|s| s.name.as_str()).collect::<Vec<_>>().join("::")
                    }
                    _ => String::new(),
                };
                if transport.is_empty() {
                    continue;
                }
                diags.push(Diag::ty(
                    site.span,
                    format!(
                        "`api::serve` over `{transport}`: this compiler serves a surface over \
                         `std::api::test::Rpc`, the in-process transport, `unix::Rpc`, `http::Rpc`, `mcp::Rpc`, `grpc::Rpc`, `ws::Hub`, `udp::Hub`, or a \
                         transport the program declares; the other transports follow (spec/api.md § The `Rpc` interface)"
                    ),
                ));
            }
            for m in &l.members {
                let LocusMember::Bindings(bb) = m else { continue };
                for hb in &bb.hubs {
                    // a hub the expansion built (`hub_expand`) is served
                    let built = l.members.iter().any(|m| {
                        matches!(m, LocusMember::Params(pb)
                            if pb.params.iter().any(|p| p.name.name == hb.instance.name && crate::hub_expand::is_built(&p.init)))
                    });
                    let bound_stream = l.members.iter().any(|m| {
                        matches!(m, LocusMember::Bindings(b)
                            if b.entries.iter().any(|e| e.topic.name == hb.topic.name))
                    });
                    if built && bound_stream {
                        continue;
                    }
                    diags.push(Diag::ty(
                        hb.span,
                        format!(
                            "`{}` is bound to the hub `self.{}`, which is described (`hale check --api`) but cannot be \
                             served: a hub is a param built by a `ws::Hub {{ bind: \"…\", …, as: \"…\" }}` literal in the \
                             main locus, and a stream row states `bound:` and `on_full:` (`drop_old` or `drop_new`) \
                             for a topic the program publishes, so the program cannot be built (spec/api.md § Streams)",
                            hb.topic.name, hb.instance.name
                        ),
                    ));
                }
            }
        }
    }
    diags
}

// ---- the admission law (spec/api.md § Surfaces and their rows) ----

/// A count as a word, for a message.
fn count_word(n: usize) -> String {
    const WORDS: [&str; 10] = ["no", "one", "two", "three", "four", "five", "six", "seven", "eight", "nine"];
    WORDS.get(n).map_or_else(|| n.to_string(), |w| w.to_string())
}

fn did_you_mean<'a>(name: &str, candidates: impl IntoIterator<Item = &'a str>) -> String {
    crate::stdlib_surface::nearest_name(name, candidates).map_or_else(String::new, |n| format!("; did you mean `{n}`?"))
}

/// Why a type a row names has no JSON form (spec/api.md § Codecs: `Int`,
/// `Float`, `Bool`, `String`, `Decimal<S>` and nested structs of the same; an
/// identity, a range and a quantity as their integer, a `Duration` as its
/// nanoseconds, a `Time` as its RFC 3339 text; a list as a record's
/// field, `bounded[T; N]` or `[T; N]` of any of those): the
/// field path from the row's type to what the codec does not carry,
/// and that type as written. `None` when every field has a form.
/// Where `te` keeps the JSON codec from carrying it (law 5's
/// classification): the path to the field it cannot and that field's type,
/// or `None` when the codec carries all of it.
pub fn codec_refusal(shapes: &Shapes<'_>, te: &TypeExpr) -> Option<(Vec<String>, String)> {
    json_refusal(shapes, te, &mut Vec::new(), &mut BTreeSet::new())
}

fn json_refusal(
    shapes: &Shapes<'_>,
    te: &TypeExpr,
    path: &mut Vec<String>,
    seen: &mut BTreeSet<String>,
) -> Option<(Vec<String>, String)> {
    use crate::topic_identity::TypeClass;
    use hale_syntax::ast::PrimType;
    // a `Decimal<S>` is a JSON number at its scale (spec/api.md § Codecs)
    // a `U256` / `I256` is a JSON string of its digits (GH #1934), and so
    // is a `U64` (GH #2121)
    let carried = |p: PrimType| {
        matches!(
            p,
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
                | PrimType::String
                | PrimType::Decimal(_)
                | PrimType::U256
                | PrimType::I256
        )
    };
    // A list is a field's: `bounded[T; N]` or `[T; N]` (spec/api.md § Codecs),
    // its element carried as a field of its type would be, and never itself a
    // list. A row's whole request or response is never a list (law 5 names it).
    if let Some((elem, _, _)) = hale_syntax::json_gen::wire_list(&shapes.dealias(te)) {
        let elem = shapes.dealias(elem);
        if path.is_empty() || hale_syntax::json_gen::wire_list(&elem).is_some() {
            return Some((path.clone(), type_text(te)));
        }
        // an enum with payloads is no list's element the codec carries (a
        // `bounded` holds one, spec/types.md § bounded[T; N], but the
        // codec has no form for the list, spec/api.md § Codecs); a
        // payload-free one is
        if matches!(shapes.classify(&elem), TypeClass::Enum { variants, .. } if variants.iter().any(|v| !v.fields.is_empty())) {
            return Some((path.clone(), type_text(te)));
        }
        // an element refused is named as the list's field, by the list's type
        // when the element is no record (a record's own field names itself)
        return match json_refusal(shapes, &elem, path, seen) {
            Some((p, _)) if p == *path => Some((p, type_text(te))),
            r => r,
        };
    }
    // a `Time` is its RFC 3339 text and a `Duration` its count of
    // nanoseconds, an alias of either what it stands for
    if matches!(shapes.dealias(te), TypeExpr::Primitive(PrimType::Time | PrimType::Duration, _)) {
        return None;
    }
    // a `std::json::Value` is any JSON, carried as its text: a field's, a
    // list's element, a map's value; never a row's whole request or response
    if hale_syntax::json_gen::is_json_value(&shapes.dealias(te)) {
        return path.is_empty().then(|| (path.clone(), type_text(te)));
    }
    match shapes.classify(te) {
        TypeClass::Prim(p) if carried(p) => None,
        // An identity, a range and a quantity are their `Int`; a point is
        // not a count (its origin is not on the wire), so R2a's codec does
        // not carry one.
        TypeClass::Named { base, unit, .. }
            if carried(base) && !unit.as_deref().is_some_and(|u| u.contains(" point")) =>
        {
            None
        }
        TypeClass::Builtin(_) => None,
        // An enum is carried, a payload-free variant as its name and one
        // with values as an object keyed by it (spec/api.md § Codecs). A
        // value is what a field of its type is, but never a list and never
        // an enum with payloads of its own; it is named as the variant.
        TypeClass::Enum { name, variants } => {
            if !seen.insert(name.to_string()) {
                return None;
            }
            for v in variants {
                for value in &v.fields {
                    path.push(v.name.name.clone());
                    let d = shapes.dealias(value);
                    let nested_payload = matches!(
                        shapes.classify(&d),
                        TypeClass::Enum { variants, .. } if variants.iter().any(|v| !v.fields.is_empty())
                    );
                    if hale_syntax::json_gen::wire_list(&d).is_some() || nested_payload {
                        return Some((path.clone(), type_text(value)));
                    }
                    if let Some(r) = json_refusal(shapes, value, path, seen) {
                        return Some(r);
                    }
                    path.pop();
                }
            }
            None
        }
        TypeClass::Struct { name, fields } => {
            if !seen.insert(name.to_string()) {
                return None;
            }
            for f in fields {
                path.push(f.name.name.clone());
                if let Some(r) = json_refusal(shapes, &f.ty, path, seen) {
                    return Some(r);
                }
                path.pop();
            }
            None
        }
        _ => Some((path.clone(), type_text(te))),
    }
}

/// The first `@positional` record `te` reaches, through its fields, its
/// lists' elements and its enums' values, by its name and the path of
/// fields that reaches it (empty when `te` is one). A surface serves none
/// (law 5, spec/api.md § Codecs, Positional records): a description, the
/// generated clients and an MCP tool's input name a record's fields as an
/// object's keys, so a positional record is read and written with the
/// program's own codec calls only (`T::api_decode`, `T::from_json`, ...).
pub fn positional_reach(shapes: &Shapes<'_>, te: &TypeExpr) -> Option<(String, Vec<String>)> {
    fn walk(
        shapes: &Shapes<'_>,
        te: &TypeExpr,
        path: &mut Vec<String>,
        seen: &mut BTreeSet<String>,
    ) -> Option<(String, Vec<String>)> {
        use crate::topic_identity::TypeClass;
        let d = shapes.dealias(te);
        if let Some((elem, _, _)) = hale_syntax::json_gen::wire_list(&d) {
            return walk(shapes, elem, path, seen);
        }
        match shapes.classify(&d) {
            TypeClass::Struct { name, fields } => {
                if shapes.is_positional(name) {
                    return Some((shapes.display_name(name), path.clone()));
                }
                if !seen.insert(name.to_string()) {
                    return None;
                }
                for f in fields {
                    path.push(f.name.name.clone());
                    if let Some(r) = walk(shapes, &f.ty, path, seen) {
                        return Some(r);
                    }
                    path.pop();
                }
                None
            }
            TypeClass::Enum { name, variants } => {
                if !seen.insert(name.to_string()) {
                    return None;
                }
                for v in variants {
                    for value in &v.fields {
                        path.push(v.name.name.clone());
                        if let Some(r) = walk(shapes, value, path, seen) {
                            return Some(r);
                        }
                        path.pop();
                    }
                }
                None
            }
            _ => None,
        }
    }
    walk(shapes, te, &mut Vec::new(), &mut BTreeSet::new())
}

/// Law 6, the statement of a row whose error type is
/// `ClosureViolation`: what `hale check --api` prints beside the member,
/// for each such row, by surface and member.
pub fn server_error_notes(rows: &SurfaceRows) -> Vec<(String, String, String)> {
    rows.rows
        .iter()
        .filter(|r| matches!(&r.handler, Handled::Fn(h) if h.server_error))
        .map(|r| {
            (
                r.surface.clone(),
                r.member.clone(),
                format!(
                    "rpc `{}`: its error type is `ClosureViolation`, so a failure is the server error; a \
                     description carries no error schema for it",
                    r.member
                ),
            )
        })
        .collect()
}

/// The admission law over the rows (spec/api.md § Surfaces and their
/// rows), each in its wording, in the order the rows were written:
///
/// 1. a row names a handler: a member fn of a declared locus, never a
///    lifecycle method, a mode or `on_failure`, and `@rpc` sits on a
///    locus fn;
/// 2. a handler takes one request;
/// 3. a member is one row of its surface;
/// 4. a required role is declared;
/// 5. every shape has a codec form: the request, response and error
///    types are carried by the JSON codec, the one codec a serve site
///    has in R1 (a `ClosureViolation` error carries no schema, so no
///    form is asked of it);
/// 7. a handler that may violate is `fallible(ClosureViolation)`
///    whatever it returns: F.42 refuses a value-returning one that is
///    not, and law 7 adds the one returning nothing, whose violation a
///    remote caller could not otherwise see. The may-violate judgment is
///    F.42's (`violate_fallible::may_violate`, over the summary).
///
/// Law 6 is a statement of the row, not a refusal
/// ([`server_error_notes`]). The serve sites' laws are R2's: a serve
/// site is named, not checked.
/// The laws of a named face: it names an application and a port of its
/// own, acts only under declared roles and consumes only surfaces the
/// program declares.
fn face_laws(rows: &SurfaceRows, roles: &crate::roles::RoleRows) -> Vec<Diag> {
    let declared: BTreeSet<&str> = roles.roles.iter().map(|r| r.name.name.as_str()).collect();
    let mut diags = Vec::new();
    let mut ports: BTreeMap<i64, &str> = BTreeMap::new();
    for f in &rows.faces {
        if f.app.is_empty() {
            diags.push(Diag::ty(f.span, format!("face `{}`: name the application that fills it: `app: \"path/to/seed\"`", f.name)));
        }
        if !(1..=65535).contains(&f.port) {
            diags.push(Diag::ty(f.span, format!("face `{}`: name the port it is served on, a literal 1..65535: `port: 8801`", f.name)));
        } else if let Some(other) = ports.insert(f.port, f.name.as_str()) {
            diags.push(Diag::ty(f.span, format!("face `{}` is served on port {}, which face `{other}` holds: a face has a port of its own", f.name, f.port)));
        }
        for r in f.roles.iter().filter(|r| !declared.contains(r.as_str())) {
            diags.push(Diag::ty(f.span, format!("face `{}` acts under role `{r}`, which the program does not declare (`role {r};`)", f.name)));
        }
        for c in f.consumes.iter().filter(|c| !rows.surfaces.iter().any(|s| &s.name == *c)) {
            diags.push(Diag::ty(f.span, format!("face `{}` consumes `{c}`, which is no surface of the program: a face consumes the surfaces the program declares", f.name)));
        }
    }
    diags
}

pub fn surface_laws(
    bundle: &Bundle<'_>,
    rows: &SurfaceRows,
    roles: &crate::roles::RoleRows,
    summary: &crate::alloc_summary::AllocSummary,
) -> Vec<Diag> {
    let face_diags = face_laws(rows, roles);
    if rows.rows.is_empty() {
        return face_diags;
    }
    let programs: Vec<&Program> = bundle.programs.values().copied().collect();
    let slices: Vec<&[TopDecl]> = programs.iter().map(|p| p.items.as_slice()).collect();
    let shapes = Shapes::of_all(&slices);
    let decls = crate::violate_fallible::fn_decl_rows(&programs);
    let may = crate::violate_fallible::may_violate(summary, &decls);
    let declared: BTreeSet<&str> = roles.roles.iter().map(|r| r.name.name.as_str()).collect();

    let mut written: Vec<&Row> = rows.rows.iter().collect();
    written.sort_by_key(|r| r.written_at);
    let mut first_of: BTreeMap<(&str, &str), Span> = BTreeMap::new();
    let mut diags = face_diags;
    // Law 8: a surface is served or imported, never both: its rows all
    // name handlers, or all name shapes; an imported surface's (`from`)
    // all name shapes.
    let mut imported: BTreeMap<&str, Span> = BTreeMap::new();
    for p in &programs {
        for d in p.items.iter() {
            if let TopDecl::Api(a) = d {
                if let Some(src) = &a.source {
                    imported.entry(a.name.name.as_str()).or_insert(src.span);
                }
            }
        }
    }
    let mut first_kind: BTreeMap<&str, &Row> = BTreeMap::new();
    for r in &written {
        let first = *first_kind.entry(r.surface.as_str()).or_insert(r);
        if let Some(from) = imported.get(r.surface.as_str()).filter(|_| !r.signature) {
            diags.push(
                Diag::ty(
                    r.span,
                    format!(
                        "rpc `{}`: `{}` is an imported surface, and its rows name the operations' shapes, not \
                         handlers: `rpc name(Request) -> Response;`",
                        r.member, r.surface
                    ),
                )
                .with_related(*from, "where the surface says it is imported"),
            );
        } else if first.signature != r.signature {
            let (shape, handler): (&Row, &Row) = if r.signature { (r, first) } else { (first, r) };
            diags.push(
                Diag::ty(
                    r.span,
                    format!(
                        "`{}` holds `{}`, a row that names a shape, and `{}`, a row that names a handler: a surface \
                         is served (its rows name handlers) or consumed (its rows name shapes); declare two surfaces",
                        r.surface, shape.member, handler.member
                    ),
                )
                .with_related(first.span, "the surface's first row"),
            );
        }
    }
    for r in written {
        let m = &r.member;
        // Law 3: a member is one row of its surface.
        if let Some(first) = first_of.get(&(r.surface.as_str(), m.as_str())) {
            diags.push(
                Diag::ty(
                    r.span,
                    format!(
                        "rpc `{m}` is in `{}` twice: a member is one row; keep one, with the roles it requires",
                        r.surface
                    ),
                )
                .with_related(*first, "its first row"),
            );
        } else {
            first_of.insert((r.surface.as_str(), m.as_str()), r.span);
        }
        // Law 4: a required role is declared.
        for (role, span) in &r.requires {
            if !declared.contains(role.as_str()) {
                diags.push(Diag::ty(
                    *span,
                    format!(
                        "rpc `{m}` requires `{role}`, which no `role` declares{}",
                        did_you_mean(role, declared.iter().copied())
                    ),
                ));
            }
        }
        // Law 1: a row names a handler.
        let locus_written = m.rsplit_once("::").map_or(m.as_str(), |(l, _)| l);
        let h = match &r.handler {
            Handled::Fn(h) => h,
            Handled::NoLocus { loci } => {
                diags.push(Diag::ty(
                    r.span,
                    format!(
                        "rpc `{m}`: no locus `{locus_written}` is declared{}",
                        did_you_mean(&r.locus, loci.iter().map(String::as_str))
                    ),
                ));
                continue;
            }
            Handled::NoFn { fns } => {
                diags.push(Diag::ty(
                    r.span,
                    format!(
                        "rpc `{m}`: `{locus_written}` declares no fn `{}`{}",
                        r.method,
                        did_you_mean(&r.method, fns.iter().map(String::as_str))
                    ),
                ));
                continue;
            }
            Handled::NotAHandler { kind } => {
                diags.push(Diag::ty(
                    r.span,
                    format!(
                        "rpc `{m}`: `{}` is a {kind} of `{locus_written}`, and a handler is a member fn",
                        r.method
                    ),
                ));
                continue;
            }
            Handled::FreeFn => {
                diags.push(Diag::ty(
                    r.span,
                    format!("`@rpc` on `{m}`: a handler is a member fn of a locus, and `{m}` is a free fn"),
                ));
                continue;
            }
        };
        // Law 2: a handler takes one request.
        if h.params.len() > 1 {
            diags.push(
                Diag::ty(
                    r.span,
                    format!(
                        "rpc `{m}`: a handler takes its request as one parameter, and `{}` takes {}: declare a \
                         type for the request",
                        r.method,
                        count_word(h.params.len())
                    ),
                )
                .with_related(h.name_span, "the handler"),
            );
        }
        // Law 5: every shape has a codec form.
        let slots = [("request", h.request.as_ref()), ("response", h.response.as_ref())]
            .into_iter()
            .chain((!h.server_error).then_some(("error", h.error.as_ref())));
        for (slot, ty) in slots {
            let Some(ty) = ty else { continue };
            // a consumed row's whole value may be free-form: the shape of a
            // document that declares none (spec/api.md § Imported surfaces)
            if r.signature && hale_syntax::json_gen::is_json_value(&shapes.dealias(&ty.te)) {
                continue;
            }
            if let Some((path, at)) = json_refusal(&shapes, &ty.te, &mut Vec::new(), &mut BTreeSet::new()) {
                let message = if path.is_empty() && hale_syntax::json_gen::wire_list(&shapes.dealias(&ty.te)).is_some() {
                    format!(
                        "rpc `{m}`: its {slot} is `{at}`, a list, which crosses as a field of a record: declare one \
                         (`type Page {{ items: {at}; }}`)"
                    )
                } else if path.is_empty() {
                    format!("rpc `{m}`: its {slot} is `{at}`, which the JSON codec does not carry")
                } else {
                    format!(
                        "rpc `{m}`: its {slot} `{}` has a field `{}: {at}`, which the JSON codec does not carry",
                        ty.display,
                        path.join(".")
                    )
                };
                diags.push(Diag::ty(r.span, message).with_related(h.name_span, "the handler"));
                continue;
            }
            // a positional record is a wire another program defines; a
            // surface's own wire names every field
            if let Some((record, path)) = positional_reach(&shapes, &ty.te) {
                let at = if path.is_empty() {
                    format!("its {slot} `{record}`")
                } else {
                    format!("its {slot} `{}` has a field `{}` of `{record}`", ty.display, path.join("."))
                };
                diags.push(
                    Diag::ty(
                        r.span,
                        format!(
                            "rpc `{m}`: {at}, a `@positional` record, which a surface does not serve: a description, \
                             the generated clients and an MCP tool name a record's fields as keys. Serve a keyed record, \
                             and read or write the positional one with `{record}::api_decode` / `api_encode`"
                        ),
                    )
                    .with_related(h.name_span, "the handler"),
                );
            }
        }
        // Law 9: a route is well formed and binds its parameters to the
        // request's scalar fields.
        if let Some(route) = &r.route {
            match crate::rest_routes::parse(route) {
                Err(why) => diags.push(
                    Diag::ty(route.span, format!("rpc `{m}`: route \"{}\": {why}", route.text))
                        .with_related(h.name_span, "the handler"),
                ),
                Ok(parsed) => {
                    let request = h.request.as_ref();
                    let fields: Vec<(String, Option<char>)> = match request.map(|t| shapes.classify(&shapes.dealias(&t.te))) {
                        Some(crate::topic_identity::TypeClass::Struct { fields, .. }) => {
                            fields.iter().map(|f| (f.name.name.clone(), crate::rest_routes::field_kind(&shapes, &f.ty))).collect()
                        }
                        _ => Vec::new(),
                    };
                    for param in parsed.params() {
                        let shown = request.map_or("nothing".to_string(), |t| format!("`{}`", t.display));
                        match fields.iter().find(|(n, _)| n == param) {
                            Some((_, Some(_))) => {}
                            Some((_, None)) => diags.push(
                                Diag::ty(
                                    route.span,
                                    format!(
                                        "rpc `{m}`: route \"{}\": the parameter `{{{param}}}` is a field of {shown} that a path cannot carry: \
                                         a parameter is an integer, a number, a bool, a string, a time or a payload-free enum",
                                        route.text
                                    ),
                                )
                                .with_related(h.name_span, "the handler"),
                            ),
                            None => diags.push(
                                Diag::ty(
                                    route.span,
                                    format!(
                                        "rpc `{m}`: route \"{}\": the parameter `{{{param}}}` names no field of its request \
                                         ({shown}){}",
                                        route.text,
                                        did_you_mean(param, fields.iter().map(|(n, _)| n.as_str()))
                                    ),
                                )
                                .with_related(h.name_span, "the handler"),
                            ),
                        }
                    }
                }
            }
        }
        // Law 7: a handler that may violate is `fallible(ClosureViolation)`,
        // whatever it returns.
        let Some(key) = &h.key else { continue };
        if h.response.is_none() && h.error.is_none() && may.contains_key(key) {
            let how = crate::violate_fallible::how(key, &may, &decls);
            diags.push(
                Diag::ty(
                    r.span,
                    format!(
                        "rpc `{m}` may violate ({how}) and returns nothing: an rpc handler that may violate is \
                         `fallible(ClosureViolation)`, so its caller receives the server error instead of a result"
                    ),
                )
                .with_related(h.name_span, "the handler"),
            );
        }
    }
    // Law 10: the routes of one surface are unambiguous: no two rows meet
    // on a path unless one is the more specific (a literal where the other
    // has a parameter, and nowhere less).
    let mut routed: Vec<(&Row, crate::rest_routes::Parsed)> = Vec::new();
    for r in rows.rows.iter().filter(|r| matches!(r.handler, Handled::Fn(_))) {
        if let Some(parsed) = r.route.as_ref().and_then(|t| crate::rest_routes::parse(t).ok()) {
            routed.push((r, parsed));
        }
    }
    routed.sort_by_key(|(r, _)| r.written_at);
    for (i, (b, pb)) in routed.iter().enumerate() {
        for (a, pa) in &routed[..i] {
            if a.surface != b.surface {
                continue;
            }
            let why = match crate::rest_routes::meet(pa, pb) {
                crate::rest_routes::Meet::Same => Some(format!("both are served at `{}`", pa.shape())),
                crate::rest_routes::Meet::Ambiguous => Some(format!(
                    "`{}` and `{}` match the same paths and neither is the more specific: give one a literal where the other has a parameter, or no overlap",
                    pa.shape(),
                    pb.shape()
                )),
                _ => None,
            };
            if let Some(why) = why {
                diags.push(
                    Diag::ty(
                        b.route.as_ref().map_or(b.span, |t| t.span),
                        format!("rpc `{}` and rpc `{}` are ambiguous routes of `{}`: {why}", a.member, b.member, a.surface),
                    )
                    .with_related(a.route.as_ref().map_or(a.span, |t| t.span), "the first route"),
                );
            }
        }
    }
    diags
}

// ---- the laws of a serve site (spec/api.md § Serving) ----

/// The name each `let h = api::serve(…)` binds, by the site's start.
fn let_handles(b: &Block, out: &mut BTreeMap<usize, String>) {
    for s in &b.stmts {
        match s {
            Stmt::Let { name, value, .. } => {
                if let Some(site) = ServeSite::of(value) {
                    out.insert(site.span.start.0 as usize, name.name.clone());
                }
            }
            Stmt::If(i) => {
                let_handles(&i.then_block, out);
                let mut e = i.else_block.as_deref();
                while let Some(branch) = e {
                    match branch {
                        ElseBranch::Else(b) => {
                            let_handles(b, out);
                            e = None;
                        }
                        ElseBranch::ElseIf(i) => {
                            let_handles(&i.then_block, out);
                            e = i.else_block.as_deref();
                        }
                    }
                }
            }
            Stmt::For { body, .. } | Stmt::While { body, .. } => let_handles(body, out),
            Stmt::Block(b) => let_handles(b, out),
            _ => {}
        }
    }
}

/// The laws of a serve site (spec/api.md § Serving), each in its wording:
///
/// 1. an exposure is named once;
/// 2. every receiver type is bound: to the one instance the serving locus
///    holds, or by `receivers:`;
/// 3. a receiver lives as long as its exposure: a param of the holder,
///    built by a literal and declared before the exposure;
/// 4. a bound type is one the rows name;
/// 5. a serve site states its queue: `bound:` and `on_full: refuse`.
///
/// And what a site needs to be served at all: a surface that is declared,
/// a name (`as:`), a transport instance, a place in a locus's body.
/// The effect rows, asked for only when they are needed (the check's
/// `CheckInputs::effects`).
pub type EffectsLookup<'e> = dyn Fn() -> Option<&'e crate::effect_rows::EffectRows> + 'e;

/// `effects` is asked only when a server's listener is born after it on the
/// main thread: the blocking analysis judges the server's `run()` then.
pub fn serve_laws(
    bundle: &Bundle<'_>,
    rows: &SurfaceRows,
    entry: &crate::entry::EntryRow,
    effects: &EffectsLookup<'_>,
    typed_bodies: &crate::typed_bodies::TypedBodies,
    placement: &crate::placement::PlacementTable,
) -> Vec<Diag> {
    let programs: Vec<&Program> = bundle.programs.values().copied().collect();
    let mut diags = Vec::new();
    // a client the client expansion did not build (spec/api.md § Calling a surface)
    diags.extend(crate::client_expand::client_laws(&programs, &bundle.import_renames, &seed_name(bundle)));
    let mut first_named: BTreeMap<String, Span> = BTreeMap::new();
    let surface_names: Vec<&str> = rows.surfaces.iter().map(|s| s.name.as_str()).collect();
    let loci = crate::rpc_expand::loci_by_name(&programs);
    // the topics some locus publishes: the ones a stream can carry
    let published: BTreeSet<String> = programs
        .iter()
        .flat_map(|p| p.items.iter())
        .filter_map(|d| match d {
            TopDecl::Locus(l) => Some(l),
            _ => None,
        })
        .flat_map(|l| l.members.iter())
        .filter_map(|m| match m {
            LocusMember::Bus(b) => Some(b),
            _ => None,
        })
        .flat_map(|b| b.members.iter())
        .filter_map(|m| match m {
            hale_syntax::ast::BusMember::Publish { subject: hale_syntax::ast::BusSubject::Topic(t), .. } => {
                Some(t.name.clone())
            }
            _ => None,
        })
        .collect();
    for p in &programs {
        for d in p.items.iter() {
            match d {
                TopDecl::Fn(f) => {
                    let mut out = Vec::new();
                    serve_sites_in(&f.body, &mut out);
                    let mut handles = BTreeMap::new();
                    let_handles(&f.body, &mut handles);
                    for s in out {
                        diags.push(Diag::ty(
                            s.span,
                            format!(
                                "`api::serve` in `{}`: an exposure is a param of the locus that holds it and its \
                                 receivers; declare it in that locus's params, `{}` (spec/api.md § Serving)",
                                f.name.name,
                                param_form(&s, handles.get(&(s.span.start.0 as usize)))
                            ),
                        ));
                    }
                }
                TopDecl::Locus(l) => {
                    serve_laws_of(bundle, entry, l, rows, &surface_names, &loci, effects, typed_bodies, placement, &mut first_named, &mut diags);
                    hub_laws_of(bundle, entry, l, &loci, &published, &mut first_named, &mut diags);
                }
                _ => {}
            }
        }
    }
    diags
}

/// The laws of a hub binding (spec/api.md § Streams): a hub names its
/// exposure once among the program's, built by a literal with a `bind:`; a
/// stream row states its queue, and its policy is one a watcher queue has.
///
/// A hub in a `main locus` the program imports is expanded as in its own
/// seed's build and never runs, as that main's serve sites never run; one
/// the program constructs is refused, as a serve site there is: only the
/// entry's `bindings { }` bind, so its streams would carry nothing.
fn hub_laws_of(
    bundle: &Bundle<'_>,
    entry: &crate::entry::EntryRow,
    l: &LocusDecl,
    loci: &BTreeMap<&str, &LocusDecl>,
    published: &BTreeSet<String>,
    first_named: &mut BTreeMap<String, Span>,
    diags: &mut Vec<Diag>,
) {
    let mut seen: BTreeSet<&str> = BTreeSet::new();
    let binds_a_hub = l.members.iter().any(|m| matches!(m, LocusMember::Bindings(bb) if !bb.hubs.is_empty()));
    if binds_a_hub && l.is_main && imported_main_is_built(bundle, entry, l) {
        for m in &l.members {
            let LocusMember::Bindings(bb) = m else { continue };
            for hb in bb.hubs.iter().filter(|hb| seen.insert(hb.instance.name.as_str())) {
                diags.push(Diag::ty(
                    hb.span,
                    format!(
                        "hub `self.{}` in `{}`, a main locus the program imports: only the entry program's main \
                         locus binds streams; hold the hub in the entry's main locus and bind the streams there \
                         (spec/api.md § Streams)",
                        hb.instance.name, l.name.name
                    ),
                ));
            }
        }
        return;
    }
    for m in &l.members {
        let LocusMember::Bindings(bb) = m else { continue };
        for hb in &bb.hubs {
            let instance = hb.instance.name.as_str();
            if seen.insert(instance) {
                let literal = l.members.iter().find_map(|m| match m {
                    LocusMember::Params(pb) => pb.params.iter().find(|p| p.name.name == instance),
                    _ => None,
                });
                let inits = match literal.map(|p| &p.init) {
                    Some(ParamInit::Value(Expr::Struct { inits, .. })) => Some(inits),
                    _ => None,
                };
                let Some(inits) = inits else {
                    diags.push(Diag::ty(
                        hb.span,
                        format!("hub `self.{instance}`: a hub is a param built by a `ws::Hub {{ … }}` literal"),
                    ));
                    continue;
                };
                let text = |n: &str| {
                    inits.iter().find(|i| i.name.name == n).and_then(|i| match &i.value {
                        Expr::Literal(hale_syntax::ast::Literal::String(s), _) => Some(s.clone()),
                        _ => None,
                    })
                };
                // a hub an `http::Rest` mounts (`hubs:`) listens on that
                // listener, and binds none of its own
                // (one of this locus's, or one held below it, GH #1818)
                let mounts = crate::rpc_expand::main_mounts(loci, l);
                let mounted = mounts.iter().any(|(m, _, _)| m.field == instance);
                // a hub's connections are taken on one listener: mounted by
                // two exposures, one of them held below main (two mounts in
                // one exposure's list are the laws of `hubs:`; two exposures
                // of this locus, the mount laws' too)
                let mine: Vec<&(crate::rpc_expand::Mount, Option<Expr>, Option<String>)> =
                    mounts.iter().filter(|(m, _, _)| m.field == instance).collect();
                let held = crate::rpc_expand::held_mounts(loci, l);
                if let Some(second) = mine.iter().skip(1).find(|(m, _, n)| {
                    n != &mine[0].2 && held.iter().any(|h| h.hub == instance && h.mount.span == m.span)
                }) {
                    diags.push(
                        Diag::ty(
                            second.0.span,
                            format!(
                                "hub `self.{instance}` of `{}` is mounted twice: a hub's connections are taken on one \
                                 listener",
                                l.name.name
                            ),
                        )
                        .with_related(mine[0].0.span, "its first mount"),
                    );
                }
                let binds = inits.iter().find(|i| i.name.name == "bind");
                match (mounted, binds) {
                    (false, None) => diags.push(Diag::ty(
                        hb.span,
                        format!(
                            "hub `self.{instance}`: a hub states the address it listens on, `bind: \"host:port\"`, or is \
                             mounted on an `http::Rest` of the main locus (`hubs: [(\"/path\", self.{instance})]`)"
                        ),
                    )),
                    (true, Some(b)) => diags.push(Diag::ty(
                        b.span,
                        format!(
                            "hub `self.{instance}` is mounted on an `http::Rest` (`hubs:`), whose listener takes its \
                             connections, so it opens none of its own: drop its `bind:`"
                        ),
                    )),
                    _ => {}
                }
                match text("as").or_else(|| text("name")) {
                    None => diags.push(Diag::ty(
                        hb.span,
                        format!("hub `self.{instance}`: a hub names its exposure with `as:`"),
                    )),
                    Some(name) => {
                        if let Some(first) = first_named.get(&name) {
                            diags.push(
                                Diag::ty(
                                    hb.span,
                                    format!("exposure `{name}` is served twice: `as:` names one exposure; name this one apart"),
                                )
                                .with_related(*first, "its first serve"),
                            );
                        } else {
                            first_named.insert(name, hb.span);
                        }
                    }
                }
            }
            if !matches!(hb.bound, Some((n, _)) if n > 0) {
                diags.push(Diag::ty(
                    hb.span,
                    format!(
                        "stream `{}` of hub `self.{instance}`: a stream row states `bound:`, the frames each admitted \
                         subscriber's queue holds",
                        hb.topic.name
                    ),
                ));
            }
            if !matches!(hb.on_full.as_ref().map(|i| i.name.as_str()), Some("drop_old" | "drop_new")) {
                diags.push(Diag::ty(
                    hb.span,
                    format!(
                        "stream `{}` of hub `self.{instance}`: a stream row states `on_full: drop_old` or `drop_new`, \
                         the two policies a watcher queue has; a subscriber that cannot keep up loses events, never \
                         the subscription, so a stream is not `refuse`d",
                        hb.topic.name
                    ),
                ));
            }
            if !published.contains(&hb.topic.name) {
                diags.push(Diag::ty(
                    hb.span,
                    format!(
                        "stream `{}` of hub `self.{instance}`: no locus publishes `{}`; a stream carries the events \
                         the program publishes",
                        hb.topic.name, hb.topic.name
                    ),
                ));
            }
        }
    }
}

/// The laws of an `http::Rest`'s `hubs:` (spec/api.md § Streams, a hub
/// mounted on an `http::Rest`, GH #1780): a list of `("/path", self.hub)`
/// pairs, each path a plain one no row of the surface serves, each hub a
/// `ws::Hub` of the main locus that streams are bound to, mounted once. In
/// the main locus, the hub is its param built by the literal; in a locus
/// below it (GH #1818), a `ws::Hub` param of the holder with no default,
/// which every construction down from the main locus hands that main
/// locus's hub (`Front { hub: self.hub }`): the hub stays the main
/// locus's, and only its connections are taken where the listener runs.
fn mount_laws(
    l: &LocusDecl,
    loci: &BTreeMap<&str, &LocusDecl>,
    hubs: &Expr,
    rows: &SurfaceRows,
    surface: &str,
    name: &str,
    mounted: &mut BTreeMap<String, Span>,
    diags: &mut Vec<Diag>,
) {
    let mounts = match crate::rpc_expand::mounts_of(hubs) {
        Ok(m) => m,
        Err(at) => {
            diags.push(Diag::ty(
                at,
                format!(
                    "exposure `{name}`: `hubs:` is a list of `(\"/path\", self.<hub>)` pairs, each a path written \
                     as a string and a `ws::Hub` param of `{}` (spec/api.md § Streams)",
                    l.name.name
                ),
            ));
            return;
        }
    };
    // the paths a row serves, by any method: `METHOD /a/{p}` (a row with no
    // route is served at `POST /call/<member>`)
    let routes: Vec<String> = rows
        .rows_of(surface)
        .map(|r| match &r.route {
            Some(rt) => rt.text.split_once(' ').map_or(rt.text.clone(), |(_, p)| p.trim().to_string()),
            None => format!("/call/{}", r.member),
        })
        .collect();
    let serves = |path: &str| -> Option<&String> {
        let want: Vec<&str> = path.trim_matches('/').split('/').collect();
        routes.iter().find(|rt| {
            let have: Vec<&str> = rt.trim_matches('/').split('/').collect();
            have.len() == want.len() && have.iter().zip(&want).all(|(h, w)| h == w || h.starts_with('{'))
        })
    };
    let mut paths: BTreeSet<&str> = BTreeSet::new();
    for m in &mounts {
        let plain = m.path.starts_with('/')
            && (m.path == "/" || !m.path.ends_with('/'))
            && !m.path.contains("//")
            && m.path.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '/' | '-' | '.' | '_' | '~'));
        if !plain || m.path == "/.description" {
            diags.push(Diag::ty(
                m.span,
                format!(
                    "exposure `{name}` mounts `self.{}` at `{}`: a mount's path starts with `/` and is letters, digits, \
                     `-`, `.`, `_`, `~` and `/` (no query, no `{{param}}`, no trailing `/`), and is not \
                     `/.description`, the exposure's own",
                    m.field, m.path
                ),
            ));
        } else if let Some(rt) = serves(&m.path) {
            diags.push(Diag::ty(
                m.span,
                format!(
                    "exposure `{name}` mounts `self.{}` at `{}`, a path a row of `{surface}` serves (`{rt}`): a path a \
                     row serves stays the surface's by every method; mount the hub at a path of its own",
                    m.field, m.path
                ),
            ));
        }
        if !paths.insert(m.path.as_str()) {
            diags.push(Diag::ty(m.span, format!("exposure `{name}` mounts two hubs at `{}`: a path takes one hub", m.path)));
        }
        let literal = l.members.iter().find_map(|mb| match mb {
            LocusMember::Params(pb) => pb.params.iter().find(|p| p.name.name == m.field),
            _ => None,
        });
        let kind = match literal.map(|p| (&p.ty, &p.init)) {
            Some((_, ParamInit::Value(Expr::Struct { path, .. }))) => Some(path),
            Some((Some(TypeExpr::Named { path, .. }), _)) => Some(path),
            _ => None,
        };
        match kind {
            Some(path) if crate::hub_expand::is_ws_hub(path) => {}
            Some(path) if crate::hub_expand::is_udp_hub(path) => {
                diags.push(Diag::ty(
                    m.span,
                    format!(
                        "exposure `{name}` mounts `self.{}`, a `udp::Hub`: a datagram hub has no connection to take \
                         over at an HTTP upgrade; mount a `ws::Hub`",
                        m.field
                    ),
                ));
                continue;
            }
            _ if l.is_main => {
                diags.push(Diag::ty(
                    m.span,
                    format!(
                        "exposure `{name}` mounts `self.{}`, which is not a hub: a mount names a param of `{}` built by \
                         a `ws::Hub {{ … }}` literal",
                        m.field, l.name.name
                    ),
                ));
                continue;
            }
            _ => {
                diags.push(Diag::ty(
                    m.span,
                    format!(
                        "exposure `{name}` held by `{}` mounts `self.{}`, which is not a hub: a mount below the main \
                         locus names a param `{}: ws::Hub;` that the main locus passes its hub to",
                        l.name.name, m.field, m.field
                    ),
                ));
                continue;
            }
        }
        // the main locus's hub the mount reaches, and that main locus: this
        // one, or each main locus the holder is held by, through the
        // constructions down the chain (GH #1818)
        let mut reached: Vec<(&LocusDecl, String)> = Vec::new();
        if l.is_main {
            reached.push((l, m.field.clone()));
        } else {
            if matches!(literal.map(|p| &p.init), Some(ParamInit::Value(_))) {
                diags.push(Diag::ty(
                    m.span,
                    format!(
                        "exposure `{name}` held by `{}` mounts `self.{}`, a hub `{}` gives a value of its own: a hub \
                         is the main locus's, its stream bindings and its sources there; declare `{}: ws::Hub;` and \
                         pass the main locus's hub down (`{} {{ {}: self.hub }}`) (spec/api.md § Streams)",
                        l.name.name, m.field, l.name.name, m.field, l.name.name, m.field
                    ),
                ));
                continue;
            }
            let mut ok = true;
            for chain in crate::rpc_expand::holder_chains(loci, &l.name.name) {
                let Some(main) = loci.get(chain.main.as_str()).copied() else { continue };
                let hub = crate::rpc_expand::passed_from_main(loci, &chain, &m.field).filter(|f| {
                    main.members.iter().any(|mb| {
                        matches!(mb, LocusMember::Params(pb) if pb.params.iter().any(|p| p.name.name == *f
                            && matches!(&p.init, ParamInit::Value(Expr::Struct { path, .. }) if crate::hub_expand::is_ws_hub(path))))
                    })
                });
                match hub {
                    Some(f) => reached.push((main, f)),
                    None => {
                        ok = false;
                        diags.push(Diag::ty(
                            m.span,
                            format!(
                                "exposure `{name}` held by `{}` mounts `self.{}`, which `{}` does not pass a hub of its \
                                 own: down `{}.{}`, each construction hands `{}` a `self.<param>`, and the main locus's \
                                 is its `ws::Hub {{ … }}` param (spec/api.md § Streams)",
                                l.name.name,
                                m.field,
                                chain.main,
                                chain.main,
                                chain.path(),
                                m.field
                            ),
                        ));
                    }
                }
            }
            if !ok {
                continue;
            }
        }
        for (main, hub) in &reached {
            let bound = main
                .members
                .iter()
                .any(|mb| matches!(mb, LocusMember::Bindings(bb) if bb.hubs.iter().any(|hb| hb.instance.name == *hub)));
            if !bound {
                diags.push(Diag::ty(
                    m.span,
                    format!(
                        "exposure `{name}` mounts `self.{}`, to which no stream is bound: a hub carries the topics bound \
                         to it (`Topic: self.{hub} requires: […], bound: N, on_full: drop_old;`{}), so a hub with none \
                         serves nothing",
                        m.field,
                        if l.is_main { String::new() } else { format!(" in `{}`", main.name.name) }
                    ),
                ));
            }
        }
        if let Some(first) = mounted.get(&m.field) {
            diags.push(
                Diag::ty(m.span, format!("hub `self.{}` is mounted twice: a hub's connections are taken on one listener", m.field))
                    .with_related(*first, "its first mount"),
            );
        } else {
            mounted.insert(m.field.clone(), m.span);
        }
    }
}

/// Whether `l` is a `main locus` the program imports and writes the name
/// of somewhere outside its declaration (`lib::Head { }`): the program
/// means it to run, and it does not. The import table says which spellings
/// name it; a program that only imports its seed's types never spells it.
fn imported_main_is_built(bundle: &Bundle<'_>, entry: &crate::entry::EntryRow, l: &LocusDecl) -> bool {
    if !entry.mains.iter().any(|m| m.imported && m.name == l.name.name) {
        return false;
    }
    let spellings: Vec<&Vec<String>> =
        bundle.import_renames.iter().filter(|(_, mangled)| *mangled == l.name.name).map(|(path, _)| path).collect();
    if spellings.is_empty() {
        return false;
    }
    let mut found = false;
    for p in bundle.programs.values() {
        for item in &p.items {
            if matches!(item, TopDecl::Locus(x) if x.name.name == l.name.name) {
                continue;
            }
            let mut last: Option<&str> = None;
            hale_syntax::names::for_each_spelled_in_item(item, &mut |sp| {
                if let hale_syntax::names::Spelled::Name(n) = sp {
                    if let Some(prev) = last {
                        if spellings.iter().any(|path| path.len() == 2 && path[0] == prev && path[1] == n) {
                            found = true;
                        }
                    }
                    last = Some(n);
                }
            });
            if found {
                return true;
            }
        }
    }
    false
}

/// Whether the `receivers:` entry `i` binds the row type `ty`: by its key
/// as written (`Orders`, `lib::Orders`), or, in a holder another seed
/// declares, whose rows and param types name its loci by their mangled
/// names (`__lib_…__Orders`) while the key keeps its author's spelling,
/// by the param it names: that param's type is `ty`, the mangling of the
/// key's name.
pub(crate) fn binds_type(i: &hale_syntax::ast::StructInit, ty: &str, params: &BTreeMap<String, String>) -> bool {
    let key = &i.name.name;
    let tail = key.rsplit("::").next().unwrap_or(key);
    if key == ty || tail == ty {
        return true;
    }
    let mangled_key = ty.starts_with("__lib_")
        && (ty.ends_with(&format!("__{}", crate::mangle::name_component(tail.as_bytes()))) || ty.ends_with(&format!("_{tail}")));
    // a list (GH #2534) is read by its first receiver's type, which the
    // serve laws hold every receiver of it to
    let field_ty = |e: &Expr| self_field(e).and_then(|f| params.get(f));
    let typed = match &i.value {
        Expr::Array(items, _) => items.first().and_then(field_ty),
        v => field_ty(v),
    };
    mangled_key && typed.is_some_and(|t| t == ty)
}

/// The param form a serve site written in a body is (GH #1565): its `let`
/// name, or its `as:` made a name, declared as an `api::Exposure`.
fn param_form(site: &ServeSite<'_>, handle: Option<&String>) -> String {
    let surface = match site.surface {
        Expr::Ident(i) => i.name.clone(),
        Expr::Path(qn) => qn.segments.iter().map(|s| s.name.as_str()).collect::<Vec<_>>().join("::"),
        _ => "…".to_string(),
    };
    let name = handle.cloned().or_else(|| match site.option("as") {
        Some(Expr::Literal(hale_syntax::ast::Literal::String(s), _)) => {
            Some(s.chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '_' }).collect())
        }
        _ => None,
    });
    format!("{}: api::Exposure = api::serve({surface}, …);", name.as_deref().unwrap_or("web"))
}

#[allow(clippy::too_many_arguments)]
fn serve_laws_of(
    bundle: &Bundle<'_>,
    entry: &crate::entry::EntryRow,
    l: &LocusDecl,
    rows: &SurfaceRows,
    surface_names: &[&str],
    loci: &BTreeMap<&str, &LocusDecl>,
    effects: &EffectsLookup<'_>,
    typed_bodies: &crate::typed_bodies::TypedBodies,
    placement: &crate::placement::PlacementTable,
    first_named: &mut BTreeMap<String, Span>,
    diags: &mut Vec<Diag>,
) {
    // The form GH #1565 retired: a serve site in a body. Its exposure was
    // always a param born with the locus; it is now declared as one.
    let mut handles: BTreeMap<usize, String> = BTreeMap::new();
    for m in &l.members {
        match m {
            LocusMember::Lifecycle(lc) => let_handles(&lc.body, &mut handles),
            LocusMember::Fn(f) => let_handles(&f.body, &mut handles),
            _ => {}
        }
    }
    for site in body_serve_sites(l) {
        let handle = handles.get(&(site.span.start.0 as usize));
        let name = handle.cloned().unwrap_or_else(|| "web".to_string());
        diags.push(Diag::ty(
            site.span,
            format!(
                "`api::serve` in a body of `{}`: an exposure is a param of the locus that holds it, built with it and \
                 placed by `placement {{ }}`; declare it in `params {{ }}`, `{}`, and use `self.{name}` where the body \
                 used the handle (`self.{name}.wait()`, `self.{name}.stop()`) (spec/api.md § Serving)",
                l.name.name,
                param_form(&site, handle)
            ),
        ));
    }
    let sites = locus_serve_sites(l);
    if sites.is_empty() {
        return;
    }
    // Only the entry program's main locus is deployed: a `main locus` that
    // arrives through `import` is constructed by nobody unless the program
    // writes its name, and a serve site in one the program does construct
    // would build, check and serve nothing (`rpc_expand` adds listeners to
    // the entry's main only). A library whose main locus is merely imported
    // for its types has serve sites that never run, and says nothing here.
    if l.is_main && imported_main_is_built(bundle, entry, l) {
        for (_, site) in &sites {
            diags.push(Diag::ty(
                site.span,
                format!(
                    "`api::serve` in `{}`, a main locus the program imports: only the entry program's main locus \
                     serves; serve from the entry's main locus or hold the exposure there (spec/api.md § Serving)",
                    l.name.name
                ),
            ));
        }
        return;
    }
    let params = param_types(l);
    let order: Vec<&str> = l
        .members
        .iter()
        .filter_map(|m| match m {
            LocusMember::Params(pb) => Some(pb.params.iter()),
            _ => None,
        })
        .flatten()
        .map(|p| p.name.name.as_str())
        .collect();
    let declared_at = |f: &str| order.iter().position(|p| *p == f);
    let literal_params: BTreeSet<&str> = l
        .members
        .iter()
        .filter_map(|m| match m {
            LocusMember::Params(pb) => Some(pb.params.iter()),
            _ => None,
        })
        .flatten()
        .filter(|p| matches!(&p.init, ParamInit::Value(Expr::Struct { .. })))
        .map(|p| p.name.name.as_str())
        .collect();
    // the hubs this locus's `http::Rest` exposures mount, each once
    let mut mounted: BTreeMap<String, Span> = BTreeMap::new();
    // GH #2492: the surface each `ws::Hub` field already carries
    let mut first_on_hub: BTreeMap<String, (Span, String)> = BTreeMap::new();
    for (param, site) in sites {
        let pname = param.name.name.as_str();
        let surface = match site.surface {
            Expr::Ident(i) => Some(i.name.clone()),
            Expr::Path(qn) => Some(qn.segments.iter().map(|s| s.name.as_str()).collect::<Vec<_>>().join("::")),
            _ => None,
        };
        let Some(surface) = surface else { continue };
        let name = match site.option("as") {
            Some(Expr::Literal(hale_syntax::ast::Literal::String(s), _)) => Some(s.clone()),
            _ => None,
        };
        // The param is the exposure: it is typed as one.
        let typed = match &param.ty {
            None => true,
            Some(TypeExpr::Named { path, .. }) => {
                let segs: Vec<&str> = path.segments.iter().map(|s| s.name.as_str()).collect();
                matches!(segs.as_slice(), ["api", "Exposure"] | ["std", "api", "Exposure"])
            }
            Some(_) => false,
        };
        if !typed {
            diags.push(Diag::ty(
                param.span,
                format!(
                    "exposure param `{pname}`: `api::serve(…)` builds an `api::Exposure`; declare `{pname}: api::Exposure`"
                ),
            ));
        }
        if !surface_names.contains(&surface.as_str()) {
            diags.push(Diag::ty(
                site.span,
                format!(
                    "serve of `{surface}`: no surface `{surface}` is declared{}",
                    did_you_mean(&surface, surface_names.iter().copied())
                ),
            ));
            continue;
        }
        if rows.rows_of(&surface).any(|r| r.signature) {
            diags.push(Diag::ty(
                site.span,
                format!(
                    "serve of `{surface}`: `{surface}` is a surface the program consumes, whose rows name shapes and \
                     no handler, so nothing here answers them (spec/api.md § Imported surfaces)"
                ),
            ));
            continue;
        }
        if site.transport.is_none() {
            diags.push(Diag::ty(
                site.span,
                format!("serve of `{surface}`: a serve site names the transport instance that carries it"),
            ));
        }
        // rpcs are not framed over datagrams yet (R6): a `udp::Hub` carries streams
        let over_udp = match site.transport {
            Some(Expr::Struct { path, .. }) => crate::hub_expand::is_udp_hub(path),
            Some(e) => self_field(e)
                .and_then(|f| params.get(f))
                .is_some_and(|t| t == "udp::Hub" || t == "std::api::udp::Hub"),
            None => false,
        };
        // One rpc surface per `ws::Hub` (GH #2492): the hub hands its call
        // frames to one exposure, so a second served over it left the first's
        // rows answering `unknown_member`, with nothing said at the check.
        let hub = site
            .transport
            .and_then(self_field)
            .filter(|f| params.get(*f).is_some_and(|t| t == "ws::Hub" || t == "std::api::ws::Hub"));
        if let Some(f) = hub {
            if let Some((first, first_surface)) = first_on_hub.get(f) {
                diags.push(
                    Diag::ty(
                        site.span,
                        format!(
                            "serve of `{surface}` over `self.{f}`, which already carries `{first_surface}`: a `ws::Hub` \
                             hands its call frames to one exposure, so `{first_surface}`'s rows would answer \
                             `unknown_member`; serve `{surface}` over a hub of its own"
                        ),
                    )
                    .with_related(*first, "the first serve over it"),
                );
            } else {
                first_on_hub.insert(f.to_string(), (site.span, surface.clone()));
            }
        }
        if over_udp {
            diags.push(Diag::ty(
                site.span,
                format!(
                    "serve of `{surface}` over a `udp::Hub`: a request and its reply over datagrams are not framed in \
                     this release, so a `udp::Hub` carries streams only; serve the surface over a `ws::Hub` or a socket \
                     transport (spec/api.md § Streams)"
                ),
            ));
        }
        let Some(name) = name else {
            diags.push(Diag::ty(
                site.span,
                format!("serve of `{surface}`: a serve site names its exposure with `as:`"),
            ));
            continue;
        };
        // Law 1: an exposure is named once.
        if let Some(first) = first_named.get(&name) {
            diags.push(
                Diag::ty(
                    site.span,
                    format!("exposure `{name}` is served twice: `as:` names one exposure; name this one apart"),
                )
                .with_related(*first, "its first serve"),
            );
        } else {
            first_named.insert(name.clone(), site.span);
        }
        // Law 5: a serve site states its queue.
        let bounded = matches!(site.option("bound"), Some(Expr::Literal(hale_syntax::ast::Literal::Int(n), _)) if *n > 0);
        let refuses = matches!(site.option("on_full"), Some(Expr::Ident(i)) if i.name == "refuse");
        let intra = matches!(site.transport, Some(Expr::Struct { path, .. }) if crate::rpc_expand::is_intra_rpc(path));
        let waits = matches!(site.option("on_full"), Some(Expr::Ident(i)) if i.name == "wait");
        if bounded && waits && !intra {
            diags.push(Diag::ty(
                site.span,
                format!(
                    "serve of `{surface}` as `{name}`: `on_full: wait` makes a caller wait for room, and a caller \
                     outside the program cannot be made to; write `on_full: refuse`, or serve it over \
                     `intra_process::Rpc`"
                ),
            ));
        } else if !bounded || !(refuses || (waits && intra)) {
            diags.push(Diag::ty(
                site.span,
                format!(
                    "serve of `{surface}` as `{name}`: a serve site states `bound:`, the requests it holds accepted \
                     and not yet answered, and `on_full: refuse`, the one policy for a request"
                ),
            ));
        }
        // GH #1780: the hubs an `http::Rest` mounts on its listener
        if let Some(hubs) = crate::rpc_expand::rest_hubs_of(l, site.transport) {
            mount_laws(l, loci, &hubs, rows, &surface, &name, &mut mounted, diags);
        }
        // The listener (GH #1565). A socket transport's listener is a param
        // of the main locus: for an exposure the main locus holds, its row
        // places the listener; for one a locus below it holds, the listener
        // runs where the main locus places the param that holds that locus.
        let listener = crate::rpc_expand::has_listener(l, site.transport);
        match socket_transport(l, site.transport) {
            // a hub is the main locus's: its listener and its stream
            // bindings are placed there (spec/api.md § Streams)
            Some(kind @ ("ws::Hub" | "udp::Hub")) if !l.is_main => diags.push(Diag::ty(
                site.span,
                format!(
                    "serve of `{surface}` over `{kind}` in `{}`: a hub is the main locus's, its listener and its \
                     stream bindings placed there; serve over it from the main locus, or serve from `{}` over a \
                     socket transport (`http::Rpc`, `unix::Rpc`) (spec/api.md § Streams)",
                    l.name.name, l.name.name
                ),
            )),
            // the compiler adds a socket transport's listener from the
            // literal that builds the transport, and reads its address there
            Some(kind) if !kind.ends_with("Hub") && !listener => diags.push(Diag::ty(
                site.span,
                format!(
                    "serve of `{surface}` as `{name}` over `{kind}`: the compiler adds the transport's listener from \
                     the literal that builds it and reads its address there, and this transport is built elsewhere; \
                     write its literal at the serve site or in the param that holds it (spec/api.md § The `Rpc` \
                     interface)"
                ),
            )),
            _ => {}
        }
        // GH #2534: an in-process exposure runs on its receivers' thread,
        // and the main locus places each of its params, so an exposure it
        // holds takes its receivers' row (`rpc_expand`). They share one.
        if l.is_main {
            if intra {
            let mut types: Vec<(usize, &str)> = rows
                .rows
                .iter()
                .filter(|r| r.surface == surface && !r.locus.is_empty())
                .map(|r| (r.written_at, r.locus.as_str()))
                .collect();
            types.sort();
            types.dedup_by(|a, b| a.1 == b.1);
            let threads: Vec<(String, crate::rpc_expand::RowThread)> = types
                .iter()
                .map(|(_, ty)| *ty)
                .flat_map(|ty| match site.receivers().iter().find(|i| binds_type(i, ty, &params)) {
                    Some(i) => match &i.value {
                        Expr::Array(items, _) => items.iter().filter_map(self_field).map(str::to_string).collect(),
                        v => self_field(v).map(str::to_string).into_iter().collect(),
                    },
                    None => {
                        let hs: Vec<&String> = params.iter().filter(|(_, t)| t.as_str() == ty).map(|(n, _)| n).collect();
                        match hs.as_slice() {
                            [one] => vec![(*one).clone()],
                            _ => Vec::new(),
                        }
                    }
                })
                .map(|f| {
                    let t = crate::rpc_expand::row_thread(l, &f);
                    (f, t)
                })
                .collect();
            let on = |t: &crate::rpc_expand::RowThread| t.say();
            if let Some((f, _)) = threads.iter().find(|(_, t)| matches!(t, crate::rpc_expand::RowThread::Pinned(_))) {
                diags.push(Diag::ty(
                    site.span,
                    format!(
                        "exposure `{name}` over `intra_process::Rpc` runs on its receivers' thread, and `{f}` is placed \
                         `pinned`, on a thread of its own; hold the exposure and `{f}` in one locus, and place that \
                         locus `pinned` (spec/api.md § The in-process transport)"
                    ),
                ));
            } else if let Some((f0, t0)) = threads.first() {
                if let Some((f1, t1)) = threads.iter().find(|(_, t)| t != t0) {
                    diags.push(Diag::ty(
                        site.span,
                        format!(
                            "exposure `{name}` over `intra_process::Rpc` binds `{f0}` on {} and `{f1}` on {}: its calls \
                             run on one thread; serve them as two exposures, or place them together",
                            on(t0),
                            on(t1)
                        ),
                    ));
                } else if let Some(f) = match site.transport {
                    Some(Expr::Struct { inits, .. }) => {
                        inits.iter().find(|i| i.name.name == "roles").and_then(|i| self_field(&i.value))
                    }
                    _ => None,
                }
                .filter(|f| crate::rpc_expand::row_thread(l, f) != *t0)
                {
                    diags.push(Diag::ty(
                        site.span,
                        format!(
                            "exposure `{name}` over `intra_process::Rpc` runs with its receivers, on {}, and asks its \
                             role source `{f}` to admit each call there, which runs on {}; place `{f}` with `{f0}`",
                            on(t0),
                            on(&crate::rpc_expand::row_thread(l, f))
                        ),
                    ));
                } else if let Some(row) = crate::rpc_expand::placement_entry(l, pname) {
                    if crate::rpc_expand::row_thread(l, pname) != *t0 {
                        diags.push(Diag::ty(
                            row.span,
                            format!(
                                "placement entry `{pname}`: exposure `{name}` over `intra_process::Rpc` runs with its \
                                 receivers, on {}; drop the row",
                                on(t0)
                            ),
                        ));
                    }
                }
            }
        } else if let Some(row) = crate::rpc_expand::placement_entry(l, pname) {
                if !listener {
                    let over = match site.transport {
                        Some(Expr::Struct { path, .. }) => {
                            path.segments.iter().map(|s| s.name.as_str()).collect::<Vec<_>>().join("::")
                        }
                        Some(e) => self_field(e).and_then(|f| params.get(f)).cloned().unwrap_or_else(|| "its transport".to_string()),
                        None => "its transport".to_string(),
                    };
                    diags.push(Diag::ty(
                        row.span,
                        format!(
                            "placement entry `{pname}`: exposure `{name}` over `{over}` has no listener of its own to \
                             place, and the exposure runs with `{}`, beside the sources it calls; drop the row",
                            l.name.name
                        ),
                    ));
                } else if !crate::rpc_expand::hosts_listener(row) {
                    diags.push(Diag::ty(
                        row.span,
                        format!(
                            "placement entry `{pname}`: an exposure's row places its listener, whose accept and reads \
                             park a coroutine, so it runs on a named pool `where async_io`; write `{pname}: \
                             cooperative(pool = io) where async_io` (spec/api.md § Serving)"
                        ),
                    ));
                }
            }
        } else if listener {
            let chains = crate::rpc_expand::holder_chains(loci, &l.name.name);
            if chains.is_empty() {
                diags.push(Diag::ty(
                    param.span,
                    format!(
                        "exposure `{name}` is held by `{}`, which no main locus holds through its params: a socket's \
                         listener is the main locus's, placed where it places the param that holds the server; hold \
                         `{}` as a param of the main locus, or of a locus its params hold (spec/api.md § Serving)",
                        l.name.name, l.name.name
                    ),
                ));
            }
            let mut by_main: BTreeMap<&str, Vec<String>> = BTreeMap::new();
            for c in &chains {
                by_main.entry(c.main.as_str()).or_default().push(c.path());
            }
            for (main, paths) in &by_main {
                if paths.len() > 1 {
                    let spelled: Vec<String> = paths.iter().map(|p| format!("`self.{p}`")).collect();
                    diags.push(Diag::ty(
                        param.span,
                        format!(
                            "exposure `{name}` is served twice: `{}`, which holds it, is held by `{main}` as {}; an \
                             exposure is served from one place, so hold its server once",
                            l.name.name,
                            spelled.join(" and ")
                        ),
                    ));
                }
            }
            let address = crate::rpc_expand::listener_address(l, site.transport);
            let fallback = crate::rpc_expand::rest_fallback_of(l, site.transport);
            for c in &chains {
                if by_main.get(c.main.as_str()).is_some_and(|p| p.len() > 1) {
                    continue;
                }
                let root = &c.fields[0].1;
                if let Some(e) = loci.get(c.main.as_str()).and_then(|m| crate::rpc_expand::placement_entry(m, root)) {
                    let k = crate::rpc_expand::entry_replicas(e);
                    if k > 1 {
                        diags.push(Diag::ty(
                            param.span,
                            format!(
                                "exposure `{name}` is served {k} times: `{}` places `{root}`, which holds `{}`, as {k} \
                                 replicas; an exposure is served from one place, so place its server unreplicated",
                                c.main, l.name.name
                            ),
                        ));
                        continue;
                    }
                }
                // an `http::Rest` fallback is read off the server as its
                // address is: a method of it cannot be (a holder that is its
                // own handler, `fallback: self`, can)
                if let Some(fb) = &fallback {
                    if let Err(what) = crate::rpc_expand::fallback_for_main(c, fb) {
                        diags.push(Diag::ty(
                            fb.span(),
                            format!(
                                "exposure `{name}` held by `{}`: its listener is `{}`'s, born after `self.{root}`, so \
                                 its `fallback:` is read off `{}` as it was built (`self.{}.<param>`, or `self.{}` \
                                 for `{}` itself), and {what} cannot be read that way; hold the handler as a param \
                                 of `{}` (spec/api.md § Serving)",
                                l.name.name,
                                c.main,
                                l.name.name,
                                c.path(),
                                c.path(),
                                l.name.name,
                                l.name.name
                            ),
                        ));
                    }
                }
                if let Some(addr) = &address {
                    let fallback_reads = fallback.as_ref().is_some_and(crate::rpc_expand::reads_holder);
                    if crate::rpc_expand::reads_holder(addr) || fallback_reads {
                        let programs: Vec<&Program> = bundle.programs.values().copied().collect();
                        let window = crate::listener_window::Window::new(&programs, loci, effects(), &bundle.import_renames, typed_bodies, placement);
                        let sites = window.constructions_of(&programs, &c.main);
                        let step = loci.get(c.main.as_str()).and_then(|m| window.before_listener(m, root, &sites));
                        if let Some((step, why)) = step {
                            diags.push(Diag::ty(
                                addr.span(),
                                format!(
                                    "exposure `{name}` held by `{}`: its address reads `{}`, so its listener (`{}`'s) \
                                     is born after `self.{root}`, once everything `{}` builds up to it has finished, and \
                                     {step} may not return ({why}): a step that waits on the exposure would never see it \
                                     served. Place `{root}` on a pool (`{root}: cooperative(pool = io) where async_io;`) \
                                     when only its `run()` waits, move the waiting into `{}`'s `run()`, or write an \
                                     address that reads nothing of `{}` (spec/api.md § Serving)",
                                    l.name.name, l.name.name, c.main, c.main, c.main, l.name.name
                                ),
                            ));
                            continue;
                        }
                    }
                    if let Err(what) = crate::rpc_expand::address_for_main(c, addr) {
                        diags.push(Diag::ty(
                            addr.span(),
                            format!(
                                "exposure `{name}` held by `{}`: its listener is `{}`'s, born after `self.{root}`, so \
                                 the address it binds is read off `{}` as it was built (`self.{}.<param>`), and {what} \
                                 cannot be read that way; compute the address from `{}`'s params (spec/api.md § Serving)",
                                l.name.name,
                                c.main,
                                l.name.name,
                                c.path(),
                                l.name.name
                            ),
                        ));
                    }
                }
            }
        }
        // The types the surface's rows name, in the order written.
        let mut named: Vec<(usize, &str)> = rows
            .rows
            .iter()
            .filter(|r| r.surface == surface && !r.locus.is_empty())
            .map(|r| (r.written_at, r.locus.as_str()))
            .collect();
        named.sort();
        let mut row_types: Vec<&str> = Vec::new();
        for (_, t) in named {
            if !row_types.contains(&t) {
                row_types.push(t);
            }
        }
        // GH #1946: an exposure dispatches to at most `MAX_RECEIVERS`
        // receiver types, the slots its runtime holds; past them the
        // expansion builds nothing, so the site is refused here rather
        // than failing the build.
        if row_types.len() > crate::rpc_expand::MAX_RECEIVERS {
            let at = site.option("receivers").map_or(site.span, |e| e.span());
            diags.push(Diag::ty(
                at,
                format!(
                    "serve of `{surface}` as `{name}`: its rows name {} receiver types, and an exposure dispatches \
                     to at most {}; serve the surface as two surfaces, each with its own exposure, or let fewer \
                     loci answer its rows (spec/api.md § Serving)",
                    row_types.len(),
                    crate::rpc_expand::MAX_RECEIVERS
                ),
            ));
        } else {
            // GH #2534: a list takes a slot per receiver
            let listed: usize = site
                .receivers()
                .iter()
                .map(|i| match &i.value {
                    Expr::Array(items, _) => items.len().saturating_sub(1),
                    _ => 0,
                })
                .sum();
            if row_types.len() + listed > crate::rpc_expand::MAX_RECEIVERS {
                let at = site.option("receivers").map_or(site.span, |e| e.span());
                diags.push(Diag::ty(
                    at,
                    format!(
                        "serve of `{surface}` as `{name}`: it binds {} receivers, and an exposure dispatches to at \
                         most {}; serve it as two exposures",
                        row_types.len() + listed,
                        crate::rpc_expand::MAX_RECEIVERS
                    ),
                ));
            }
        }
        // Law 4: a bound type is one the rows name.
        for i in site.receivers() {
            if !row_types.iter().any(|t| binds_type(i, t, &params)) {
                diags.push(Diag::ty(
                    i.span,
                    format!(
                        "serve of `{surface}`: `receivers:` binds `{}`, which no row of `{surface}` names",
                        i.name.name
                    ),
                ));
            }
        }
        // Law 3, the order half: a receiver is born before the exposure that
        // binds it (a locus's params are built in declaration order); both
        // are the holder's, so neither outlives the other's holder.
        let born_after = |field: &str, at: Span, diags: &mut Vec<Diag>| {
            if declared_at(field) > declared_at(pname) {
                diags.push(Diag::ty(
                    at,
                    format!(
                        "serve of `{surface}` as `{name}`: `{field}` is declared after `{pname}`, the exposure that \
                         binds it; a receiver is born before the exposure that binds it, so declare `{field}` first"
                    ),
                ));
            }
        };
        // Laws 2 and 3, per receiver type the rows name.
        for ty in &row_types {
            let ty: &str = ty;
            let bound_here = site.receivers().iter().find(|i| {
                binds_type(i, ty, &params)
            });
            let instance: Option<(&Expr, Span)> = bound_here.map(|i| (&i.value, i.span));
            let Some((expr, at)) = instance else {
                let holders: Vec<&String> = params.iter().filter(|(_, t)| t.as_str() == ty).map(|(n, _)| n).collect();
                match holders.as_slice() {
                    [one] => {
                        if !literal_params.contains(one.as_str()) {
                            diags.push(Diag::ty(
                                site.span,
                                format!(
                                    "serve of `{surface}`: `{one}` is not built by a literal in a param of `{}`: the \
                                     serve numbers the instance in the literal that builds it",
                                    l.name.name
                                ),
                            ));
                        } else {
                            born_after(one, site.span, diags);
                        }
                    }
                    [] => diags.push(Diag::ty(
                        site.span,
                        format!(
                            "serve of `{surface}` as `{name}`: `{ty}` is held by no param of `{}`, and the serve binds \
                             none: bind the instance that answers (`receivers: {{ {ty}: self.<param> }}`)",
                            l.name.name
                        ),
                    )),
                    many => {
                        let spelled: Vec<String> = many.iter().map(|h| format!("`self.{h}`")).collect();
                        let list = match spelled.as_slice() {
                            [a, b] => format!("{a} and {b}"),
                            [init @ .., last] => format!("{} and {last}", init.join(", ")),
                            [] => String::new(),
                        };
                        diags.push(Diag::ty(
                            site.span,
                            format!(
                                "serve of `{surface}` as `{name}`: `{ty}` is held {}, as {list}, and the serve binds \
                                 {}: name the one that answers (`receivers: {{ {ty}: self.{} }}`)",
                                if many.len() == 2 { "twice".to_string() } else { format!("{} times", count_word(many.len())) },
                                if many.len() == 2 { "neither".to_string() } else { "none of them".to_string() },
                                many[0]
                            ),
                        ));
                    }
                }
                continue;
            };
            // GH #2534: a list of receivers of one type, over the in-process
            // transport alone: each is a receiver as one bound alone is
            let listed: Vec<&Expr> = match expr {
                Expr::Array(items, _) => {
                    if !intra {
                        diags.push(Diag::ty(
                            at,
                            format!(
                                "serve of `{surface}` as `{name}`: `receivers:` binds a list of `{ty}`, and only an \
                                 exposure over `intra_process::Rpc` hands calls to a list; bind one instance \
                                 (`receivers: {{ {ty}: self.<param> }}`)"
                            ),
                        ));
                        continue;
                    }
                    if items.is_empty() {
                        diags.push(Diag::ty(
                            at,
                            format!("serve of `{surface}` as `{name}`: `receivers:` binds an empty list of `{ty}`"),
                        ));
                        continue;
                    }
                    let mut seen: BTreeSet<&str> = BTreeSet::new();
                    for f in items.iter().filter_map(self_field) {
                        // every receiver of a list is of the type it binds
                        if let Some(t) = params.get(f).filter(|t| t.as_str() != ty) {
                            diags.push(Diag::ty(
                                at,
                                format!(
                                    "serve of `{surface}` as `{name}`: `self.{f}` is a `{t}`, and the list binds `{ty}`; \
                                     a list holds receivers of the one type it binds"
                                ),
                            ));
                        }
                        if !seen.insert(f) {
                            diags.push(Diag::ty(
                                at,
                                format!(
                                    "serve of `{surface}` as `{name}`: `self.{f}` is listed twice among the \
                                     receivers of `{ty}`; a receiver takes one call at a time, so list each once"
                                ),
                            ));
                        }
                    }
                    items.iter().collect()
                }
                e => vec![e],
            };
            for expr in listed {
            // Law 3: a receiver outlives its exposure.
            match self_field(expr) {
                Some(field) if params.contains_key(field) => {
                    if !literal_params.contains(field) {
                        diags.push(Diag::ty(
                            at,
                            format!(
                                "serve of `{surface}`: `{field}` is not built by a literal in a param of `{}`: the \
                                 serve numbers the instance in the literal that builds it",
                                l.name.name
                            ),
                        ));
                    } else {
                        born_after(field, at, diags);
                    }
                }
                Some(field) => diags.push(Diag::ty(
                    at,
                    format!(
                        "serve of `{surface}`: `self.{field}` is no param of `{}`; hold the receiver as a param",
                        l.name.name
                    ),
                )),
                None => diags.push(Diag::ty(
                    at,
                    format!(
                        "serve of `{surface}`: the receiver of `{ty}` is no param of `{}`; hold it as a param \
                         and bind it as `self.<param>`",
                        l.name.name
                    ),
                )),
            }
            }
        }
    }
}

// ---- the schemas a description carries (spec/api.md § The description) ----

/// A field's, a member's or a stream's JSON Schema in a description.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FieldSchema {
    /// `{"type": …}`, with a named scalar's `x-hale-type` and a
    /// quantity's or a point's `x-hale-unit` (its `q(…)` tag).
    Scalar { json: &'static str, hale_type: Option<String>, unit: Option<String> },
    /// `{"$ref": "#/schemas/<name>"}`: a struct, its schema in the
    /// document's `schemas`.
    Ref(String),
    /// `{"type": "string", "format": "date-time", "x-hale-type": "Time"}`:
    /// an instant, its RFC 3339 text in UTC (spec/api.md § Codecs).
    Time,
    /// `{"type": "array", "items": …, "maxItems": N}`, and `"minItems": N`
    /// for a fixed array (`exact`): a `bounded[T; N]` or a `[T; N]`.
    List { items: Box<FieldSchema>, max: u64, exact: bool },
    /// An optional field, the first half of a presence pair (`x` beside
    /// `has_x: Bool`, spec/api.md § Codecs): `{"anyOf": [<inner>, {"type":
    /// "null"}]}`, never required. `flag` is its flag's field name. A
    /// presence triple's field (`clear_x: Bool` beside them) has `clear`, its
    /// clear flag's name: `null` is then the field cleared, a value of its own
    /// (`"x-hale-null": "clear"`).
    Nullable { inner: Box<FieldSchema>, flag: String, clear: Option<String> },
    /// The presence flag of the optional field `of`: no JSON key (a JSON
    /// document leaves it out of a record's properties), a `bool` field as
    /// protobuf carries it. `flag` is the flag's own declared name, which an
    /// optional field's `Nullable::flag` names (its JSON key may differ).
    /// `clears` marks a presence triple's clear flag (`clear_x`), which says
    /// the payload sent `of` as `null`, rather than its presence flag.
    Presence { of: String, flag: String, clears: bool },
    /// An enum (spec/api.md § Codecs), inline where it is used: `name` its
    /// declared name, and each variant with the schemas of its values (none
    /// for a payload-free variant). A payload-free enum is `{"type":
    /// "string", "enum": [...]}`; one with payloads a `oneOf` of that and an
    /// object per variant with values, keyed by the variant. `classes` are
    /// the variants that declare an error class, with it (`("Missing",
    /// "not_found")`), in declaration order: none for most enums.
    /// `wire` holds what the variants' `json:` tags say (GH #1951 item 5):
    /// their wire names and the catch-all.
    Enum { name: String, variants: Vec<(String, Vec<FieldSchema>)>, classes: Vec<(String, String)>, wire: EnumWire },
    /// A wire map (`bounded[T; N] indexed_by <key>`, spec/api.md § Codecs):
    /// `{"type": "object", "additionalProperties": <value>, "maxProperties":
    /// N, "x-hale-key": "<key>"}`, the value the record `name`'s schema
    /// without its key (lifted out of each value, the object's key): `key`
    /// the record's field, `lifted` its JSON key (its `json:` tag, or its name).
    /// A map of values (`indexed_by <key> -> <value>`) has `of`: the value
    /// field's JSON key in the record and its schema, each element crossing
    /// as it alone
    /// (`"additionalProperties": <its schema>`, `"x-hale-value": "<value>"`).
    Map { name: String, key: String, lifted: String, value: TypeSchema, max: u64, of: Option<(String, Box<FieldSchema>)> },
    /// A `std::json::Value` (spec/api.md § Codecs): any JSON, carried as
    /// its text and never decoded, `{"x-hale-any": true}`.
    Any,
    /// A type the codec does not carry (law 5 refuses its row).
    Unformed,
}

/// GH #1951 item 5: what an enum's variant tags say of its JSON wire
/// (spec/api.md § Codecs): the variants a `json:` tag renames, each with
/// its wire name, and the catch-all (`json:",other"`). The default, no
/// rename and no catch-all, is every enum without a variant tag, whose
/// variants cross as their names.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct EnumWire {
    /// `(variant, wire name)` of each renamed variant, in declaration order.
    pub renames: Vec<(String, String)>,
    /// The catch-all variant, and whether it is lossless: it holds the
    /// string it caught (its one value a `String`), and has no wire name.
    pub other: Option<(String, bool)>,
}

impl EnumWire {
    pub fn of(vs: &[hale_syntax::ast::EnumVariant]) -> EnumWire {
        use hale_syntax::json_gen::{enum_other, json_tag_key, variant_wire_name};
        EnumWire {
            renames: vs
                .iter()
                .filter(|v| json_tag_key(v.tag.as_deref()).is_some())
                .map(|v| (v.name.name.clone(), variant_wire_name(v)))
                .collect(),
            other: enum_other(vs).map(|(v, lossless)| (v.name.name.clone(), lossless)),
        }
    }

    /// Whether the tags say nothing: every variant crosses as its name and
    /// an unknown one is refused.
    pub fn is_plain(&self) -> bool {
        self.renames.is_empty() && self.other.is_none()
    }

    /// Variant `v`'s name on the JSON wire.
    pub fn name<'a>(&'a self, v: &'a str) -> &'a str {
        self.renames.iter().find(|(n, _)| n == v).map_or(v, |(_, w)| w.as_str())
    }

    /// Whether `v` is the lossless catch-all, which crosses as the string it
    /// holds and is no wire name of the enum's.
    pub fn is_lossless_other(&self, v: &str) -> bool {
        matches!(&self.other, Some((o, true)) if o == v)
    }

    /// The catch-all's variant name, if the enum has one.
    pub fn other_variant(&self) -> Option<&str> {
        self.other.as_ref().map(|(o, _)| o.as_str())
    }
}

/// A field's schema as its `json:` tag has it written: `json:"key,string"`
/// puts a `Decimal<S>` (or each of a list's) in a JSON string holding its
/// digits, `{"type": "string", "x-hale-type": "Decimal<2>"}`, which is what
/// the encoder writes (spec/api.md § Codecs). The decoder reads a Decimal
/// from either form.
fn tagged_schema(tag: Option<&str>, schema: FieldSchema) -> FieldSchema {
    let options = hale_syntax::json_gen::json_tag_options(tag);
    let string = options.iter().any(|o| o == "string");
    // GH #1934: `json:",hex"` on an `Int` writes `0x` hex text, so its
    // schema is a string naming the scalar, as a quoted Decimal's is (a
    // `U64` / `U256` / `I256` is a string either way)
    let hex = options.iter().any(|o| o == "hex");
    if !string && !hex {
        return schema;
    }
    fn quote(f: FieldSchema, string: bool, hex: bool) -> FieldSchema {
        match f {
            FieldSchema::Scalar { hale_type: Some(t), unit, .. } if string && t.starts_with("Decimal<") => {
                FieldSchema::Scalar { json: "string", hale_type: Some(t), unit }
            }
            FieldSchema::Scalar { json: "integer", hale_type: None, unit: None } if hex => {
                FieldSchema::Scalar { json: "string", hale_type: Some("Int".to_string()), unit: None }
            }
            FieldSchema::List { items, max, exact } => {
                FieldSchema::List { items: Box::new(quote(*items, string, hex)), max, exact }
            }
            f => f,
        }
    }
    quote(schema, string, hex)
}

/// GH #1674: the docs of every declared type that has any, by document name.
fn type_docs(shapes: &Shapes<'_>) -> BTreeMap<String, TypeDocs> {
    let declared: BTreeMap<&str, &hale_syntax::ast::TypeDecl> = shapes.declared().collect();
    // a scalar's or an enum's doc, which a field of it without one states
    let inline_doc = |te: &TypeExpr| -> Option<String> {
        let TypeExpr::Named { path, generic_args, .. } = te else { return None };
        if path.segments.len() != 1 || !generic_args.is_empty() {
            return None;
        }
        let td = declared.get(path.segments[0].name.as_str())?;
        match &td.body {
            TypeDeclBody::Scalar(_) | TypeDeclBody::Alias(_) | TypeDeclBody::Enum(_) => td.doc.0.clone(),
            TypeDeclBody::Struct(_) => None,
        }
    };
    let mut out = BTreeMap::new();
    for (name, td) in &declared {
        let mut docs = TypeDocs { doc: td.doc.0.clone(), ..TypeDocs::default() };
        match &td.body {
            TypeDeclBody::Struct(fields) => {
                for f in fields {
                    let key = hale_syntax::json_gen::json_tag_key(f.tag.as_deref()).unwrap_or_else(|| f.name.name.clone());
                    if let Some(d) = f.doc.0.clone().or_else(|| inline_doc(&f.ty)) {
                        docs.fields.push((key, d));
                    }
                }
            }
            TypeDeclBody::Enum(variants) => {
                for v in variants {
                    if let Some(d) = &v.doc.0 {
                        docs.variants.push((v.name.name.clone(), d.clone()));
                    }
                }
            }
            TypeDeclBody::Scalar(_) | TypeDeclBody::Alias(_) => {}
        }
        if docs != TypeDocs::default() {
            out.insert(shapes.display_name(name), docs);
        }
    }
    out
}

/// A struct's schema: its properties in declaration order, each its
/// JSON key (a `json:"key"` tag renames it) and schema, and the keys a
/// value must carry (every field without a literal default).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TypeSchema {
    pub properties: Vec<(String, FieldSchema)>,
    pub required: Vec<String>,
}

/// GH #1674: what the doc comments of a declared type say, as a document
/// names its parts (spec/api.md § Documenting a surface): the type's own,
/// each field's by its JSON key, and each variant's. A field with none
/// takes the doc of the named scalar or enum it is declared with, which
/// a document states inline. Prose is not shape: nothing here reaches a
/// shape hash or a digest.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TypeDocs {
    pub doc: Option<String>,
    pub fields: Vec<(String, String)>,
    pub variants: Vec<(String, String)>,
}

impl TypeDocs {
    /// The doc of the field whose JSON key is `key`.
    pub fn field(&self, key: &str) -> Option<&str> {
        self.fields.iter().find(|(k, _)| k == key).map(|(_, d)| d.as_str())
    }

    /// The doc of the variant `v`.
    pub fn variant(&self, v: &str) -> Option<&str> {
        self.variants.iter().find(|(n, _)| n == v).map(|(_, d)| d.as_str())
    }
}

/// The schemas of the types a bundle declares, read as the JSON codec
/// reads them (law 5's classification).
pub struct Schemas<'a> {
    shapes: Shapes<'a>,
    /// GH #1674: each documented type's docs, by the name a document gives it.
    docs: BTreeMap<String, TypeDocs>,
}

impl<'a> Schemas<'a> {
    /// The scalar fields of a request record, by name and kind (`i`, `f`,
    /// `b`, `s`): what a route's path and query can carry.
    pub fn request_fields(&self, te: &TypeExpr) -> Vec<(String, char)> {
        crate::rest_routes::fields(&self.shapes, Some(te))
    }

    pub fn of(programs: &[&'a Program]) -> Schemas<'a> {
        let slices: Vec<&'a [TopDecl]> = programs.iter().map(|p| p.items.as_slice()).collect();
        let shapes = Shapes::of_all(&slices);
        let docs = type_docs(&shapes);
        Schemas { shapes, docs }
    }

    /// Every type the programs declare, as generated code spells its
    /// document name (`lib_Item`).
    pub fn declared_idents(&self) -> BTreeSet<String> {
        self.shapes.declared().map(|(n, _)| crate::api_names::type_ident(&self.shapes.display_name(n))).collect()
    }

    /// GH #1674: the docs of the type a document names `name`, when any of
    /// it is documented.
    pub fn docs(&self, name: &str) -> Option<&TypeDocs> {
        self.docs.get(name)
    }

    /// A row's type as a document spells it: the author's spelling of an
    /// imported type, the signature's text otherwise.
    pub fn show(&self, t: &RowTy) -> String {
        self.shapes.display_of(&t.te).unwrap_or_else(|| t.display.clone())
    }

    /// The schema `te` is in a description, every struct schema it
    /// reaches added to `out` by name.
    pub fn type_ref(&self, te: &TypeExpr, out: &mut BTreeMap<String, TypeSchema>) -> FieldSchema {
        use crate::topic_identity::TypeClass;
        use hale_syntax::ast::PrimType;
        let json = |p: PrimType| match p {
            PrimType::Int => Some("integer"),
            // GH #2132: a JSON number, every width below 2^53
            p if p.is_narrow_int() => Some("integer"),
            PrimType::Float | PrimType::Decimal(_) => Some("number"),
            PrimType::Bool => Some("boolean"),
            PrimType::String => Some("string"),
            _ => None,
        };
        // an instant is its text; a `Duration` the quantity it is, its count
        // of nanoseconds
        match self.shapes.dealias(te) {
            // free-form JSON: any value, its text carried as sent
            d if hale_syntax::json_gen::is_json_value(&d) => return FieldSchema::Any,
            TypeExpr::Primitive(PrimType::Time, _) => return FieldSchema::Time,
            TypeExpr::Primitive(PrimType::Duration, _) => {
                return FieldSchema::Scalar {
                    json: "integer",
                    hale_type: Some("Duration".to_string()),
                    unit: Some("q(ns)".to_string()),
                }
            }
            _ => {}
        }
        // a list: its elements as a field of their type, never a list
        if let Some((elem, max, exact)) = hale_syntax::json_gen::wire_list(&self.shapes.dealias(te)) {
            if hale_syntax::json_gen::wire_list(&self.shapes.dealias(elem)).is_some() {
                return FieldSchema::Unformed;
            }
            return match self.type_ref(elem, out) {
                FieldSchema::Unformed => FieldSchema::Unformed,
                items => FieldSchema::List { items: Box::new(items), max, exact },
            };
        }
        match self.shapes.classify(te) {
            // a `Decimal<S>` is a number, named with its scale
            // (`"x-hale-type": "Decimal<2>"`), since a reader that keeps the
            // digits wants to know how many there are
            TypeClass::Prim(PrimType::Decimal(scale)) => {
                FieldSchema::Scalar { json: "number", hale_type: Some(format!("Decimal<{scale}>")), unit: None }
            }
            // GH #1934: a 256-bit integer is a JSON string of its digits
            // (decimal, or `0x` hex), named so a reader keeps every digit;
            // so is a `U64` (GH #2121), past a JS number's 2^53
            TypeClass::Prim(p @ (PrimType::U64 | PrimType::U256 | PrimType::I256)) => {
                FieldSchema::Scalar { json: "string", hale_type: Some(crate::ty::prim_name(p).to_string()), unit: None }
            }
            // GH #2132: a fixed-width integer is a JSON integer, named so a
            // reader knows its range
            TypeClass::Prim(p) if p.is_narrow_int() => {
                FieldSchema::Scalar { json: "integer", hale_type: Some(crate::ty::prim_name(p).to_string()), unit: None }
            }
            TypeClass::Prim(p) => {
                json(p).map_or(FieldSchema::Unformed, |j| FieldSchema::Scalar { json: j, hale_type: None, unit: None })
            }
            TypeClass::Named { name, base, unit } => json(base).map_or(FieldSchema::Unformed, |j| FieldSchema::Scalar {
                json: j,
                hale_type: Some(self.shapes.display_name(name)),
                unit,
            }),
            TypeClass::Struct { name, fields } => {
                let name = self.shapes.display_name(name);
                let name = name.as_str();
                if !out.contains_key(name) {
                    // Reserve the name first, so a type that reaches
                    // itself stops here.
                    out.insert(name.to_string(), TypeSchema { properties: Vec::new(), required: Vec::new() });
                    let mut properties = Vec::new();
                    let mut required = Vec::new();
                    let is_bool = |te: &TypeExpr| matches!(self.shapes.dealias(te), TypeExpr::Primitive(PrimType::Bool, _));
                    let pairs = hale_syntax::json_gen::presence_pairs(fields, &is_bool);
                    let clears = hale_syntax::json_gen::presence_clears(fields, &is_bool);
                    for f in fields {
                        let key = hale_syntax::json_gen::json_tag_key(f.tag.as_deref()).unwrap_or_else(|| f.name.name.clone());
                        let name = f.name.name.as_str();
                        if let Some((of, _)) = pairs.iter().find(|(_, flag)| *flag == name) {
                            properties.push((key, FieldSchema::Presence { of: of.to_string(), flag: name.to_string(), clears: false }));
                            continue;
                        }
                        if let Some((of, _)) = clears.iter().find(|(_, clear)| *clear == name) {
                            properties.push((key, FieldSchema::Presence { of: of.to_string(), flag: name.to_string(), clears: true }));
                            continue;
                        }
                        // a wire map: the element's schema without its key
                        let mut map = None;
                        if let (Some(k), Some((elem, max, false))) =
                            (&f.indexed_by, hale_syntax::json_gen::wire_list(&self.shapes.dealias(&f.ty)))
                        {
                            if let (FieldSchema::Ref(elem_name), TypeClass::Struct { fields: elem_fields, .. }) =
                                (self.type_ref(elem, out), self.shapes.classify(elem))
                            {
                                let lifted = elem_fields
                                    .iter()
                                    .find(|g| g.name.name == k.name)
                                    .and_then(|g| hale_syntax::json_gen::json_tag_key(g.tag.as_deref()))
                                    .unwrap_or_else(|| k.name.clone());
                                let mut value = out.get(&elem_name).cloned().unwrap_or(TypeSchema { properties: Vec::new(), required: Vec::new() });
                                value.properties.retain(|(p, _)| *p != lifted);
                                value.required.retain(|r| *r != lifted);
                                // a map of values: each element its value alone
                                // (its JSON key in the record, as `lifted` is the key's)
                                let of = f.map_value.as_ref().and_then(|v| {
                                    let g = elem_fields.iter().find(|g| g.name.name == v.name)?;
                                    let vkey = hale_syntax::json_gen::json_tag_key(g.tag.as_deref()).unwrap_or_else(|| v.name.clone());
                                    Some((vkey, Box::new(tagged_schema(g.tag.as_deref(), self.type_ref(&g.ty, out)))))
                                });
                                map = Some(FieldSchema::Map { name: elem_name, key: k.name.clone(), lifted, value, max, of });
                            }
                        }
                        // an optional field (a map among them) is its value's
                        // schema or `null`
                        if let Some((_, flag)) = pairs.iter().find(|(of, _)| *of == name) {
                            let inner = map.unwrap_or_else(|| tagged_schema(f.tag.as_deref(), self.type_ref(&f.ty, out)));
                            let schema = match inner {
                                FieldSchema::Unformed => FieldSchema::Unformed,
                                inner => FieldSchema::Nullable {
                                    inner: Box::new(inner),
                                    flag: flag.to_string(),
                                    clear: clears.iter().find(|(of, _)| *of == name).map(|(_, c)| c.to_string()),
                                },
                            };
                            properties.push((key, schema));
                            continue;
                        }
                        if let Some(m) = map {
                            properties.push((key, m));
                            continue;
                        }
                        properties.push((key.clone(), tagged_schema(f.tag.as_deref(), self.type_ref(&f.ty, out))));
                        if hale_syntax::json_gen::wire_required(&self.shapes.dealias(&f.ty), f.default.is_some()) {
                            required.push(key);
                        }
                    }
                    out.insert(name.to_string(), TypeSchema { properties, required });
                }
                FieldSchema::Ref(name.to_string())
            }
            TypeClass::Builtin(name) => {
                // A builtin record is its fields, as the contract shape
                // renders them; a user declaration of the name wins
                // (`classify` sees it as a struct first).
                if !out.contains_key(name) {
                    let mut properties = Vec::new();
                    let mut required = Vec::new();
                    for (f, ty) in self.shapes.builtin_fields(te) {
                        properties.push((f.clone(), self.type_ref(&ty, out)));
                        required.push(f);
                    }
                    out.insert(name.to_string(), TypeSchema { properties, required });
                }
                FieldSchema::Ref(name.to_string())
            }
            TypeClass::Enum { name, variants } => {
                let mut out_variants = Vec::new();
                let classes: Vec<(String, String)> =
                    variants.iter().filter_map(|v| Some((v.name.name.clone(), v.class.as_ref()?.name.clone()))).collect();
                for v in variants {
                    let mut values = Vec::new();
                    for value in &v.fields {
                        match self.type_ref(value, out) {
                            FieldSchema::Unformed => return FieldSchema::Unformed,
                            f => values.push(f),
                        }
                    }
                    out_variants.push((v.name.name.clone(), values));
                }
                FieldSchema::Enum { name: self.shapes.display_name(name), variants: out_variants, classes, wire: EnumWire::of(variants) }
            }
            TypeClass::Other => FieldSchema::Unformed,
        }
    }
}
