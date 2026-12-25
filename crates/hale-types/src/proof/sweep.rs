//! Stream commands over a rectangular index space. Every iteration
//! consumes a fresh bounded draw. Only the loop-carried word may
//! change. Omit the command if any statement lacks these semantics.
mod command;
mod fleet;
use super::execute::Evaluator;
use crate::stdlib_surface::{row, IntrinsicId, Lower};
use crate::typed_bodies::{CalleeRef, TypedBodies};
use hale_model::proof::{SampledLine, SampledOutput, Term};
use hale_syntax::ast::*;
use std::collections::{BTreeMap, BTreeSet};

fn span(stmt: &Stmt) -> Option<(&str, u64, &[Stmt])> {
    let Stmt::For {
        name,
        iter:
            Expr::Range {
                lo,
                hi,
                inclusive: false,
                ..
            },
        body,
        ..
    } = stmt
    else {
        return None;
    };
    let (Expr::Literal(Literal::Int(0), _), Expr::Literal(Literal::Int(n), _)) =
        (lo.as_ref(), hi.as_ref())
    else {
        return None;
    };
    (*n > 0 && body.tail.is_none()).then_some((&name.name, *n as u64, &body.stmts))
}

fn resolved<'a>(typed: &'a TypedBodies, call: &Expr) -> Option<&'a CalleeRef> {
    typed
        .views()
        .values()
        .flatten()
        .find_map(|v| v.callee(call))
}

fn printed<'a>(typed: &TypedBodies, stmt: &'a Stmt) -> Option<&'a Expr> {
    let Stmt::Expr(call @ Expr::Call { args, .. }) = stmt else {
        return None;
    };
    let [x] = &args[..] else { return None };
    matches!(resolved(typed,call), Some(CalleeRef::Std(p)) if p==&["println"]).then_some(x)
}

fn draw(typed: &TypedBodies, expr: &Expr) -> Option<u64> {
    let Expr::Call { args, .. } = expr else {
        return None;
    };
    let [Expr::Literal(Literal::Int(n), _)] = &args[..] else {
        return None;
    };
    let CalleeRef::Std(path) = resolved(typed, expr)? else {
        return None;
    };
    let method = row(&path.iter().map(String::as_str).collect::<Vec<_>>())?;
    (*n > 0 && matches!(method.lower, Lower::Intrinsic(IntrinsicId::RandNextInt)))
        .then_some(*n as u64)
}

pub(super) fn project<'a>(
    programs: &[&'a Program],
    eval: &mut Evaluator<'a>,
    typed: &TypedBodies,
) -> Option<SampledOutput> {
    if programs
        .iter()
        .flat_map(|p| &p.items)
        .any(|d| matches!(d, TopDecl::Locus(l) if l.is_main))
    {
        return fleet::project(programs, eval, typed);
    }
    let main = *eval.functions.get("main")?;
    if main.body.tail.is_some()
        || !main.params.is_empty()
        || !main.decorators.is_empty()
        || main.ret.is_some()
        || main.fallible.is_some()
        || main.export
        || main.ffi.is_some()
        || main.rpc.is_some()
        || !main.generics.is_empty()
    {
        return None;
    }
    let mut body = &main.body.stmts[..];
    let mut source = command::Reader::default();
    let mut prefix = vec![];
    while let Some((stmt, tail)) = body.split_first() {
        let Some(x) = printed(typed, stmt) else { break };
        prefix.push(match x {
            Expr::Literal(Literal::String(s), _) if !s.chars().any(char::is_control) => {
                source.header.push(SampledLine::Text(s.clone()));
                s.clone()
            }
            Expr::Literal(Literal::Int(n), _) => {
                source.header.push(SampledLine::Signed(*n));
                n.to_string()
            }
            _ => return None,
        });
        body = tail;
    }
    let mut scope = BTreeMap::new();
    let mut bound_names = BTreeSet::new();
    let mut axes = vec![];
    while let [axis] = body {
        let (id, n, inner) = span(axis)?;
        if !bound_names.insert(id) {
            return None;
        }
        source.axes.push(id);
        axes.push(n);
        scope.insert(id.to_string(), Term::Arg(axes.len()));
        body = inner;
    }
    let [Stmt::Let {
        name,
        is_mut: true,
        ty: None | Some(TypeExpr::Primitive(PrimType::Int, _)),
        value: Expr::Literal(Literal::Int(initial), _),
        ..
    }, inner, output] = body
    else {
        return None;
    };
    if *initial != 0
        || !bound_names.insert(&name.name)
        || !matches!(printed(typed,output)?,Expr::Ident(id) if id.name==name.name)
    {
        return None;
    }
    let (counter, draws, statements) = span(inner)?;
    if !bound_names.insert(counter) {
        return None;
    }
    let (assign, locals) = statements.split_last()?;
    let mut domain = None;
    let mut budget: usize = 16384;
    for local in locals {
        let Stmt::Let {
            name,
            is_mut: false,
            ty: None | Some(TypeExpr::Primitive(PrimType::Int, _)),
            value,
            ..
        } = local
        else {
            return None;
        };
        if !bound_names.insert(&name.name) {
            return None;
        }
        let limit = draw(typed, value);
        source.locals.push((&name.name, value, limit));
        let term = if let Some(n) = limit {
            if domain.replace(n).is_some() {
                return None;
            }
            Term::Arg(0)
        } else {
            eval.expression(value, &scope).ok()?
        };
        budget = budget.checked_sub(term.nodes())?;
        scope.insert(name.name.clone(), term);
    }
    let Stmt::Assign {
        target,
        op: AssignOp::Eq,
        value: call @ Expr::Call { args, .. },
        ..
    } = assign
    else {
        return None;
    };
    if target.head.name != name.name || !target.tail.is_empty() {
        return None;
    }
    let CalleeRef::Fn(callee) = resolved(typed, call)? else {
        return None;
    };
    let update = eval.functions.get(callee.as_str())?;
    if update.params.len() != args.len() {
        return None;
    }
    let mut slot = None;
    let mut arguments = vec![];
    for (i, arg) in args.iter().enumerate() {
        let value = if matches!(arg,Expr::Ident(id) if id.name==name.name) {
            if slot.replace(i).is_some() {
                return None;
            }
            Term::Lit(0)
        } else {
            // No argument or helper can observe the running word or
            // iteration number through a second expression.
            eval.expression(arg, &scope).ok()?
        };
        budget = budget.checked_sub(value.nodes())?;
        arguments.push(value);
    }
    let slot = slot?;
    source.accumulator = &name.name;
    source.initial = *initial;
    source.counter = counter;
    Some(SampledOutput {
        source: source.read(eval, &scope, args, &arguments, slot),
        prefix,
        axes,
        draws,
        domain: domain?,
        callee: callee.clone(),
        slot,
        arguments,
        crew: None,
    })
}
