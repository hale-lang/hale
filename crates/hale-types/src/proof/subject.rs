//! Method contracts and functional comparison use the same complete
//! method steps as the retry checker. No claim is a premise of another.
use super::{decide, method, Evidence, Refusal};
use hale_model::{
    proof::{Compare, Condition, Formula, Method, Predicate, Reference, Term},
    ApplicationModel, EntityRef, FunctionId, FunctionKind,
};
use hale_syntax::ast::{LocusMember, NodeId, PrimType, Program, TopDecl, TypeExpr};
use std::collections::BTreeSet;
use Refusal::{Invalid, Missing};

/// A method can be named independently of a repository or retry marker.
/// Only actual selected methods need a projection. Reuse any steps already
/// extracted for the retry law but never transfer its verdict.
pub(crate) fn derive<'a>(
    programs: &[&'a Program],
    renames: &'a [(Vec<String>, String)],
    m: &mut ApplicationModel,
    function: impl Fn(NodeId) -> Option<FunctionId>,
) {
    let selected: BTreeSet<_> = m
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
    if selected.is_empty() {
        return;
    }
    let mut sites = None;
    let facts = &mut m.analyses.proof_bodies;
    for decl in programs.iter().flat_map(|p| &p.items) {
        let TopDecl::Locus(l) = decl else { continue };
        for member in &l.members {
            let LocusMember::Fn(f) = member else { continue };
            let Some(id) = function(f.id).filter(|i| selected.contains(i)) else {
                continue;
            };
            if f.ret.is_none() && f.fallible.is_none() {
                if let Some(Ok(state)) = facts.states.get(&l.name.name) {
                    if let Some(index) = state.updates.iter().position(|w| w.method == f.name.name)
                    {
                        let args = f.params.iter().map(|p| p.name.name.clone()).collect();
                        facts
                            .unit_steps
                            .insert(id, (l.name.name.clone(), index, args));
                    }
                }
            }
            if f.fallible.is_some()
                || !matches!(&f.ret, None | Some(TypeExpr::Primitive(PrimType::Int, _)))
            {
                facts
                    .subjects
                    .insert(id, Err("needs a total method returning Int or unit"));
            } else if !facts.methods.contains_key(&id) {
                let sites =
                    sites.get_or_insert_with(|| super::state::Sites::collect(programs, renames));
                facts.subjects.insert(id, method::project(sites, l, f));
            }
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
        Some(Ok(method)) => Ok((&f.display, method)),
        Some(Err(why)) => Err(Missing(format!("`{}`: {why}", f.display))),
        None => Err(Missing(format!(
            "no resolved method step for `{}`",
            f.display
        ))),
    })
}

pub(super) fn reply<'a>(name: &str, step: &'a Method) -> Result<&'a Term, Refusal> {
    let [word] = step.reply.as_slice() else {
        return Err(Invalid(format!("`{name}` has no signed reply")));
    };
    Ok(word)
}

pub(super) fn contract<'a>(
    name: &str,
    m: &Method,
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
        if !names.insert(s.as_str()) {
            return Err(Invalid(format!("shadowed method binding `{s}`")));
        }
    }
    if let Predicate::Ensures(x, k) = predicate {
        let arg = lookup(x).ok_or_else(|| Invalid(format!("unknown method argument `{x}`")))?;
        let goal = Condition::Compare(
            Compare::Eq,
            reply(name, m)?.clone(),
            Term::Mul(arg.into(), Term::Lit(*k).into()),
        );
        return decide::check(name, arity, goal);
    }
    let Predicate::Contract(Formula { binders, body }) = predicate else {
        return Err(Missing("unsupported method property".into()));
    };
    if binders.iter().any(|b| !names.insert(b.as_str())) {
        return Err(Invalid("shadowed method contract binder".into()));
    }
    let mut remaining = 16384usize;
    let goal = body.bind(&mut |r| {
        let arg = match r {
            Reference::Count(..) | Reference::Element(..) => {
                return Err(Missing("needs projected inline list storage".into()))
            }
            Reference::Result => reply(name, m)?.clone(),
            Reference::Current(s) | Reference::Old(s) => {
                if let Some(i) = m.fields.iter().position(|x| x == s) {
                    if matches!(r, Reference::Old(_)) {
                        Term::Arg(i)
                    } else {
                        m.after[i].clone()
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
        remaining = remaining
            .checked_sub(arg.nodes())
            .ok_or_else(|| Missing("expanded method contract exceeds budget".into()))?;
        Ok(arg)
    })?;
    decide::check(name, arity + binders.len(), goal)
}
