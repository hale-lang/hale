//! The only admission failures represented here are explicit exits before
//! any write. A late failure cannot silently acquire rollback semantics.
use super::{apply, state, Condition, Evaluator, Method, Result, Term};
use hale_model::proof::Rejection;
use hale_syntax::ast::*;
use std::collections::BTreeMap;

type Scope = BTreeMap<String, Term>;

pub(super) fn record(
    sites: &state::Sites<'_>,
    l: &LocusDecl,
    ty: &TypeExpr,
) -> Result<Vec<String>> {
    let TypeExpr::Named {
        path, generic_args, ..
    } = ty
    else {
        return Err("needs a scalar or flat record");
    };
    if !generic_args.is_empty() {
        return Err("needs a monomorphic record");
    }
    let def = state::records::layout(sites, l, path)?;
    let TypeDeclBody::Struct(fields) = &def.body else {
        return Err("expected a record");
    };
    Ok(fields.iter().map(|f| f.name.name.clone()).collect())
}

pub(super) fn reply(
    names: &[String],
    expr: &Expr,
    eval: &mut Evaluator<'_>,
    scope: &Scope,
) -> Result<Vec<Term>> {
    names
        .iter()
        .map(|name| match expr {
            Expr::Ident(id) => scope
                .get(&format!("{}.{name}", id.name))
                .cloned()
                .ok_or("needs an explicit record argument"),
            Expr::Struct { inits, .. } if inits.len() == names.len() => {
                let init = inits
                    .iter()
                    .find(|i| i.name.name == *name)
                    .ok_or("missing reply field")?;
                eval.expression(&init.value, scope)
            }
            _ => Err("needs an argument or explicit record reply"),
        })
        .collect()
}

pub(super) fn prefix<'a>(
    sites: &state::Sites<'_>,
    l: &LocusDecl,
    f: &FnDecl,
    mut body: &'a [Stmt],
    eval: &mut Evaluator<'_>,
    scope: &Scope,
) -> Result<(Vec<Rejection>, &'a [Stmt])> {
    let Some(error) = &f.fallible else {
        return Ok((vec![], body));
    };
    let TypeExpr::Named {
        path, generic_args, ..
    } = error
    else {
        return Err("needs a declared error enum");
    };
    let name = sites.resolve(path).ok_or("unresolved error type")?;
    let Some([def]) = sites.types.get(name).map(Vec::as_slice) else {
        return Err("unresolved error enum");
    };
    if !generic_args.is_empty()
        || !def.generics.is_empty()
        || l.members
            .iter()
            .any(|m| matches!(m, LocusMember::Type(t) if t.name.name == name))
    {
        return Err("needs a unique monomorphic error type");
    }
    let TypeDeclBody::Enum(variants) = &def.body else {
        return Err("expected an error enum");
    };
    let mut cases = Vec::new();
    let mut budget = 4096usize;
    while let [Stmt::If(branch), rest @ ..] = body {
        let [Stmt::Fail {
            value: Expr::Path(p),
            ..
        }] = branch.then_block.stmts.as_slice()
        else {
            break;
        };
        if branch.else_block.is_some() || branch.then_block.tail.is_some() {
            return Err("needs an isolated admission guard");
        }
        let mut owner = p.clone();
        let tag = owner.segments.pop().ok_or("missing variant")?.name;
        // The constructor's place in the whole declaration, so that a
        // variant with a payload before it still counts. Only then is
        // the constructor itself required to carry none.
        let index = variants
            .iter()
            .position(|v| v.name.name == tag)
            .filter(|i| variants[*i].fields.is_empty());
        let (Some(index), true) = (index, sites.resolve(&owner) == Some(name)) else {
            return Err("needs an explicit error variant without payload");
        };
        let guard = eval.condition(&branch.cond, scope)?;
        budget = budget
            .checked_sub(1 + guard.nodes())
            .ok_or("admission guard budget exhausted")?;
        cases.push(Rejection {
            guard,
            variant: format!("{name}::{tag}"),
            index,
            tagged: variants.iter().all(|v| v.fields.is_empty()),
        });
        body = rest;
    }
    if cases.is_empty() {
        return Err("needs explicit failures before any mutation");
    }
    Ok((cases, body))
}

/// A counterexample to success-only repetition must be executable on
/// both passes. On the second pass each guard reads the first post-state.
pub(super) fn both_succeed(
    m: &Method,
    slots: &[Term],
    mut goal: Condition<usize>,
    fuel: &mut usize,
) -> Result<Condition<usize>> {
    for case in &m.rejections {
        let second = case
            .guard
            .bind(&mut |i| apply(&Term::Arg(*i), slots, fuel))?;
        let rejected = Condition::Or(case.guard.clone().into(), second.into());
        goal = Condition::Implies(Condition::Not(rejected.into()).into(), goal.into());
    }
    Ok(goal)
}
