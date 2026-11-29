//! GH #2068 (F.59): a receiver call on a text value, written as the path
//! call it means.
//!
//! For `x` of type `String` or `StringView`, `x.f(args)` is
//! `std::str::f(x, args)`; for a `Bytes`, a `BytesView` or a `BytesMut`,
//! `std::bytes::f(x, args)`; when that fn is public and takes the
//! receiver's type first. Only the check knows a receiver's type, so the
//! check decides: it types each such call as the path call it means and
//! records it by the call's node id (`TypingRecord::receiver_calls`).
//! The snapshot then rewrites each recorded call into that path call
//! ([`rewrite`]) and types the program again, so every pass after the
//! check (the effects, allocation and ownership analyses, the summaries,
//! lowering) reads the one call it would read had the program spelled the
//! path: a receiver call is classified exactly as the path call is,
//! because it is the path call.
//!
//! The rewritten call keeps its node id and its span, and its callee
//! spells the path at the method name's span, so a diagnostic about it
//! points where the name was written. Its receiver becomes its first
//! argument.

use std::collections::BTreeMap;

use hale_syntax::ast::*;

/// Whether `programs` hold a call the check may resolve as a receiver
/// call: a method call (`x.f(…)`, `x` not `self`) whose name is a public
/// fn of `std::str` or `std::bytes`, or (F.66) an operation of a
/// `bounded` list (`xs.push(x)`). A program with none is never typed to
/// decide.
pub fn any_candidate(programs: &mut [&mut Program]) -> bool {
    let mut found = false;
    for p in programs.iter_mut() {
        hale_syntax::json_gen::rewrite_items(&mut p.items, &mut |e: &mut Expr| {
            if let Expr::Call { callee, .. } = e {
                if let Expr::Field { receiver, name, .. } = callee.as_ref() {
                    if !matches!(receiver.as_ref(), Expr::KwSelf(_))
                        && (crate::stdlib_surface::is_receiver_fn_name(&name.name)
                            || hale_syntax::bounded_ops::is_op(&name.name))
                    {
                        found = true;
                    }
                }
            }
        });
        if found {
            return true;
        }
    }
    false
}

/// Whether `programs` hold a receiver call that may be a text source
/// (`x.words()`, [`hale_syntax::str_sources::receiver_source_shape`]): a
/// `for` or a chain over one is left as written until the snapshot
/// settles the receiver calls, which then desugars it.
pub fn any_deferred_source(programs: &mut [&mut Program]) -> bool {
    let mut found = false;
    for p in programs.iter_mut() {
        hale_syntax::json_gen::rewrite_items(&mut p.items, &mut |e: &mut Expr| {
            if hale_syntax::str_sources::receiver_source_shape(e) {
                found = true;
            }
        });
        if found {
            return true;
        }
    }
    false
}

/// Rewrite each call `calls` records (by node id) into the path call it
/// means: `x.f(args)` becomes `std::str::f(x, args)`. Returns how many
/// were rewritten.
pub fn rewrite(programs: &mut [&mut Program], calls: &BTreeMap<u32, Vec<String>>) -> usize {
    let mut n = 0;
    for p in programs.iter_mut() {
        hale_syntax::json_gen::rewrite_items(&mut p.items, &mut |e: &mut Expr| {
            let Expr::Call { callee, args, id, .. } = e else { return };
            if id.is_none() {
                return;
            }
            let Some(path) = calls.get(&id.0) else { return };
            let Expr::Field { receiver, name, .. } = callee.as_mut() else { return };
            let at = name.span;
            let receiver = std::mem::replace(receiver.as_mut(), Expr::Literal(Literal::Nil, at));
            **callee = Expr::Path(QualifiedName {
                segments: path.iter().map(|s| Ident::new(s.clone(), at)).collect(),
                span: at,
            });
            args.insert(0, receiver);
            n += 1;
        });
    }
    n
}

/// F.66: rewrite each call `calls` records (by node id) into the call of
/// the `bounded` operation it is: `xs.push(x)` becomes the call whose
/// callee is `.push` ([`hale_syntax::bounded_ops::callee_name`]) and whose
/// first argument is `xs`. The call keeps its node id and its span, and
/// its callee is at the method name's span. Returns how many were
/// rewritten.
pub fn rewrite_bounded(programs: &mut [&mut Program], calls: &BTreeMap<u32, &'static str>) -> usize {
    let mut n = 0;
    for p in programs.iter_mut() {
        n += rewrite_bounded_items(&mut p.items, calls);
    }
    n
}

/// [`rewrite_bounded`] over a program's items.
pub fn rewrite_bounded_items(items: &mut [TopDecl], calls: &BTreeMap<u32, &'static str>) -> usize {
    let mut n = 0;
    hale_syntax::json_gen::rewrite_items(items, &mut |e: &mut Expr| {
        let Expr::Call { callee, args, id, .. } = e else { return };
        if id.is_none() {
            return;
        }
        let Some(op) = calls.get(&id.0) else { return };
        let Expr::Field { receiver, name, .. } = callee.as_mut() else { return };
        let at = name.span;
        let receiver = std::mem::replace(receiver.as_mut(), Expr::Literal(Literal::Nil, at));
        **callee = Expr::Ident(Ident::new(hale_syntax::bounded_ops::callee_name(op), at));
        args.insert(0, receiver);
        n += 1;
    });
    n
}

/// F.66: the bundled stdlib's operations of `bounded` lists, written as
/// the calls the snapshot writes for a program's.
///
/// The stdlib is merged into every program after the program's snapshot
/// has settled, and its analysis copy is walked apart from any bundle
/// ([`crate::stdlib_bodies`]), so no check decides its calls. It is a
/// closed world the compiler ships, though, and a list in it is named one
/// of two ways: a local or a parameter its declaration writes as a
/// `bounded[T; N]` (`let mut out: bounded[String; 32] = []`), or a field
/// path ending in a field a stdlib record or locus declares as one and
/// none declares as anything else (`p.path_keys`, `h.counts`). Each
/// `xs.op(…)` with such a receiver is rewritten
/// ([`hale_syntax::bounded_ops::rewrite_where`]). `stdlib_bounded_calls_are_written`
/// holds the checker to the same answer: its walk of the stdlib resolves
/// no operation this left as a method call, and finds no written call on
/// anything but a list.
pub fn rewrite_stdlib_bounded(program: &mut Program) -> usize {
    use std::collections::BTreeSet;
    let mut bounded_fields: BTreeSet<String> = BTreeSet::new();
    let mut other_fields: BTreeSet<String> = BTreeSet::new();
    let aliases: BTreeSet<String> = program
        .items
        .iter()
        .filter_map(|it| match it {
            TopDecl::Type(t) if matches!(&t.body, TypeDeclBody::Alias(TypeExpr::Bounded { .. })) => {
                Some(t.name.name.clone())
            }
            _ => None,
        })
        .collect();
    let is_bounded = |te: &TypeExpr| match te {
        TypeExpr::Bounded { .. } => true,
        TypeExpr::Named { path, generic_args, .. } => {
            generic_args.is_empty() && path.segments.len() == 1 && aliases.contains(&path.segments[0].name)
        }
        _ => false,
    };
    let mut note = |name: &str, te: Option<&TypeExpr>| {
        if te.is_some_and(is_bounded) {
            bounded_fields.insert(name.to_string());
        } else {
            other_fields.insert(name.to_string());
        }
    };
    for it in &program.items {
        match it {
            TopDecl::Type(t) => {
                if let TypeDeclBody::Struct(fields) = &t.body {
                    for f in fields {
                        note(&f.name.name, Some(&f.ty));
                    }
                }
            }
            TopDecl::Locus(l) => {
                for m in &l.members {
                    match m {
                        LocusMember::Params(pb) => {
                            for p in &pb.params {
                                note(&p.name.name, p.ty.as_ref());
                            }
                        }
                        LocusMember::Type(t) => {
                            if let TypeDeclBody::Struct(fields) = &t.body {
                                for f in fields {
                                    note(&f.name.name, Some(&f.ty));
                                }
                            }
                        }
                        _ => {}
                    }
                }
            }
            _ => {}
        }
    }
    let fields: BTreeSet<String> = bounded_fields.difference(&other_fields).cloned().collect();
    let mut n = 0;
    for it in program.items.iter_mut() {
        let mut locals: BTreeSet<String> = BTreeSet::new();
        bounded_locals_of(it, &is_bounded, &mut locals);
        n += hale_syntax::bounded_ops::rewrite_where(std::slice::from_mut(it), &|receiver: &Expr| match receiver {
            Expr::Ident(i) => locals.contains(&i.name),
            Expr::Field { name, .. } => fields.contains(&name.name),
            _ => false,
        });
    }
    n
}

/// The names `item` declares as `bounded` lists: its parameters and the
/// `let`s its bodies write with a `bounded[T; N]` type.
fn bounded_locals_of(item: &TopDecl, is_bounded: &dyn Fn(&TypeExpr) -> bool, out: &mut std::collections::BTreeSet<String>) {
    fn block(b: &Block, is_bounded: &dyn Fn(&TypeExpr) -> bool, out: &mut std::collections::BTreeSet<String>) {
        for s in &b.stmts {
            stmt(s, is_bounded, out);
        }
    }
    fn if_stmt(i: &IfStmt, is_bounded: &dyn Fn(&TypeExpr) -> bool, out: &mut std::collections::BTreeSet<String>) {
        block(&i.then_block, is_bounded, out);
        match i.else_block.as_deref() {
            Some(ElseBranch::Else(b)) => block(b, is_bounded, out),
            Some(ElseBranch::ElseIf(n)) => if_stmt(n, is_bounded, out),
            None => {}
        }
    }
    fn stmt(s: &Stmt, is_bounded: &dyn Fn(&TypeExpr) -> bool, out: &mut std::collections::BTreeSet<String>) {
        match s {
            Stmt::Let { name, ty: Some(t), .. } if is_bounded(t) => {
                out.insert(name.name.clone());
            }
            Stmt::If(i) => if_stmt(i, is_bounded, out),
            Stmt::Match(m) => {
                for arm in &m.arms {
                    if let MatchArmBody::Block(b) = &arm.body {
                        block(b, is_bounded, out);
                    }
                }
            }
            Stmt::For { body, .. } | Stmt::While { body, .. } | Stmt::Block(body) | Stmt::ShmWrite { body, .. } => {
                block(body, is_bounded, out)
            }
            _ => {}
        }
    }
    fn body(
        params: &[Param],
        b: &Block,
        is_bounded: &dyn Fn(&TypeExpr) -> bool,
        out: &mut std::collections::BTreeSet<String>,
    ) {
        for p in params {
            if is_bounded(&p.ty) {
                out.insert(p.name.name.clone());
            }
        }
        block(b, is_bounded, out);
    }
    match item {
        TopDecl::Fn(f) => body(&f.params, &f.body, is_bounded, out),
        TopDecl::Locus(l) => {
            for m in &l.members {
                match m {
                    LocusMember::Fn(f) => body(&f.params, &f.body, is_bounded, out),
                    LocusMember::Lifecycle(lc) => body(&lc.params, &lc.body, is_bounded, out),
                    _ => {}
                }
            }
        }
        _ => {}
    }
}
