//! F.66: a `bounded[T; N]` list's operations are method calls
//! (`xs.push(x)`, `xs.at(i)`, `xs.count()`), and the call each one is
//! once the check has decided it.
//!
//! Only the check knows a receiver is a `bounded` list (`xs.push(x)` on a
//! `@form(vec)` is the form's own method), so it decides, as it decides a
//! text value's receiver call (F.59): it records the call by its node id,
//! and the snapshot writes it as the call every pass after the check
//! reads — the intrinsic, with the receiver as its first argument and a
//! callee no program can spell ([`callee_name`]: the operation's name
//! after a `.`). A program's own fn of the same name (`fn count(r: Row)`)
//! is never that callee, so the two are told apart by the call itself,
//! with no rule about which declaration answers.

use crate::ast::Expr;

/// The operations of a `bounded[T; N]` list, by their method names.
pub const OPS: &[&str] = &["push", "at", "set", "count", "clear", "truncate"];

/// How many arguments `op` takes after its receiver, if it is one.
pub fn arity(op: &str) -> Option<usize> {
    match op {
        "count" | "clear" => Some(0),
        "push" | "at" | "truncate" => Some(1),
        "set" => Some(2),
        _ => None,
    }
}

/// Whether `name` is an operation's method name.
pub fn is_op(name: &str) -> bool {
    OPS.contains(&name)
}

/// The callee the snapshot writes for the operation `op`: its name after
/// a `.`, which the lexer never reads as an identifier.
pub fn callee_name(op: &str) -> String {
    format!(".{op}")
}

/// The operation a callee name written by [`callee_name`] calls.
pub fn op_of_name(name: &str) -> Option<&'static str> {
    let op = name.strip_prefix('.')?;
    OPS.iter().copied().find(|o| *o == op)
}

/// The operation `callee` calls, when it is one the snapshot wrote.
pub fn op_of_callee(callee: &Expr) -> Option<&'static str> {
    match callee {
        Expr::Ident(i) => op_of_name(&i.name),
        _ => None,
    }
}

/// The operation `call` is (`Expr::Call` with such a callee) and its
/// arguments, the list first.
pub fn op_call(call: &Expr) -> Option<(&'static str, &[Expr])> {
    match call {
        Expr::Call { callee, args, .. } => op_of_callee(callee).map(|op| (op, args.as_slice())),
        _ => None,
    }
}

/// Rewrite each `xs.op(…)` in `items` whose receiver `is_list` answers
/// for, and whose arguments the operation takes, into the call of the
/// operation ([`callee_name`], the list its first argument), keeping the
/// call's id and span. For code whose lists are known without a check:
/// the codecs' own holders, and the bundled stdlib. Returns how many were
/// rewritten.
pub fn rewrite_where(items: &mut [crate::ast::TopDecl], is_list: &dyn Fn(&Expr) -> bool) -> usize {
    use crate::ast::{Ident, Literal};
    let mut n = 0;
    crate::json_gen::rewrite_items(items, &mut |e: &mut Expr| {
        let Expr::Call { callee, args, .. } = e else { return };
        let Expr::Field { receiver, name, .. } = callee.as_mut() else { return };
        let Some(op) = OPS.iter().copied().find(|o| *o == name.name) else { return };
        if arity(op) != Some(args.len()) || !is_list(receiver) {
            return;
        }
        let at = name.span;
        let receiver = std::mem::replace(receiver.as_mut(), Expr::Literal(Literal::Nil, at));
        **callee = Expr::Ident(Ident::new(callee_name(op), at));
        args.insert(0, receiver);
        n += 1;
    });
    n
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn callee_round_trips_and_no_identifier_is_one() {
        for op in OPS {
            assert_eq!(op_of_name(&callee_name(op)), Some(*op));
            assert_eq!(op_of_name(op), None, "a written name is a program's");
        }
        assert_eq!(op_of_name(".len"), None);
    }
}
