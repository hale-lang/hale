//! GH #2534: calls inside the program never wait for one another.
//!
//! A client of an exposure the program serves over `intra_process::Rpc`
//! waits for its answer, and keeps what it holds while it waits: the
//! exposure and the receiver whose handler it is running in, and its thread
//! when that thread waits by stopping (main, a pinned thread, a classic
//! pool; a coroutine on an `async_io` pool parks and holds none). If what
//! it waits for needs one of those, at any depth, nothing moves. Every
//! piece of that is known before the program runs: the serve sites, the
//! clients and the exposures they name, the code that reaches each client
//! (the call graph), and the thread each locus runs on (the placement
//! table). So the check orders everything held before everything a call
//! needs, and refuses an order with a ring (spec/api.md § The in-process
//! transport).
//!
//! A call needs the exposure it names, every receiver the exposure binds,
//! and the stopping threads the exposure and its receivers run on, the
//! caller's own included: a call is handed over by the bus and never runs
//! inline, so a caller that stops the thread its exposure runs on waits for
//! itself.
//!
//! Failure handling is kept out of every ring by a rule instead of an
//! order: code an `on_failure` reaches, and code an exposure runs to admit
//! a call (its role source), makes no in-process call. Then a failure that
//! waits for its owner's thread waits for code that asks nothing, and the
//! stopped caller that is that owner runs the failure while it waits.

use std::collections::{BTreeMap, BTreeSet};

use hale_syntax::ast::{Expr, LocusMember, ParamInit, TopDecl};
use hale_syntax::{Diag, Span};

use crate::alloc_summary::{AllocSummary, DeclId, FnKey};
use crate::callgraph::{witness_path, Probe};
use crate::placement::{DomainKind, PlacementTable};
use crate::surfaces::SurfaceRows;
use crate::Bundle;

/// One thing a waiting caller holds, or a call needs.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
enum Held {
    Exposure(String),
    Receiver(String),
    Thread(String),
}

impl Held {
    fn say(&self) -> String {
        match self {
            Held::Exposure(n) => format!("exposure `{n}`"),
            Held::Receiver(t) => format!("receiver `{t}`"),
            Held::Thread(d) => d.clone(),
        }
    }
}

/// An exposure served in the program.
struct Exposure {
    name: String,
    surface: String,
    receivers: Vec<String>,
    roles: Option<String>,
}

/// The exposures an `intra_process::Client` of each surface names, and each
/// client's site: (surface, exposure named, locus, span).
pub(crate) fn client_sites(bundle: &Bundle<'_>) -> Vec<(String, String, String, Span)> {
    let mut out = Vec::new();
    for p in bundle.programs.values() {
        for d in &p.items {
            let TopDecl::Locus(l) = d else { continue };
            for m in &l.members {
                let LocusMember::Params(pb) = m else { continue };
                for param in &pb.params {
                    let ParamInit::Value(Expr::Struct { path, inits, .. }) = &param.init else { continue };
                    let Some(locus) = path.segments.last().map(|s| s.name.as_str()) else { continue };
                    let Some(surface) = locus.strip_prefix("__ApiClient_") else { continue };
                    let Some(t) = inits.iter().find(|i| i.name.name == "__transport") else { continue };
                    let Expr::Struct { path: tp, inits: ti, .. } = &t.value else { continue };
                    if tp.segments.last().map(|s| s.name.as_str()) != Some("__StdApiIntraClient") {
                        continue;
                    }
                    let at = ti.iter().find(|i| i.name.name == "exposure").map(|i| &i.value);
                    let named: Vec<String> = match at {
                        Some(Expr::Literal(hale_syntax::ast::Literal::String(s), _)) => vec![s.clone()],
                        // GH #2534: an address (`self.at.name`): every
                        // exposure it may be; one the check cannot follow
                        // is refused (`address_laws`)
                        Some(Expr::Field { receiver, name, .. }) if name.name == "name" => match crate::surfaces::self_field(receiver) {
                            Some(f) => follow(bundle, &l.name.name, f).map(|ns| ns.into_iter().collect()).unwrap_or_default(),
                            None => Vec::new(),
                        },
                        _ => vec![String::new()],
                    };
                    for n in named {
                        out.push((surface.to_string(), n, l.name.name.clone(), param.span));
                    }
                }
            }
        }
    }
    out
}

/// The in-process exposures the program serves, by their `as:` name (one
/// name, one exposure): each with the type of the role source its transport
/// names, which the exposure asks to admit a call to a row that `requires`
/// roles.
pub(crate) fn intra_role_sources(bundle: &Bundle<'_>) -> BTreeMap<String, Option<String>> {
    let mut out = BTreeMap::new();
    let instanced = instances(bundle);
    for p in bundle.programs.values() {
        for d in &p.items {
            let TopDecl::Locus(l) = d else { continue };
            let params = crate::surfaces::param_types(l);
            for (_, site) in crate::surfaces::locus_serve_sites(l) {
                let Some(Expr::Struct { path, inits, .. }) = site.transport else { continue };
                if !crate::rpc_expand::is_intra_rpc(path) {
                    continue;
                }
                let Some(Expr::Literal(hale_syntax::ast::Literal::String(name), _)) = site.option("as") else { continue };
                // a param it reads, or a source written in place
                let roles = inits
                    .iter()
                    .find(|i| i.name.name == "roles")
                    .and_then(|i| crate::surfaces::source_of(&i.value, &params))
                    .and_then(|src| src.ty);
                // GH #2534: an instance's exposure by its path
                match instanced.get(&l.name.name) {
                    Some(fields) => {
                        for f in fields {
                            out.insert(format!("{f}.{name}"), roles.clone());
                        }
                    }
                    None => {
                        out.insert(name.clone(), roles);
                    }
                }
            }
        }
    }
    out
}

/// Whether a path names `std::api::Address` (the client expansion spells
/// `api::Address` so), and not a type of the program's that is also called
/// `Address`.
fn is_std_address(path: &hale_syntax::ast::QualifiedName) -> bool {
    matches!(
        path.segments.iter().map(|s| s.name.as_str()).collect::<Vec<_>>().as_slice(),
        ["std", "api", "Address"] | ["__StdApiAddress"]
    )
}

/// GH #2534: the exposures the address param `field` of `locus` may name:
/// what its default and every literal that builds the locus give it, an
/// exposure's address (`std::api::Address { name: "db" }`, which an
/// exposure written there became) or an address param of the locus that
/// builds it, followed in turn. `Err` names what the check cannot follow.
pub(crate) fn follow(bundle: &Bundle<'_>, locus: &str, field: &str) -> Result<BTreeSet<String>, String> {
    use hale_syntax::ast::Literal;
    // what an address expression names, in the locus `at` that writes it
    // (`None` in a free fn): an exposure's name, a forwarded address param,
    // or what the check cannot follow
    enum Given {
        Name(String),
        Empty,
        Forward(String, String),
    }
    fn locus_decl<'b>(bundle: &'b Bundle<'_>, name: &str) -> Option<&'b hale_syntax::ast::LocusDecl> {
        bundle.programs.values().flat_map(|p| p.items.iter()).find_map(|d| match d {
            TopDecl::Locus(l) if l.name.name == name => Some(l),
            _ => None,
        })
    }
    fn address_param(l: &hale_syntax::ast::LocusDecl, f: &str) -> bool {
        l.members.iter().any(|m| {
            matches!(m, LocusMember::Params(pb) if pb.params.iter().any(|p| p.name.name == f
                && matches!(&p.ty, Some(hale_syntax::ast::TypeExpr::Named { path, .. })
                    if is_std_address(path))))
        })
    }
    fn given(bundle: &Bundle<'_>, at: Option<&str>, locus: &str, field: &str, e: &Expr) -> Result<Given, String> {
        match e {
            Expr::Struct { path, inits, .. } if is_std_address(path) => {
                match inits.iter().find(|i| i.name.name == "name").map(|i| &i.value) {
                    Some(Expr::Literal(Literal::String(n), _)) => Ok(Given::Name(n.clone())),
                    None => Ok(Given::Empty),
                    Some(_) => Err(format!("`{locus}.{field}` is given an address whose name is no literal")),
                }
            }
            e => match (crate::surfaces::self_field(e), at) {
                (Some(f), Some(at)) if locus_decl(bundle, at).is_some_and(|l| address_param(l, f)) => {
                    Ok(Given::Forward(at.to_string(), f.to_string()))
                }
                (Some(f), Some(at)) => Err(format!("`{locus}.{field}` is given `self.{f}` in `{at}`, which is no exposure and no address")),
                _ => Err(format!(
                    "`{locus}.{field}` is given an address the check cannot follow (it is read from a value, or chosen as the program runs); give it an exposure, or an address param, in the literal"
                )),
            },
        }
    }
    fn go(
        bundle: &Bundle<'_>,
        locus: &str,
        field: &str,
        seen: &mut BTreeSet<(String, String)>,
        out: &mut BTreeSet<String>,
    ) -> Result<(), String> {
        if !seen.insert((locus.to_string(), field.to_string())) {
            return Ok(());
        }
        // the param's default: what a literal that leaves the field out gives
        let default = locus_decl(bundle, locus).and_then(|l| {
            l.members.iter().find_map(|m| match m {
                LocusMember::Params(pb) => pb.params.iter().find(|p| p.name.name == field).and_then(|p| match &p.init {
                    ParamInit::Value(e) => Some(e.clone()),
                    _ => None,
                }),
                _ => None,
            })
        });
        let mut take = |g: Given, seen: &mut BTreeSet<(String, String)>, out: &mut BTreeSet<String>, why_empty: String| -> Result<(), String> {
            match g {
                Given::Name(n) => {
                    out.insert(n);
                    Ok(())
                }
                Given::Empty => Err(why_empty),
                Given::Forward(at, f) => go(bundle, &at, &f, seen, out),
            }
        };
        // every literal that builds `locus`, in every declaration (a free
        // fn's included), each in the locus that writes it
        let mut built = 0usize;
        for p in bundle.programs.values() {
            for d in &p.items {
                let at = match d {
                    TopDecl::Locus(l) => Some(l.name.name.clone()),
                    _ => None,
                };
                let mut found: Vec<Option<Expr>> = Vec::new();
                crate::listener_window::for_each_expression_root(std::slice::from_ref(d), &mut |root| {
                    let mut look = |v: crate::listener_window::Visited<'_>| {
                        if let crate::listener_window::Visited::Expr(Expr::Struct { path, inits, .. }) = v {
                            // the locus by its whole path: as declared, or
                            // through an import's rename
                            let segs: Vec<String> = path.segments.iter().map(|s| s.name.clone()).collect();
                            let names = segs.join("::") == locus
                                || bundle.import_renames.iter().any(|(p, to)| *p == segs && to == locus);
                            if names {
                                found.push(inits.iter().find(|i| i.name.name == field).map(|i| i.value.clone()));
                            }
                        }
                    };
                    match root {
                        crate::listener_window::Root::Block(b) => crate::listener_window::visit_block(b, &mut look),
                        crate::listener_window::Root::Expr(e) => crate::listener_window::visit_expr(e, &mut look),
                    }
                });
                for v in found {
                    built += 1;
                    let builder = at.clone().unwrap_or_else(|| "a free fn".to_string());
                    match v {
                        Some(e) => {
                            let g = given(bundle, at.as_deref(), locus, field, &e)?;
                            take(g, seen, out, format!("`{builder}` builds `{locus}` with an empty `{field}`, which names no exposure"))?;
                        }
                        // left out: the default stands for it
                        None => {
                            let g = match &default {
                                Some(e) => given(bundle, Some(locus), locus, field, e)?,
                                None => Given::Empty,
                            };
                            take(g, seen, out, format!("`{builder}` builds `{locus}` without `{field}`, and its default names no exposure"))?;
                        }
                    }
                }
            }
        }
        if built == 0 {
            return Err(format!("`{locus}.{field}` is given no exposure: no literal builds `{locus}`"));
        }
        Ok(())
    }
    let mut out = BTreeSet::new();
    go(bundle, locus, field, &mut BTreeSet::new(), &mut out)?;
    if out.is_empty() {
        return Err(format!("`{locus}.{field}` is given no exposure: no literal that builds `{locus}` names one"));
    }
    Ok(out)
}

/// GH #2534 (#2581 review): an address is given in the literal that builds
/// its locus, and the check follows it from there, so it is never written
/// after, nor its name: a write sent calls to an exposure the check never
/// saw. Read off the checker's resolved writes, which name the receiver and
/// the param at each step whatever spells them (`self.a.at`, an alias, a
/// fn's parameter, an element), each in its own scope.
pub fn address_write_laws(bundle: &Bundle<'_>, table: &crate::typed_bodies::TypedBodies) -> Vec<Diag> {
    let mut addresses: BTreeSet<(String, String)> = BTreeSet::new();
    for p in bundle.programs.values() {
        for d in &p.items {
            let TopDecl::Locus(l) = d else { continue };
            for m in &l.members {
                let LocusMember::Params(pb) = m else { continue };
                for param in &pb.params {
                    if matches!(&param.ty, Some(hale_syntax::ast::TypeExpr::Named { path, .. }) if is_std_address(path)) {
                        addresses.insert((l.name.name.clone(), param.name.name.clone()));
                    }
                }
            }
        }
    }
    if addresses.is_empty() {
        return Vec::new();
    }
    let mut diags = Vec::new();
    let mut seen: BTreeSet<(u32, u32)> = BTreeSet::new();
    for (_, a) in table.param_accesses() {
        if !matches!(a.kind, crate::typed_bodies::AccessKind::Write) || !addresses.contains(&(a.locus.clone(), a.param.clone())) {
            continue;
        }
        if !seen.insert((a.span.start.0, a.span.end.0)) {
            continue;
        }
        diags.push(Diag::ty(
            a.span,
            format!(
                "`{}.{}` is an address: it is given in the literal that builds `{}`, and the check follows it from \
                 there, so it is not written after; build the locus that asks with the address it asks by",
                a.locus, a.param, a.locus
            ),
        ));
    }
    diags
}

/// The refusals of an address a client asks by: one the check cannot
/// follow to the exposures it may be.
pub fn address_laws(bundle: &Bundle<'_>) -> Vec<Diag> {
    let mut diags = Vec::new();
    for p in bundle.programs.values() {
        for d in &p.items {
            let TopDecl::Locus(l) = d else { continue };
            for m in &l.members {
                let LocusMember::Params(pb) = m else { continue };
                for param in &pb.params {
                    let ParamInit::Value(Expr::Struct { path, inits, .. }) = &param.init else { continue };
                    if !path.segments.last().is_some_and(|s| s.name.starts_with("__ApiClient_")) {
                        continue;
                    }
                    let Some(t) = inits.iter().find(|i| i.name.name == "__transport") else { continue };
                    let Expr::Struct { inits: ti, .. } = &t.value else { continue };
                    let Some(Expr::Field { receiver, name, .. }) = ti.iter().find(|i| i.name.name == "exposure").map(|i| &i.value) else { continue };
                    if name.name != "name" {
                        continue;
                    }
                    let why = match crate::surfaces::self_field(receiver) {
                        Some(f) => follow(bundle, &l.name.name, f).err(),
                        None => Some("`exposure:` is an exposure's name, or an address param".to_string()),
                    };
                    if let Some(why) = why {
                        diags.push(Diag::ty(param.span, format!("client `{}`: {why}", param.name.name)));
                    }
                }
            }
        }
    }
    diags
}

/// GH #2534: the holders the main locus holds more than once, each by its
/// params (`rpc_expand::instanced_holders`).
fn instances(bundle: &Bundle<'_>) -> BTreeMap<String, Vec<String>> {
    let programs: Vec<&hale_syntax::ast::Program> = bundle.programs.values().copied().collect();
    crate::rpc_expand::instanced_holders(&programs, &bundle.import_renames)
}

/// The domains a locus type runs in: each with its name and whether it
/// waits by stopping. A type the table cannot place is taken as main, the
/// thread every program has.
fn domains_of(placement: &PlacementTable, by_type: &BTreeMap<String, crate::placement::TypeDomains>, ty: &str) -> Vec<(String, bool)> {
    let Some(td) = by_type.get(ty) else { return vec![("main".to_string(), true)] };
    let mut out: Vec<(String, bool)> = td
        .known
        .iter()
        .map(|d| {
            let stops = !matches!(&placement.domain(*d).kind, DomainKind::Pool { async_io: true, .. });
            (placement.domain_name(*d), stops)
        })
        .collect();
    if td.unknown || out.is_empty() {
        out.push(("main".to_string(), true));
    }
    out
}

/// Whether the fn `key` reaches a method of the client locus of `surface`.
/// A body that is no row of the summary (an `on_failure`, which the summary
/// keeps among its declaration bodies) is walked from its own calls.
fn asks(summary: &AllocSummary, key: &FnKey, surface: &str) -> bool {
    let client = format!("__ApiClient_{surface}");
    let mut pred = |p: &Probe<'_>| match p {
        Probe::Resolved(k, _) if k.locus.as_deref() == Some(client.as_str()) => Some(k.display()),
        _ => None,
    };
    if summary.fns.contains_key(key) {
        return witness_path(summary, key, &mut pred).is_some();
    }
    let Some(body) = summary.declaration_bodies.iter().find(|b| &b.summary.key == key) else { return false };
    body.summary.calls.iter().any(|edge| match &edge.callee {
        crate::alloc_summary::Callee::Resolved(k) => {
            k.locus.as_deref() == Some(client.as_str()) || witness_path(summary, k, &mut pred).is_some()
        }
        _ => false,
    })
}

pub fn intra_ring_laws(
    bundle: &Bundle<'_>,
    surfaces: &SurfaceRows,
    placement: &PlacementTable,
    summary: &AllocSummary,
) -> Vec<Diag> {
    let mut diags = Vec::new();
    let instanced = instances(bundle);
    let exposures: Vec<Exposure> = surfaces
        .serves
        .iter()
        .filter(|s| s.transport.as_ref().is_some_and(|t| t.kind == "intra_process"))
        .flat_map(|s| {
            // GH #2534: a holder the main locus holds more than once serves
            // an exposure per instance, named by its path
            let names: Vec<String> = match (&s.name, instanced.get(&s.serving_locus)) {
                (Some(n), Some(fields)) => fields.iter().map(|f| format!("{f}.{n}")).collect(),
                (Some(n), None) => vec![n.clone()],
                (None, _) => Vec::new(),
            };
            names.into_iter().filter_map(move |name| {
                Some(Exposure {
                    name,
                    surface: s.surface.clone()?,
                    receivers: s.receivers.iter().map(|r| r.ty.clone()).collect(),
                    roles: s.transport.as_ref().and_then(|t| t.roles.as_ref()).and_then(|r| r.ty.clone()),
                })
            })
        })
        .collect();
    diags.extend(address_laws(bundle));
    // GH #2534: an in-process exposure is found by its name, which its
    // serve site writes, so its holder is built once: two instances would
    // be two exposures of one name, each taking the other's calls
    for s in surfaces.serves.iter().filter(|s| s.transport.as_ref().is_some_and(|t| t.kind == "intra_process")) {
        let Some(name) = &s.name else { continue };
        // one instance per construction, path and replica (the alternatives
        // of an `if` are one); a construction in a loop builds many
        let built: BTreeSet<(crate::placement::Origin, String, Option<u32>)> = placement
            .instances
            .iter()
            .filter(|(_, r)| r.realizes.as_ref().is_some_and(|d| d.lowered == s.serving_locus))
            // a value handed into a field is the construction it was built
            // as (`built_by`), counted there once
            .filter(|(_, r)| r.built_by.is_none())
            .map(|(k, _)| {
                (k.origin, k.path.iter().map(|st| st.field.as_str()).collect::<Vec<_>>().join("."), k.replica)
            })
            .collect();
        // the template an instance is built under may be built many times:
        // a root constructed in a loop (or by a fn called in one), a
        // template `fn main` builds in a loop
        let templates = placement.templates();
        // how many can be live at once: per template, the siblings within
        // each alternative of a choice summed and the largest alternative
        // taken (`per_occurrence`), the templates added
        let holder = |_: &crate::placement::InstanceKey, r: &crate::placement::InstanceRow| {
            r.realizes.as_ref().is_some_and(|d| d.lowered == s.serving_locus) && r.built_by.is_none()
        };
        let live: u64 = templates.iter().map(|(t, _)| placement.per_occurrence(t, &holder)).sum();
        let looped = placement.instances.iter().any(|(k, r)| {
            r.realizes.as_ref().is_some_and(|d| d.lowered == s.serving_locus)
                && r.built_by.is_none()
                && templates.iter().any(|(t, b)| t.origin == k.origin && !matches!(b, crate::placement::Bound::Once))
        });
        // a locus built as the program runs builds what its defaults build,
        // which the table does not expand: followed here
        let dynamic = placement.dynamic.iter().any(|d| {
            d.realizes.as_ref().is_some_and(|r| r.lowered == s.serving_locus)
                || d.template.iter().any(|t| *t == s.serving_locus)
        });
        // a holder held by the main locus more than once, and built nowhere
        // else, is its instances, each an exposure of its own
        let as_instances = instanced.get(&s.serving_locus).is_some_and(|fields| {
            built.iter().all(|(_, p, r)| r.is_none() && fields.iter().any(|f| f == p)) && built.len() == fields.len()
        });
        if (live > 1 || dynamic || looped) && !(as_instances && !dynamic && !looped) {
            let how = if dynamic || looped {
                "builds it as the program runs, so it may be built more than once".to_string()
            } else {
                let paths: Vec<String> = built
                    .iter()
                    .map(|(_, p, r)| (if p.is_empty() { "the entry".to_string() } else { p.clone() }, r))
                    .map(|(p, r)| match r {
                        Some(r) => format!("`{p}` (replica {r})"),
                        None => format!("`{p}`"),
                    })
                    .collect();
                format!("builds it {live} times ({})", paths.join(", "))
            };
            diags.push(Diag::ty(
                s.span,
                format!(
                    "exposure `{name}` over `intra_process::Rpc` is held by `{}`, and the program {how}: an \
                     exposure is found by its name, so its holder is built once; hold `{}` once, or serve the \
                     surface from the main locus with an `as:` per instance",
                    s.serving_locus, s.serving_locus
                ),
            ));
        }
    }
    // (#2589 review) an exposure is found by its name: an `as:` that is an
    // instance's path name would take that instance's calls
    {
        let mut named: BTreeMap<&str, usize> = BTreeMap::new();
        for e in &exposures {
            *named.entry(e.name.as_str()).or_default() += 1;
        }
        for s in surfaces.serves.iter().filter(|s| s.transport.as_ref().is_some_and(|t| t.kind == "intra_process")) {
            let Some(n) = &s.name else { continue };
            if !instanced.contains_key(&s.serving_locus) && named.get(n.as_str()).is_some_and(|c| *c > 1) {
                diags.push(Diag::ty(
                    s.span,
                    format!(
                        "exposure `{n}` over `intra_process::Rpc` is named as an instance's exposure is, by its path: \
                         an exposure is found by its name, so name this one apart"
                    ),
                ));
            }
        }
    }
    let clients = client_sites(bundle);
    if clients.is_empty() {
        return diags;
    }
    // a client names an exposure of its surface the program serves in process
    for (surface, named, _, span) in &clients {
        if let Some(s) = surfaces.serves.iter().find(|s| s.name.as_ref() == Some(named) && instanced.contains_key(&s.serving_locus)) {
            let paths: Vec<String> = instanced[&s.serving_locus].iter().map(|f| format!("`{f}.{named}`")).collect();
            diags.push(Diag::ty(
                *span,
                format!(
                    "client of `{surface}`: exposure `{named}` is held by `{}`, which the main locus holds more than \
                     once, so each instance's is named by its path: {}; name one, or hand the client an address",
                    s.serving_locus,
                    paths.join(", ")
                ),
            ));
            continue;
        }
        if !exposures.iter().any(|e| &e.surface == surface && &e.name == named) {
            diags.push(Diag::ty(
                *span,
                format!(
                    "client of `{surface}`: no exposure `{named}` serves it over `intra_process::Rpc` in this \
                     program; `exposure:` is the `as:` of one"
                ),
            ));
        }
    }
    // surface -> the exposures its clients may reach
    let mut reach: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
    for (surface, named, _, _) in &clients {
        if exposures.iter().any(|e| &e.surface == surface && &e.name == named) {
            reach.entry(surface.as_str()).or_default().insert(named.as_str());
        }
    }
    let by_type = placement.domains_by_type();
    let handlers: BTreeMap<(&str, &str), Vec<&str>> = {
        // (receiver type, method) -> the exposures it is a handler of
        let mut m: BTreeMap<(&str, &str), Vec<&str>> = BTreeMap::new();
        for e in &exposures {
            for r in surfaces.rows.iter().filter(|r| r.surface == e.surface && !r.signature) {
                m.entry((r.locus.as_str(), r.method.as_str())).or_default().push(e.name.as_str());
            }
        }
        m
    };
    let roles: BTreeSet<&str> = exposures.iter().filter_map(|e| e.roles.as_deref()).collect();
    let mut order: BTreeMap<Held, BTreeSet<Held>> = BTreeMap::new();
    let mut why: BTreeMap<(Held, Held), (String, Span)> = BTreeMap::new();
    for p in bundle.programs.values() {
        for d in &p.items {
            let TopDecl::Locus(l) = d else { continue };
            // every body of the locus: its methods, and its lifecycle hooks
            // (`run()` is where a main locus most often asks)
            let bodies: Vec<(FnKey, String, Span)> = l
                .members
                .iter()
                .filter_map(|m| match m {
                    LocusMember::Fn(fd) => Some((
                        FnKey::method(DeclId::user(fd.id), l.name.name.clone(), fd.name.name.clone()),
                        fd.name.name.clone(),
                        fd.name.span,
                    )),
                    // `on_failure(c: Child) { … }`, keyed as the call graph keys it
                    LocusMember::Failure(f) => Some((
                        FnKey::method(DeclId::user(f.id), l.name.name.clone(), "on_failure"),
                        "on_failure".to_string(),
                        f.span,
                    )),
                    LocusMember::Lifecycle(lc) if !lc.synthesized => {
                        let name = crate::alloc_summary::lifecycle_key(lc.kind).0;
                        Some((FnKey::method(DeclId::user(lc.id), l.name.name.clone(), name.clone()), name, lc.span))
                    }
                    _ => None,
                })
                .collect();
            for (key, fname, fspan) in bodies {
                for (surface, named) in &reach {
                    if !asks(summary, &key, surface) {
                        continue;
                    }
                    let at = format!("`{}::{}`", l.name.name, fname);
                    // failure handling and admission ask nothing
                    if fname == "on_failure" || roles.contains(l.name.name.as_str()) {
                        let what = if fname == "on_failure" {
                            "an `on_failure`"
                        } else {
                            "a role source an in-process exposure asks to admit a call"
                        };
                        diags.push(Diag::ty(
                            fspan,
                            format!(
                                "{at} is {what}, and it reaches a call of `{surface}` over `intra_process::Client`: \
                                 code that runs while a call waits for its answer makes no in-process call of its \
                                 own; tell it with a topic"
                            ),
                        ));
                        continue;
                    }
                    for (dom, stops) in domains_of(placement, &by_type, &l.name.name) {
                        let mut held: Vec<Held> = Vec::new();
                        if let Some(of) = handlers.get(&(l.name.name.as_str(), fname.as_str())) {
                            for x in of {
                                held.push(Held::Exposure(x.to_string()));
                            }
                            held.push(Held::Receiver(l.name.name.clone()));
                        }
                        if stops {
                            held.push(Held::Thread(dom.clone()));
                        }
                        for e in exposures.iter().filter(|e| &e.surface == surface && named.contains(e.name.as_str())) {
                            // A call whose exposure and receivers all run on
                            // the caller's own thread runs inline, there, to
                            // its answer (an inline frame): it needs no thread,
                            // only the exposure and its receivers. One that
                            // reaches any other thread is handed over, and its
                            // answer comes back through the caller's queue.
                            let here = |t: &str| {
                                let ds = domains_of(placement, &by_type, t);
                                !ds.is_empty() && ds.iter().all(|(d, _)| d == &dom)
                            };
                            // the exposure runs with its receivers, on their thread
                            let inline = e.receivers.iter().all(|r| here(r));
                            let mut need = vec![Held::Exposure(e.name.clone())];
                            for r in &e.receivers {
                                need.push(Held::Receiver(r.clone()));
                                for (rd, rs) in domains_of(placement, &by_type, r) {
                                    if rs && !inline {
                                        need.push(Held::Thread(rd));
                                    }
                                }
                            }
                            for h in &held {
                                for n in &need {
                                    order.entry(h.clone()).or_default().insert(n.clone());
                                    why.entry((h.clone(), n.clone()))
                                        .or_insert_with(|| (format!("{at} holds {} while it asks `{}`", h.say(), e.name), fspan));
                                }
                            }
                        }
                    }
                }
            }
        }
    }
    if let Some(ring) = find_ring(&order) {
        let mut steps = Vec::new();
        let mut span = None;
        for w in ring.windows(2) {
            if let Some((text, sp)) = why.get(&(w[0].clone(), w[1].clone())) {
                span.get_or_insert(*sp);
                steps.push(format!("{text}, which needs {}", w[1].say()));
            }
        }
        let Some(span) = span else { return diags };
        diags.push(Diag::ty(
            span,
            format!(
                "in-process calls can wait for each other: {}. A call waits holding what it holds, so this \
                 never ends; place a caller on a pool `where async_io`, where it parks and holds no thread, \
                 or tell one of them with a topic",
                steps.join("; ")
            ),
        ));
    }
    diags
}

/// A ring in the order, as the things on it, the first repeated at the end.
fn find_ring(order: &BTreeMap<Held, BTreeSet<Held>>) -> Option<Vec<Held>> {
    fn dfs(
        n: &Held,
        order: &BTreeMap<Held, BTreeSet<Held>>,
        state: &mut BTreeMap<Held, u8>,
        stack: &mut Vec<Held>,
    ) -> Option<Vec<Held>> {
        match state.get(n) {
            Some(1) => {
                let at = stack.iter().position(|x| x == n).unwrap_or(0);
                let mut ring = stack[at..].to_vec();
                ring.push(n.clone());
                return Some(ring);
            }
            Some(_) => return None,
            None => {}
        }
        state.insert(n.clone(), 1);
        stack.push(n.clone());
        for m in order.get(n).into_iter().flatten() {
            if let Some(r) = dfs(m, order, state, stack) {
                return Some(r);
            }
        }
        stack.pop();
        state.insert(n.clone(), 2);
        None
    }
    let mut state = BTreeMap::new();
    for n in order.keys() {
        let mut stack = Vec::new();
        if let Some(r) = dfs(n, order, &mut state, &mut stack) {
            return Some(r);
        }
    }
    None
}
