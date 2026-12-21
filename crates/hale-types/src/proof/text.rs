//! Closed chains of unary string operations. Each consumes the result
//! of the previous operation, starting with the sole string argument.
use hale_model::proof::TextOp;
use hale_syntax::ast::*;

fn chain(x: &Expr, input: &str, ops: &mut Vec<TextOp>, depth: usize) -> Option<()> {
    if depth > 16 {
        return None;
    }
    match x {
        Expr::Ident(i) if i.name == input => Some(()),
        Expr::Call { callee, args, .. } => {
            let [arg] = &args[..] else {
                return None;
            };
            let op = match callee.as_ref() {
                Expr::Path(p) => {
                    let [s, m, f] = &p.segments[..] else {
                        return None;
                    };
                    if s.name != "std" || m.name != "str" {
                        return None;
                    }
                    f.name.as_str()
                }
                Expr::Ident(i) => i.name.strip_prefix("std::str::")?,
                _ => return None,
            };
            let primitive = match op {
                "trim" => TextOp::Trim,
                "lower" => TextOp::Lower,
                "upper" => TextOp::Upper,
                _ => return None,
            };
            chain(arg, input, ops, depth + 1)?;
            ops.push(primitive);
            Some(())
        }
        _ => None,
    }
}

pub(super) fn project(f: &FnDecl) -> Option<Vec<TextOp>> {
    let [input] = &f.params[..] else {
        return None;
    };
    let string = |t: &TypeExpr| matches!(t, TypeExpr::Primitive(PrimType::String, _));
    if f.ffi.is_some()
        || f.fallible.is_some()
        || !f.generics.is_empty()
        || f.export
        || !f.decorators.is_empty()
        || input.default.is_some()
        || !string(&input.ty)
        || !f.ret.as_ref().is_some_and(string)
    {
        return None;
    }
    let value = match (&f.body.stmts[..], &f.body.tail) {
        ([Stmt::Return(Some(e), _)], None) => e,
        ([], Some(e)) => e.as_ref(),
        _ => return None,
    };
    let mut ops = vec![];
    chain(value, &input.name.name, &mut ops, 0)?;
    (!ops.is_empty()).then_some(ops)
}
