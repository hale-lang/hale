//! F.69 (GH #2224): the construction sites a program's declarations
//! hold — every struct or locus literal and every field assignment — with
//! the type each builds and the fields it sets.
//!
//! `forbid builds(G, T { f, … })` is a claim about what a body *writes*
//! into a value, not what it reaches: "no `std::http::BodyReader` built
//! in `hosted_fetch` sets `bearer`". Reachability cannot say it (a reader
//! with a credential and one without reach the same code), so the fact it
//! reads is derived here, one row per **construction site**:
//!
//! | site | the type | the fields set |
//! |---|---|---|
//! | `T { a: …, b: … }` | `T`, resolved as the checker resolves a literal's path: a program type or locus by its name, an imported seed's through the import renames, a standard-library locus through its public path | `a`, `b` — the explicit fields; `T`'s own defaults are `T`'s, never the literal's |
//! | `x.f = …`, `x.a.f = …`, `self.a.f = …` | the type of the receiver, when the walk can type it: `self` is the enclosing locus, a field is its declared type, a local is its `let`'s annotation or the literal it is bound to, a parameter is its declared type | `f` |
//!
//! A literal of a **program record type** evaluates the defaults of the
//! fields it leaves out, so a literal a default holds is a site of the
//! builder (a literal in a default two literals leave is two sites, as
//! [`crate::listener_window`] counts constructions). A literal of a
//! **locus** is a step of the walk instead: building `L` runs `L`'s
//! `params` defaults and its hooks, which are `L`'s own rows and
//! functions, reached through the build (the model's `locus_builds`).
//!
//! The walk is **fail-closed**, as the rest of the stack: a literal whose
//! type path resolves to no declaration is a row of `Unknown` type (its
//! fields are set on a type the walk cannot see); an assignment through a
//! receiver the walk cannot type is a row of `Unknown` type naming the
//! receiver; a **standard-library locus** literal is a `Known` row marked
//! `opaque`, an interior whose `params` defaults and hooks the walk does
//! not enter — what it does with a field it is handed (`SseReader`'s
//! `bearer` becomes its `BodyReader`'s) is unseen. The judgment reads the
//! three the same way: a row of the claimed type setting a named field is
//! the violation's witness; an unknown or opaque row setting a named field
//! leaves the claim `uncertified`, naming the site and why. Nothing is
//! dropped: a row that could not be stated would let a law hold over it.
//!
//! The row's **owner** is the function whose body holds the site (a
//! method, a hook, a free fn — the grain a group's function expansion
//! reads), or the locus itself for a site in a `params` default or
//! another member no function owns, exactly as [`crate::listens`] charges
//! a listener. Standard-library bodies appended to the program construct
//! values too, but they are interiors of the program's sites, not
//! declarations of it, and are never rows.

use std::collections::BTreeMap;

use hale_model::{BuildKind, BuiltType};
use hale_syntax::ast::{Expr, LValueSeg, LocusDecl, LocusMember, Program, Stmt, StructField, TopDecl, TypeDeclBody, TypeExpr};
use hale_syntax::Span;

use crate::listener_window::{visit_block, visit_expr, Root, Visited};
pub use crate::listens::Owner;
use crate::listens::{for_each_owned_root, is_stdlib_pos};

/// Nested defaults deeper than this are not followed (the window's own
/// bound, `listener_window::TOO_DEEP`); the literal that leaves them is a
/// row of unknown type, so a law over it fails closed.
const MAX_DEPTH: usize = 32;

/// One construction site.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Site {
    pub owner: Owner,
    pub ty: BuiltType,
    /// Sorted and distinct.
    pub fields: Vec<String>,
    pub how: BuildKind,
    /// The locus param whose default holds the site, when a locus owns it
    /// there.
    pub default_of: Option<String>,
    /// The literal, or the assignment.
    pub span: Span,
}

/// What a canonical type name declares.
enum Decl<'a> {
    Locus(&'a LocusDecl, bool),
    Struct(&'a [StructField]),
    Other,
}

struct Walk<'a> {
    renames: &'a [(Vec<String>, String)],
    snapshot: &'a crate::snapshot::Snapshot,
    /// Every declaration by its raw name, with whether it is the standard
    /// library's.
    decls: BTreeMap<&'a str, Decl<'a>>,
}

impl<'a> Walk<'a> {
    /// The canonical name a type path resolves to: a single segment is a
    /// post-merge raw name (a program's, an imported seed's mangled, a
    /// runtime locus's); a path is an imported seed's through the import
    /// renames, else a standard-library locus's through its public path.
    fn canonical(&self, segs: &[&str]) -> Option<String> {
        match segs {
            [one] => Some(one.to_string()),
            _ => {
                let joined = segs.join("::");
                self.renames
                    .iter()
                    .find(|(p, _)| p.join("::") == joined)
                    .map(|(_, m)| m.clone())
                    .or_else(|| crate::stdlib_bodies::mangled_locus_name(segs).map(|m| m.to_string()))
            }
        }
    }

    /// The type a literal's path builds: known when the name is declared
    /// in the bundle or is a standard-library runtime locus; a
    /// standard-library locus is opaque.
    fn built_type(&self, segs: &[&str]) -> BuiltType {
        let written = segs.join("::");
        let Some(name) = self.canonical(segs) else {
            return BuiltType::Unknown(written);
        };
        let stdlib_locus = hale_stdlib::PATH_RENAMES.iter().any(|(_, m)| *m == name);
        match self.decls.get(name.as_str()) {
            Some(Decl::Locus(_, std)) => BuiltType::Known { display: self.display(&name), name, opaque: *std },
            Some(Decl::Struct(_)) | Some(Decl::Other) => BuiltType::Known { display: self.display(&name), name, opaque: false },
            // A standard-library name its analysis copy does not declare
            // (a runtime locus synthesized at expansion): an interior.
            None if stdlib_locus => BuiltType::Known { display: self.display(&name), name, opaque: true },
            None => BuiltType::Unknown(written),
        }
    }

    fn display(&self, raw: &str) -> String {
        crate::stdlib_bodies::demangle_str(raw, self.renames)
    }

    /// The canonical name a declared type names, when it is a struct or
    /// locus type the walk can follow fields through.
    fn type_of_expr(&self, t: &TypeExpr) -> Option<String> {
        match t {
            TypeExpr::Named { path, .. } => {
                let segs: Vec<&str> = path.segments.iter().map(|s| s.name.as_str()).collect();
                self.canonical(&segs)
            }
            _ => None,
        }
    }

    /// The declared type of field `field` of type `ty`: a locus's param
    /// (its annotation, else the literal its default builds), or a record
    /// type's field.
    fn field_type(&self, ty: &str, field: &str) -> Option<String> {
        match self.decls.get(ty)? {
            Decl::Locus(l, _) => {
                for m in &l.members {
                    let LocusMember::Params(pb) = m else { continue };
                    for p in &pb.params {
                        if p.name.name != field {
                            continue;
                        }
                        if let Some(t) = &p.ty {
                            return self.type_of_expr(t);
                        }
                        if let hale_syntax::ast::ParamInit::Value(Expr::Struct { path, .. }) = &p.init {
                            let segs: Vec<&str> = path.segments.iter().map(|s| s.name.as_str()).collect();
                            return self.canonical(&segs);
                        }
                        return None;
                    }
                }
                None
            }
            Decl::Struct(fields) => fields.iter().find(|f| f.name.name == field).and_then(|f| self.type_of_expr(&f.ty)),
            Decl::Other => None,
        }
    }

    /// The defaults a literal of a record type leaves to the type: the
    /// default expressions of the fields the literal does not set.
    fn omitted_defaults(&self, segs: &[&str], set: &[&str]) -> Vec<&'a Expr> {
        let Some(name) = self.canonical(segs) else { return Vec::new() };
        match self.decls.get(name.as_str()) {
            Some(Decl::Struct(fields)) => fields
                .iter()
                .filter(|f| !set.contains(&f.name.name.as_str()))
                .filter_map(|f| f.default.as_ref())
                .collect(),
            _ => Vec::new(),
        }
    }
}

/// A span as a map key.
type SpanKey = (usize, usize);

fn key(sp: Span) -> SpanKey {
    (sp.start.as_usize(), sp.end.as_usize())
}

/// `self.a.b` or `x.a.b` as text.
fn lvalue_text(head: &str, tail: &[LValueSeg]) -> String {
    let mut s = head.to_string();
    for seg in tail {
        match seg {
            LValueSeg::Field(f) => {
                s.push('.');
                s.push_str(&f.name);
            }
            LValueSeg::Index(_) => s.push_str("[…]"),
        }
    }
    s
}

/// Every construction site the programs hold, in walk order. A literal of
/// a program locus is a row with its fields (none for `L { }`): the step
/// the walk takes into `L`'s rows and hooks is read off it. `snapshot` is the bundle's,
/// whose use resolution tells a local's declaration from a field.
pub fn build_sites<'a>(
    programs: &[&'a Program],
    renames: &'a [(Vec<String>, String)],
    snapshot: &'a crate::snapshot::Snapshot,
) -> Vec<Site> {
    // The declarations a literal can name: the standard library's first
    // (its parsed analysis copy, whose loci are interiors and whose record
    // types' defaults the walk expands as a program's), then the program's
    // own and the stdlib files appended to it.
    let mut decls: BTreeMap<&str, Decl<'a>> = BTreeMap::new();
    let stdlib: Vec<&'a Program> = crate::stdlib_bodies::program().into_iter().collect();
    for (p, std) in stdlib.iter().map(|p| (*p, true)).chain(programs.iter().map(|p| (*p, false))) {
        for d in p.items.iter() {
            match d {
                TopDecl::Locus(l) => {
                    decls.insert(l.name.name.as_str(), Decl::Locus(l, std || is_stdlib_pos(l.name.span.start.as_usize() as u32)));
                }
                TopDecl::Type(t) => {
                    let d = match &t.body {
                        TypeDeclBody::Struct(fields) => Decl::Struct(fields),
                        _ => Decl::Other,
                    };
                    decls.insert(t.name.name.as_str(), d);
                }
                _ => {}
            }
        }
    }
    let w = Walk { renames, snapshot, decls };
    let mut sites: Vec<Site> = Vec::new();
    for p in programs {
        // The `let`s and parameters in scope of this program's roots, by
        // the span the snapshot's use resolution names them at.
        let mut lets: BTreeMap<SpanKey, (Option<&TypeExpr>, &Expr)> = BTreeMap::new();
        let mut params: BTreeMap<SpanKey, &TypeExpr> = BTreeMap::new();
        collect_bindings(p, &mut lets, &mut params);
        // A locus-owned root inside a param's default is that param's: a
        // literal supplying the param never evaluates it.
        let mut param_spans: Vec<(String, (usize, usize), String)> = Vec::new();
        for d in p.items.iter() {
            let TopDecl::Locus(l) = d else { continue };
            for m in &l.members {
                let LocusMember::Params(pb) = m else { continue };
                for prm in &pb.params {
                    if let hale_syntax::ast::ParamInit::Value(e) = &prm.init {
                        param_spans.push((l.name.name.clone(), key(e.span()), prm.name.name.clone()));
                    }
                }
            }
        }
        let mut at = |owner: &Owner, root: Root<'a>| {
            let default_of = match (owner, &root) {
                (Owner::Locus(l), Root::Expr(e)) => {
                    let k = key(e.span());
                    param_spans.iter().find(|(pl, sp, _)| pl == l && *sp == k).map(|(_, _, n)| n.clone())
                }
                _ => None,
            };
            walk_root(&w, owner, default_of, root, &mut lets, &params, &mut sites)
        };
        for_each_owned_root(p, &mut at);
    }
    sites
}

/// Every site one owned root holds, and the defaults its record-type
/// literals leave, each a root of its own, bounded in depth.
#[allow(clippy::too_many_arguments)]
fn walk_root<'a>(
    w: &Walk<'a>,
    owner: &Owner,
    default_of: Option<String>,
    root: Root<'a>,
    lets: &mut BTreeMap<SpanKey, (Option<&'a TypeExpr>, &'a Expr)>,
    params: &BTreeMap<SpanKey, &'a TypeExpr>,
    sites: &mut Vec<Site>,
) {
    // Breadth over the root and the defaults its literals leave,
    // each a root of its own, bounded in depth.
    let mut queue: Vec<(Root<'a>, usize)> = vec![(root, 0)];
    while let Some((r, depth)) = queue.pop() {
        let mut seen: Vec<Visited<'a>> = Vec::new();
        let mut on = |v: Visited<'a>| seen.push(v);
        match r {
            Root::Block(b) => visit_block(b, &mut on),
            Root::Expr(e) => visit_expr(e, &mut on),
        }
        // The `let`s of this very root (a closure body's, a nested
        // block's) join the program's: the walk sees every binding
        // the snapshot can name.
        for v in &seen {
            if let Visited::Stmt(Stmt::Let { ty, value, span, .. }) = v {
                lets.insert(key(*span), (ty.as_ref(), value));
            }
        }
        for v in &seen {
            match v {
                Visited::Expr(Expr::Struct { path, inits, span, .. }) => {
                    let segs: Vec<&str> = path.segments.iter().map(|s| s.name.as_str()).collect();
                    let mut fields: Vec<String> = inits.iter().map(|i| i.name.name.clone()).collect();
                    fields.sort();
                    fields.dedup();
                    let ty = w.built_type(&segs);
                    // The defaults the literal leaves to a record type
                    // are evaluated here, by this builder.
                    let set: Vec<&str> = inits.iter().map(|i| i.name.name.as_str()).collect();
                    let defaults = w.omitted_defaults(&segs, &set);
                    if !defaults.is_empty() && depth >= MAX_DEPTH {
                        sites.push(Site {
                            owner: owner.clone(),
                            ty: BuiltType::Unknown(format!(
                                "{} — its defaults nest deeper than the walk follows ({MAX_DEPTH})",
                                segs.join("::")
                            )),
                            fields: Vec::new(),
                            how: BuildKind::Literal,
                            default_of: default_of.clone(),
                            span: *span,
                        });
                    } else {
                        for d in defaults {
                            queue.push((Root::Expr(d), depth + 1));
                        }
                    }
                    sites.push(Site { owner: owner.clone(), ty, fields, how: BuildKind::Literal, default_of: default_of.clone(), span: *span });
                }
                Visited::Stmt(Stmt::Assign { target, span, id, .. }) => {
                    let Some(LValueSeg::Field(field)) = target.tail.last() else { continue };
                    let receiver = &target.tail[..target.tail.len() - 1];
                    let text = lvalue_text(&target.head.name, receiver);
                    // The head's type: `self` is the enclosing locus;
                    // a local is its `let`'s annotation or the literal
                    // it is bound to; a parameter its declared type.
                    let head_ty: Result<String, String> = if target.head.name == "self" {
                        match owner {
                            Owner::Fn(f) => f.rsplit_once("::").map(|(l, _)| l.to_string()).ok_or_else(|| "`self` names no locus here".to_string()),
                            Owner::Locus(l) => Ok(l.clone()),
                        }
                    } else {
                        match w.snapshot.declaration_of(*id).and_then(|sid| w.snapshot.site(sid)).map(|s| key(s.span)) {
                            Some(sp) => {
                                if let Some((ty, value)) = lets.get(&sp) {
                                    match ty {
                                        Some(t) => w.type_of_expr(t).ok_or_else(|| format!("`{}` is declared with a type the walk cannot follow fields through", target.head.name)),
                                        None => match value {
                                            Expr::Struct { path, .. } => {
                                                let segs: Vec<&str> = path.segments.iter().map(|s| s.name.as_str()).collect();
                                                w.canonical(&segs).ok_or_else(|| format!("`{}` is bound to a literal of a type the walk cannot resolve", target.head.name))
                                            }
                                            _ => Err(format!("`{}` is a local bound to a value whose type the walk cannot see (write `let {}: T = …`)", target.head.name, target.head.name)),
                                        },
                                    }
                                } else if let Some(t) = params.get(&sp) {
                                    w.type_of_expr(t).ok_or_else(|| format!("`{}` is a parameter of a type the walk cannot follow fields through", target.head.name))
                                } else {
                                    Err(format!("`{}` is bound by a loop or a pattern, which the walk cannot type", target.head.name))
                                }
                            }
                            None => Err(format!("`{}` is no local, parameter or `self` the walk can type", target.head.name)),
                        }
                    };
                    let mut cur = head_ty;
                    for seg in receiver {
                        cur = match (&cur, seg) {
                            (Ok(t), LValueSeg::Field(f)) => w.field_type(t, &f.name).ok_or_else(|| format!("`{text}` has a field `{}` whose type the walk cannot follow", f.name)),
                            (Ok(_), LValueSeg::Index(_)) => Err(format!("`{text}` indexes a collection, whose element type the walk cannot follow")),
                            (Err(e), _) => Err(e.clone()),
                        };
                    }
                    let ty = match cur {
                        Ok(name) => {
                            let display = w.display(&name);
                            let opaque = matches!(w.decls.get(name.as_str()), Some(Decl::Locus(_, true)));
                            BuiltType::Known { name, display, opaque }
                        }
                        Err(why) => BuiltType::Unknown(format!("the receiver of `{}.{}`: {}", text, field.name, why)),
                    };
                    sites.push(Site { owner: owner.clone(), ty, fields: vec![field.name.clone()], how: BuildKind::Assign, default_of: default_of.clone(), span: *span });
                }
                _ => {}
            }
        }
    }
}

/// Every `let` and every parameter a program declares, by span: what the
/// snapshot's use resolution names a local's declaration by.
fn collect_bindings<'a>(p: &'a Program, lets: &mut BTreeMap<SpanKey, (Option<&'a TypeExpr>, &'a Expr)>, params: &mut BTreeMap<SpanKey, &'a TypeExpr>) {
    let mut on = |v: Visited<'a>| {
        if let Visited::Stmt(Stmt::Let { ty, value, span, .. }) = v {
            lets.insert(key(*span), (ty.as_ref(), value));
        }
    };
    let fn_params = |ps: &'a [hale_syntax::ast::Param], params: &mut BTreeMap<SpanKey, &'a TypeExpr>| {
        for prm in ps {
            params.insert(key(prm.span), &prm.ty);
            params.insert(key(prm.name.span), &prm.ty);
        }
    };
    for d in p.items.iter() {
        match d {
            TopDecl::Fn(f) => {
                fn_params(&f.params, params);
                visit_block(&f.body, &mut on);
            }
            TopDecl::Locus(l) => {
                for m in &l.members {
                    match m {
                        LocusMember::Fn(f) => {
                            fn_params(&f.params, params);
                            visit_block(&f.body, &mut on);
                        }
                        LocusMember::Lifecycle(lc) => {
                            fn_params(&lc.params, params);
                            visit_block(&lc.body, &mut on);
                        }
                        LocusMember::Failure(fd) => {
                            fn_params(&fd.params, params);
                            visit_block(&fd.body, &mut on);
                        }
                        _ => {}
                    }
                }
            }
            _ => {}
        }
    }
}

/// Whether a canonical type name is the standard library's (F.69,
/// GH #2224): a public path's runtime name, or a declaration of the
/// library's analysis copy. A standard-library locus literal setting a
/// field is an interior the walk cannot see into, which matters to a law
/// over a standard-library type (the interior may build it: `SseReader`
/// hands its `bearer` to the `BodyReader` it builds) and not to a law over
/// a program's own type, which no library body can construct.
pub fn is_stdlib_type(raw: &str) -> bool {
    hale_stdlib::PATH_RENAMES.iter().any(|(_, m)| *m == raw)
        || crate::stdlib_bodies::program().is_some_and(|p| {
            p.items.iter().any(|d| match d {
                TopDecl::Locus(l) => l.name.name == raw,
                TopDecl::Type(t) => t.name.name == raw,
                _ => false,
            })
        })
}

/// The lifecycle hooks building a locus runs: its `birth` and `run` at the
/// literal, its `drain` and `dissolve` when it goes (GH #2238's
/// construction). A row of `member_of` whose function is one of these is
/// a step of the construction walk.
pub const HOOKS_A_BUILD_RUNS: &[&str] = &["birth", "run", "drain", "dissolve"];

/// The hook names, as a set.
pub fn is_hook_a_build_runs(fn_name: &str) -> bool {
    let tail = fn_name.rsplit_once("::").map_or(fn_name, |(_, m)| m);
    HOOKS_A_BUILD_RUNS.contains(&tail)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hooks_a_build_runs_are_the_constructions() {
        for h in ["Api::birth", "Api::run", "Api::drain", "Api::dissolve"] {
            assert!(is_hook_a_build_runs(h), "{h}");
        }
        for h in ["Api::accept", "Api::release", "Api::handle", "birthday", "free"] {
            assert!(!is_hook_a_build_runs(h), "{h}");
        }
    }

    #[test]
    fn lvalue_text_reads_as_written() {
        let f = |n: &str| LValueSeg::Field(hale_syntax::ast::Ident::new(n.to_string(), Span::new(0, 0)));
        assert_eq!(lvalue_text("self", &[f("a"), f("b")]), "self.a.b");
        assert_eq!(lvalue_text("x", &[]), "x");
    }
}
