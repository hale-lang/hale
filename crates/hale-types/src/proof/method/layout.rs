//! Projected representation of a single method receiver. Reuse the
//! layout rules and element operations of state laws. Loads and stores
//! are over logical words. Physical separation remains a runtime premise.
use super::{apply, state, Evaluator, Result, Term};
use hale_syntax::ast::*;
use std::collections::BTreeMap;

type Lists = BTreeMap<String, (usize, usize)>;
type Scope = BTreeMap<String, Term>;

pub(super) fn fields(
    sites: &state::Sites<'_>,
    l: &LocusDecl,
    f: &FnDecl,
) -> Result<(Vec<String>, Lists, Scope)> {
    let mut fields = vec![];
    let mut bounded = BTreeMap::new();
    for m in &l.members {
        let LocusMember::Params(b) = m else { continue };
        for p in &b.params {
            let name = &p.name.name;
            if p.serve.is_some() {
                return Err("cannot project a served receiver");
            }
            match &p.ty {
                Some(TypeExpr::Primitive(PrimType::Int, _)) => fields.push(name.clone()),
                Some(TypeExpr::Bounded { elem, cap, .. }) => {
                    sites.list(name, elem, *cap as usize, &p.init)?;
                    bounded.insert(name.clone(), (fields.len(), *cap as usize));
                    fields.push(format!("{name}.count()"));
                    fields.extend((0..*cap).map(|i| format!("{name}[{i}]")));
                }
                Some(TypeExpr::Named {
                    path, generic_args, ..
                }) if generic_args.is_empty() => {
                    let layout = state::records::layout(sites, l, path)?;
                    // A caller can pass a record field by reference.
                    // Reading that argument after a write would then
                    // no longer be a read of an input word.
                    if f.params.iter().any(|p| {
                        matches!(&p.ty, TypeExpr::Named { path: arg, .. }
                            if sites.resolve(arg) == sites.resolve(path))
                    }) {
                        return Err("a record argument may alias a receiver field");
                    }
                    let TypeDeclBody::Struct(row) = &layout.body else {
                        return Err("expected a flat record");
                    };
                    fields.extend(row.iter().map(|x| format!("{name}.{}", x.name.name)));
                }
                _ => return Err("needs signed fields, flat records or bounded signed lists"),
            }
        }
    }
    let scope = fields
        .iter()
        .enumerate()
        .map(|(i, field)| (format!("self.{field}"), Term::Arg(i)))
        .collect();
    Ok((fields, bounded, scope))
}

// One list operation evaluates every changed word on the incoming
// snapshot. Capture every source first, including the prior length.
// Later writes may refer to slots changed by an earlier assignment.
pub(super) fn write(
    stmt: &Stmt,
    lists: &Lists,
    width: usize,
    eval: &mut Evaluator<'_>,
    scope: &Scope,
    slots: &mut Vec<Term>,
    writes: &mut Vec<(usize, Term)>,
    fuel: &mut usize,
) -> Result<bool> {
    if lists.is_empty() {
        return Ok(false);
    }
    let Some(update) = state::bounded::write(stmt, lists, eval, scope, width)? else {
        return Ok(false);
    };
    let mut saved = vec![];
    for (i, term) in update.into_iter().enumerate() {
        if term == Term::Arg(i) {
            continue;
        }
        if slots.len() >= 128 {
            return Err("too many captured list words");
        }
        let value = apply(&term, slots, fuel)?;
        saved.push((i, slots.len()));
        writes.push((slots.len(), term));
        slots.push(value);
    }
    for (i, local) in saved {
        writes.push((i, Term::Arg(local)));
        slots[i] = slots[local].clone();
    }
    Ok(true)
}

pub(super) fn canonical(method: &super::Method, slots: &[i64]) -> bool {
    method.bounded.values().all(|&(base, cap)| {
        let Ok(len) = usize::try_from(slots[base]) else {
            return false;
        };
        len <= cap
            && slots[base + 1 + len..base + 1 + cap]
                .iter()
                .all(|x| *x == 0)
    })
}
