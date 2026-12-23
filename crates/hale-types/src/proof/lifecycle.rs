//! Ordered observations of a single, explicit run hook. Source order
//! comes from statements. Each invocation must agree with the checked
//! declaration, the receiver and the exact site in the calls relation.
use super::state::{records, Sites};
use crate::{
    placement::SiteUniverse,
    typed_bodies::{AccessKind, TypedBodies, TypedBody, READ_BINDING},
};
use hale_model::{
    proof::lifecycle::{Barrier, Reply, Step, Trace, Value},
    ApplicationModel, Call, DispatchKind, FunctionId, FunctionKind, ProvenanceId,
};
use hale_syntax::{ast::*, Span};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, PartialEq, Eq)]
enum Shape {
    Int,
    Record(String),
}

type Checked<T> = Result<T, Barrier>;

fn int(e: &Expr) -> Option<i64> {
    match e {
        Expr::Literal(Literal::Int(n), _) => Some(*n),
        Expr::Unary {
            op: UnaryOp::Neg,
            operand,
            ..
        } => match &**operand {
            Expr::Literal(Literal::Int(n), _) => Some(n.wrapping_neg()),
            _ => None,
        },
        _ => None,
    }
}

// This shape has no nested call, assignment, default or control flow.
// An assertion still cuts the interval even when its arguments are pure.
fn simple(e: &Expr) -> bool {
    match e {
        Expr::Literal(..) | Expr::Ident(_) | Expr::KwSelf(_) => true,
        Expr::Field { receiver, .. } => simple(receiver),
        Expr::Unary { operand, .. } => simple(operand),
        Expr::Binary { left, right, .. } => simple(left) && simple(right),
        _ => false,
    }
}

fn param<'a>(owner: &'a LocusDecl, field: &str) -> Checked<&'a ParamDecl> {
    let mut candidates = owner
        .members
        .iter()
        .filter_map(|m| match m {
            LocusMember::Params(b) => Some(b.params.iter()),
            _ => None,
        })
        .flatten()
        .filter(|p| p.name.name == field);
    let p = candidates.next().ok_or(Barrier::Unresolved)?;
    if candidates.next().is_some() || p.serve.is_some() {
        return Err(Barrier::Alias);
    }
    Ok(p)
}

struct World<'a> {
    sites: Sites<'a>,
    loci: BTreeMap<&'a str, Vec<&'a LocusDecl>>,
    methods: BTreeMap<FunctionId, (&'a LocusDecl, &'a FnDecl)>,
    typed: &'a TypedBodies,
    origins: BTreeMap<(FunctionId, ProvenanceId), Option<&'a Call>>,
    origin: &'a dyn Fn(Span) -> Option<ProvenanceId>,
}

struct Run<'a> {
    world: &'a World<'a>,
    from: FunctionId,
    owner: &'a LocusDecl,
    body: &'a TypedBody,
    locals: BTreeMap<String, (u32, Shape)>,
    slots: BTreeSet<u32>,
    seen: BTreeSet<u32>,
}

impl<'a> Run<'a> {
    fn access(&self, owner: &LocusDecl, name: &Ident, span: Span, kind: AccessKind) -> Checked<()> {
        let mut rows = self.body.param_accesses.iter().filter(|a| {
            a.span == span
                && a.kind == kind
                && a.param == name.name
                && a.evaluation.is_empty()
                && a.specialization.is_empty()
        });
        let row = rows.next().ok_or(Barrier::Unresolved)?;
        if rows.next().is_some()
            || owner.id.is_none()
            || row.receiver.universe != SiteUniverse::User
            || row.receiver.decl.0 != owner.id.0
            || !row
                .reader
                .is_some_and(|r| r.universe == SiteUniverse::User && r.decl.0 == self.owner.id.0)
        {
            return Err(Barrier::Unresolved);
        }
        Ok(())
    }

    fn receiver(&self, expr: &Expr, expected: &LocusDecl) -> Checked<Vec<String>> {
        let mut fields = vec![];
        let mut e = expr;
        while let Expr::Field {
            receiver,
            name,
            span,
        } = e
        {
            fields.push((name, *span));
            e = receiver;
        }
        if !matches!(e, Expr::KwSelf(_)) {
            return Err(Barrier::Alias);
        }
        let mut path = Vec::new();
        let mut owner = self.owner;
        for (name, span) in fields.into_iter().rev() {
            self.access(owner, name, span, AccessKind::Read)?;
            let p = param(owner, &name.name)?;
            let Some(TypeExpr::Named {
                path: ty,
                generic_args,
                ..
            }) = &p.ty
            else {
                return Err(Barrier::Alias);
            };
            let key = self.world.sites.resolve(ty).ok_or(Barrier::Unresolved)?;
            let Some([child]) = self.world.loci.get(key).map(Vec::as_slice) else {
                return Err(Barrier::Unresolved);
            };
            if !generic_args.is_empty() || !child.generics.is_empty() {
                return Err(Barrier::Unsupported);
            }
            owner = child;
            path.push(name.name.clone());
        }
        if !std::ptr::eq(owner, expected) {
            return Err(Barrier::Unresolved);
        }
        Ok(path)
    }

    fn shape(&self, owner: &LocusDecl, ty: &TypeExpr) -> Checked<Shape> {
        match ty {
            TypeExpr::Primitive(PrimType::Int, _) => Ok(Shape::Int),
            TypeExpr::Named {
                path, generic_args, ..
            } if generic_args.is_empty() => {
                let decl =
                    records::layout(&self.world.sites, owner, path).map_err(|_| Barrier::Alias)?;
                Ok(Shape::Record(decl.name.name.clone()))
            }
            _ => Err(Barrier::Unsupported),
        }
    }

    fn scalar(&self, e: &Expr) -> Checked<(Value, Shape)> {
        if let Some(n) = int(e) {
            return Ok((Value::Int(n), Shape::Int));
        }
        let Expr::Ident(x) = e else {
            return Err(Barrier::Unsupported);
        };
        let Some((slot, ty)) = self.locals.get(&x.name) else {
            return Err(Barrier::Alias);
        };
        if x.id.is_none() || self.world.typed.reads(x.id, &[]) != Some(READ_BINDING) {
            return Err(Barrier::Unresolved);
        }
        Ok((Value::Local(*slot), ty.clone()))
    }

    fn value(&self, e: &Expr) -> Checked<(Value, Shape)> {
        let Expr::Struct { path, inits, .. } = e else {
            if matches!(e, Expr::KwSelf(_) | Expr::Field { .. }) {
                return Err(Barrier::Alias);
            }
            return self.scalar(e);
        };
        let ty =
            records::layout(&self.world.sites, self.owner, path).map_err(|_| Barrier::Alias)?;
        let TypeDeclBody::Struct(def) = &ty.body else {
            return Err(Barrier::Unresolved);
        };
        // No omitted fields. An omitted default may itself execute calls.
        let mut names: BTreeSet<_> = def.iter().map(|f| &f.name.name).collect();
        let mut fields = vec![];
        for init in inits {
            if !names.remove(&init.name.name) {
                return Err(Barrier::Unresolved);
            }
            let (value, Shape::Int) = self.scalar(&init.value)? else {
                return Err(Barrier::Alias);
            };
            fields.push((init.name.name.clone(), value));
        }
        if !names.is_empty() {
            return Err(Barrier::Unsupported);
        }
        let name = ty.name.name.clone();
        Ok((
            Value::Record {
                name: name.clone(),
                fields,
            },
            Shape::Record(name),
        ))
    }

    fn argument(&self, e: &Expr, owner: &LocusDecl, expected: &TypeExpr) -> Checked<Value> {
        let (v, shape) = self.value(e)?;
        if self.shape(owner, expected)? != shape {
            return Err(Barrier::Unresolved);
        }
        Ok(v)
    }

    fn invoke(&mut self, e: &Expr, reply: Reply) -> Checked<Step> {
        let (inner, fallback) = match e {
            Expr::Or {
                inner,
                disposition: OrDisposition::Substitute(v),
                ..
            } => (&**inner, Some(&**v)),
            _ => (e, None),
        };
        let Expr::Call {
            callee,
            args,
            span,
            id,
        } = inner
        else {
            return Err(Barrier::Unsupported);
        };
        let Expr::Field { receiver, .. } = &**callee else {
            return Err(Barrier::Unsupported);
        };
        let pid = (self.world.origin)(*span).ok_or(Barrier::Unresolved)?;
        let c = self
            .world
            .origins
            .get(&(self.from, pid))
            .copied()
            .flatten()
            .ok_or(Barrier::Unresolved)?;
        let &(owner, decl) = self.world.methods.get(&c.to).ok_or(Barrier::Unresolved)?;
        let rows = self.world.typed.omitted_args().calls_at(id.0, &[]);
        if c.in_loop
            || c.unbounded
            || c.dispatch != DispatchKind::Direct
            || id.is_none()
            || decl.id.is_none()
            || !decl.generics.is_empty()
            || !rows.is_some_and(|rs| {
                rs.len() == 1
                    && rs
                        .iter()
                        .all(|r| r.callee == Some(decl.id.0) && r.from.is_none())
            })
            || args.len() != decl.params.len()
            || !self.seen.insert(c.site)
        {
            return Err(Barrier::Unresolved);
        }
        if decl.fallible.is_some() != fallback.is_some() {
            return Err(Barrier::Unsupported);
        }
        let receiver = self.receiver(receiver, owner)?;
        let args = args
            .iter()
            .zip(&decl.params)
            .map(|(arg, p)| self.argument(arg, owner, &p.ty))
            .collect::<Checked<_>>()?;
        // A substitute introduces an implicit error binder. Never
        // resolve its use to a preceding local with the same name.
        if let Some(v) = fallback {
            let error = |e: &Expr| matches!(e, Expr::Ident(x) if x.name == "err");
            if error(v)
                || matches!(v,Expr::Struct{inits,..} if inits.iter().any(|f| error(&f.value)))
            {
                return Err(Barrier::Alias);
            }
        }
        let fallback = fallback
            .map(|v| self.argument(v, owner, decl.ret.as_ref().ok_or(Barrier::Unsupported)?))
            .transpose()?;
        Ok(Step::Invoke {
            call: c.clone(),
            receiver,
            args,
            reply,
            fallback,
        })
    }

    fn write(&self, target: &LValue, op: AssignOp, value: &Expr) -> Checked<Step> {
        if target.head.name != "self" {
            return Err(Barrier::Mutable);
        }
        let path = target
            .tail
            .iter()
            .map(|s| match s {
                LValueSeg::Field(f) => Ok(f.name.clone()),
                _ => Err(Barrier::Alias),
            })
            .collect::<Checked<Vec<_>>>()?;
        let [LValueSeg::Field(field)] = target.tail.as_slice() else {
            return Err(Barrier::Write(path));
        };
        let Some(TypeExpr::Primitive(PrimType::Int, _)) = &param(self.owner, &field.name)?.ty
        else {
            return Err(Barrier::Write(path));
        };
        self.access(self.owner, field, field.span, AccessKind::Write)?;
        let by = match (op, value) {
            (AssignOp::PlusEq, rhs) => int(rhs),
            (
                AssignOp::Eq,
                Expr::Binary {
                    op: BinOp::Add,
                    left,
                    right,
                    ..
                },
            ) => {
                let Expr::Field {
                    receiver,
                    name,
                    span,
                } = &**left
                else {
                    return Err(Barrier::Write(path));
                };
                if !matches!(&**receiver, Expr::KwSelf(_)) || name.name != field.name {
                    return Err(Barrier::Write(path));
                }
                self.access(self.owner, name, *span, AccessKind::Read)?;
                int(right)
            }
            _ => None,
        };
        match by {
            Some(by) => Ok(Step::Increment { path, by }),
            None => Err(Barrier::Write(path)),
        }
    }

    fn step(&mut self, stmt: &Stmt) -> Checked<Step> {
        match stmt {
            Stmt::Let {
                name,
                id,
                is_mut,
                ty,
                value,
                ..
            } => {
                if *is_mut {
                    return Err(Barrier::Mutable);
                }
                if id.is_none() || !self.slots.insert(id.0) {
                    return Err(Barrier::Unresolved);
                }
                let slot = id.0;
                if matches!(value, Expr::Call { .. } | Expr::Or { .. }) {
                    let reply = if name.name == "_" {
                        Reply::Discard
                    } else {
                        Reply::Bind(slot)
                    };
                    let step = self.invoke(value, reply)?;
                    self.locals.remove(&name.name);
                    return Ok(step);
                }
                let (value, shape) = self.value(value)?;
                if let Some(ty) = ty {
                    if self.shape(self.owner, ty)? != shape {
                        return Err(Barrier::Unresolved);
                    }
                }
                if name.name == "_" {
                    return Err(Barrier::Unsupported);
                }
                self.locals.insert(name.name.clone(), (slot, shape));
                Ok(Step::Bind { slot, value })
            }
            Stmt::Assign {
                target, op, value, ..
            } => self.write(target, *op, value),
            Stmt::Expr(Expr::Call { callee, args, .. })
                if args.iter().all(simple)
                    && matches!(&**callee, Expr::Path(p) if
                p.segments.iter().map(|s| s.name.as_str()).eq(["std","test","assert"])) =>
            {
                Err(Barrier::Assertion)
            }
            Stmt::Expr(call) => self.invoke(call, Reply::Discard),
            _ => Err(Barrier::Unsupported),
        }
    }

    fn project(mut self, block: &Block) -> Vec<Step> {
        let mut steps = vec![];
        for stmt in &block.stmts {
            let step = self.step(stmt).unwrap_or_else(|why| {
                // Even a refused let shadows any prior name. An unknown
                // block can also write through an existing local alias.
                match stmt {
                    Stmt::Let { name, .. } => {
                        self.locals.remove(&name.name);
                    }
                    Stmt::Assign { target, .. } => {
                        self.locals.remove(&target.head.name);
                        if target.head.name != "self" && !target.tail.is_empty() {
                            // Any record can have been copied through a
                            // local alias. Forget the earlier identities
                            // before reading a later request.
                            self.locals.retain(|_, (_, ty)| *ty == Shape::Int);
                        }
                    }
                    _ if why != Barrier::Assertion => self.locals.clear(),
                    _ => {}
                }
                Step::Barrier(why)
            });
            steps.push(step);
        }
        if block.tail.is_some() {
            steps.push(Step::Barrier(Barrier::Unsupported));
        }
        steps
    }
}

pub(crate) fn derive<'a>(
    programs: &[&'a Program],
    renames: &'a [(Vec<String>, String)],
    typed: &'a TypedBodies,
    model: &ApplicationModel,
    function: impl Fn(NodeId) -> Option<FunctionId>,
    origin: impl Fn(Span) -> Option<ProvenanceId>,
) -> BTreeMap<FunctionId, Trace> {
    let mut hooks = vec![];
    let mut loci = BTreeMap::<_, Vec<_>>::new();
    let mut methods = BTreeMap::new();
    for d in programs.iter().flat_map(|p| &p.items) {
        let TopDecl::Locus(l) = d else { continue };
        loci.entry(l.name.name.as_str()).or_default().push(l);
        for member in &l.members {
            match member {
                LocusMember::Lifecycle(h)
                    if !h.synthesized
                        && matches!(h.kind, LifecycleKind::Run)
                        && !h.body.stmts.is_empty()
                        && l.generics.is_empty() =>
                {
                    if let (Some(f), Some(body)) = (function(h.id), typed.body(h.id)) {
                        let row = &model.entities.functions[f.index()];
                        if let Some(owner) = row.owner.filter(|_| row.kind == FunctionKind::Hook) {
                            hooks.push((f, owner, l, body, &h.body));
                        }
                    }
                }
                LocusMember::Fn(method) => {
                    if let Some(f) = function(method.id) {
                        methods.insert(f, (l, method));
                    }
                }
                _ => {}
            }
        }
    }
    if hooks.is_empty() {
        return BTreeMap::new();
    }
    let mut ordered = BTreeSet::new();
    let mut callers = BTreeSet::new();
    for (from, _, _, _, block) in &hooks {
        callers.insert(*from);
        for stmt in &block.stmts {
            if let Stmt::Assign { id, target, .. } = stmt {
                if !id.is_none() && target.head.name != "self" {
                    ordered.insert(id.0);
                }
            }
        }
    }
    let mut origins = BTreeMap::new();
    for call in model
        .relations
        .calls
        .iter()
        .filter(|c| callers.contains(&c.from))
    {
        origins
            .entry((call.from, call.provenance))
            .and_modify(|v| *v = None)
            .or_insert(Some(call));
    }
    let world = World {
        sites: Sites::collect_with_ordered_writes(programs, renames, &ordered),
        typed,
        loci,
        methods,
        origins,
        origin: &origin,
    };
    hooks
        .into_iter()
        .map(|(from, owner, l, body, block)| {
            let run = Run {
                world: &world,
                from,
                owner: l,
                body,
                locals: BTreeMap::new(),
                slots: BTreeSet::new(),
                seen: BTreeSet::new(),
            };
            (
                from,
                Trace {
                    owner,
                    steps: run.project(block),
                },
            )
        })
        .collect()
}
