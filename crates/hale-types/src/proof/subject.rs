//! Method contracts and functional comparison use the same complete
//! method steps as the retry checker. No claim is a premise of another.
use super::{decide, Evidence, Refusal};
use hale_model::{
    proof::{Compare, Condition, Formula, Method, Predicate, Reference, Term},
    ApplicationModel, EntityRef, FunctionId, FunctionKind,
};
use hale_syntax::ast::{LocusMember, NodeId, Program, TopDecl};
mod compose;
use std::collections::BTreeSet;
use Refusal::{Invalid, Missing};

/// A method can be named independently of a repository or retry marker.
/// Only actual selected methods need a projection. Reuse any steps already
/// extracted for the retry law but never transfer its verdict.
pub(crate) fn derive<'a>(
    programs: &[&'a Program],
    renames: &'a [(Vec<String>, String)],
    typed: &crate::typed_bodies::TypedBodies,
    m: &mut ApplicationModel,
    function: impl Fn(NodeId) -> Option<FunctionId>,
) {
    let mut selected: BTreeSet<_> = m
        .relations
        .group_members
        .iter()
        .filter_map(|r| {
            let EntityRef::Function(id) = r.member else {
                return None;
            };
            (m.entities.functions[id.index()].kind == FunctionKind::Method).then_some(id)
        })
        .collect();
    // State discovery runs before resolved function identities are
    // available. Revisit only selected receivers where a pure caller
    // needs the application model's checked call relation.
    let mut parents: BTreeSet<_> = m
        .relations
        .group_members
        .iter()
        .filter_map(|member| {
            let EntityRef::LocusDecl(id) = member.member else {
                return None;
            };
            let name = &m.entities.loci[id.index()].name;
            m.analyses
                .proof_bodies
                .states
                .get(name)
                .is_some_and(Result::is_err)
                .then_some(name.as_str())
        })
        .collect();
    if selected.is_empty() && parents.is_empty() {
        return;
    }
    let mut sites = super::state::Sites::collect(programs, renames);
    let facts = &mut m.analyses.proof_bodies;
    let mut decls = std::collections::BTreeMap::new();
    for decl in programs.iter().flat_map(|p| &p.items) {
        let TopDecl::Locus(l) = decl else { continue };
        for member in &l.members {
            let LocusMember::Fn(f) = member else { continue };
            let Some(id) = function(f.id) else { continue };
            decls.insert(id, (l, f));
            if selected.contains(&id)
                && f.ret.is_none()
                && f.fallible.is_none()
                && facts.states.get(&l.name.name).is_some_and(Result::is_err)
            {
                parents.insert(l.name.name.as_str());
            }
        }
    }
    for (&id, &(l, f)) in &decls {
        if parents.contains(l.name.name.as_str()) && f.ret.is_some() {
            selected.insert(id);
        }
    }
    compose::derive(&sites, typed, &decls, &m.relations.calls, &selected, facts);
    let mut retry = std::collections::BTreeMap::new();
    for (&id, step) in &facts.subjects {
        let Ok(method) = step else {
            continue;
        };
        if !matches!(method.program, hale_model::proof::MethodSource::Call(_)) {
            continue;
        }
        let (l, f) = decls[&id];
        if !parents.contains(l.name.name.as_str()) || f.id.is_none() {
            continue;
        }
        retry.insert(l.name.name.as_str(), l);
        let operation = hale_model::proof::Write {
            method: f.name.name.clone(),
            parameters: method.arguments.len(),
            after: method.after.clone(),
        };
        sites
            .callers
            .insert(f.id, (method.fields.clone(), operation));
    }
    if !retry.is_empty() {
        let functions = programs
            .iter()
            .flat_map(|p| &p.items)
            .filter_map(|d| match d {
                TopDecl::Fn(f) => Some((f.name.name.as_str(), f)),
                _ => None,
            })
            .collect();
        let mut evaluator = super::execute::Evaluator::new(functions);
        for (name, l) in retry {
            facts.states.insert(
                name.to_owned(),
                sites.project(l, &mut evaluator, Some(typed)),
            );
        }
    }
    // A unit call can use the joint receiver update only after the
    // returning adapters have been accounted for. Record arguments
    // retain their field paths through the ordinary method projection.
    for id in selected {
        let Some(&(l, f)) = decls.get(&id) else {
            continue;
        };
        if f.ret.is_some()
            || f.fallible.is_some()
            || f.params.iter().any(|p| {
                !matches!(
                    p.ty,
                    hale_syntax::ast::TypeExpr::Primitive(hale_syntax::ast::PrimType::Int, _)
                )
            })
        {
            continue;
        }
        let Some(Ok(state)) = facts.states.get(&l.name.name) else {
            continue;
        };
        if let Some(index) = state
            .updates
            .iter()
            .position(|w| w.method == f.name.name && w.parameters == f.params.len())
        {
            let args = f.params.iter().map(|p| p.name.name.clone()).collect();
            facts
                .unit_steps
                .insert(id, (l.name.name.clone(), index, args));
        }
    }
}

pub(super) fn get(
    m: &ApplicationModel,
    entity: EntityRef,
) -> Option<Result<(&str, &Method), Refusal>> {
    let EntityRef::Function(id) = entity else {
        return None;
    };
    let f = &m.entities.functions[id.index()];
    if f.kind != FunctionKind::Method {
        return None;
    }
    let facts = &m.analyses.proof_bodies;
    let step = facts.subjects.get(&id).or_else(|| facts.methods.get(&id));
    Some(match step {
        Some(Ok(method)) if !method.rejections.is_empty() => Err(Missing(format!(
            "`{}`: a total method observation needs a failure-free interface",
            f.display
        ))),
        Some(Ok(method)) => Ok((&f.display, method)),
        Some(Err(why)) => Err(Missing(format!("`{}`: {why}", f.display))),
        None => Err(Missing(format!(
            "no resolved method step for `{}`",
            f.display
        ))),
    })
}

pub(super) fn reply<'a>(name: &str, step: &'a Method) -> Result<&'a Term, Refusal> {
    if step.reply_fields.is_some() {
        return Err(Invalid(format!(
            "select a named field of the reply of `{name}`"
        )));
    }
    let [word] = step.reply.as_slice() else {
        return Err(Invalid(format!("`{name}` has no signed reply")));
    };
    Ok(word)
}

pub(super) fn contract<'a>(
    name: &str,
    function: FunctionId,
    m: &'a Method,
    predicate: &Predicate,
) -> Result<Evidence<'a>, Refusal> {
    let d = m.fields.len();
    let arity = d + m.arguments.len();
    let lookup = |s: &str| {
        m.arguments
            .iter()
            .position(|x| x == s)
            .map(|i| Term::Arg(d + i))
    };
    let mut names = BTreeSet::from(["result"]);
    for s in m.fields.iter().chain(&m.arguments) {
        if s.starts_with("result.") || !names.insert(s.as_str()) {
            return Err(Invalid(format!("shadowed method binding `{s}`")));
        }
    }
    let checked = |inputs: usize, post: Condition<usize>| {
        let before: Vec<_> = (0..d).map(Term::Arg).collect();
        let post = match super::state::bounded::valid(&m.bounded, &before) {
            Some(valid) => Condition::Implies(valid.into(), post.into()),
            None => post,
        };
        let mut fuel = 16384usize;
        let outputs: Vec<_> = m.after.iter().chain(&m.reply).collect();
        let goal = post.bind(&mut |i| {
            if *i < inputs {
                return Ok(Term::Arg(*i));
            }
            let value = outputs[i - inputs];
            fuel = fuel
                .checked_sub(value.nodes())
                .ok_or_else(|| Missing("expanded method contract exceeds budget".into()))?;
            Ok::<_, Refusal>(value.clone())
        })?;
        decide::check(name, inputs, goal)?;
        Ok(Evidence::Invocation {
            function,
            method: m,
            inputs,
            post,
        })
    };
    if let Predicate::Ensures(x, k) = predicate {
        let arg = lookup(x).ok_or_else(|| Invalid(format!("unknown method argument `{x}`")))?;
        reply(name, m)?;
        let goal = Condition::Compare(
            Compare::Eq,
            Term::Arg(arity + d),
            Term::Mul(arg.into(), Term::Lit(*k).into()),
        );
        return checked(arity, goal);
    }
    let Predicate::Contract(Formula { binders, body }) = predicate else {
        return Err(Missing("unsupported method property".into()));
    };
    if binders.iter().any(|b| !names.insert(b.as_str())) {
        return Err(Invalid("shadowed method contract binder".into()));
    }
    let inputs = arity + binders.len();
    let after: Vec<_> = (inputs..inputs + d).map(Term::Arg).collect();
    let goal = body.bind(&mut |r| {
        let arg = match r {
            Reference::Count(path, old) | Reference::Element(path, old, _, _) => {
                let index = match r {
                    Reference::Element(_, _, i, k) => Some((*i, *k)),
                    _ => None,
                };
                super::state::bounded::observe(&m.bounded, path, *old, index, true, &after)?
            }
            Reference::Reply(field) => {
                let Some(i) = m
                    .reply_fields
                    .as_ref()
                    .and_then(|names| names.iter().position(|s| s == field))
                else {
                    return Err(Invalid(format!(
                        "unknown reply field `{field}` on `{name}`"
                    )));
                };
                Term::Arg(inputs + d + i)
            }
            Reference::Result => {
                reply(name, m)?;
                Term::Arg(inputs + d)
            }
            Reference::Current(s) | Reference::Old(s) => {
                if let Some(i) = m.fields.iter().position(|x| x == s) {
                    if matches!(r, Reference::Old(_)) {
                        Term::Arg(i)
                    } else {
                        Term::Arg(inputs + i)
                    }
                } else if let Some(arg) = lookup(s) {
                    arg
                } else if let Some(i) = binders
                    .iter()
                    .position(|b| b == s)
                    .filter(|_| matches!(r, Reference::Current(_)))
                {
                    Term::Arg(arity + i)
                } else {
                    return Err(Invalid(format!("unknown method word `{s}`")));
                }
            }
        };
        Ok(arg)
    })?;
    checked(inputs, goal)
}
