//! Project all user statements of a closed command. Preserve every
//! assignment as a term over prior slots, including the operands of
//! calls removed by optimization. Unknown effects leave main open.
use super::execute::Evaluator;
use hale_model::proof::{Command, Facts, Print, Term};
use hale_syntax::ast::*;
use std::collections::BTreeMap;

fn push(c: &mut Command, term: Term, remaining: &mut usize) -> Option<usize> {
    *remaining = remaining.checked_sub(term.nodes())?;
    let i = c.slots.len();
    c.slots.push(term);
    Some(i)
}

fn empty_entry(l: &LocusDecl) -> bool {
    l.is_main
        && !l.export
        && l.annotations.is_empty()
        && l.generics.is_empty()
        && l.members.iter().all(|m| match m {
            LocusMember::Claims(_) | LocusMember::Type(_) | LocusMember::Const(_) => true,
            LocusMember::Lifecycle(lc) => {
                lc.synthesized && lc.body.stmts.is_empty() && lc.body.tail.is_none()
            }
            _ => false,
        })
}

pub(super) fn project(
    programs: &[&Program],
    facts: &Facts,
    eval: &mut Evaluator<'_>,
) -> Option<Command> {
    let mut roots = programs
        .iter()
        .flat_map(|p| &p.items)
        .filter_map(|i| match i {
            TopDecl::Locus(l) if l.is_main => Some(l),
            _ => None,
        });
    let root = roots.next()?;
    if roots.next().is_some() || !empty_entry(root) || eval.functions.contains_key("println") {
        return None;
    }
    let main = *eval.functions.get("main")?;
    if main.body.tail.is_some()
        || !main.params.is_empty()
        || !main.decorators.is_empty()
        || main.ret.is_some()
        || main.fallible.is_some()
        || main.export
        || main.ffi.is_some()
    {
        return None;
    }
    let [Stmt::Expr(Expr::Struct { path, inits, .. }), body @ .., Stmt::Expr(Expr::Call { callee, args, .. })] =
        &main.body.stmts[..]
    else {
        return None;
    };
    if !matches!(&path.segments[..],[id] if id.name==root.name.name)
        || !inits.is_empty()
        || !matches!(callee.as_ref(),Expr::Ident(id) if id.name=="println")
    {
        return None;
    }
    let [answer] = &args[..] else { return None };
    let mut c = Command {
        root: root.name.name.clone(),
        ..Command::default()
    };
    if body.is_empty() {
        if let Expr::Call { callee, args, .. } = answer {
            if let (Expr::Ident(f), [Expr::Literal(Literal::String(input), _)]) =
                (callee.as_ref(), &args[..])
            {
                if input.len() > 512 || input.contains('\0') {
                    return None;
                }
                c.output = Print::Text {
                    input: input.clone(),
                    ops: facts.text.get(&f.name)?.clone(),
                };
                return Some(c);
            }
        }
    }
    let mut locs = BTreeMap::new();
    let mut scope = BTreeMap::new();
    let mut budget = 16384;
    for stmt in body {
        match stmt {
            Stmt::Let {
                is_mut: false,
                name,
                value: Expr::Struct { path, inits, .. },
                ..
            } => {
                let [ty] = &path.segments[..] else {
                    return None;
                };
                let machine = facts.states.get(&ty.name)?.as_ref().ok()?;
                if machine.composed
                    || !inits.is_empty()
                    || scope.contains_key(&name.name)
                    || locs.contains_key(&name.name)
                {
                    return None;
                }
                if !machine.bounded.is_empty() {
                    return None;
                }
                let mut receiver = vec![];
                for (field, value) in machine.fields.iter().zip(machine.initial.first()?) {
                    let slot = push(&mut c, value.clone(), &mut budget)?;
                    scope.insert(format!("{}.{}", name.name, field), Term::Arg(slot));
                    receiver.push(slot);
                }
                locs.insert(name.name.clone(), (machine, c.receivers.len()));
                c.owners.push(ty.name.clone());
                c.receivers.push(receiver);
            }
            Stmt::Let {
                is_mut: false,
                name,
                value,
                ty: None | Some(TypeExpr::Primitive(PrimType::Int, _)),
                ..
            } => {
                if locs.contains_key(&name.name) || scope.contains_key(&name.name) {
                    return None;
                }
                let slot = push(&mut c, eval.expression(value, &scope).ok()?, &mut budget)?;
                scope.insert(name.name.clone(), Term::Arg(slot));
            }
            Stmt::Expr(Expr::Call { callee, args, .. }) => {
                let Expr::Field { receiver, name, .. } = callee.as_ref() else {
                    return None;
                };
                let Expr::Ident(id) = receiver.as_ref() else {
                    return None;
                };
                let &(machine, index) = locs.get(&id.name)?;
                let update = machine.updates.iter().find(|u| u.method == name.name)?;
                if update.parameters != args.len() {
                    return None;
                }
                let mut inputs = c.receivers[index].clone();
                for arg in args {
                    inputs.push(push(
                        &mut c,
                        eval.expression(arg, &scope).ok()?,
                        &mut budget,
                    )?);
                }
                // All fields on the RHS see the same pre-call snapshot.
                for (i, after) in update.after.iter().enumerate() {
                    let term = after
                        .bind(&mut |x| inputs.get(*x).copied().map(Term::Arg).ok_or(()))
                        .ok()?;
                    let slot = push(&mut c, term, &mut budget)?;
                    c.receivers[index][i] = slot;
                    scope.insert(
                        format!("{}.{}", id.name, machine.fields[i]),
                        Term::Arg(slot),
                    );
                }
                c.commits += 1;
            }
            _ => return None,
        }
    }
    c.output = Print::Signed(push(
        &mut c,
        eval.expression(answer, &scope).ok()?,
        &mut budget,
    )?);
    (c.slots.len() <= 512).then_some(c)
}
