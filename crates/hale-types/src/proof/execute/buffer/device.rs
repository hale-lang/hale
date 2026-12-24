//! A C call returning a status followed by a guarded fallback. Preserve
//! the exact input positions, declaration targets and status convention.
//! The external function is never symbolically evaluated.
use super::*;
use crate::typed_bodies::TypedBodies;
use hale_model::proof::DeviceCall;

fn ordinary(f: &FnDecl) -> bool {
    f.fallible.is_none()
        && f.rpc.is_none()
        && f.decorators.is_empty()
        && f.generics.is_empty()
        && matches!(f.ret, Some(TypeExpr::Primitive(PrimType::Int, _)))
        && f.params.iter().all(|p| p.default.is_none())
}

fn argument(f: &FnDecl, x: &Expr) -> Option<(usize, Option<usize>)> {
    let (param, index) = match x {
        Expr::Ident(name) => (name, None),
        Expr::Index {
            receiver, index, ..
        } => {
            let Expr::Ident(name) = receiver.as_ref() else {
                return None;
            };
            let Expr::Literal(Literal::Int(n), _) = index.as_ref() else {
                return None;
            };
            (name, Some(usize::try_from(*n).ok()?))
        }
        _ => return None,
    };
    let port = f.params.iter().position(|p| p.name.name == param.name)?;
    match (width(&f.params[port].ty).ok()?, index) {
        (None, None) => Some((port, None)),
        (Some(limit), Some(j)) if j < limit => Some((port, Some(j))),
        _ => None,
    }
}

impl Evaluator<'_> {
    pub(in crate::proof) fn device(&self, f: &FnDecl, typed: &TypedBodies) -> Option<DeviceCall> {
        let [Stmt::Let {
            is_mut: false,
            name,
            ty: None | Some(TypeExpr::Primitive(PrimType::Int, _)),
            value: Expr::Call {
                callee, args, id, ..
            },
            ..
        }, Stmt::If(branch), Stmt::Return(Some(Expr::Ident(result)), _)] = f.body.stmts.as_slice()
        else {
            return None;
        };
        if !ordinary(f)
            || f.ffi.is_some()
            || f.body.tail.is_some()
            || name.name != result.name
            || branch.else_block.is_some()
            || branch.then_block.tail.is_some()
            || f.params.iter().any(|p| p.name.name == name.name)
        {
            return None;
        }
        let Expr::Binary {
            op: BinOp::NotEq,
            left,
            right,
            ..
        } = &branch.cond
        else {
            return None;
        };
        let (Expr::Ident(status), Expr::Literal(Literal::Int(success), _)) =
            (left.as_ref(), right.as_ref())
        else {
            return None;
        };
        if status.name != name.name {
            return None;
        }
        let [Stmt::Expr(Expr::Call {
            callee: fallback,
            args: ports,
            id: nested,
            ..
        })] = branch.then_block.stmts.as_slice()
        else {
            return None;
        };

        // Preserve binding identity on both the outer invocation and
        // the recovery edge. No bare spelling is an alternate target.
        let mut scope: Scope = f
            .params
            .iter()
            .enumerate()
            .map(|(i, p)| (p.name.name.clone(), Term::Arg(i)))
            .collect();
        let foreign = self.direct(*id, callee, &scope).ok()?;
        program::check_target(*id, foreign.id, typed).ok()?;
        scope.insert(name.name.clone(), Term::Arg(f.params.len()));
        let host = self.direct(*nested, fallback, &scope).ok()?;
        program::check_target(*nested, host.id, typed).ok()?;
        if !ordinary(foreign)
            || !ordinary(host)
            || host.ffi.is_some()
            || foreign.ffi.as_ref()?.abi != "c"
            || foreign.params.len() != args.len()
            || !foreign
                .params
                .iter()
                .all(|p| matches!(p.ty, TypeExpr::Primitive(PrimType::Int, _)))
            || host.params.len() != ports.len()
            || f.params.len() != ports.len() + 1
        {
            return None;
        }
        // The fallback reuses the unchanged prefix of the wrapper's
        // signature. The last scalar is an opaque device handle.
        for (i, arg) in ports.iter().enumerate() {
            if !matches!(arg, Expr::Ident(p) if p.name == f.params[i].name.name)
                || width(&f.params[i].ty).ok()? != width(&host.params[i].ty).ok()?
            {
                return None;
            }
        }
        let (first, rest) = args.split_first()?;
        let (handle, None) = argument(f, first)? else {
            return None;
        };
        if handle != ports.len() {
            return None;
        }
        let reads = rest
            .iter()
            .map(|arg| argument(f, arg))
            .collect::<Option<Vec<_>>>()?;
        Some(DeviceCall {
            external: foreign.name.name.clone(),
            fallback: host.name.name.clone(),
            handle,
            reads,
            success: *success,
        })
    }
}
