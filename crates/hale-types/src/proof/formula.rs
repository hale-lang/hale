//! Lower a pure clause. Names remain local until the group has been
//! resolved. Only the named binders introduce fresh words.
use hale_model::proof::{Compare, Condition, Formula, Predicate, Reference, Word};
use hale_syntax::ast::{BinOp, Expr, Literal, UnaryOp};

pub(super) fn comparison(op: BinOp) -> Result<Compare, &'static str> {
    Ok(match op {
        BinOp::Eq => Compare::Eq,
        BinOp::NotEq => Compare::Ne,
        BinOp::Lt => Compare::Lt,
        BinOp::LtEq => Compare::Le,
        BinOp::Gt => Compare::Gt,
        BinOp::GtEq => Compare::Ge,
        _ => return Err("expected a comparison of Int expressions"),
    })
}

fn app(e: &Expr) -> Option<(&str, &[Expr])> {
    let Expr::Call { callee, args, .. } = e else {
        return None;
    };
    let Expr::Ident(id) = callee.as_ref() else {
        return None;
    };
    Some((&id.name, args))
}

fn record_field(e: &Expr) -> Result<String, &'static str> {
    let mut path = Vec::new();
    let mut base = e;
    while let Expr::Field { receiver, name, .. } = base {
        if path.len() == 16 {
            return Err("field path exceeds the projection depth");
        }
        path.push(name.name.as_str());
        base = receiver;
    }
    if let Expr::Ident(row) = base {
        if row.name != "result" {
            path.push(row.name.as_str());
            path.reverse();
            return Ok(path.join("."));
        }
    }
    Err("expected a record field")
}

fn observation(e: &Expr, old: bool) -> Option<Reference> {
    use hale_syntax::ast::OrDisposition;
    let number = |x: &Expr| match x {
        Expr::Literal(Literal::Int(i), _) => Some(*i),
        Expr::Unary {
            op: UnaryOp::Neg,
            operand,
            ..
        } => match operand.as_ref() {
            Expr::Literal(Literal::Int(i), _) => Some(i.wrapping_neg()),
            _ => None,
        },
        _ => None,
    };
    let (call, fallback) = match e {
        Expr::Or {
            inner,
            disposition: OrDisposition::Substitute(x),
            ..
        } => (inner.as_ref(), Some(number(x)?)),
        _ => (e, None),
    };
    let Expr::Call { callee, args, .. } = call else {
        return None;
    };
    let Expr::Field { receiver, name, .. } = callee.as_ref() else {
        return None;
    };
    let field = record_field(receiver).ok()?;
    match (name.name.as_str(), args.as_slice(), fallback) {
        ("count", [], None) => Some(Reference::Count(field, old)),
        ("at" | "get", [i], Some(k)) => Some(Reference::Element(field, old, number(i)?, k)),
        _ => None,
    }
}

fn word(e: &Expr, depth: u8) -> Result<Word<Reference>, &'static str> {
    let next = depth
        .checked_sub(1)
        .ok_or("formula exceeds the projection depth")?;
    let lower = |x| word(x, next).map(Box::new);
    if let Some(r) = observation(e, false) {
        return Ok(Word::Arg(r));
    }
    Ok(match e {
        Expr::Unary {
            op: UnaryOp::BitNot,
            operand,
            ..
        } => Word::BitNot(lower(operand)?),
        Expr::Ident(id) if id.name == "result" => Word::Arg(Reference::Result),
        Expr::Ident(id) => Word::Arg(Reference::Current(id.name.clone())),
        Expr::Field { receiver, name, .. } if matches!(receiver.as_ref(), Expr::Ident(r) if r.name == "result") => {
            Word::Arg(Reference::Reply(name.name.clone()))
        }
        Expr::Field { .. } => Word::Arg(Reference::Current(record_field(e)?)),
        Expr::Literal(Literal::Int(k), _) => Word::Lit(*k),
        Expr::Unary {
            op: UnaryOp::Neg,
            operand,
            ..
        } => match word(operand, next)? {
            Word::Lit(n) => Word::Lit(n.wrapping_neg()),
            x => Word::Neg(x.into()),
        },
        Expr::Binary {
            op, left, right, ..
        } => match op {
            BinOp::Add => Word::Add(lower(left)?, lower(right)?),
            BinOp::Sub => Word::Sub(lower(left)?, lower(right)?),
            BinOp::Mul => Word::Mul(lower(left)?, lower(right)?),
            BinOp::BitAnd => Word::BitAnd(lower(left)?, lower(right)?),
            BinOp::BitOr => Word::BitOr(lower(left)?, lower(right)?),
            BinOp::BitXor => Word::BitXor(lower(left)?, lower(right)?),
            BinOp::Shl | BinOp::Shr => {
                let a = lower(left)?;
                match word(right, next)? {
                    Word::Lit(k @ 0..=63) => {
                        if matches!(op, BinOp::Shl) {
                            Word::Shl(a, k as u8)
                        } else {
                            Word::Shr(a, k as u8)
                        }
                    }
                    _ => return Err("a proven logical shift requires a count in 0..=63"),
                }
            }
            _ => return Err("expected Int arithmetic"),
        },
        _ => match app(e) {
            Some(("old", [Expr::Ident(id)])) if id.name != "result" => {
                Word::Arg(Reference::Old(id.name.clone()))
            }
            Some(("old", [field @ Expr::Field { .. }])) => {
                Word::Arg(Reference::Old(record_field(field)?))
            }
            Some(("old", [x @ (Expr::Call { .. } | Expr::Or { .. })])) => {
                Word::Arg(observation(x, true).ok_or("unsupported old observation")?)
            }
            Some(("choose", [cond, yes, no])) => {
                Word::If(condition(cond, next)?.into(), lower(yes)?, lower(no)?)
            }
            _ => return Err("expected an Int, a name, old(name), or choose(test, yes, no)"),
        },
    })
}

fn condition(e: &Expr, depth: u8) -> Result<Condition<Reference>, &'static str> {
    let next = depth
        .checked_sub(1)
        .ok_or("formula exceeds the projection depth")?;
    let lower = |x| condition(x, next).map(Box::new);
    Ok(match e {
        Expr::Literal(Literal::Bool(b), _) => Condition::Bool(*b),
        Expr::Binary {
            op, left, right, ..
        } => match op {
            BinOp::And => Condition::And(lower(left)?, lower(right)?),
            BinOp::Or => Condition::Or(lower(left)?, lower(right)?),
            _ => Condition::Compare(comparison(*op)?, word(left, next)?, word(right, next)?),
        },
        Expr::Unary {
            op: UnaryOp::Not,
            operand,
            ..
        } => Condition::Not(lower(operand)?),
        _ => match app(e) {
            Some(("implies", [p, q])) => Condition::Implies(lower(p)?, lower(q)?),
            _ => return Err("expected a boolean formula or implies(p, q)"),
        },
    })
}

pub fn lower(kind: &str, expr: &Expr, number: Option<i64>) -> Predicate {
    if kind == "deadline" {
        return match (number, app(expr)) {
            (
                Some(ns),
                Some((
                    "cost",
                    [Expr::Literal(Literal::Int(step), _), Expr::Literal(Literal::Int(delay), _)],
                )),
            ) if ns > 0 && *step > 0 && *delay >= 0 => Predicate::Budget {
                ns,
                step: *step,
                delay: *delay,
            },
            _ => Predicate::IllFormed(
                "expected cost(positive step ns, nonnegative scheduling ns)".into(),
            ),
        };
    }
    let mut binders = Vec::new();
    let mut e = expr;
    while let Some(("forall", [Expr::Ident(x), rest])) = app(e) {
        if x.name == "result" || binders.contains(&x.name) || binders.len() >= 32 {
            return Predicate::IllFormed("invalid, shadowed or excessive universal binder".into());
        }
        binders.push(x.name.clone());
        e = rest;
    }
    let body = match condition(e, 128) {
        Ok(x) => x,
        Err(why) => return Predicate::IllFormed(why.into()),
    };
    // Preserve the original law identities and compact wire forms.
    if binders.is_empty() {
        use Reference::*;
        match (kind, &body) {
            ("ensures", Condition::Compare(Compare::Eq, Word::Arg(Result), Word::Mul(x, k))) => {
                if let (Word::Arg(Current(name)), Word::Lit(multiplier)) = (x.as_ref(), k.as_ref())
                {
                    return Predicate::Ensures(name.clone(), *multiplier);
                }
            }
            (
                "invariant",
                Condition::Compare(Compare::Ge, Word::Arg(Current(name)), Word::Lit(minimum)),
            ) if !name.contains('.') => return Predicate::Invariant(name.clone(), *minimum),
            _ => {}
        }
    }
    let formula = Formula { binders, body };
    match kind {
        "ensures" => Predicate::Contract(formula),
        "invariant" => Predicate::State(formula),
        "preserves" => Predicate::Preserves(formula),
        _ => Predicate::IllFormed("unknown contract".into()),
    }
}
