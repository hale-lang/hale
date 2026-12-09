//! F.69 (GH #2227): the listeners a program's declarations build, with
//! the address each binds as far as the checker can read it.
//!
//! `require listens(all G, loopback)` is a claim over values — the host
//! a listening transport is bound to — which the claims otherwise never
//! see. The fact it reads is derived here, one row per **listener site**:
//! a place in a declaration's own code that builds a listening transport.
//!
//! | site | the address |
//! |---|---|
//! | `std::http::Server { host: …, port: … }` | `host`, or `127.0.0.1` when left out |
//! | `std::io::tcp::Listener { host, port }` | `host`, or `127.0.0.1` |
//! | `std::io::tcp::Acceptor { host, port, path }` | the Unix socket `path` when it is set, else `host` or `127.0.0.1` |
//! | `std::io::udp::Reader { addr, port }` | `addr`, or `0.0.0.0` |
//! | `std::io::udp::bind(addr, port)` | the first argument |
//! | `api::serve(S, T { bind: "host:port" })` — the listener the expansion adds to the main locus for an `http::Rest`, `mcp::Rpc`, `grpc::Rpc`, `ws::Hub` or `udp::Hub` transport | the host half of `bind`, as the api runtime reads it (`hale_model::bind_host`) |
//! | `api::serve(S, unix::Rpc { path })` | the Unix socket `path` |
//!
//! An address is **constant** when it is a string literal, a `const` of
//! one (a locus's or the program's, an imported seed's through its
//! alias), or the standard library's default for a field the literal
//! leaves out. Anything else — a parameter (`self.host`), a local, an
//! argument, a call's result, an expression — is **unknown**, and the row
//! says why in the author's terms ("it reads `self.host`"). An unknown
//! address is never dropped: a law over its owner is `uncertified`, not
//! held, which is the point of the form (a program that wants a
//! configurable bind address has to say so in its law).
//!
//! The row's **owner** is the function whose body holds the site (a
//! method, a hook, a free fn — the grain a group's function expansion
//! reads), or the locus itself for a site in a `params` default or another
//! member no function owns (the grain a group's locus members read). A
//! listener the serve expansion adds to the main locus is the main locus's,
//! at the serve site's span. Standard-library bodies appended to the
//! program (the connection substrate, the api runtime) build sockets too,
//! but they are interiors of the program's own sites, not declarations of
//! it, and are not walked.
//!
//! The walk covers every expression a declaration of the program holds
//! (the roots of [`crate::listener_window::for_each_expression_root`], each
//! charged to its owner), so a listener built in a param default or a
//! closure assertion is found as one in a body is.

use std::collections::BTreeMap;

use hale_model::{bind_host, ListenAddress};
use hale_syntax::ast::{Expr, Literal, LocusMember, Program, TopDecl};
use hale_syntax::Span;

use crate::listener_window::{visit_block, visit_expr, Root, Visited};

/// The declaration that builds a listener, by its raw (post-merge) name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Owner {
    /// A function — a free fn, a method `Locus::m` or a hook `Locus::birth`.
    Fn(String),
    /// A locus, for a site in a member no function owns (a `params`
    /// default, a const, a closure assertion, a failure handler's body).
    Locus(String),
}

/// One listener site.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Site {
    pub owner: Owner,
    /// The listener as the author names it: `std::http::Server`,
    /// `api::serve`, `std::io::udp::bind`.
    pub transport: &'static str,
    pub address: ListenAddress,
    /// The literal, the call, or the serve site.
    pub span: Span,
}

/// How one listening transport is read.
struct Listener {
    /// The author's spelling of the locus (`PATH_RENAMES`' public path).
    public: &'static [&'static str],
    /// The runtime locus the public path names, which a literal the
    /// expansion synthesizes spells directly.
    mangled: &'static str,
    /// The display text of the row.
    display: &'static str,
    /// The field that holds the host, and the stdlib's default for it when
    /// a literal leaves it out.
    host: Option<(&'static str, &'static str)>,
    /// The field that holds a `host:port` bind string.
    bind: Option<&'static str>,
    /// The field that holds a Unix socket path, which takes the place of
    /// the host when it is set.
    unix: Option<&'static str>,
}

/// The listening transports the standard library offers a program. The
/// defaults are the stdlib's own (`crates/hale-stdlib/hl`), pinned by
/// [`tests::defaults_are_the_stdlib_s`].
const LISTENERS: &[Listener] = &[
    Listener {
        public: &["std", "http", "Server"],
        mangled: "__StdHttpServer",
        display: "std::http::Server",
        host: Some(("host", "127.0.0.1")),
        bind: None,
        unix: None,
    },
    Listener {
        public: &["std", "io", "tcp", "Listener"],
        mangled: "__StdIoTcpListener",
        display: "std::io::tcp::Listener",
        host: Some(("host", "127.0.0.1")),
        bind: None,
        unix: None,
    },
    Listener {
        public: &["std", "io", "tcp", "Acceptor"],
        mangled: "__StdIoTcpAcceptor",
        display: "std::io::tcp::Acceptor",
        host: Some(("host", "127.0.0.1")),
        bind: None,
        unix: Some("path"),
    },
    Listener {
        public: &["std", "io", "udp", "Reader"],
        mangled: "__StdIoUdpReader",
        display: "std::io::udp::Reader",
        host: Some(("addr", "0.0.0.0")),
        bind: None,
        unix: None,
    },
    // The listeners `api::serve` adds to the main locus (`rpc_expand`,
    // `hub_expand`), each carrying the transport's `bind:` or `path:` at
    // the serve site's span.
    Listener { public: &[], mangled: "__StdApiHttpListener", display: "api::serve", host: None, bind: Some("bind"), unix: None },
    Listener { public: &[], mangled: "__StdIoH2Listener", display: "api::serve", host: None, bind: Some("bind"), unix: None },
    Listener { public: &[], mangled: "__StdApiWsListener", display: "api::serve", host: None, bind: Some("bind"), unix: None },
    Listener { public: &[], mangled: "__StdApiUdpEndpoint", display: "api::serve", host: None, bind: Some("bind"), unix: None },
    Listener { public: &[], mangled: "__StdApiUnixListener", display: "api::serve", host: None, bind: None, unix: Some("path") },
];

/// The path-call primitive that binds a UDP socket.
const UDP_BIND: &[&str] = &["std", "io", "udp", "bind"];

fn listener_of(segs: &[&str]) -> Option<&'static Listener> {
    LISTENERS.iter().find(|l| (!l.public.is_empty() && l.public == segs) || matches!(segs, [one] if *one == l.mangled))
}

/// Whether a declaration is the standard library's, appended to the program
/// or the api runtime's: its bodies are interiors, not the program's sites.
pub(crate) fn is_stdlib_pos(pos: u32) -> bool {
    crate::rpc_expand::runtime_source_at(pos).is_some()
        || crate::rpc_expand::is_appended_stdlib_pos(pos)
        || crate::rpc_expand::is_tcp_serve_appended_pos(pos)
}

/// A lifecycle hook's function name, as the model names it.
fn hook_name(k: &hale_syntax::ast::LifecycleKind) -> &'static str {
    use hale_syntax::ast::LifecycleKind as LK;
    match k {
        LK::Birth => "birth",
        LK::Accept => "accept",
        LK::Release => "release",
        LK::Run => "run",
        LK::Drain => "drain",
        LK::Dissolve => "dissolve",
    }
}

struct Walk<'a> {
    consts: &'a BTreeMap<String, String>,
    renames: &'a [(Vec<String>, String)],
    /// The snapshot's resolution of each use: a name that resolves to a
    /// local binding is that local, whatever `const` shares its spelling.
    snapshot: &'a crate::snapshot::Snapshot,
}

impl Walk<'_> {
    /// A string the expression is: a literal, or a const of one. A name a
    /// local or a parameter in scope binds is that binding, not the const.
    fn string(&self, e: &Expr) -> Option<String> {
        match e {
            Expr::Literal(Literal::String(s), _) => Some(s.clone()),
            Expr::Ident(id) if self.snapshot.declaration_of(id.id).is_some() => None,
            Expr::Ident(id) => self.consts.get(&id.name).cloned(),
            Expr::Path(qn) => {
                let segs: Vec<String> = qn.segments.iter().map(|s| s.name.clone()).collect();
                let mangled = self.renames.iter().find(|(p, _)| *p == segs).map(|(_, m)| m.as_str());
                mangled.and_then(|m| self.consts.get(m)).cloned()
            }
            _ => None,
        }
    }

    /// Why an expression is no constant address, in the author's terms.
    fn why(&self, e: &Expr) -> String {
        match e {
            Expr::Field { .. } => match field_chain(e) {
                Some(chain) => format!("it reads `{chain}`"),
                None => "it reads a field".to_string(),
            },
            Expr::Ident(id) if self.snapshot.declaration_of(id.id).is_some() => {
                format!("it reads `{}`, a local or a parameter, not a `const`", id.name)
            }
            Expr::Ident(id) => format!("it reads `{}`, which is no `const` of a string literal", id.name),
            Expr::Path(qn) => format!(
                "it reads `{}`, which is no `const` of a string literal",
                qn.segments.iter().map(|s| s.name.as_str()).collect::<Vec<_>>().join("::")
            ),
            Expr::Call { callee, .. } => match callee_text(callee) {
                Some(c) => format!("it is the result of a call to `{c}`"),
                None => "it is the result of a call".to_string(),
            },
            Expr::Binary { .. } | Expr::Unary { .. } | Expr::Index { .. } => "it is computed by an expression".to_string(),
            Expr::If(_) | Expr::Match(_) => "it depends on a branch".to_string(),
            Expr::Literal(_, _) => "it is not a string".to_string(),
            _ => "it is computed".to_string(),
        }
    }
}

/// `self.a.b` as text, for a field chain rooted at `self` (the serve
/// expansion's `__rpc_main_self` is the main locus's `self`) or at a name.
fn field_chain(e: &Expr) -> Option<String> {
    match e {
        Expr::Field { receiver, name, .. } => Some(format!("{}.{}", field_chain(receiver)?, name.name)),
        Expr::KwSelf(_) => Some("self".to_string()),
        Expr::Ident(id) if id.name == "__rpc_main_self" => Some("self".to_string()),
        Expr::Ident(id) => Some(id.name.clone()),
        _ => None,
    }
}

fn callee_text(e: &Expr) -> Option<String> {
    match e {
        Expr::Path(qn) => Some(qn.segments.iter().map(|s| s.name.as_str()).collect::<Vec<_>>().join("::")),
        Expr::Ident(id) => Some(id.name.clone()),
        Expr::Field { .. } => field_chain(e),
        _ => None,
    }
}

/// Every listener site the programs hold, in walk order. `snapshot` is the
/// bundle's, whose use resolution tells a local from a `const` of the same
/// spelling.
pub fn listen_sites(programs: &[&Program], renames: &[(Vec<String>, String)], snapshot: &crate::snapshot::Snapshot) -> Vec<Site> {
    let mut consts: BTreeMap<String, String> = BTreeMap::new();
    for p in programs {
        for d in p.items.iter() {
            match d {
                TopDecl::Const(c) => {
                    if let Expr::Literal(Literal::String(s), _) = &c.value {
                        consts.insert(c.name.name.clone(), s.clone());
                    }
                }
                TopDecl::Locus(l) => {
                    for m in &l.members {
                        if let LocusMember::Const(c) = m {
                            if let Expr::Literal(Literal::String(s), _) = &c.value {
                                consts.entry(c.name.name.clone()).or_insert_with(|| s.clone());
                            }
                        }
                    }
                }
                _ => {}
            }
        }
    }
    let w = Walk { consts: &consts, renames, snapshot };
    let mut out: Vec<Site> = Vec::new();
    for p in programs {
        let mut at = |owner: &Owner, root: Root<'_>| {
            let mut on = |v: Visited<'_>| {
                let Visited::Expr(e) = v else { return };
                if let Some(site) = site_of(&w, owner, e) {
                    out.push(site);
                }
            };
            match root {
                Root::Block(b) => visit_block(b, &mut on),
                Root::Expr(e) => visit_expr(e, &mut on),
            }
        };
        for_each_owned_root(p, &mut at);
    }
    out
}

/// Every expression root a declaration of the program owns, with its owner:
/// [`crate::listener_window::for_each_expression_root`]'s roots, less the ones no declaration a
/// group can name evaluates (a free const, a record type's field default —
/// a listener built there belongs to whoever evaluates it) and the standard
/// library's appended declarations (interiors, not the program's sites).
/// A locus's members are the locus's but its methods and hooks, which are
/// their own function's.
pub(crate) fn for_each_owned_root<'a>(p: &'a Program, f: &mut dyn FnMut(&Owner, Root<'a>)) {
    use hale_syntax::ast::{Param, ParamInit};
    let defaults = |params: &'a [Param], owner: &Owner, f: &mut dyn FnMut(&Owner, Root<'a>)| {
        for prm in params {
            if let Some(d) = &prm.default {
                f(owner, Root::Expr(d));
            }
        }
    };
    for d in p.items.iter() {
        match d {
            TopDecl::Fn(func) => {
                if is_stdlib_pos(func.name.span.start.as_usize() as u32) {
                    continue;
                }
                let o = Owner::Fn(func.name.name.clone());
                defaults(&func.params, &o, f);
                f(&o, Root::Block(&func.body));
            }
            TopDecl::Locus(l) => {
                if is_stdlib_pos(l.name.span.start.as_usize() as u32) {
                    continue;
                }
                let locus = Owner::Locus(l.name.name.clone());
                let of_fn = |n: &str| Owner::Fn(format!("{}::{n}", l.name.name));
                for m in &l.members {
                    match m {
                        LocusMember::Params(pb) => {
                            for prm in &pb.params {
                                if let ParamInit::Value(e) = &prm.init {
                                    f(&locus, Root::Expr(e));
                                }
                            }
                        }
                        LocusMember::Lifecycle(lc) => {
                            let o = of_fn(hook_name(&lc.kind));
                            defaults(&lc.params, &o, f);
                            f(&o, Root::Block(&lc.body));
                        }
                        LocusMember::Failure(fd) => {
                            defaults(&fd.params, &locus, f);
                            f(&locus, Root::Block(&fd.body));
                        }
                        LocusMember::Closure(c) => {
                            if let Some(a) = &c.assertion {
                                f(&locus, Root::Expr(&a.left));
                                f(&locus, Root::Expr(&a.right));
                                f(&locus, Root::Expr(&a.tolerance));
                            }
                        }
                        LocusMember::BirthCheck(bc) => f(&locus, Root::Expr(&bc.cond)),
                        LocusMember::Fn(func) => {
                            let o = of_fn(&func.name.name);
                            defaults(&func.params, &o, f);
                            f(&o, Root::Block(&func.body));
                        }
                        LocusMember::Const(c) => f(&locus, Root::Expr(&c.value)),
                        LocusMember::Type(t) => {
                            if let hale_syntax::ast::TypeDeclBody::Struct(fields) = &t.body {
                                for x in fields {
                                    if let Some(d) = &x.default {
                                        f(&locus, Root::Expr(d));
                                    }
                                }
                            }
                        }
                        LocusMember::Bus(b) => {
                            for mem in &b.members {
                                if let hale_syntax::ast::BusMember::Subscribe {
                                    key_filter: Some(hale_syntax::ast::KeyFilter::Specific { expr, .. }),
                                    ..
                                } = mem
                                {
                                    f(&locus, Root::Expr(expr));
                                }
                            }
                        }
                        LocusMember::Contract(_)
                        | LocusMember::Capacity(_)
                        | LocusMember::Bindings(_)
                        | LocusMember::Placement(_)
                        | LocusMember::Topology(_)
                        | LocusMember::Claims(_)
                        | LocusMember::Seam(_) => {}
                    }
                }
            }
            _ => {}
        }
    }
}

/// The listener site `e` is, when it is one.
fn site_of(w: &Walk<'_>, owner: &Owner, e: &Expr) -> Option<Site> {
    match e {
        Expr::Struct { path, inits, span, .. } => {
            let segs: Vec<&str> = path.segments.iter().map(|s| s.name.as_str()).collect();
            let l = listener_of(&segs)?;
            let init = |n: &str| inits.iter().find(|i| i.name.name == n);
            // A Unix socket path, when the transport takes one and the
            // literal sets it: a constant path is loopback by nature; one
            // the checker cannot read decides TCP or Unix, so the whole
            // address is unknown; an empty one leaves the host to decide.
            // A listener the serve expansion synthesized is placed at its
            // address's own span, the one the serve site wrote (the
            // literal's is the main locus's name, shared by every one).
            let mut site_span = *span;
            if let Some(f) = l.unix {
                if let Some(i) = init(f) {
                    if l.host.is_none() {
                        site_span = i.value.span();
                    }
                    match w.string(&i.value) {
                        Some(p) if !p.is_empty() => return Some(Site { owner: owner.clone(), transport: l.display, address: ListenAddress::Unix(p), span: site_span }),
                        Some(_) => {}
                        None => return Some(Site { owner: owner.clone(), transport: l.display, address: ListenAddress::Unknown(w.why(&i.value)), span: site_span }),
                    }
                } else if l.host.is_none() {
                    // the api's Unix listener always carries its path
                    return None;
                }
            }
            if let Some(f) = l.bind {
                let i = init(f)?;
                let address = match w.string(&i.value) {
                    Some(b) => ListenAddress::Host(bind_host(&b)),
                    None => ListenAddress::Unknown(w.why(&i.value)),
                };
                return Some(Site { owner: owner.clone(), transport: l.display, address, span: i.value.span() });
            }
            let (f, default) = l.host?;
            let address = match init(f) {
                None => ListenAddress::Host(default.to_string()),
                Some(i) => match w.string(&i.value) {
                    Some(h) => ListenAddress::Host(h),
                    None => ListenAddress::Unknown(w.why(&i.value)),
                },
            };
            Some(Site { owner: owner.clone(), transport: l.display, address, span: site_span })
        }
        Expr::Call { callee, args, span, .. } => {
            let Expr::Path(qn) = callee.as_ref() else { return None };
            let segs: Vec<&str> = qn.segments.iter().map(|s| s.name.as_str()).collect();
            if segs != UDP_BIND {
                return None;
            }
            let address = match args.first() {
                None => return None,
                Some(a) => match w.string(a) {
                    Some(h) => ListenAddress::Host(h),
                    None => ListenAddress::Unknown(w.why(a)),
                },
            };
            Some(Site { owner: owner.clone(), transport: "std::io::udp::bind", address, span: *span })
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The default a stdlib locus declares for one of its params.
    fn stdlib_default(source: &str, locus: &str, field: &str) -> Option<String> {
        let prog = hale_syntax::parse_source(source).expect("the stdlib parses");
        for item in prog.items.iter() {
            let TopDecl::Locus(l) = item else { continue };
            if l.name.name != locus {
                continue;
            }
            for m in &l.members {
                let LocusMember::Params(pb) = m else { continue };
                for p in &pb.params {
                    if p.name.name == field {
                        if let hale_syntax::ast::ParamInit::Value(Expr::Literal(Literal::String(s), _)) = &p.init {
                            return Some(s.clone());
                        }
                    }
                }
            }
        }
        None
    }

    /// The defaults the table carries are the standard library's own: a
    /// change to a listener's default host there must move the table here.
    #[test]
    fn defaults_are_the_stdlib_s() {
        let sources: &[&str] = &[hale_stdlib::AP_SOURCE, hale_stdlib::TCP_SERVE_SOURCE, hale_stdlib::TCP_LISTENER_SOURCE];
        for l in LISTENERS {
            let Some((field, default)) = l.host else { continue };
            let found = sources.iter().find_map(|s| stdlib_default(s, l.mangled, field));
            assert_eq!(found.as_deref(), Some(default), "{}'s default `{field}` moved in the stdlib", l.display);
        }
        for l in LISTENERS {
            let public: Vec<&str> = l.public.to_vec();
            if public.is_empty() {
                continue;
            }
            let renamed = hale_stdlib::PATH_RENAMES.iter().find(|(p, _)| *p == public.as_slice()).map(|(_, m)| *m);
            assert_eq!(renamed, Some(l.mangled), "{}'s runtime locus moved in PATH_RENAMES", l.display);
        }
    }

    #[test]
    fn loopback_is_the_loopback_interface() {
        for h in ["127.0.0.1", "127.1.2.3", "::1", "[::1]", "localhost", "LOCALHOST", "0:0:0:0:0:0:0:1", "::ffff:127.0.0.1"] {
            assert!(ListenAddress::Host(h.to_string()).is_loopback(), "{h}");
        }
        for h in ["0.0.0.0", "10.0.0.1", "::", "[::]", "example.test", "128.0.0.1", "", "127.0.0.1:8080"] {
            assert!(!ListenAddress::Host(h.to_string()).is_loopback(), "{h}");
        }
        assert!(ListenAddress::Unix("/run/x.sock".to_string()).is_loopback());
        assert!(!ListenAddress::Unknown("it reads `self.host`".to_string()).is_loopback());
        assert_eq!(bind_host("0.0.0.0:8080"), "0.0.0.0");
        assert_eq!(bind_host("[::1]:8080"), "[::1]");
        assert_eq!(bind_host(":8080"), "127.0.0.1");
        assert_eq!(bind_host(""), "127.0.0.1");
    }
}
