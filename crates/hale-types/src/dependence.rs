//! F.69 (GH #2226): the explicit data dependences of a program's
//! declarations — which values each body's values are computed from, and
//! where a value leaves the body: into a call's argument, the return, or
//! a place the walk does not follow it out of.
//!
//! `forbid flows(Request.prompt, args(stream_publish))` is a claim about
//! where a *value* goes, not what code reaches what: the prompt and a
//! ticket id reach the same publish. The fact it reads is derived here,
//! one graph per declaration (the owner — a function, or a locus for a
//! root no function owns, as [`crate::listens`] charges a listener):
//!
//! | node | what it is |
//! |---|---|
//! | `Param(i)`, `SelfValue` | a parameter, `self` |
//! | `Read { site }` | a field read `e.f`, with `e`'s type and `f` |
//! | `Value { site }` | a literal, a failure handler's payload, a name or a default the walk did not resolve |
//! | `Arg { call, index }`, `Receiver { call }`, `Result { call }` | a call site's arguments, receiver and value |
//! | `Ret` | what the owner hands back: a `return`, the body's tail, a `fail` |
//! | `Store { site }` | a place the walk does not follow a value out of |
//!
//! and one edge `from → to` per explicit dependence: an assignment or a
//! binding (a local is the union of what is written to it, flow-
//! insensitively, to a fixpoint), a field read of a dependent receiver,
//! an operator's operands, a literal's fields (and the record defaults it
//! leaves, evaluated where it is written), string building, a
//! standard-library call's arguments and receiver into its value, an
//! `or` handler's `err` (the failed call's value). A call of the program
//! is not an edge: its row names the callee, whose parameters its
//! arguments are and whose return its value is, and a claim crosses it
//! through the callee's summary (which parameters reach its return).
//!
//! Every node carries its type as the checker gave it (`FlowType`): the
//! named types the value holds, a record's and a generic's fields and
//! arguments transitively, or `Untyped` where the checker left it. A
//! claim over a whole type reads the values that hold it; a claim over a
//! field reads the field's reads.
//!
//! **What the walk does not follow** is a row too, never left out: a
//! write to a field of the locus (`self.f = v`, read back by another
//! method), a write through a parameter (an argument is passed by
//! reference: the caller sees it), a standard-library method that may
//! keep its arguments in a receiver that is no local, a bus hop's
//! payload, a form's cell, a violation's or an `or raise`'s payload, a
//! param of a locus literal (read back through `self.k`), each a `Store`
//! the value flows into; a call through a function value or on an
//! untyped receiver, an `Unknown` callee; a default nested past the
//! depth bound, an `Untyped` value. Control dependence (a branch on a
//! secret) and timing are out of scope: an `if`'s value is its arms',
//! never its condition's.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use hale_model::{EntityRef, FlowCallee, FlowDetail, FlowNode, FlowType, FunctionId};
use hale_syntax::ast::{
    Block, ElseBranch, Expr, IfStmt, LValueSeg, LocusDecl, LocusMember, MatchArmBody, MatchStmt, OrDisposition, Param,
    ParamInit, Pattern, Program, Stmt, StructField, TopDecl, TypeDeclBody,
};
use hale_syntax::Span;

pub use crate::listens::Owner;
use crate::listens::is_stdlib_pos;
use crate::symbol::{TopSymbol, TypeKind};
use crate::ty::Ty;
use crate::typed_bodies::{CalleeRef, TypedBodies, ViewTypes};

/// Nested defaults and const initializers deeper than this are not
/// followed: the value they would give is an `Untyped` value.
const MAX_DEPTH: usize = 32;

/// Whom a call site calls, as the walk resolved it.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum Callee {
    /// A function of the program, by raw name (`f`, `Locus::m`).
    Program(String),
    /// Outside the program, by its public path: the walk does not enter
    /// it, and its edges say what its value depends on.
    Outside(String),
    /// A callee the walk cannot follow, and why.
    Unknown(String),
}

/// One node of an owner's graph: its type, what it is, and where.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NodeInfo {
    pub ty: Option<FlowType>,
    pub detail: FlowDetail,
    pub span: Span,
}

/// One declaration's data-dependence graph.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Graph {
    pub owner: Owner,
    pub nodes: BTreeMap<FlowNode, NodeInfo>,
    /// Each call site's callees (an interface call has one per method
    /// that can serve it) and its span.
    pub calls: BTreeMap<u32, (BTreeSet<Callee>, Span)>,
    /// `(to, from)`.
    pub edges: BTreeSet<(FlowNode, FlowNode)>,
}

/// What a canonical type name declares, to the walk.
enum Decl<'a> {
    /// A locus, with whether it is the standard library's.
    Locus(bool),
    Struct(&'a [StructField]),
    Other,
}

/// The tables every owner's walk reads.
struct World<'a> {
    snapshot: &'a crate::snapshot::Snapshot,
    typed: &'a TypedBodies,
    top: &'a crate::resolve::TopScope,
    renames: &'a [(Vec<String>, String)],
    decls: BTreeMap<&'a str, Decl<'a>>,
    /// The program's functions by raw name (`f`, `L::m`), the standard
    /// library's appended ones left out: they are interiors.
    fns: BTreeSet<String>,
    /// The program's methods by name, for a call through an interface.
    methods: BTreeMap<String, Vec<String>>,
    /// The top-level consts by raw name, and a locus's by (locus, name).
    consts: BTreeMap<(Option<String>, String), &'a Expr>,
    /// A locus's consts' declared types, by (locus, name), as the
    /// canonical name a named type resolves to.
    local_const_tys: BTreeMap<(String, String), Ty>,
    /// The typing of the declaration that holds a const's initializer or a
    /// record field's default, by the expression's identity: it is walked
    /// where it is read, and typed where it is written.
    views_of: HashMap<usize, &'a ViewTypes>,
    demangler: crate::stdlib_bodies::Demangler,
    /// The named types a named type holds, transitively, once each.
    holds: std::cell::RefCell<HashMap<String, Option<BTreeSet<String>>>>,
    /// The generic record and enum types the program and the standard
    /// library declare, by raw name, and every type declaration by its
    /// node id: what a specialization's fields are read through.
    generic_types: BTreeMap<&'a str, &'a hale_syntax::ast::TypeDecl>,
    type_by_id: BTreeMap<u32, &'a hale_syntax::ast::TypeDecl>,
}

impl<'a> World<'a> {
    /// The canonical name a literal's or a type's path resolves to: a
    /// single segment is a post-merge raw name; a path an imported seed's
    /// through the renames, else a standard-library locus's.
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

    /// The type a node's value has, as a row states it: the named types
    /// it holds, or `Untyped` when the checker left it (or a part of it)
    /// untyped.
    fn flow_type(&self, ty: Option<&Ty>, what: &str) -> FlowType {
        let mut out = BTreeSet::new();
        match ty {
            Some(t) if self.collect(t, &mut out) => FlowType::Typed(out.into_iter().collect()),
            _ => FlowType::Untyped(format!("{what}, which the checker left untyped")),
        }
    }

    /// Add the named types `t` holds to `out`; `false` when a part of it
    /// is untyped.
    fn collect(&self, t: &Ty, out: &mut BTreeSet<String>) -> bool {
        match t {
            Ty::Prim(_) | Ty::Unit => true,
            Ty::Unknown => false,
            Ty::Named(n) => match self.holds_of(n) {
                Some(set) => {
                    out.extend(set);
                    true
                }
                None => false,
            },
            Ty::Projection(_, inner) => self.collect(inner, out),
            Ty::Array(e, _) | Ty::Bounded(e, _) => self.collect(e, out),
            Ty::Tuple(ts) => ts.iter().fold(true, |ok, t| self.collect(t, out) && ok),
            Ty::Cell { elem, .. } => self.collect(elem, out),
            Ty::Fallible { success, payload } => self.collect(success, out) & self.collect(payload, out),
            // A function value holds no data of its own: what it computes
            // from is its arguments, which a call through it states.
            Ty::Function { .. } => true,
        }
    }

    /// The named types a named type holds: itself, and every named type
    /// its definition names — a record's field types, an enum's payloads,
    /// an alias's target, a specialization's fields and payloads as its
    /// template is with its parameters bound — transitively, to the closure
    /// (a recursive record holds what each of its members does, whichever
    /// is asked first). A locus, a specialization of a generic one too, is
    /// a handle on its state and holds itself alone: its params are read
    /// out of it one by one, each read typed as it is, and its type
    /// arguments are no data of it. `None` when a part of one is untyped.
    fn holds_of(&self, n: &str) -> Option<BTreeSet<String>> {
        if let Some(done) = self.holds.borrow().get(n) {
            return done.clone();
        }
        let mut seen: BTreeSet<String> = BTreeSet::from([n.to_string()]);
        let mut work: Vec<String> = vec![n.to_string()];
        let mut ok = true;
        while let Some(x) = work.pop() {
            match self.names_of(&x) {
                Some(ds) => {
                    for d in ds {
                        if seen.insert(d.clone()) {
                            work.push(d);
                        }
                    }
                }
                None => ok = false,
            }
        }
        // Every type reached is cached only for the root it was asked
        // for: a member of a cycle asks its own closure, never a partial
        // one an outer walk was in the middle of.
        let res = if ok { Some(seen) } else { None };
        self.holds.borrow_mut().insert(n.to_string(), res.clone());
        res
    }

    /// The named types a named type's own definition names, one level:
    /// `None` when a part of it is untyped.
    fn names_of(&self, n: &str) -> Option<BTreeSet<String>> {
        let mono = self.typed.monomorphs().named(n);
        if mono.is_some_and(|m| matches!(m.kind, crate::typed_bodies::TemplateKind::Locus)) || matches!(self.top.lookup(n), Some(TopSymbol::Locus(_))) {
            return Some(BTreeSet::new());
        }
        let mut out = BTreeSet::new();
        let mut ok = true;
        // A record or enum specialization: its template's fields and
        // payloads, each with the template's parameters bound to the
        // specialization's arguments, a nested application to the
        // specialization the checker made of it (the shape table leaves a
        // nested application's parameters unbound).
        let template = mono.filter(|m| matches!(m.kind, crate::typed_bodies::TemplateKind::Type)).and_then(|m| {
            // The template by its node id, held to the specialization's name
            // and arity (the standard library's copy numbers its own nodes).
            self.type_by_id
                .get(&m.template.0)
                .filter(|t| t.generics.len() == m.args.len() && m.name.starts_with(t.name.name.as_str()))
                .map(|t| (m, *t))
        });
        if let Some(t) = template {
            let (m, decl) = t;
            let bindings: BTreeMap<String, Ty> = decl.generics.iter().map(|g| g.name.name.clone()).zip(m.args.iter().cloned()).collect();
            let fields: Vec<&hale_syntax::ast::TypeExpr> = match &decl.body {
                TypeDeclBody::Struct(fs) => fs.iter().map(|f| &f.ty).collect(),
                TypeDeclBody::Enum(vs) => vs.iter().flat_map(|v| v.fields.iter()).collect(),
                TypeDeclBody::Alias(te) => vec![te],
                TypeDeclBody::Scalar(_) => Vec::new(),
            };
            for te in fields {
                match self.bound_ty(te, &bindings) {
                    Some(t) => ok &= names_in(&t, &mut out),
                    None => ok = false,
                }
            }
            return ok.then_some(out);
        }
        if let Some(shape) = self.typed.mono_shapes().get(n) {
            match shape {
                crate::typed_bodies::MonoShape::Struct(tys) => {
                    for t in tys {
                        ok &= names_in(t, &mut out);
                    }
                }
                crate::typed_bodies::MonoShape::Enum(vs) => {
                    for t in vs.iter().flatten() {
                        ok &= names_in(t, &mut out);
                    }
                }
                crate::typed_bodies::MonoShape::Locus { .. } => {}
            }
            return ok.then_some(out);
        }
        if let Some(m) = mono {
            // A specialization with no stated shape: its arguments.
            for a in &m.args {
                ok &= names_in(a, &mut out);
            }
        }
        match self.top.lookup(n) {
            Some(TopSymbol::Type(ti)) => match &ti.kind {
                TypeKind::Struct(fields) => {
                    for f in fields {
                        ok &= names_in(&f.ty, &mut out);
                    }
                }
                TypeKind::Enum(vs) => {
                    for t in vs.iter().flat_map(|v| v.fields.iter()) {
                        ok &= names_in(t, &mut out);
                    }
                }
                TypeKind::Alias(t) => ok &= names_in(t, &mut out),
                TypeKind::Scalar(_) => {}
            },
            _ => {}
        }
        ok.then_some(out)
    }

    /// The type a template's type expression is with the template's
    /// parameters bound: a parameter its argument, a name its declaration,
    /// a nested application the specialization the checker recorded for
    /// it. `None` for one the walk cannot resolve.
    fn bound_ty(&self, te: &hale_syntax::ast::TypeExpr, bindings: &BTreeMap<String, Ty>) -> Option<Ty> {
        use hale_syntax::ast::TypeExpr as TE;
        Some(match te {
            TE::Primitive(p, _) => Ty::Prim(*p),
            TE::Named { path, generic_args, .. } => {
                let segs: Vec<&str> = path.segments.iter().map(|s| s.name.as_str()).collect();
                if generic_args.is_empty() {
                    if let [one] = segs.as_slice() {
                        if let Some(b) = bindings.get(*one) {
                            return Some(b.clone());
                        }
                    }
                    Ty::Named(self.canonical(&segs)?)
                } else {
                    let args: Vec<Ty> = generic_args.iter().map(|a| self.bound_ty(a, bindings)).collect::<Option<_>>()?;
                    let canon = self.canonical(&segs)?;
                    let tmpl = self.generic_types.get(canon.as_str())?;
                    Ty::Named(self.typed.monomorphs().of(tmpl.id, &args)?.name.clone())
                }
            }
            TE::Projection { inner, .. } => self.bound_ty(inner, bindings)?,
            TE::Array { elem, size, .. } => {
                let n = match size {
                    Some(Expr::Literal(hale_syntax::ast::Literal::Int(n), _)) if *n >= 0 => Some(*n as u64),
                    _ => None,
                };
                Ty::Array(Box::new(self.bound_ty(elem, bindings)?), n)
            }
            TE::Bounded { elem, cap, .. } => Ty::Bounded(Box::new(self.bound_ty(elem, bindings)?), *cap),
            TE::Tuple(ts, _) => Ty::Tuple(ts.iter().map(|t| self.bound_ty(t, bindings)).collect::<Option<_>>()?),
            // A function value holds no data of its own.
            TE::Function { .. } => Ty::Unit,
        })
    }

    /// A raw name as its author spells it.
    fn display(&self, raw: &str) -> String {
        if let Some((p, _)) = hale_stdlib::PATH_RENAMES.iter().find(|(_, m)| *m == raw) {
            return p.join("::");
        }
        self.demangler.demangle(raw)
    }
}

/// A span as a map key.
type SpanKey = (usize, usize);

fn key(sp: Span) -> SpanKey {
    (sp.start.as_usize(), sp.end.as_usize())
}

fn addr<T>(x: &T) -> usize {
    x as *const T as usize
}

/// A set of nodes a value depends on.
type Deps = BTreeSet<FlowNode>;

/// How a binding is bound.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Bound {
    /// A local: a `let`, a loop's or a pattern's name.
    Local,
    /// A parameter: a write through it is the caller's.
    Param,
    /// The binding a shared-memory write fills: a hop.
    Hop,
}

/// One owner's walk.
struct Body<'a, 'w> {
    w: &'w World<'a>,
    views: &'a ViewTypes,
    self_ty: Option<String>,
    g: Graph,
    /// Site ordinals by node identity and kind, numbered on first sight.
    sites: HashMap<(usize, u8), u32>,
    counters: [u32; 4],
    /// Every binding by the span its declaration is named at.
    bindings: HashMap<SpanKey, (Bound, Deps)>,
    changed: bool,
    /// The failed call's value an `or` handler's `err` reads, innermost
    /// last.
    err: Vec<Deps>,
    /// A const's value, once per pass and depth.
    consts: HashMap<(usize, usize), Deps>,
    depth: usize,
}

const CALL: u8 = 0;
const READ: u8 = 1;
const VALUE: u8 = 2;
const STORE: u8 = 3;

impl<'a, 'w> Body<'a, 'w> {
    fn site(&mut self, at: usize, kind: u8) -> u32 {
        let next = &mut self.counters[kind as usize];
        *self.sites.entry((at, kind)).or_insert_with(|| {
            let n = *next;
            *next += 1;
            n
        })
    }

    fn node(&mut self, n: FlowNode, ty: Option<FlowType>, detail: FlowDetail, span: Span) -> FlowNode {
        self.g.nodes.entry(n.clone()).or_insert(NodeInfo { ty, detail, span });
        n
    }

    fn flow(&mut self, from: &Deps, to: &FlowNode) {
        for f in from {
            self.g.edges.insert((to.clone(), f.clone()));
        }
    }

    fn typed_node(&mut self, n: FlowNode, e: &Expr, what: &str) -> FlowNode {
        if self.g.nodes.contains_key(&n) {
            return n;
        }
        let ty = self.w.flow_type(self.expr_ty(e).as_ref(), what);
        self.node(n, Some(ty), FlowDetail::Plain, e.span())
    }

    /// A store: the place a value flows into and the walk stops at.
    fn store(&mut self, at: usize, tag: u8, why: impl FnOnce() -> String, span: Span) -> FlowNode {
        let site = self.site(at.wrapping_add(tag as usize), STORE);
        let n = FlowNode::Store { site };
        if !self.g.nodes.contains_key(&n) {
            self.node(n.clone(), None, FlowDetail::Note(why()), span);
        }
        n
    }

    /// An unresolved or opaque value, typed as the checker typed `e` when
    /// it did.
    fn value(&mut self, at: usize, ty: Option<FlowType>, note: String, span: Span) -> FlowNode {
        let site = self.site(at, VALUE);
        let n = FlowNode::Value { site };
        if !self.g.nodes.contains_key(&n) {
            let ty = ty.unwrap_or_else(|| FlowType::Untyped(note.clone()));
            self.node(n.clone(), Some(ty), FlowDetail::Note(note), span);
        }
        n
    }

    /// The type the checker gave `e`, else what its syntax says: a const's
    /// declared type, a literal's path, `self`'s locus, a field's declared
    /// type on a receiver typed so. A default or an initializer evaluated
    /// away from its declaration has no row of the owner's; the syntax
    /// still types what it can.
    fn expr_ty(&self, e: &Expr) -> Option<Ty> {
        let checked = match e {
            Expr::KwSelf(_) if !self.views.has_expr(e) => None,
            _ => self.views.typed(e).filter(|t| !matches!(t, Ty::Unknown)).cloned(),
        };
        checked.or_else(|| self.syntactic_ty(e))
    }

    fn syntactic_ty(&self, e: &Expr) -> Option<Ty> {
        let w = self.w;
        let const_ty = |raw: &str| match w.top.lookup(raw) {
            Some(TopSymbol::Const(c)) if !matches!(c.ty, Ty::Unknown) => Some(c.ty.clone()),
            _ => None,
        };
        match e {
            Expr::KwSelf(_) => self.self_ty.clone().map(Ty::Named),
            Expr::Ident(id) if self.binding_of(id.id).is_none() => {
                let local = self.owner_locus().and_then(|l| w.local_const_tys.get(&(l, id.name.clone())).cloned());
                local.or_else(|| const_ty(&id.name))
            }
            Expr::Path(qn) => {
                let segs: Vec<String> = qn.segments.iter().map(|s| s.name.clone()).collect();
                w.renames.iter().find(|(p, _)| *p == segs).and_then(|(_, m)| const_ty(m))
            }
            Expr::Struct { path, .. } => {
                let segs: Vec<&str> = path.segments.iter().map(|s| s.name.as_str()).collect();
                w.canonical(&segs).filter(|n| w.decls.contains_key(n.as_str())).map(Ty::Named)
            }
            Expr::Field { receiver, name, .. } => {
                let Some(Ty::Named(t)) = self.expr_ty(receiver) else { return None };
                match w.top.lookup(&t) {
                    Some(TopSymbol::Type(ti)) => match &ti.kind {
                        TypeKind::Struct(fields) => fields.iter().find(|f| f.name == name.name).map(|f| f.ty.clone()),
                        _ => None,
                    },
                    Some(TopSymbol::Locus(li)) => li.params.iter().find(|p| p.name == name.name).map(|p| p.ty.clone()),
                    _ => None,
                }
                .filter(|t| !matches!(t, Ty::Unknown))
            }
            _ => None,
        }
    }

    fn bind(&mut self, at: SpanKey, how: Bound, deps: Deps) {
        let slot = self.bindings.entry(at).or_insert_with(|| (how, Deps::new()));
        let before = slot.1.len();
        slot.1.extend(deps);
        if slot.1.len() != before {
            self.changed = true;
        }
    }

    /// The binding a use names, by the snapshot's resolution.
    fn binding_of(&self, id: hale_syntax::ast::NodeId) -> Option<(SpanKey, Bound)> {
        let sid = self.w.snapshot.declaration_of(id)?;
        let sp = key(self.w.snapshot.site(sid)?.span);
        self.bindings.get(&sp).map(|(b, _)| (sp, *b))
    }

    fn block(&mut self, b: &'a Block) -> Deps {
        for s in &b.stmts {
            self.stmt(s);
        }
        match &b.tail {
            Some(t) => self.expr(t),
            None => Deps::new(),
        }
    }

    fn if_stmt(&mut self, i: &'a IfStmt) -> Deps {
        // The condition decides which arm runs: control dependence, out of
        // scope. Its calls are still sites.
        let _ = self.expr(&i.cond);
        let mut out = self.block(&i.then_block);
        match i.else_block.as_deref() {
            Some(ElseBranch::Else(b)) => out.extend(self.block(b)),
            Some(ElseBranch::ElseIf(e)) => out.extend(self.if_stmt(e)),
            None => {}
        }
        out
    }

    fn match_stmt(&mut self, m: &'a MatchStmt) -> Deps {
        let scrutinee = self.expr(&m.scrutinee);
        let mut out = Deps::new();
        for arm in &m.arms {
            self.pattern(&arm.pattern, &scrutinee);
            if let Some(g) = &arm.guard {
                let _ = self.expr(g);
            }
            out.extend(match &arm.body {
                MatchArmBody::Expr(e) => self.expr(e),
                MatchArmBody::Block(b) => self.block(b),
            });
        }
        out
    }

    /// A pattern's names are bound to what the scrutinee depends on.
    fn pattern(&mut self, p: &'a Pattern, deps: &Deps) {
        match p {
            Pattern::Binding(id) => self.bind(key(id.span), Bound::Local, deps.clone()),
            Pattern::Constructor { args, .. } | Pattern::DotVariant { args, .. } | Pattern::Tuple(args, _) => {
                for a in args {
                    self.pattern(a, deps);
                }
            }
            Pattern::Or(alts, _) => {
                for a in alts {
                    self.pattern(a, deps);
                }
            }
            Pattern::Literal(..) | Pattern::Wildcard(_) => {}
        }
    }

    fn stmt(&mut self, s: &'a Stmt) {
        match s {
            Stmt::Let { name, value, span, .. } => {
                let v = self.expr(value);
                self.bind(key(*span), Bound::Local, v.clone());
                self.bind(key(name.span), Bound::Local, v);
            }
            Stmt::LetTuple { names, value, span, .. } => {
                let v = self.expr(value);
                self.bind(key(*span), Bound::Local, v.clone());
                for n in names {
                    self.bind(key(n.span), Bound::Local, v.clone());
                }
            }
            Stmt::Assign { target, value, span, id, .. } => {
                let mut v = self.expr(value);
                for seg in &target.tail {
                    if let LValueSeg::Index(ix) = seg {
                        v.extend(self.expr(ix));
                    }
                }
                let text = lvalue_text(&target.head.name, &target.tail);
                if target.head.name == "self" {
                    let st = self.store(addr(s), 0, || format!("`{text}`, a field of the locus, read back by its methods"), *span);
                    self.flow(&v, &st);
                    return;
                }
                match self.binding_of(*id) {
                    // A local holding a locus is a handle: a write through
                    // it is the locus's state, which its methods read back.
                    Some((at, Bound::Local)) if !target.tail.is_empty() && self.is_handle(self.views.place(&target.head)) => {
                        let head = target.head.name.clone();
                        let st = self.store(addr(s), 0, || format!("`{text}`, a field of the locus the local `{head}` holds, read back by its methods"), *span);
                        self.flow(&v, &st);
                        self.bind(at, Bound::Local, v);
                    }
                    Some((at, Bound::Local)) => self.bind(at, Bound::Local, v),
                    Some((at, Bound::Param)) => {
                        let name = target.head.name.clone();
                        let st = self.store(addr(s), 0, || format!("`{text}`, written through the parameter `{name}` into the caller's value"), *span);
                        self.flow(&v, &st);
                        self.bind(at, Bound::Param, v);
                    }
                    Some((_, Bound::Hop)) => {
                        let st = self.store(addr(s), 0, || format!("`{text}`, a shared-memory write another process reads"), *span);
                        self.flow(&v, &st);
                    }
                    None => {
                        let st = self.store(addr(s), 0, || format!("`{text}`, a place the walk cannot resolve"), *span);
                        self.flow(&v, &st);
                    }
                }
            }
            Stmt::If(i) => {
                let _ = self.if_stmt(i);
            }
            Stmt::Match(m) => {
                let _ = self.match_stmt(m);
            }
            Stmt::For { name, iter, body, span, .. } => {
                let v = self.expr(iter);
                self.bind(key(*span), Bound::Local, v.clone());
                self.bind(key(name.span), Bound::Local, v);
                let _ = self.block(body);
            }
            Stmt::While { cond, body, .. } => {
                let _ = self.expr(cond);
                let _ = self.block(body);
            }
            Stmt::Return(Some(e), _) | Stmt::Fail { value: e, .. } => {
                let v = self.expr(e);
                self.flow(&v, &FlowNode::Ret);
            }
            Stmt::Return(None, _) | Stmt::Break(_) | Stmt::Continue(_) | Stmt::Yield(_) | Stmt::Terminate(_) => {}
            Stmt::Block(b) => {
                let _ = self.block(b);
            }
            Stmt::Recovery { args, .. } => {
                for a in args {
                    let _ = self.expr(a);
                }
            }
            Stmt::Violate { name, payload, span } => {
                if let Some(p) = payload {
                    let v = self.expr(p);
                    let n = name.name.clone();
                    let st = self.store(addr(s), 0, || format!("the payload of the violation `{n}`, handed to a failure handler"), *span);
                    self.flow(&v, &st);
                }
            }
            Stmt::Send { subject, value, or_disposition, span, .. } => {
                let _ = self.expr(subject);
                let v = self.expr(value);
                let text = subject_text(subject);
                let st = self.store(addr(s), 0, || format!("a bus hop's payload, published on `{text}`"), *span);
                self.flow(&v, &st);
                if let Some(d) = or_disposition {
                    let _ = self.disposition(d, Deps::new());
                }
            }
            Stmt::ShmWrite { max, binding, body, .. } => {
                let _ = self.expr(max);
                self.bind(key(binding.span), Bound::Hop, Deps::new());
                let _ = self.block(body);
            }
            Stmt::Expr(e) => {
                let _ = self.expr(e);
            }
        }
    }

    /// An `or`'s disposition over the failed call's value `inner`: what
    /// the whole expression adds to it.
    fn disposition(&mut self, d: &'a OrDisposition, inner: Deps) -> Deps {
        match d {
            OrDisposition::Raise(span) => {
                let st = self.store(addr(d), 1, || "an `or raise`'s error payload, handed to a failure handler".to_string(), *span);
                self.flow(&inner, &st);
                Deps::new()
            }
            OrDisposition::Substitute(e) => {
                self.err.push(inner);
                let v = self.expr(e);
                self.err.pop();
                v
            }
            OrDisposition::Fail(e, _) => {
                self.err.push(inner);
                let v = self.expr(e);
                self.err.pop();
                self.flow(&v, &FlowNode::Ret);
                Deps::new()
            }
            OrDisposition::Discard(_) | OrDisposition::Wait(_) => Deps::new(),
        }
    }

    fn expr(&mut self, e: &'a Expr) -> Deps {
        match e {
            Expr::Literal(..) => Deps::new(),
            Expr::Ident(id) => {
                if let Some((at, _)) = self.binding_of(id.id) {
                    return self.bindings.get(&at).map(|(_, d)| d.clone()).unwrap_or_default();
                }
                if id.name == "err" {
                    if let Some(top) = self.err.last() {
                        return top.clone();
                    }
                }
                let local = self.owner_locus().and_then(|l| self.w.consts.get(&(Some(l), id.name.clone())).copied());
                if let Some(init) = local.or_else(|| self.w.consts.get(&(None, id.name.clone())).copied()) {
                    return self.const_value(init, e);
                }
                if self.w.fns.contains(&id.name) || self.w.top.lookup(&id.name).is_some() {
                    // A function used as a value, or a module item: no data.
                    return Deps::new();
                }
                let ty = self.expr_ty(e).map(|t| self.w.flow_type(Some(&t), &format!("`{}`", id.name)));
                let n = self.value(addr(e), ty, format!("`{}`, a name the walk did not resolve", id.name), id.span);
                Deps::from([n])
            }
            Expr::Path(qn) => {
                let segs: Vec<String> = qn.segments.iter().map(|s| s.name.clone()).collect();
                let mangled = self.w.renames.iter().find(|(p, _)| *p == segs).map(|(_, m)| m.clone());
                match mangled.and_then(|m| self.w.consts.get(&(None, m)).copied()) {
                    Some(init) => self.const_value(init, e),
                    // An enum variant, a module item: no data.
                    None => Deps::new(),
                }
            }
            Expr::KwSelf(span) => {
                let ty = self.self_ty.clone().map(|t| self.w.flow_type(Some(&Ty::Named(t)), "`self`"));
                let n = FlowNode::SelfValue;
                if !self.g.nodes.contains_key(&n) {
                    self.node(n.clone(), Some(ty.unwrap_or_else(|| FlowType::Untyped("`self`, which names no locus here".to_string()))), FlowDetail::Plain, *span);
                }
                Deps::from([n])
            }
            Expr::Binary { left, right, .. } | Expr::Approx { left, right, .. } => {
                let mut v = self.expr(left);
                v.extend(self.expr(right));
                if let Expr::Approx { tolerance, .. } = e {
                    v.extend(self.expr(tolerance));
                }
                v
            }
            Expr::Range { lo: left, hi: right, .. } | Expr::Index { receiver: left, index: right, .. } => {
                let mut v = self.expr(left);
                v.extend(self.expr(right));
                v
            }
            Expr::Unary { operand: x, .. } | Expr::Sum(x, _) | Expr::Prod(x, _) | Expr::ArrayRepeat { val: x, .. } | Expr::Path2 { receiver: x, .. } => {
                self.expr(x)
            }
            Expr::Tuple(xs, _) | Expr::Array(xs, _) => {
                let mut v = Deps::new();
                for x in xs {
                    v.extend(self.expr(x));
                }
                v
            }
            Expr::Field { receiver, name, span } => {
                let r = self.expr(receiver);
                let site = self.site(addr(e), READ);
                let n = FlowNode::Read { site };
                if !self.g.nodes.contains_key(&n) {
                    let recv = match receiver.as_ref() {
                        Expr::KwSelf(_) if !self.views.has_expr(receiver) => self.self_ty.clone(),
                        r => match self.expr_ty(r) {
                            Some(Ty::Named(t)) => Some(t),
                            Some(Ty::Projection(_, inner)) => match *inner {
                                Ty::Named(t) => Some(t),
                                _ => None,
                            },
                            _ => None,
                        },
                    };
                    let ty = self.w.flow_type(self.expr_ty(e).as_ref(), &format!("the read of `.{}`", name.name));
                    self.node(n.clone(), Some(ty), FlowDetail::Read { receiver: recv, field: name.name.clone() }, *span);
                }
                self.flow(&r, &n);
                Deps::from([n])
            }
            Expr::Struct { path, inits, span, .. } => self.literal(e, path, inits, *span),
            Expr::Block(b) => self.block(b),
            Expr::If(i) => self.if_stmt(i),
            Expr::Match(m) => self.match_stmt(m),
            Expr::Or { inner, disposition, .. } => {
                let i = self.expr(inner);
                let mut v = self.disposition(disposition, i.clone());
                if !matches!(disposition, OrDisposition::Discard(_)) {
                    v.extend(i);
                }
                v
            }
            Expr::Call { callee, args, span, .. } => self.call(e, callee, args, *span),
        }
    }

    /// An expression another declaration holds (a const's initializer, a
    /// record field's default), walked here under that declaration's
    /// typing.
    fn elsewhere(&mut self, e: &'a Expr) -> Deps {
        let held = self.views;
        if let Some(v) = self.w.views_of.get(&addr(e)) {
            self.views = v;
        }
        let out = self.expr(e);
        self.views = held;
        out
    }

    /// A const read: its initializer is evaluated where it is read; past
    /// the depth bound the value is untyped.
    fn const_value(&mut self, init: &'a Expr, at: &'a Expr) -> Deps {
        let k = (addr(init), self.depth);
        if let Some(d) = self.consts.get(&k) {
            return d.clone();
        }
        if self.depth >= MAX_DEPTH {
            let n = self.value(addr(at), None, format!("a const whose initializer nests deeper than the walk follows ({MAX_DEPTH})"), at.span());
            return Deps::from([n]);
        }
        // A cycle reads nothing new.
        self.consts.insert(k, Deps::new());
        self.depth += 1;
        let v = self.elsewhere(init);
        self.depth -= 1;
        self.consts.insert(k, v.clone());
        v
    }

    /// A struct or locus literal.
    fn literal(&mut self, e: &'a Expr, path: &'a hale_syntax::ast::QualifiedName, inits: &'a [hale_syntax::ast::StructInit], span: Span) -> Deps {
        let segs: Vec<&str> = path.segments.iter().map(|s| s.name.as_str()).collect();
        let name = match self.expr_ty(e) {
            Some(Ty::Named(n)) if self.w.decls.contains_key(n.as_str()) => Some(n),
            _ => self.w.canonical(&segs),
        };
        let decl = name.as_deref().and_then(|n| self.w.decls.get(n));
        let written = match &name {
            Some(n) if decl.is_some() => self.w.display(n),
            _ => segs.join("::"),
        };
        // The checker's type, else the declaration the path names: a
        // literal typed in two contexts with two answers is still a
        // literal of its path's type.
        let named = name.clone().filter(|_| decl.is_some()).map(Ty::Named);
        let checked = self.expr_ty(e);
        let ty = self.w.flow_type(checked.or(named).as_ref(), &format!("the `{written}` literal"));
        let site = self.site(addr(e), VALUE);
        let n = FlowNode::Value { site };
        if !self.g.nodes.contains_key(&n) {
            self.node(n.clone(), Some(ty), FlowDetail::Note(format!("a `{written}` literal")), span);
        }
        if let Some(Decl::Locus(false)) = decl {
            // A locus of the program keeps its params: each is read back
            // through `self.k` by the locus's own code.
            for i in inits {
                let v = self.expr(&i.value);
                let (field, locus) = (i.name.name.clone(), written.clone());
                let st = self.store(addr(i), 0, || format!("the param `{field}` of the `{locus}` the literal builds, read back through `self.{field}`"), i.span);
                self.flow(&v, &st);
            }
            return Deps::from([n]);
        }
        for i in inits {
            let v = self.expr(&i.value);
            self.flow(&v, &n);
        }
        // The defaults a record literal leaves are evaluated here.
        if let Some(Decl::Struct(fields)) = decl {
            let set: Vec<&str> = inits.iter().map(|i| i.name.name.as_str()).collect();
            for f in fields.iter().filter(|f| !set.contains(&f.name.name.as_str())) {
                let Some(d) = &f.default else { continue };
                if self.depth >= MAX_DEPTH {
                    let deep = self.value(addr(d), None, format!("the default of `{written}.{}`, nested deeper than the walk follows ({MAX_DEPTH})", f.name.name), span);
                    self.flow(&Deps::from([deep]), &n);
                    continue;
                }
                self.depth += 1;
                let v = self.elsewhere(d);
                self.depth -= 1;
                self.flow(&v, &n);
            }
        }
        Deps::from([n])
    }

    fn call(&mut self, e: &'a Expr, callee: &'a Expr, args: &'a [Expr], span: Span) -> Deps {
        let call = self.site(addr(e), CALL);
        let resolved = self.callees(e, callee);
        let mut arg_nodes = Deps::new();
        for (i, a) in args.iter().enumerate() {
            let v = self.expr(a);
            let n = self.typed_node(FlowNode::Arg { call, index: i as u32 }, a, &format!("argument {}", i + 1));
            self.flow(&v, &n);
            arg_nodes.insert(n);
        }
        // A method's receiver; a function-typed field read is the callee,
        // not an argument. A computed callee (`pick()(21)`, a local or a
        // field holding a function) is walked once, as any expression: its
        // own calls are sites, and the call's value depends on it too.
        let mut recv_node = None;
        let mut recv_place = None;
        let mut callee_deps = Deps::new();
        let by_value = matches!(self.views.callee(e), Some(CalleeRef::Value));
        match callee {
            // A function-valued field is read, as any field is: the call's
            // value depends on the read (`self.by(n)` reads `Scaler.by`).
            Expr::Field { .. } if by_value => callee_deps = self.expr(callee),
            Expr::Field { receiver, .. } => {
                let v = self.expr(receiver);
                let n = self.typed_node(FlowNode::Receiver { call }, receiver, "the receiver");
                self.flow(&v, &n);
                recv_node = Some(n);
                recv_place = Some(receiver.as_ref());
            }
            // A name is a function the call names, or a value it holds.
            Expr::Ident(_) if by_value => callee_deps = self.expr(callee),
            Expr::Ident(_) | Expr::Path(_) => {}
            computed => callee_deps = self.expr(computed),
        }
        let result = self.typed_node(FlowNode::Result { call }, e, "the call's value");
        self.flow(&callee_deps, &result);
        let entry = self.g.calls.entry(call).or_insert_with(|| (BTreeSet::new(), span));
        entry.0.extend(resolved.iter().cloned());
        // Into the program, the callee's summary carries its arguments; a
        // call outside it or one the walk cannot follow is a value of
        // every argument and the receiver.
        let enters = resolved.iter().all(|c| matches!(c, Callee::Program(_)));
        if !enters {
            let mut ins = arg_nodes.clone();
            ins.extend(recv_node.clone());
            self.flow(&ins, &result);
            // A standard-library method may keep what it is handed in its
            // receiver (`buf.push(x)`): a local receiver is written; one
            // that is no local is a place the walk stops at.
            if let (Some(place), false) = (recv_place, arg_nodes.is_empty()) {
                self.receiver_write(e, place, &arg_nodes);
            }
        }
        Deps::from([result])
    }

    /// The arguments of a method call outside the program are written into
    /// its receiver's place.
    fn receiver_write(&mut self, call: &'a Expr, place: &'a Expr, args: &Deps) {
        let mut root = place;
        while let Expr::Field { receiver, .. } | Expr::Index { receiver, .. } = root {
            root = receiver;
        }
        let text = expr_text(place);
        match root {
            Expr::Ident(id) => match self.binding_of(id.id) {
                Some((_, Bound::Local)) if self.expr_ty(root).is_some_and(|t| self.is_handle(&t)) => {
                    let st = self.store(addr(call), 2, || format!("`{text}`, a locus a local holds, which a method may keep its arguments in, read back elsewhere"), place.span());
                    self.flow(args, &st);
                }
                Some((at, Bound::Local)) => self.bind(at, Bound::Local, args.clone()),
                Some((at, Bound::Param)) => {
                    let st = self.store(addr(call), 2, || format!("`{text}`, which a method may keep its arguments in, the caller's value through a parameter"), place.span());
                    self.flow(args, &st);
                    self.bind(at, Bound::Param, args.clone());
                }
                _ => {
                    let st = self.store(addr(call), 2, || format!("`{text}`, which a method may keep its arguments in, read back elsewhere"), place.span());
                    self.flow(args, &st);
                }
            },
            Expr::KwSelf(_) => {
                let st = self.store(addr(call), 2, || format!("`{text}`, a field of the locus a method may keep its arguments in, read back elsewhere"), place.span());
                self.flow(args, &st);
            }
            // A temporary: what it keeps dies with it.
            _ => {}
        }
    }

    /// Whom a call calls: the checker's resolution, read as the walk
    /// follows it.
    fn callees(&self, e: &'a Expr, callee: &'a Expr) -> Vec<Callee> {
        let w = self.w;
        let program = |n: &str| -> Callee {
            if w.fns.contains(n) {
                Callee::Program(n.to_string())
            } else {
                Callee::Outside(w.display(n))
            }
        };
        let method_name = match callee {
            Expr::Field { name, .. } => Some(name.name.as_str()),
            _ => None,
        };
        match self.views.callee(e) {
            Some(CalleeRef::Fn(n)) => vec![program(n)],
            Some(CalleeRef::HandleFn(n)) => vec![Callee::Outside(w.display(n))],
            Some(CalleeRef::Method { owner, name }) => vec![program(&format!("{owner}::{name}"))],
            // Through an interface: the methods of the program's loci the
            // checker admits as conforming to the receiver's interface (a
            // locus declaring the name but not the rest of the interface
            // cannot serve the call); a receiver whose interface the walk
            // cannot name reads every locus declaring the name.
            Some(CalleeRef::Dispatch(m)) => {
                let all = w.methods.get(m).cloned().unwrap_or_default();
                let iface = match callee {
                    Expr::Field { receiver, .. } => match self.expr_ty(receiver) {
                        Some(Ty::Named(n)) if matches!(w.top.lookup(&n), Some(TopSymbol::Interface(_))) => Some(n),
                        _ => None,
                    },
                    _ => None,
                };
                let served: Vec<String> = match &iface {
                    Some(i) => {
                        let loci: Vec<&str> = all.iter().filter_map(|f| f.rsplit_once("::").map(|(l, _)| l)).collect();
                        let admitted = crate::check::interface_admits(w.top, i, loci);
                        all.iter().filter(|f| f.rsplit_once("::").is_some_and(|(l, _)| admitted.contains(l))).cloned().collect()
                    }
                    None => all,
                };
                if served.is_empty() {
                    vec![Callee::Unknown(format!("`.{m}()` through an interface no locus of the program serves"))]
                } else {
                    served.into_iter().map(Callee::Program).collect()
                }
            }
            Some(CalleeRef::FormOp(owner)) => vec![Callee::Outside(format!("{}.{}", w.display(owner), method_name.unwrap_or("?")))],
            Some(CalleeRef::Ctor) => vec![Callee::Outside(callee_text(callee))],
            Some(CalleeRef::Std(p)) => vec![Callee::Outside(p.join("::"))],
            Some(CalleeRef::Bounded) => vec![Callee::Outside(callee_text(callee))],
            Some(CalleeRef::Value) => vec![Callee::Unknown(format!("`{}` is a function value, whose target is not knowable statically", callee_text(callee)))],
            Some(CalleeRef::Unknown) | None => match callee {
                // A member of a value no locus or interface types — a
                // string's, a list's, a record's — is a builtin's.
                Expr::Field { receiver, name, .. } => match self.expr_ty(receiver) {
                    Some(t) if builtin_receiver(w, &t) => vec![Callee::Outside(format!("{}.{}", t.display(), name.name))],
                    Some(Ty::Unknown) | None => vec![Callee::Unknown(format!("`.{}()` on a receiver the checker did not type", name.name))],
                    Some(t) => vec![Callee::Unknown(format!("`.{}()` on a `{}`, which the checker did not resolve", name.name, t.display()))],
                },
                Expr::Ident(id) if w.fns.contains(&id.name) => vec![Callee::Program(id.name.clone())],
                Expr::Path(qn) => {
                    let segs: Vec<String> = qn.segments.iter().map(|s| s.name.clone()).collect();
                    match w.renames.iter().find(|(p, _)| *p == segs).map(|(_, m)| m.clone()) {
                        Some(m) if w.fns.contains(&m) => vec![Callee::Program(m)],
                        _ if segs.first().map(String::as_str) == Some("std") => vec![Callee::Outside(segs.join("::"))],
                        _ => vec![Callee::Unknown(format!("`{}`, which the checker did not resolve", segs.join("::")))],
                    }
                }
                _ => vec![Callee::Unknown(format!("`{}`, which the checker did not resolve", callee_text(callee)))],
            },
        }
    }

    /// Whether a value of type `t` is a handle: a locus's (the program's
    /// or the standard library's) or an interface's, which shares the
    /// locus's state with every other holder.
    fn is_handle(&self, t: &Ty) -> bool {
        let t = match t {
            Ty::Projection(_, inner) => inner.as_ref(),
            t => t,
        };
        match t {
            Ty::Named(n) => {
                matches!(self.w.decls.get(n.as_str()), Some(Decl::Locus(_)))
                    || matches!(self.w.top.lookup(n), Some(TopSymbol::Locus(_) | TopSymbol::Interface(_)))
                    || self.w.typed.monomorphs().named(n).is_some_and(|m| matches!(m.kind, crate::typed_bodies::TemplateKind::Locus))
            }
            _ => false,
        }
    }

    fn owner_locus(&self) -> Option<String> {
        match &self.g.owner {
            Owner::Fn(f) => f.rsplit_once("::").map(|(l, _)| l.to_string()),
            Owner::Locus(l) => Some(l.clone()),
        }
    }
}

/// The named types a type mentions at its own level — a tuple's, an
/// array's or a fallible's parts, never a named type's definition — into
/// `out`; `false` when a part is untyped.
fn names_in(t: &Ty, out: &mut BTreeSet<String>) -> bool {
    match t {
        Ty::Prim(_) | Ty::Unit | Ty::Function { .. } => true,
        Ty::Unknown => false,
        Ty::Named(n) => {
            out.insert(n.clone());
            true
        }
        Ty::Projection(_, inner) => names_in(inner, out),
        Ty::Array(e, _) | Ty::Bounded(e, _) => names_in(e, out),
        Ty::Tuple(ts) => ts.iter().fold(true, |ok, t| names_in(t, out) && ok),
        Ty::Cell { elem, .. } => names_in(elem, out),
        Ty::Fallible { success, payload } => names_in(success, out) & names_in(payload, out),
    }
}

/// Whether a method on a value of type `t` is a builtin's: a primitive,
/// a list, a tuple, a record or an enum, anything but a locus or an
/// interface of the program.
fn builtin_receiver(w: &World<'_>, t: &Ty) -> bool {
    match t {
        Ty::Unknown => false,
        Ty::Named(n) => !matches!(w.top.lookup(n), Some(TopSymbol::Locus(_) | TopSymbol::Interface(_))) || matches!(w.decls.get(n.as_str()), Some(Decl::Locus(true))),
        Ty::Projection(_, inner) => builtin_receiver(w, inner),
        _ => true,
    }
}

/// `self.a.b` or `x.a[…]` as text.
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

/// An expression as short text, for a row's note.
fn expr_text(e: &Expr) -> String {
    match e {
        Expr::Ident(id) => id.name.clone(),
        Expr::KwSelf(_) => "self".to_string(),
        Expr::Path(qn) => qn.segments.iter().map(|s| s.name.as_str()).collect::<Vec<_>>().join("::"),
        Expr::Field { receiver, name, .. } => format!("{}.{}", expr_text(receiver), name.name),
        Expr::Index { receiver, .. } => format!("{}[…]", expr_text(receiver)),
        Expr::Call { callee, .. } => format!("{}(…)", expr_text(callee)),
        _ => "…".to_string(),
    }
}

fn callee_text(e: &Expr) -> String {
    expr_text(e)
}

fn subject_text(e: &Expr) -> String {
    expr_text(e)
}

/// One owned root and how it is walked.
enum RootKind<'a> {
    /// A function's: its params bind `Param(i)`, their defaults flow into
    /// them, its body's tail is its return.
    Fn(&'a [Param], &'a Block),
    /// A locus param's default: its value is the param, read back through
    /// `self.k`.
    LocusDefault(String, &'a Expr),
    /// A failure handler: its params are the payload the runtime hands it.
    Failure(&'a [Param], &'a Block),
    /// An expression whose value goes nowhere (a closure assertion, a birth
    /// check, a subscription's key): its calls are still sites.
    Discard(&'a Expr),
}

/// Every data-dependence graph the programs' declarations hold, one per
/// owner, in program and item order. `programs` is the bundle's, keyed as
/// the typed bodies' `views` are; `snapshot` resolves a use to its binding.
pub fn flow_graphs<'a>(
    programs: &BTreeMap<String, &'a Program>,
    renames: &'a [(Vec<String>, String)],
    snapshot: &'a crate::snapshot::Snapshot,
    typed: &'a TypedBodies,
    top: &'a crate::resolve::TopScope,
) -> Vec<Graph> {
    let mut decls: BTreeMap<&str, Decl<'a>> = BTreeMap::new();
    let stdlib: Vec<&'a Program> = crate::stdlib_bodies::program().into_iter().collect();
    for (p, std) in stdlib.iter().map(|p| (*p, true)).chain(programs.values().map(|p| (*p, false))) {
        for d in p.items.iter() {
            match d {
                TopDecl::Locus(l) => {
                    decls.insert(l.name.name.as_str(), Decl::Locus(std || is_stdlib_pos(l.name.span.start.as_usize() as u32)));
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
    let mut fns: BTreeSet<String> = BTreeSet::new();
    let mut methods: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut consts: BTreeMap<(Option<String>, String), &'a Expr> = BTreeMap::new();
    let mut local_const_tys: BTreeMap<(String, String), Ty> = BTreeMap::new();
    for p in programs.values() {
        for d in p.items.iter() {
            match d {
                TopDecl::Fn(f) if !is_stdlib_pos(f.name.span.start.as_usize() as u32) => {
                    fns.insert(f.name.name.clone());
                }
                TopDecl::Const(c) => {
                    consts.insert((None, c.name.name.clone()), &c.value);
                }
                TopDecl::Locus(l) => {
                    let std = is_stdlib_pos(l.name.span.start.as_usize() as u32);
                    for m in &l.members {
                        match m {
                            LocusMember::Fn(f) if !std => {
                                let full = format!("{}::{}", l.name.name, f.name.name);
                                fns.insert(full.clone());
                                methods.entry(f.name.name.clone()).or_default().push(full);
                            }
                            LocusMember::Const(c) => {
                                consts.insert((Some(l.name.name.clone()), c.name.name.clone()), &c.value);
                                if let hale_syntax::ast::TypeExpr::Named { path, .. } = &c.ty {
                                    let segs: Vec<&str> = path.segments.iter().map(|s| s.name.as_str()).collect();
                                    if let [one] = segs.as_slice() {
                                        local_const_tys.insert((l.name.name.clone(), c.name.name.clone()), Ty::Named(one.to_string()));
                                    }
                                }
                            }
                            _ => {}
                        }
                    }
                }
                _ => {}
            }
        }
    }
    let mut views_of: HashMap<usize, &'a ViewTypes> = HashMap::new();
    for (pk, p) in programs {
        let Some(views) = typed.views().get(pk) else { continue };
        for (ix, d) in p.items.iter().enumerate() {
            let Some(v) = views.get(ix) else { continue };
            let v: &'a ViewTypes = v;
            let defaults = |fields: &'a [StructField], views_of: &mut HashMap<usize, &'a ViewTypes>| {
                for f in fields {
                    if let Some(e) = &f.default {
                        views_of.insert(addr(e), v);
                    }
                }
            };
            match d {
                TopDecl::Const(c) => {
                    views_of.insert(addr(&c.value), v);
                }
                TopDecl::Type(t) => {
                    if let TypeDeclBody::Struct(fields) = &t.body {
                        defaults(fields, &mut views_of);
                    }
                }
                TopDecl::Locus(l) => {
                    for m in &l.members {
                        match m {
                            LocusMember::Const(c) => {
                                views_of.insert(addr(&c.value), v);
                            }
                            LocusMember::Type(t) => {
                                if let TypeDeclBody::Struct(fields) = &t.body {
                                    defaults(fields, &mut views_of);
                                }
                            }
                            _ => {}
                        }
                    }
                }
                _ => {}
            }
        }
    }
    let mut generic_types: BTreeMap<&'a str, &'a hale_syntax::ast::TypeDecl> = BTreeMap::new();
    let mut type_by_id: BTreeMap<u32, &'a hale_syntax::ast::TypeDecl> = BTreeMap::new();
    for p in stdlib.iter().copied().chain(programs.values().copied()) {
        for d in p.items.iter() {
            if let TopDecl::Type(t) = d {
                type_by_id.insert(t.id.0, t);
                if !t.generics.is_empty() {
                    generic_types.insert(t.name.name.as_str(), t);
                }
            }
        }
    }
    let w = World {
        generic_types,
        type_by_id,
        snapshot,
        typed,
        top,
        renames,
        decls,
        fns,
        methods,
        consts,
        local_const_tys,
        views_of,
        demangler: crate::stdlib_bodies::Demangler::new(renames),
        holds: std::cell::RefCell::new(HashMap::new()),
    };
    let none = ViewTypes::default();
    let mut out = Vec::new();
    for (pk, p) in programs {
        let views = typed.views().get(pk);
        for (ix, d) in p.items.iter().enumerate() {
            let v: &ViewTypes = views.and_then(|vs| vs.get(ix)).map_or(&none, |v| &**v);
            match d {
                TopDecl::Fn(f) => {
                    if is_stdlib_pos(f.name.span.start.as_usize() as u32) {
                        continue;
                    }
                    out.push(walk_owner(&w, v, Owner::Fn(f.name.name.clone()), None, &[RootKind::Fn(&f.params, &f.body)]));
                }
                TopDecl::Locus(l) => {
                    if is_stdlib_pos(l.name.span.start.as_usize() as u32) {
                        continue;
                    }
                    walk_locus(&w, v, l, &mut out);
                }
                _ => {}
            }
        }
    }
    out
}

/// A locus's owners: each function's graph, and the locus's own for the
/// roots no function owns.
fn walk_locus<'a>(w: &World<'a>, v: &'a ViewTypes, l: &'a LocusDecl, out: &mut Vec<Graph>) {
    let name = l.name.name.clone();
    let mut own: Vec<RootKind<'a>> = Vec::new();
    for m in &l.members {
        match m {
            LocusMember::Params(pb) => {
                for prm in &pb.params {
                    if let ParamInit::Value(e) = &prm.init {
                        own.push(RootKind::LocusDefault(prm.name.name.clone(), e));
                    }
                }
            }
            LocusMember::Lifecycle(lc) => {
                let f = format!("{name}::{}", hook_name(&lc.kind));
                out.push(walk_owner(w, v, Owner::Fn(f), Some(name.clone()), &[RootKind::Fn(&lc.params, &lc.body)]));
            }
            LocusMember::Fn(f) => {
                let full = format!("{name}::{}", f.name.name);
                out.push(walk_owner(w, v, Owner::Fn(full), Some(name.clone()), &[RootKind::Fn(&f.params, &f.body)]));
            }
            LocusMember::Failure(fd) => own.push(RootKind::Failure(&fd.params, &fd.body)),
            LocusMember::Closure(c) => {
                if let Some(a) = &c.assertion {
                    own.push(RootKind::Discard(&a.left));
                    own.push(RootKind::Discard(&a.right));
                    own.push(RootKind::Discard(&a.tolerance));
                }
            }
            LocusMember::BirthCheck(bc) => own.push(RootKind::Discard(&bc.cond)),
            LocusMember::Bus(b) => {
                for mem in &b.members {
                    if let hale_syntax::ast::BusMember::Subscribe { key_filter: Some(hale_syntax::ast::KeyFilter::Specific { expr, .. }), .. } = mem {
                        own.push(RootKind::Discard(expr));
                    }
                }
            }
            // A const is evaluated where it is read, a record type's
            // default where a literal leaves it.
            LocusMember::Const(_) | LocusMember::Type(_) => {}
            LocusMember::Contract(_)
            | LocusMember::Capacity(_)
            | LocusMember::Bindings(_)
            | LocusMember::Placement(_)
            | LocusMember::Topology(_)
            | LocusMember::Claims(_)
            | LocusMember::Seam(_) => {}
        }
    }
    if !own.is_empty() {
        out.push(walk_owner(w, v, Owner::Locus(name.clone()), Some(name), &own));
    }
}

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

/// Walk one owner's roots to a fixpoint: a local is the union of every
/// value written to it, so a pass that grows one walks again.
fn walk_owner<'a>(w: &World<'a>, views: &'a ViewTypes, owner: Owner, self_ty: Option<String>, roots: &[RootKind<'a>]) -> Graph {
    let mut b = Body {
        w,
        views,
        self_ty,
        g: Graph { owner, nodes: BTreeMap::new(), calls: BTreeMap::new(), edges: BTreeSet::new() },
        sites: HashMap::new(),
        counters: [0; 4],
        bindings: HashMap::new(),
        changed: false,
        err: Vec::new(),
        consts: HashMap::new(),
        depth: 0,
    };
    loop {
        b.changed = false;
        b.consts.clear();
        for r in roots {
            walk_root(&mut b, r);
        }
        if !b.changed {
            break;
        }
    }
    b.g
}

fn walk_root<'a>(b: &mut Body<'a, '_>, r: &RootKind<'a>) {
    match r {
        RootKind::Fn(params, body) => {
            for (i, prm) in params.iter().enumerate() {
                let n = FlowNode::Param(i as u32);
                if !b.g.nodes.contains_key(&n) {
                    let ty = b.w.flow_type(Some(b.views.binding(&prm.name)).filter(|t| !matches!(t, Ty::Unknown)), &format!("the parameter `{}`", prm.name.name));
                    b.node(n.clone(), Some(ty), FlowDetail::Plain, prm.span);
                }
                b.bind(key(prm.span), Bound::Param, Deps::from([n.clone()]));
                b.bind(key(prm.name.span), Bound::Param, Deps::from([n.clone()]));
                // A default a call leaves is the parameter's value: it reads
                // only constants and the module's items, so it is the same
                // value wherever it is evaluated.
                if let Some(d) = &prm.default {
                    let v = b.expr(d);
                    b.flow(&v, &n);
                }
            }
            b.node(FlowNode::Ret, None, FlowDetail::Plain, body.span);
            let v = b.block(body);
            b.flow(&v, &FlowNode::Ret);
        }
        RootKind::LocusDefault(param, e) => {
            let v = b.expr(e);
            let locus = b.owner_locus().unwrap_or_default();
            let p = param.clone();
            let st = b.store(addr(*e), 3, || format!("the default of `{locus}.{p}`, read back through `self.{p}`"), e.span());
            b.flow(&v, &st);
        }
        RootKind::Failure(params, body) => {
            b.node(FlowNode::Ret, None, FlowDetail::Plain, body.span);
            for prm in params.iter() {
                let ty = b.w.flow_type(Some(b.views.binding(&prm.name)).filter(|t| !matches!(t, Ty::Unknown)), &format!("the failure payload `{}`", prm.name.name));
                let n = b.value(addr(prm), Some(ty), format!("the failure payload `{}`", prm.name.name), prm.span);
                b.bind(key(prm.span), Bound::Local, Deps::from([n.clone()]));
                b.bind(key(prm.name.span), Bound::Local, Deps::from([n.clone()]));
                if let Some(d) = &prm.default {
                    let v = b.expr(d);
                    b.flow(&v, &n);
                }
            }
            let _ = b.block(body);
        }
        RootKind::Discard(e) => {
            let _ = b.expr(e);
        }
    }
}

/// The model's data-dependence rows, indexed for the walk across calls.
pub struct FlowIndex<'m> {
    /// Each node's row.
    nodes: BTreeMap<(EntityRef, &'m FlowNode), &'m hale_model::FlowNodeRow>,
    /// Each node's successors within its owner.
    succ: BTreeMap<(EntityRef, &'m FlowNode), Vec<&'m FlowNode>>,
    /// Each call site's callees.
    callees: BTreeMap<(EntityRef, u32), Vec<&'m FlowCallee>>,
    /// The call sites that call each function.
    callers: BTreeMap<FunctionId, Vec<(EntityRef, u32)>>,
    /// The functions with a graph, in id order, with their inputs.
    functions: Vec<(FunctionId, Vec<&'m FlowNode>)>,
}

/// What one function hands on (F.69, GH #2226): for each of its inputs (a
/// parameter, `self`), whether its value reaches the function's return, and
/// which of its own call sites' arguments it reaches — within the function
/// and across the calls it makes, by their callees' summaries.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Summary {
    /// The inputs whose value reaches the return.
    pub to_ret: BTreeSet<FlowNode>,
    /// The arguments and receivers of this function's call sites each
    /// input reaches.
    pub to_args: BTreeMap<FlowNode, BTreeSet<FlowNode>>,
}

/// How the walk reached a node (F.69, GH #2226).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Step {
    /// A source: where the walk starts.
    Origin,
    /// A dependence within the owner, from the node named.
    Edge(EntityRef, FlowNode),
    /// A call's value from one of its arguments, through the callee's
    /// summary (the argument reaches the callee's return).
    Through(EntityRef, FlowNode),
    /// A callee's input, from the call's argument or receiver named.
    Enter(EntityRef, FlowNode),
    /// A call's value, from the callee's return, which a source within
    /// the callee reaches whoever calls it.
    Return(EntityRef),
}

/// Whether a node is reached from a source within its own call (`Up`: its
/// owner's return hands it to every caller) or only through an input a
/// caller handed it (`Down`: it goes back through that caller's summary
/// alone).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Mode {
    Down,
    Up,
}

/// Every node the walk reaches from a set of sources, with how.
#[derive(Debug, Clone, Default)]
pub struct Reach {
    pub reached: BTreeMap<(EntityRef, FlowNode), (Mode, Step)>,
}

impl Reach {
    /// The nodes from a source to `at`, source first.
    pub fn path(&self, at: &(EntityRef, FlowNode)) -> Vec<(EntityRef, FlowNode)> {
        let mut out = vec![at.clone()];
        let mut cur = at.clone();
        let mut guard = self.reached.len() + 1;
        while let Some((_, step)) = self.reached.get(&cur) {
            let prev = match step {
                Step::Origin => break,
                Step::Edge(o, n) | Step::Through(o, n) | Step::Enter(o, n) => (*o, n.clone()),
                Step::Return(o) => (*o, FlowNode::Ret),
            };
            out.push(prev.clone());
            cur = prev;
            guard -= 1;
            if guard == 0 {
                break;
            }
        }
        out.reverse();
        out
    }
}

impl<'m> FlowIndex<'m> {
    pub fn new(m: &'m hale_model::ApplicationModel) -> Self {
        let r = &m.relations;
        let mut nodes = BTreeMap::new();
        let mut functions: BTreeMap<FunctionId, Vec<&FlowNode>> = BTreeMap::new();
        for n in &r.flow_nodes {
            nodes.insert((n.owner, &n.node), n);
            if let EntityRef::Function(f) = n.owner {
                let inputs = functions.entry(f).or_default();
                if matches!(n.node, FlowNode::Param(_) | FlowNode::SelfValue) {
                    inputs.push(&n.node);
                }
            }
        }
        let mut succ: BTreeMap<(EntityRef, &FlowNode), Vec<&FlowNode>> = BTreeMap::new();
        for e in &r.flow_edges {
            succ.entry((e.owner, &e.from)).or_default().push(&e.to);
        }
        let mut callees: BTreeMap<(EntityRef, u32), Vec<&FlowCallee>> = BTreeMap::new();
        let mut callers: BTreeMap<FunctionId, Vec<(EntityRef, u32)>> = BTreeMap::new();
        for c in &r.flow_calls {
            callees.entry((c.owner, c.call)).or_default().push(&c.callee);
            if let FlowCallee::Function(f) = c.callee {
                callers.entry(f).or_default().push((c.owner, c.call));
            }
        }
        FlowIndex { nodes, succ, callees, callers, functions: functions.into_iter().collect() }
    }

    /// A node's row.
    pub fn node(&self, owner: EntityRef, n: &FlowNode) -> Option<&'m hale_model::FlowNodeRow> {
        self.nodes.get(&(owner, n)).copied()
    }

    /// The callees of a call site.
    pub fn callees(&self, owner: EntityRef, call: u32) -> &[&'m FlowCallee] {
        self.callees.get(&(owner, call)).map_or(&[], |v| v.as_slice())
    }

    /// The input of a callee an argument or a receiver is: `Arg { index }`
    /// is `Param(index)`, a receiver is `self`.
    fn input_of(n: &FlowNode) -> Option<(u32, FlowNode)> {
        match n {
            FlowNode::Arg { call, index } => Some((*call, FlowNode::Param(*index))),
            FlowNode::Receiver { call } => Some((*call, FlowNode::SelfValue)),
            _ => None,
        }
    }

    /// Every function's summary, to the least fixpoint: a callee's
    /// summary is what a call to it carries from an argument to its value.
    pub fn summaries(&self) -> BTreeMap<FunctionId, Summary> {
        self.summaries_within(&BTreeSet::new())
    }

    /// [`Self::summaries`] in a world that leaves `outside` out: a call
    /// is carried through no callee of it, so an implementation only a
    /// host declares never makes an imported function return what it is
    /// handed (GH #2255).
    pub fn summaries_within(&self, outside: &BTreeSet<FunctionId>) -> BTreeMap<FunctionId, Summary> {
        let mut sums: BTreeMap<FunctionId, Summary> = self.functions.iter().map(|(f, _)| (*f, Summary::default())).collect();
        loop {
            let mut changed = false;
            for (f, inputs) in &self.functions {
                let owner = EntityRef::Function(*f);
                let mut next = Summary::default();
                for input in inputs.iter().copied() {
                    let mut seen: BTreeSet<&FlowNode> = BTreeSet::from([input]);
                    let mut work = vec![input];
                    let mut args = BTreeSet::new();
                    while let Some(n) = work.pop() {
                        if *n == FlowNode::Ret {
                            next.to_ret.insert(input.clone());
                        }
                        let step = |to: &'m FlowNode, seen: &mut BTreeSet<&'m FlowNode>, work: &mut Vec<&'m FlowNode>| {
                            if seen.insert(to) {
                                work.push(to);
                            }
                        };
                        for to in self.succ.get(&(owner, n)).into_iter().flatten() {
                            step(to, &mut seen, &mut work);
                        }
                        if let Some((call, at)) = Self::input_of(n) {
                            args.insert(n.clone());
                            let through = self.callees(owner, call).iter().any(|c| match c {
                                FlowCallee::Function(g) => !outside.contains(g) && sums.get(g).is_some_and(|s| s.to_ret.contains(&at)),
                                _ => false,
                            });
                            if through {
                                if let Some(row) = self.nodes.get(&(owner, &FlowNode::Result { call })) {
                                    step(&row.node, &mut seen, &mut work);
                                }
                            }
                        }
                    }
                    if !args.is_empty() {
                        next.to_args.insert(input.clone(), args);
                    }
                }
                let held = sums.get_mut(f).expect("every function has a summary");
                if *held != next {
                    changed |= held.to_ret != next.to_ret;
                    *held = next;
                }
            }
            if !changed {
                break;
            }
        }
        sums
    }

    /// Every node the values of `sources` reach: within an owner along its
    /// edges; from an argument into the callee's input and, through the
    /// callee's summary, to the call's value; from a return a source of the
    /// callee's own reaches, to every call's value.
    pub fn reach(&self, sums: &BTreeMap<FunctionId, Summary>, sources: impl IntoIterator<Item = (EntityRef, FlowNode)>) -> Reach {
        self.reach_within(sums, sources, &BTreeSet::new())
    }

    /// [`Self::reach`], never crossing into or out of a declaration of
    /// `outside`: the functions and loci outside the world a law is judged
    /// in (an imported main's law dispatches over its own seeds'
    /// implementations alone, GH #2255, and a host's call of one of its
    /// functions — a locus's param default included — is no caller there).
    pub fn reach_within(
        &self,
        sums: &BTreeMap<FunctionId, Summary>,
        sources: impl IntoIterator<Item = (EntityRef, FlowNode)>,
        outside: &BTreeSet<EntityRef>,
    ) -> Reach {
        let mut reach = Reach::default();
        let mut work: Vec<(EntityRef, FlowNode, Mode)> = Vec::new();
        let visit = |reach: &mut Reach, work: &mut Vec<(EntityRef, FlowNode, Mode)>, at: (EntityRef, FlowNode), mode: Mode, step: Step| {
            let better = match reach.reached.get(&at) {
                None => true,
                Some((held, _)) => *held < mode,
            };
            if better {
                reach.reached.insert(at.clone(), (mode, step));
                work.push((at.0, at.1, mode));
            }
        };
        for s in sources {
            visit(&mut reach, &mut work, s, Mode::Up, Step::Origin);
        }
        while let Some((owner, n, mode)) = work.pop() {
            if reach.reached.get(&(owner, n.clone())).is_some_and(|(m, _)| *m > mode) {
                continue;
            }
            for to in self.succ.get(&(owner, &n)).into_iter().flatten() {
                visit(&mut reach, &mut work, (owner, (*to).clone()), mode, Step::Edge(owner, n.clone()));
            }
            if let Some((call, input)) = Self::input_of(&n) {
                for c in self.callees(owner, call) {
                    let FlowCallee::Function(g) = c else { continue };
                    if outside.contains(&EntityRef::Function(*g)) {
                        continue;
                    }
                    let callee = EntityRef::Function(*g);
                    if sums.get(g).is_some_and(|s| s.to_ret.contains(&input)) {
                        visit(&mut reach, &mut work, (owner, FlowNode::Result { call }), mode, Step::Through(owner, n.clone()));
                    }
                    if self.nodes.contains_key(&(callee, &input)) {
                        visit(&mut reach, &mut work, (callee, input.clone()), Mode::Down, Step::Enter(owner, n.clone()));
                    }
                }
            }
            if let (FlowNode::Ret, Mode::Up, EntityRef::Function(g)) = (&n, mode, owner) {
                for (caller, call) in self.callers.get(&g).into_iter().flatten() {
                    if outside.contains(caller) {
                        continue;
                    }
                    visit(&mut reach, &mut work, (*caller, FlowNode::Result { call: *call }), Mode::Up, Step::Return(owner));
                }
            }
        }
        reach
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lvalue_text_reads_as_written() {
        let f = |n: &str| LValueSeg::Field(hale_syntax::ast::Ident::new(n.to_string(), Span::new(0, 0)));
        assert_eq!(lvalue_text("self", &[f("a"), f("b")]), "self.a.b");
        assert_eq!(lvalue_text("x", &[]), "x");
    }
}
