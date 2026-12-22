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
                    let named = ti.iter().find(|i| i.name.name == "exposure").and_then(|i| match &i.value {
                        Expr::Literal(hale_syntax::ast::Literal::String(s), _) => Some(s.clone()),
                        _ => None,
                    });
                    out.push((
                        surface.to_string(),
                        named.unwrap_or_default(),
                        l.name.name.clone(),
                        param.span,
                    ));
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
                out.insert(name.clone(), roles);
            }
        }
    }
    out
}

/// Whether a literal of `locus` builds `holder`: it is the holder, or a
/// param of it is built by default (a literal in its declaration) as a
/// locus that does.
fn builds_by_default(bundle: &Bundle<'_>, locus: &str, holder: &str, seen: &mut BTreeSet<String>) -> bool {
    if locus == holder {
        return true;
    }
    if !seen.insert(locus.to_string()) {
        return false;
    }
    let Some(l) = bundle.programs.values().flat_map(|p| p.items.iter()).find_map(|d| match d {
        TopDecl::Locus(l) if l.name.name == locus => Some(l),
        _ => None,
    }) else {
        return false;
    };
    l.members.iter().any(|m| {
        let LocusMember::Params(pb) = m else { return false };
        pb.params.iter().any(|p| match &p.init {
            ParamInit::Value(Expr::Struct { path, .. }) => {
                let ty = path.segments.iter().map(|s| s.name.as_str()).collect::<Vec<_>>().join("::");
                builds_by_default(bundle, &ty, holder, seen)
            }
            _ => false,
        })
    })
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
    let exposures: Vec<Exposure> = surfaces
        .serves
        .iter()
        .filter(|s| s.transport.as_ref().is_some_and(|t| t.kind == "intra_process"))
        .filter_map(|s| {
            Some(Exposure {
                name: s.name.clone()?,
                surface: s.surface.clone()?,
                receivers: s.receivers.iter().map(|r| r.ty.clone()).collect(),
                roles: s.transport.as_ref().and_then(|t| t.roles.as_ref()).and_then(|r| r.ty.clone()),
            })
        })
        .collect();
    // GH #2534: an in-process exposure is found by its name, which its
    // serve site writes, so its holder is built once: two instances would
    // be two exposures of one name, each taking the other's calls
    for s in surfaces.serves.iter().filter(|s| s.transport.as_ref().is_some_and(|t| t.kind == "intra_process")) {
        let Some(name) = &s.name else { continue };
        // one instance per construction, path and replica (the alternatives
        // of an `if` are one); a construction in a loop builds many
        let built: BTreeSet<(String, String, Option<u32>)> = placement
            .instances
            .iter()
            .filter(|(_, r)| r.realizes.as_ref().is_some_and(|d| d.lowered == s.serving_locus))
            .map(|(k, _)| {
                (
                    format!("{:?}", k.origin),
                    k.path.iter().map(|st| st.field.as_str()).collect::<Vec<_>>().join("."),
                    k.replica,
                )
            })
            .collect();
        let looped = placement.instances.iter().any(|(k, r)| {
            r.realizes.as_ref().is_some_and(|d| d.lowered == s.serving_locus)
                && matches!(k.origin, crate::placement::Origin::Construction(site)
                    if placement.entry_literals.iter().any(|c| c.literal == site && !matches!(c.bound, crate::placement::Bound::Once)))
        });
        // a locus built as the program runs builds what its defaults build,
        // which the table does not expand: followed here
        let dynamic = placement.dynamic.iter().any(|d| {
            d.realizes.as_ref().is_some_and(|r| builds_by_default(bundle, &r.lowered, &s.serving_locus, &mut BTreeSet::new()))
        });
        if built.len() > 1 || dynamic || looped {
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
                format!("builds it {} times ({})", built.len(), paths.join(", "))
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
    let clients = client_sites(bundle);
    if clients.is_empty() {
        return diags;
    }
    // a client names an exposure of its surface the program serves in process
    for (surface, named, _, span) in &clients {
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
