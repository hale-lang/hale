//! Structural rankings and nonblocking closures use control syntax even
//! when no finite, expanded value term is available.
use super::{Evidence, Refusal};
use crate::listener_window::{visit_block, Visited};
use crate::typed_bodies::{TypedBodies, READ_BINDING};
use hale_model::proof::{Facts, Ranking};
use hale_syntax::ast::*;
use std::collections::{BTreeMap, BTreeSet};

fn scalar(e: &Expr, x: &str) -> bool {
    matches!(e, Expr::Literal(Literal::Int(_), _)) || variable(e, x)
}
fn variable(e: &Expr, x: &str) -> bool {
    matches!(e,Expr::Ident(id) if id.name==x)
}
fn subtract(e: &Expr, x: &str) -> Option<i64> {
    let Expr::Binary {
        op: BinOp::Sub,
        left,
        right,
        ..
    } = e
    else {
        return None;
    };
    let Expr::Literal(Literal::Int(n), _) = right.as_ref() else {
        return None;
    };
    variable(left, x).then_some(*n)
}

pub(super) fn ranking(f: &FnDecl) -> Option<Ranking> {
    super::signature(f).ok()?;
    if !f.decorators.is_empty() || f.rpc.is_some() || f.body.tail.is_some() {
        return None;
    }
    let [param] = &f.params[..] else { return None };
    let x = &param.name.name;
    let (counter, cond, negated, amount, exit) = match &f.body.stmts[..] {
        [Stmt::If(test), Stmt::Return(Some(Expr::Call { callee, args, .. }), _)] => {
            let [Stmt::Return(Some(base), _)] = &test.then_block.stmts[..] else {
                return None;
            };
            let [next] = &args[..] else { return None };
            if !scalar(base, x)
                || test.then_block.tail.is_some()
                || test.else_block.is_some()
                || !variable(callee, &f.name.name)
                || x == &f.name.name
            {
                return None;
            }
            (x, &test.cond, true, subtract(next, x)?, base)
        }
        [Stmt::Let {
            is_mut: true,
            name,
            ty,
            value,
            ..
        }, Stmt::While { cond, body, .. }, Stmt::Return(Some(end), _)] => {
            let v = &name.name;
            if !matches!(ty, None | Some(TypeExpr::Primitive(PrimType::Int, _)))
                || !variable(value, x)
                || !scalar(end, v)
                || body.tail.is_some()
            {
                return None;
            }
            let [Stmt::Assign {
                target, op, value, ..
            }] = &body.stmts[..]
            else {
                return None;
            };
            if &target.head.name != v || !target.tail.is_empty() {
                return None;
            }
            let k = match (op, value) {
                (AssignOp::MinusEq, Expr::Literal(Literal::Int(n), _)) => *n,
                (AssignOp::Eq, e) => subtract(e, v)?,
                _ => return None,
            };
            (v, cond, false, k, end)
        }
        _ => return None,
    };
    let Expr::Binary {
        op, left, right, ..
    } = cond
    else {
        return None;
    };
    let Expr::Literal(Literal::Int(threshold), _) = right.as_ref() else {
        return None;
    };
    if !variable(left, counter) || amount <= 0 {
        return None;
    }
    let strict = match (op, negated) {
        (BinOp::Gt, false) | (BinOp::LtEq, true) => true,
        (BinOp::GtEq, false) | (BinOp::Lt, true) => false,
        _ => return None,
    };
    let minimum = threshold.saturating_add(i64::from(strict));
    (minimum >= amount).then_some(Ranking {
        strict,
        threshold: *threshold,
        amount,
        exit: match exit {
            Expr::Literal(Literal::Int(n), _) => Some(*n),
            _ => None,
        },
    })
}

/// Admit only local operations over primitive words and direct calls.
/// Never infer an absence of waiting from an empty or incomplete effect row.
pub(super) fn dependencies(
    f: &FnDecl,
    typed: &TypedBodies,
    functions: &BTreeMap<&str, &FnDecl>,
) -> Option<Vec<String>> {
    super::signature(f).ok()?;
    if !f.decorators.is_empty() || f.rpc.is_some() {
        return None;
    }
    let mut ok = true;
    let mut edges = BTreeSet::new();
    // Free function bodies are evaluated outside an argument-default
    // path. Only the exact callee node is accounted for by a CallRow.
    // Every other read needs an unambiguous local binding at that site.
    let mut callees = BTreeSet::new();
    visit_block(&f.body, &mut |item| match item {
        Visited::Expr(e) => match e {
            Expr::Ident(id) => {
                if !callees.remove(&id.id.0) && typed.reads(id.id, &[]) != Some(READ_BINDING) {
                    ok = false;
                }
            }
            Expr::Literal(Literal::Int(_) | Literal::Bool(_), _) => {}
            Expr::Unary {
                op: UnaryOp::Neg | UnaryOp::Not,
                ..
            } => {}
            Expr::Binary {
                op:
                    BinOp::Add
                    | BinOp::Sub
                    | BinOp::Mul
                    | BinOp::And
                    | BinOp::Or
                    | BinOp::Eq
                    | BinOp::NotEq
                    | BinOp::Lt
                    | BinOp::Gt
                    | BinOp::LtEq
                    | BinOp::GtEq,
                ..
            } => {}
            Expr::Call {
                callee, id: call, ..
            } => {
                if let Expr::Ident(id) = callee.as_ref() {
                    let target = functions.get(id.name.as_str());
                    let sites = typed.omitted_args().calls_at(call.0, &[]);
                    ok &= target.is_some_and(|decl| {
                        sites.is_some_and(|rows| {
                            rows.len() == 1
                                && rows
                                    .iter()
                                    .all(|r| r.callee == Some(decl.id.0) && r.from.is_none())
                        })
                    });
                    callees.insert(id.id.0);
                    edges.insert(id.name.clone());
                } else {
                    ok = false
                }
            }
            _ => ok = false,
        },
        Visited::Stmt(stmt) => match stmt {
            Stmt::Let {
                ty: None | Some(TypeExpr::Primitive(PrimType::Int, _)),
                ..
            } => {}
            Stmt::Assign {
                target,
                op: AssignOp::Eq | AssignOp::PlusEq | AssignOp::MinusEq | AssignOp::StarEq,
                ..
            } if target.tail.is_empty() => {}
            Stmt::If(_)
            | Stmt::While { .. }
            | Stmt::Block(_)
            | Stmt::Break(_)
            | Stmt::Continue(_)
            | Stmt::Return(..) => {}
            _ => ok = false,
        },
        Visited::OrWait => ok = false,
        _ => {}
    });
    if !ok || !callees.is_empty() {
        return None;
    }
    Some(edges.into_iter().collect())
}

pub(super) fn closure<'a>(facts: &'a Facts, start: &'a str) -> Result<Evidence<'a>, Refusal> {
    let mut ids = BTreeMap::from([(start, 0usize)]);
    let mut graph = vec![];
    let mut queue = vec![start];
    while graph.len() < queue.len() {
        let name = queue[graph.len()];
        let deps = facts
            .functions
            .get(name)
            .and_then(|b| b.dependencies.as_deref())
            .ok_or_else(|| {
                Refusal::Missing(format!(
                    "needs a wait graph and blocking semantics for `{name}`"
                ))
            })?;
        let mut row = vec![];
        for callee in deps {
            let i = *ids.entry(callee).or_insert_with(|| {
                queue.push(callee);
                queue.len() - 1
            });
            row.push(i);
        }
        graph.push(row);
        if queue.len() > 512 {
            return Err(Refusal::Missing(
                "wait graph exceeds projection budget".into(),
            ));
        }
    }
    Ok(Evidence::NoWaitGraph { graph })
}

/// The exact back edge of an additive tail recurrence. Decreasing a
/// strictly positive signed input by one cannot wrap. Every other input
/// besides the accumulator must pass through unchanged. The evaluator
/// removes both evolving inputs before interpreting the increment.
pub(super) fn recurrence(f: &FnDecl) -> Option<(&str, &str, &Expr)> {
    let [Stmt::If(test), Stmt::Return(Some(Expr::Call { callee, args, .. }), _)] =
        &f.body.stmts[..]
    else {
        return None;
    };
    if f.body.tail.is_some()
        || test.then_block.tail.is_some()
        || test.else_block.is_some()
        || !variable(callee, &f.name.name)
        || args.len() != f.params.len()
    {
        return None;
    }
    let Expr::Binary {
        op: BinOp::LtEq,
        left,
        right,
        ..
    } = &test.cond
    else {
        return None;
    };
    let Expr::Ident(n) = left.as_ref() else {
        return None;
    };
    if !matches!(right.as_ref(), Expr::Literal(Literal::Int(0), _)) {
        return None;
    }
    let [Stmt::Return(Some(Expr::Ident(acc)), _)] = &test.then_block.stmts[..] else {
        return None;
    };
    if n.name == acc.name {
        return None;
    }
    let mut decreased = false;
    let mut step = None;
    for (p, argument) in f.params.iter().zip(args) {
        let name = &p.name.name;
        if name == &n.name {
            if subtract(argument, name) != Some(1) {
                return None;
            }
            decreased = true;
        } else if name == &acc.name {
            let Expr::Binary {
                op: BinOp::Add,
                left,
                right,
                ..
            } = argument
            else {
                return None;
            };
            if !variable(left, name) {
                return None;
            }
            step = Some(right.as_ref());
        } else if !variable(argument, name) {
            return None;
        }
    }
    decreased.then_some((n.name.as_str(), acc.name.as_str(), step?))
}
