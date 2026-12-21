//! A complete method step, independent of the other operations of the
//! receiver. The law quantifies over *every* state, so no constructor or
//! invariant of a different method can silently discharge an obligation.
use super::{decide, execute::Evaluator, state};
use hale_model::proof::{Compare, Condition, Method, Term};
use hale_syntax::ast::{FnDecl, LocusDecl, LocusMember, PrimType, Stmt, TypeExpr};
use std::collections::BTreeMap;

type Result<T> = std::result::Result<T, &'static str>;

/// Evaluate a term in the current symbolic snapshot. A saved local
/// keeps the value at its definition even across subsequent writes.
fn apply(term: &Term, slots: &[Term], fuel: &mut usize) -> Result<Term> {
    let mut charge = |n| {
        *fuel = fuel
            .checked_sub(n)
            .ok_or("method projection budget exhausted")?;
        Ok::<_, &'static str>(())
    };
    charge(term.nodes())?;
    term.bind(&mut |i| {
        let value = slots.get(*i).ok_or("unresolved method slot")?;
        charge(value.nodes())?;
        Ok(value.clone())
    })
}

pub(super) fn project(l: &LocusDecl, f: &FnDecl) -> Result<Method> {
    if !l.generics.is_empty()
        || l.export
        || !l.annotations.is_empty()
        || !f.generics.is_empty()
        || f.export
        || f.rpc.is_some()
        || f.ffi.is_some()
        || f.fallible.is_some()
        || f.decorators
            .iter()
            .any(|d| !matches!(d.name.as_str(), "effects" | "idempotent"))
    {
        return Err("needs a local, monomorphic, infallible method");
    }
    let mut fields = vec![];
    let mut scope = BTreeMap::new();
    for m in &l.members {
        if let LocusMember::Params(b) = m {
            for p in &b.params {
                if !matches!(p.ty, Some(TypeExpr::Primitive(PrimType::Int, _))) || p.serve.is_some()
                {
                    return Err("needs an Int receiver state");
                }
                scope.insert(format!("self.{}", p.name.name), Term::Arg(fields.len()));
                fields.push(p.name.name.clone());
            }
        }
    }
    let mut arguments = vec![];
    for p in &f.params {
        if p.default.is_some() || !matches!(p.ty, TypeExpr::Primitive(PrimType::Int, _)) {
            return Err("needs explicit Int arguments");
        }
        scope.insert(
            p.name.name.clone(),
            Term::Arg(fields.len() + arguments.len()),
        );
        arguments.push(p.name.name.clone());
    }
    if fields.is_empty() || fields.len() + arguments.len() > 32 || f.body.stmts.len() > 64 {
        return Err("method state or body outside projection bounds");
    }
    let (stmts, reply) = match (&f.body.stmts[..], &f.body.tail, &f.ret) {
        (
            [xs @ .., Stmt::Return(Some(e), _)],
            None,
            Some(TypeExpr::Primitive(PrimType::Int, _)),
        ) => (xs, Some(e)),
        (xs, Some(e), Some(TypeExpr::Primitive(PrimType::Int, _))) => (xs, Some(e.as_ref())),
        (xs, None, None) => (xs, None),
        _ => return Err("needs a unit or final Int return"),
    };
    // No callees are assumed pure. An unmodeled call even in a
    // discarded binding or a reply leaves the marker on trust.
    let mut eval = Evaluator::new(BTreeMap::new());
    let mut slots: Vec<_> = (0..fields.len() + arguments.len()).map(Term::Arg).collect();
    let mut fuel = 4096usize;
    for stmt in stmts {
        if let Stmt::Let {
            name,
            value,
            ty: None | Some(TypeExpr::Primitive(PrimType::Int, _)),
            ..
        } = stmt
        {
            let value = apply(&eval.expression(value, &scope)?, &slots, &mut fuel)?;
            scope.insert(name.name.clone(), Term::Arg(slots.len()));
            slots.push(value);
        } else {
            let (i, rhs) = state::assignment(stmt, &mut eval, &scope, &fields, &BTreeMap::new())?;
            slots[i] = apply(&rhs, &slots, &mut fuel)?;
        }
    }
    let reply = reply
        .map(|e| apply(&eval.expression(e, &scope)?, &slots, &mut fuel))
        .transpose()?;
    slots.truncate(fields.len());
    Ok(Method {
        fields,
        arguments,
        after: slots,
        reply,
    })
}

/// Search result over a projected method. The package replays the
/// positive or negative theorem against the method step itself.
pub enum Repetition {
    Proved,
    /// Concrete pre-state followed by arguments, in declaration order.
    Refuted(Vec<i64>),
    Unresolved(&'static str),
}

pub fn repeated(m: &Method) -> Repetition {
    let n = m.fields.len() + m.arguments.len();
    let mut slots = m.after.clone();
    slots.extend((m.fields.len()..n).map(Term::Arg));
    let mut fuel = 8192usize;
    let mut open = false;
    for once in &m.after {
        let twice = match apply(once, &slots, &mut fuel) {
            Ok(t) => t,
            Err(reason) => return Repetition::Unresolved(reason),
        };
        let goal = Condition::Compare(Compare::Eq, twice, once.clone());
        if !decide::follows(&goal, &[], n) {
            if let Some(xs) = decide::counterexample(&goal, n) {
                return Repetition::Refuted(xs);
            }
            open = true;
        }
    }
    if open {
        Repetition::Unresolved("no proof or counterexample within the search budget")
    } else {
        Repetition::Proved
    }
}
