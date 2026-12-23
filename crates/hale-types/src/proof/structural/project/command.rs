//! Project a complete free command through the structural equation reader.
//! Only closed, total expressions can be substituted for immutable locals.
use super::{Reader, Scope, Sort, Value};
use crate::{proof::structural::visit, ty::Ty, typed_bodies::ViewTypes};
use hale_model::proof::structural::Command;
use hale_syntax::ast::*;
use std::collections::BTreeSet;

struct Entry<'a> {
    view: &'a ViewTypes,
    scope: Scope,
    locals: Vec<Value>,
    calls: BTreeSet<usize>,
    remaining: usize,
}

impl Entry<'_> {
    // Charge each occurrence, including every duplicated use. Previously
    // closed locals have already passed the same size and depth limits.
    fn close(&mut self, value: &mut Value, depth: u8) -> Option<()> {
        let d = depth.checked_sub(1)?;
        self.remaining = self.remaining.checked_sub(1)?;
        if let Value::Slot(i) = value {
            *value = self.locals.get(*i)?.clone();
        }
        if let Value::Apply(i, _) = value {
            self.calls.insert(*i);
        }
        match value {
            Value::Slot(_) => return None,
            Value::Lit(_) => (),
            Value::Construct(_, _, xs) | Value::Apply(_, xs) => {
                for x in xs {
                    self.close(x, d)?;
                }
            }
            Value::Binary(_, a, b) => {
                self.close(a, d)?;
                self.close(b, d)?;
            }
            Value::Branch(_, test, yes, no) => {
                for x in test.iter_mut() {
                    self.close(x, d)?;
                }
                self.close(yes, d)?;
                self.close(no, d)?;
            }
        }
        Some(())
    }

    fn read(&mut self, r: &Reader<'_, '_>, x: &Expr) -> Option<(Value, Sort)> {
        let sort = match self.view.typed(x)? {
            Ty::Prim(PrimType::Int) => Sort::Word,
            Ty::Named(name) => Sort::Data(r.ir.families.iter().position(|f| f.record == *name)?),
            _ => return None,
        };
        let mut v = r.expr(x, sort, &self.scope, 96).ok()?;
        self.close(&mut v, 96)?;
        Some((v, sort))
    }

    fn word(&mut self, r: &Reader<'_, '_>, x: &Expr) -> Option<Value> {
        let (v, sort) = self.read(r, x)?;
        (sort == Sort::Word).then_some(v)
    }
}

// A resolved builtin has no free-function target or omitted arguments.
fn builtin<'a>(r: &Reader<'_, '_>, stmt: &'a Stmt) -> Option<(&'a Expr, &'a [Expr])> {
    let Stmt::Expr(Expr::Call {
        id, callee, args, ..
    }) = stmt
    else {
        return None;
    };
    let calls = r.typed.omitted_args().calls_at(id.0, &[])?;
    if id.is_none()
        || calls.len() != 1
        || calls.iter().any(|c| c.callee.is_some() || c.from.is_some())
    {
        return None;
    }
    Some((callee, args))
}

fn equality<'a>(r: &Reader<'_, '_>, stmt: &'a Stmt) -> Option<(&'a Expr, &'a Expr)> {
    let (Expr::Path(path), args) = builtin(r, stmt)? else {
        return None;
    };
    let [std, test, op] = path.segments.as_slice() else {
        return None;
    };
    if std.name != "std" || test.name != "test" || r.sites.resolve(path).is_some() {
        return None;
    }
    // The message is evaluated even when the check passes. An arbitrary
    // expression there would need its own execution and effects evidence.
    let [args @ .., Expr::Literal(Literal::String(_), _)] = args else {
        return None;
    };
    match (op.name.as_str(), args) {
        (
            "assert",
            [Expr::Binary {
                op: BinOp::Eq,
                left,
                right,
                ..
            }],
        ) => Some((left, right)),
        ("assert_eq_int", [left, right]) => Some((left, right)),
        _ => None,
    }
}

pub(super) fn project(programs: &[&Program], r: &Reader<'_, '_>) -> Option<Command> {
    let mut entry = None;
    for program in programs {
        for (index, item) in program.items.iter().enumerate() {
            match item {
                TopDecl::Fn(f) if f.name.name == "main" => {
                    if entry.replace((index, f)).is_some() {
                        return None;
                    }
                }
                TopDecl::Fn(f) if f.name.name == "println" => return None,
                TopDecl::Locus(l) if l.is_main => return None,
                _ => (),
            }
        }
    }
    let (index, main) = entry?;
    if main.id.is_none()
        || !main.params.is_empty()
        || !main.generics.is_empty()
        || !main.decorators.is_empty()
        || main.ret.is_some()
        || main.fallible.is_some()
        || main.ffi.is_some()
        || main.export
        || main.rpc.is_some()
        || main.body.tail.is_some()
    {
        return None;
    }
    let (last, body) = main.body.stmts.split_last()?;
    let (Expr::Ident(print), [answer]) = builtin(r, last)? else {
        return None;
    };
    if print.name != "println" {
        return None;
    }
    // Each view is keyed by the expressions it actually typed. Select the
    // view for this declaration even if other input files have item index.
    let mut views = r
        .typed
        .views()
        .values()
        .filter_map(|rows| rows.get(index))
        .filter(|v| v.typed(answer).is_some());
    let view = views.next()?;
    if views.next().is_some() {
        return None;
    }
    let mut e = Entry {
        view,
        scope: Scope::new(),
        locals: Vec::new(),
        calls: BTreeSet::new(),
        remaining: 4096,
    };
    let mut equalities = Vec::new();
    for stmt in body {
        if let Stmt::Let {
            is_mut: false,
            name,
            value,
            ..
        } = stmt
        {
            let (v, sort) = e.read(r, value)?;
            if name.name == "println"
                || e.scope
                    .insert(name.name.clone(), (Value::Slot(e.locals.len()), sort))
                    .is_some()
            {
                return None;
            }
            e.locals.push(v);
        } else {
            let (a, b) = equality(r, stmt)?;
            equalities.push((e.word(r, a)?, e.word(r, b)?));
        }
    }
    let printed = e.word(r, answer)?;
    let mut order = Vec::new();
    let mut active = BTreeSet::new();
    // Validate unused initializers too. Substitution must not erase a call
    // that can fail, have effects or participate in mutual recursion.
    for i in e.calls {
        visit(r.ir, i, &mut order, &mut active).ok()?;
    }
    Some(Command {
        equalities,
        printed,
        order,
    })
}
