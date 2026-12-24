//! A word choice can occur inside another expression. Both arms are
//! modeled, but only the selected value is evaluated at runtime.
use super::*;

// Recording a call or access unconditionally would change the trace.
// Check the syntactic boundary before lowering even the test. Nested
// choices check their own operands when visited by word().
fn pure(e: &Expr, depth: u8) -> bool {
    let Some(next) = depth.checked_sub(1) else {
        return false;
    };
    match e {
        Expr::Literal(..) | Expr::Ident(_) | Expr::If(_) => true,
        Expr::Unary { operand, .. } => pure(operand, next),
        Expr::Binary { left, right, .. } => pure(left, next) && pure(right, next),
        _ => false,
    }
}

impl Evaluator<'_> {
    pub(super) fn choice(&mut self, b: &IfStmt, scope: &Scope, depth: u8) -> Result<Term> {
        let Some(ElseBranch::Else(other)) = b.else_block.as_deref() else {
            return Err("word choice needs two expression arms");
        };
        let ([], Some(yes), [], Some(no)) = (
            b.then_block.stmts.as_slice(),
            &b.then_block.tail,
            other.stmts.as_slice(),
            &other.tail,
        ) else {
            return Err("word choice arms must contain only a value");
        };
        if !pure(&b.cond, depth) || !pure(yes, depth) || !pure(no, depth) {
            return Err("word choice needs pure local operands");
        }
        Ok(Term::If(
            self.guard(&b.cond, scope, depth)?.into(),
            self.word(yes, scope, depth)?.into(),
            self.word(no, scope, depth)?.into(),
        ))
    }
}
