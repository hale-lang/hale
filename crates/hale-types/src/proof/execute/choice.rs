//! A word choice can occur inside another expression. Both arms are
//! modeled, but only the selected value is evaluated at runtime.
use super::*;

// Recording a call or access unconditionally would change the trace.
// Check the syntactic boundary before lowering even the test. Nested
// choices check their own operands when visited by word().
fn pure_if(b: &IfStmt, depth: u8) -> bool {
    let Some(next) = depth.checked_sub(1) else {
        return false;
    };
    if !b.then_block.stmts.is_empty() || !pure(&b.cond, next) {
        return false;
    }
    let Some(yes) = &b.then_block.tail else {
        return false;
    };
    if !pure(yes, next) {
        return false;
    }
    match b.else_block.as_deref() {
        Some(ElseBranch::Else(other)) => {
            other.stmts.is_empty() && other.tail.as_ref().is_some_and(|no| pure(no, next))
        }
        Some(ElseBranch::ElseIf(elif)) => pure_if(elif, next),
        None => false,
    }
}

fn pure(e: &Expr, depth: u8) -> bool {
    let Some(next) = depth.checked_sub(1) else {
        return false;
    };
    match e {
        Expr::Literal(..) | Expr::Ident(_) => true,
        Expr::If(inner) => pure_if(inner, next),
        Expr::Unary { operand, .. } => pure(operand, next),
        Expr::Binary { left, right, .. } => pure(left, next) && pure(right, next),
        _ => false,
    }
}

impl Evaluator<'_> {
    pub(super) fn choice(&mut self, b: &IfStmt, scope: &Scope, depth: u8) -> Result<Term> {
        let ([], Some(yes)) = (b.then_block.stmts.as_slice(), &b.then_block.tail) else {
            return Err("word choice arms must contain only a value");
        };
        if !pure(&b.cond, depth) || !pure(yes, depth) {
            return Err("word choice needs pure local operands");
        }
        let no_term = match b.else_block.as_deref() {
            Some(ElseBranch::Else(other)) => {
                let ([], Some(no)) = (other.stmts.as_slice(), &other.tail) else {
                    return Err("word choice arms must contain only a value");
                };
                if !pure(no, depth) {
                    return Err("word choice needs pure local operands");
                }
                self.word(no, scope, depth)?
            }
            Some(ElseBranch::ElseIf(elif)) => self.choice(elif, scope, depth)?,
            None => return Err("word choice needs two expression arms"),
        };
        Ok(Term::If(
            self.guard(&b.cond, scope, depth)?.into(),
            self.word(yes, scope, depth)?.into(),
            no_term.into(),
        ))
    }
}
