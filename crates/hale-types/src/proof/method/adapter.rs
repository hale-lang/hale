//! Follow the checked direct-call relation backwards from actual annotated
//! declarations. Seams have already become methods at this point. Reconstruct
//! the request, frame and reply from the whole caller, including unused lets.
use super::{state, Evaluator, Result};
use crate::typed_bodies::TypedBodies;
use hale_model::{
    proof::{Adapter, Facts, Term},
    Call, DispatchKind, FunctionId,
};
use hale_syntax::ast::*;
use std::collections::{BTreeMap, BTreeSet};

type Decl<'a> = (&'a LocusDecl, &'a FnDecl);

pub(crate) fn derive<'a>(
    programs: &[&'a Program],
    renames: &'a [(Vec<String>, String)],
    typed: &TypedBodies,
    calls: &[Call],
    facts: &mut Facts,
    method_id: impl Fn(NodeId) -> Option<FunctionId>,
) {
    if facts.methods.is_empty() {
        return;
    }
    let mut methods = BTreeMap::new();
    for d in programs.iter().flat_map(|p| &p.items) {
        let TopDecl::Locus(l) = d else { continue };
        for member in &l.members {
            if let LocusMember::Fn(f) = member {
                if let Some(id) = method_id(f.id) {
                    methods.insert(id, (l, f));
                }
            }
        }
    }
    let mut callers = BTreeMap::<_, Vec<_>>::new();
    let mut outgoing = BTreeMap::<_, Vec<_>>::new();
    for c in calls {
        if methods.contains_key(&c.from) {
            callers.entry(c.to).or_default().push(c.from);
            outgoing.entry(c.from).or_default().push(c);
        }
    }
    let mut seen: BTreeSet<_> = facts.methods.keys().copied().collect();
    let mut frontier = seen.clone();
    let mut sites = None;
    while !frontier.is_empty() {
        let mut next = BTreeSet::new();
        for target in frontier {
            for &id in callers.get(&target).into_iter().flatten() {
                if !seen.insert(id) {
                    continue;
                }
                let step = match &outgoing[&id][..] {
                    [c] if matches!(c.dispatch, DispatchKind::Direct)
                        && !c.in_loop
                        && !c.unbounded =>
                    {
                        let sites =
                            sites.get_or_insert_with(|| state::Sites::collect(programs, renames));
                        project(sites, typed, methods[&id], methods[&target], c)
                    }
                    _ => Err("needs exactly one direct, non-looping method call"),
                };
                // The linked check of a composed step places the
                // caller's words, with or without a claims block.
                if step.is_ok() {
                    let l = methods[&id].0;
                    facts
                        .layouts
                        .entry(l.name.name.clone())
                        .or_insert_with(|| crate::proof::layout(l));
                }
                // Even a rejected hop matters to the result for its callers.
                facts.adapters.push((id, step));
                next.insert(id);
            }
        }
        frontier = next;
    }
}

fn scalar(t: &TypeExpr) -> bool {
    matches!(t, TypeExpr::Primitive(PrimType::Int, _))
}

fn record(sites: &state::Sites<'_>, l: &LocusDecl, t: &TypeExpr) -> Result<Vec<String>> {
    let TypeExpr::Named {
        path, generic_args, ..
    } = t
    else {
        return Err("expected record");
    };
    if !generic_args.is_empty() {
        return Err("expected a monomorphic record");
    }
    let ty = state::records::layout(sites, l, path)?;
    let TypeDeclBody::Struct(fields) = &ty.body else {
        return Err("expected a record");
    };
    Ok(fields.iter().map(|f| f.name.name.clone()).collect())
}

pub(in crate::proof) fn project(
    sites: &state::Sites<'_>,
    typed: &TypedBodies,
    (l, f): Decl<'_>,
    (owner, callee): Decl<'_>,
    call: &Call,
) -> Result<Adapter> {
    if !l.generics.is_empty()
        || l.export
        || !l.annotations.is_empty()
        || !f.generics.is_empty()
        || f.export
        || f.rpc.is_some()
        || f.ffi.is_some()
        || f.fallible.is_some()
        || f.decorators.iter().any(|d| d.name != "effects")
        || f.body.stmts.len() > 64
    {
        return Err("needs a local monomorphic method without failure or implicit effects");
    }
    if !callee.ret.as_ref().is_some_and(scalar)
        || callee
            .params
            .iter()
            .any(|p| !scalar(&p.ty) || p.default.is_some())
    {
        return Err("the selected call needs explicit Int inputs and an Int reply");
    }
    let (body, reply) = match (&f.body.stmts[..], &f.body.tail) {
        ([xs @ .., Stmt::Return(Some(e), _)], None) => (xs, e),
        (xs, Some(e)) => (xs, e.as_ref()),
        _ => return Err("needs a final reply"),
    };
    let mut bindings = vec![];
    for statement in body {
        match statement {
            Stmt::Let {
                name,
                value,
                ty: None | Some(TypeExpr::Primitive(PrimType::Int, _)),
                ..
            } => bindings.push((name.name.as_str(), value)),
            _ => {
                return Err(
                    "the caller must preserve its frame and bind only pure values and one call",
                )
            }
        }
    }
    let (output, result_field) = match (&f.ret, reply) {
        (Some(t), _) if scalar(t) => (reply, None),
        (Some(t), Expr::Struct { path, inits, .. }) => {
            let fields = record(sites, l, t)?;
            let ([field], [init]) = (&fields[..], &inits[..]) else {
                return Err("needs a single explicit reply field");
            };
            let TypeExpr::Named { path: expected, .. } = t else {
                return Err("expected a record");
            };
            if sites.resolve(expected) != sites.resolve(path) || &init.name.name != field {
                return Err("reply constructor mismatch");
            }
            (&init.value, Some(field.clone()))
        }
        _ => return Err("needs an Int or one-field record reply"),
    };
    // A final call and a call saved in a let share the same evaluation order.
    let calls: Vec<_> = bindings
        .iter()
        .map(|(_, v)| *v)
        .chain([output])
        .filter_map(|v| match v {
            Expr::Call { .. } => Some((v, v, None)),
            Expr::Or {
                inner,
                disposition: OrDisposition::Substitute(other),
                ..
            } if matches!(inner.as_ref(), Expr::Call { .. }) => {
                Some((v, inner.as_ref(), Some(other.as_ref())))
            }
            _ => None,
        })
        .collect();
    let [(
        _,
        Expr::Call {
            callee: called,
            args,
            id,
            ..
        },
        _,
    )] = calls.as_slice()
    else {
        return Err("the call must be a direct binding or return value");
    };
    let (site, _, substitute) = calls[0];
    if callee.fallible.is_some() != substitute.is_some() {
        return Err("a fallible call needs an explicit substitute reply");
    }
    let rows = typed.omitted_args().calls_at(id.0, &[]);
    if id.is_none()
        || callee.id.is_none()
        || !rows.is_some_and(|rs| {
            rs.len() == 1
                && rs
                    .iter()
                    .all(|r| r.callee == Some(callee.id.0) && r.from.is_none())
        })
        || args.len() != callee.params.len()
    {
        return Err("the checked call and resolved method must agree");
    }
    let Expr::Field { receiver, .. } = called.as_ref() else {
        return Err("expected a method receiver");
    };
    let mut frame = vec![];
    let mut scope = BTreeMap::new();
    let mut offset = 0;
    let child = match receiver.as_ref() {
        Expr::KwSelf(_) if std::ptr::eq(l, owner) => None,
        Expr::Field { receiver, name, .. } if matches!(receiver.as_ref(), Expr::KwSelf(_)) => {
            let mut found = false;
            for member in &l.members {
                let LocusMember::Params(b) = member else {
                    continue;
                };
                for p in &b.params {
                    if p.serve.is_some() {
                        return Err("cannot frame a served receiver");
                    }
                    if p.name.name == name.name {
                        let Some(TypeExpr::Named {
                            path, generic_args, ..
                        }) = &p.ty
                        else {
                            return Err("expected a child locus");
                        };
                        if found
                            || !generic_args.is_empty()
                            || sites.resolve(path) != Some(&owner.name.name)
                        {
                            return Err("the child declaration must match the selected method");
                        }
                        offset = frame.len();
                        found = true;
                    } else if p.ty.as_ref().is_some_and(scalar) {
                        scope.insert(format!("self.{}", p.name.name), Term::Arg(frame.len()));
                        frame.push(p.name.name.clone());
                    } else {
                        return Err("needs a single child and a frame of Int fields");
                    }
                }
            }
            if !found {
                return Err("missing owned child");
            }
            Some(name.name.clone())
        }
        _ => return Err("needs self or one of its own children"),
    };
    let mut arguments = vec![];
    for p in &f.params {
        if p.default.is_some() {
            return Err("needs explicit request arguments");
        }
        let keys = if scalar(&p.ty) {
            vec![p.name.name.clone()]
        } else {
            record(sites, l, &p.ty)?
                .into_iter()
                .map(|field| format!("{}.{field}", p.name.name))
                .collect()
        };
        for key in keys {
            scope.insert(key.clone(), Term::Arg(frame.len() + arguments.len()));
            arguments.push(key);
        }
    }
    let n = frame.len() + arguments.len();
    if n > 32 {
        return Err("adapter slot budget exhausted");
    }
    let mut eval = Evaluator::new(BTreeMap::new());
    // Preserve the order of every binding. The reply occupies the
    // slot between the request-side and response-side locals.
    let mut before = Vec::new();
    let mut after = Vec::new();
    let mut captured = None;
    let mut fuel = 8192usize;
    let mut pure = |e: &Expr, scope: &BTreeMap<String, Term>| {
        let t = eval.expression(e, scope)?;
        fuel = fuel
            .checked_sub(t.nodes())
            .ok_or("adapter term budget exhausted")?;
        Ok::<_, &'static str>(t)
    };
    for (i, (key, v)) in bindings.into_iter().enumerate() {
        if scope
            .keys()
            .any(|k| k == key || k.split('.').next() == Some(key))
        {
            return Err("an adapter binding shadows another value");
        }
        if std::ptr::eq(v, site) {
            captured = Some(scope.clone());
        } else if captured.is_none() {
            before.push(pure(v, &scope)?);
        } else {
            after.push(pure(v, &scope)?);
        }
        scope.insert(key.to_owned(), Term::Arg(n + i));
    }
    let response = if std::ptr::eq(output, site) {
        captured = Some(scope);
        Term::Arg(n + before.len())
    } else {
        pure(output, &scope)?
    };
    let mut captured = captured.ok_or("missing call")?;
    let prepare = args
        .iter()
        .map(|arg| pure(arg, &captured))
        .collect::<Result<Vec<_>>>()?;
    // The error payload shadows a local named err. A substitute may
    // inspect the prior bindings, never a later local or child storage.
    captured.retain(|key, _| key.split('.').next() != Some("err"));
    let fallback = substitute.map(|expr| pure(expr, &captured)).transpose()?;
    Ok(Adapter {
        target: call.to,
        site: call.site,
        child,
        offset,
        frame,
        arguments,
        before,
        prepare,
        fallback,
        after,
        response,
        result_field,
    })
}
