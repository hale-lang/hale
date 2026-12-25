//! A command whose cells are computed by several workers. Each worker is
//! a locus of the main one. Its `run` visits a range, and sends the
//! coordinates of a cell with a total of fresh draws. One collector adds
//! every total to a cell and prints after a fixed number of messages.
//! Omit the command if any statement, member or declaration says more
//! than that. Which cells a worker has is data: the replay checks that
//! the workers share out the draws of every cell.
use super::{draw, resolved, Evaluator};
use crate::typed_bodies::{CalleeRef, TypedBodies};
use hale_model::proof::{SampledCrew, SampledLine, SampledOutput, SampledTask, Term};
use hale_syntax::ast::*;
use std::collections::{BTreeMap, BTreeSet};

type Scope = BTreeMap<String, Term>;

const CELLS: usize = 4096;

struct Reader<'a, 'e> {
    loci: BTreeMap<&'a str, &'a LocusDecl>,
    topics: BTreeMap<&'a str, &'a TopicDecl>,
    types: BTreeMap<&'a str, &'a TypeDecl>,
    eval: &'e mut Evaluator<'a>,
    typed: &'e TypedBodies,
}

/// What a worker does at each cell, before the coordinates are matched.
struct Work<'a> {
    locus: &'a str,
    fields: u64,
    topic: &'a str,
    dims: Vec<u64>,
    /// The fields of the message over the loop indices. The total is None.
    sent: Vec<(&'a str, Option<Term>)>,
    draws: u64,
    domain: u64,
    callee: &'a str,
    slot: usize,
    /// Over the loop indices, then the draw. The slot holds zero.
    arguments: Vec<Term>,
}

struct Collector<'a> {
    locus: &'a str,
    handler: &'a str,
    topic: &'a str,
    /// The fields of the message, in the order of the declaration.
    payload: Vec<&'a str>,
    /// The words of the locus before its counter.
    before: u64,
    /// Over the fields of the message, in the order of the declaration.
    index: Term,
    added: &'a str,
    size: u64,
    expect: u64,
    header: Vec<SampledLine>,
}

fn name(x: &Expr) -> Option<&str> {
    match x {
        Expr::Ident(id) => Some(&id.name),
        _ => None,
    }
}

fn own_field(x: &Expr) -> Option<&str> {
    match x {
        Expr::Field { receiver, name, .. } if matches!(receiver.as_ref(), Expr::KwSelf(_)) => {
            Some(&name.name)
        }
        _ => None,
    }
}

fn cell_of(x: &Expr) -> Option<(&str, &Expr)> {
    match x {
        Expr::Index {
            receiver, index, ..
        } => Some((own_field(receiver)?, index)),
        _ => None,
    }
}

fn int(x: &Expr) -> Option<i64> {
    match x {
        Expr::Literal(Literal::Int(n), _) => Some(*n),
        _ => None,
    }
}

fn is_int(ty: &Option<TypeExpr>) -> bool {
    matches!(ty, None | Some(TypeExpr::Primitive(PrimType::Int, _)))
}

fn literal(x: &Expr) -> Option<&[StructInit]> {
    match x {
        Expr::Struct { inits, .. } => Some(inits),
        _ => None,
    }
}

fn built(x: &Expr) -> Option<&str> {
    match x {
        Expr::Struct { path, .. } => match &path.segments[..] {
            [id] => Some(&id.name),
            _ => None,
        },
        _ => None,
    }
}

fn topic(subject: &BusSubject) -> Option<&str> {
    match subject {
        BusSubject::Topic(id) => Some(&id.name),
        _ => None,
    }
}

fn printed<'a>(typed: &TypedBodies, stmt: &'a Stmt) -> Option<&'a Expr> {
    super::printed(typed, stmt)
}

/// A range from zero. Its end may be a constant of this worker.
fn range<'a>(
    eval: &mut Evaluator<'_>,
    scope: &Scope,
    stmt: &'a Stmt,
) -> Option<(&'a str, u64, &'a [Stmt])> {
    let Stmt::For {
        name,
        iter:
            Expr::Range {
                lo,
                hi,
                inclusive: false,
                ..
            },
        body,
        ..
    } = stmt
    else {
        return None;
    };
    let Term::Lit(n @ 1..) = eval.expression(hi, scope).ok()? else {
        return None;
    };
    (int(lo) == Some(0) && body.tail.is_none()).then_some((&name.name, n as u64, &body.stmts))
}

impl<'a> Reader<'a, '_> {
    /// Members this projection reads. Everything else can add behavior.
    fn plain(&self, l: &LocusDecl) -> bool {
        !l.export
            && !l.supervised
            && l.generics.is_empty()
            && l.annotations.is_empty()
            && l.form.is_none()
            && l.locality.is_none()
            && l.runs_under.is_none()
            && l.members.iter().all(|m| match m {
                LocusMember::Params(_)
                | LocusMember::Bus(_)
                | LocusMember::Placement(_)
                | LocusMember::Claims(_) => true,
                LocusMember::Lifecycle(lc) => {
                    matches!(lc.kind, LifecycleKind::Run)
                        || (lc.synthesized && lc.body.stmts.is_empty() && lc.body.tail.is_none())
                }
                LocusMember::Fn(_) => true,
                _ => false,
            })
    }

    fn params(&self, l: &'a LocusDecl) -> Vec<&'a ParamDecl> {
        l.members
            .iter()
            .filter_map(|m| match m {
                LocusMember::Params(b) => Some(&b.params),
                _ => None,
            })
            .flatten()
            .collect()
    }

    fn bus(&self, l: &'a LocusDecl) -> Vec<&'a BusMember> {
        l.members
            .iter()
            .filter_map(|m| match m {
                LocusMember::Bus(b) => Some(&b.members),
                _ => None,
            })
            .flatten()
            .collect()
    }

    fn methods(&self, l: &'a LocusDecl) -> Vec<&'a FnDecl> {
        l.members
            .iter()
            .filter_map(|m| match m {
                LocusMember::Fn(f) => Some(f),
                _ => None,
            })
            .collect()
    }

    fn run(&self, l: &'a LocusDecl) -> Option<&'a LifecycleDecl> {
        l.members.iter().find_map(|m| match m {
            LocusMember::Lifecycle(lc)
                if matches!(lc.kind, LifecycleKind::Run) && !lc.synthesized =>
            {
                Some(lc)
            }
            _ => None,
        })
    }

    /// An unkeyed topic without a bound. Its payload has only integers.
    fn payload(&self, topic: &str) -> Option<(&'a str, Vec<&'a str>)> {
        let t = self.topics.get(topic)?;
        if t.keyed_by.is_some()
            || t.bounded.is_some()
            || t.on_full_fail.is_some()
            || t.on_unmatched.is_some()
            || t.parent.is_some()
            || t.subject.is_some()
        {
            return None;
        }
        let TypeExpr::Named { path, .. } = &t.payload else {
            return None;
        };
        let [id] = &path.segments[..] else {
            return None;
        };
        let decl = self.types.get(id.name.as_str())?;
        let TypeDeclBody::Struct(fields) = &decl.body else {
            return None;
        };
        if !decl.generics.is_empty() {
            return None;
        }
        let names = fields
            .iter()
            .map(|f| {
                matches!(f.ty, TypeExpr::Primitive(PrimType::Int, _))
                    .then_some(f.name.name.as_str())
            })
            .collect::<Option<Vec<_>>>()?;
        Some((&decl.name.name, names))
    }

    fn work(&mut self, l: &'a LocusDecl, inits: &'a [StructInit]) -> Option<Work<'a>> {
        let [BusMember::Publish {
            subject,
            ty: None,
            alias: None,
            ..
        }] = self.bus(l)[..]
        else {
            return None;
        };
        let topic = topic(subject)?;
        if !self.methods(l).is_empty() {
            return None;
        }
        let run = self.run(l)?;
        if run.body.tail.is_some() || !run.params.is_empty() || run.ret.is_some() {
            return None;
        }
        // The worker cannot assign its own fields below, so an initial
        // literal is the value at every use.
        let mut scope = Scope::new();
        let params = self.params(l);
        for p in &params {
            let given = inits.iter().find(|i| i.name.name == p.name.name);
            let value = match (given, &p.init) {
                (Some(i), _) => &i.value,
                (None, ParamInit::Value(x)) => x,
                _ => return None,
            };
            if !matches!(p.ty, Some(TypeExpr::Primitive(PrimType::Int, _))) || p.serve.is_some() {
                return None;
            }
            scope.insert(format!("self.{}", p.name.name), Term::Lit(int(value)?));
        }
        if inits
            .iter()
            .any(|i| !params.iter().any(|p| p.name.name == i.name.name))
        {
            return None;
        }
        let mut used = BTreeSet::new();
        let mut dims = vec![];
        let mut body = &run.body.stmts[..];
        // Outer ranges, each with immutable locals before the next one.
        let (total, inner, send) = loop {
            while let [Stmt::Let {
                name,
                is_mut: false,
                ty,
                value,
                ..
            }, rest @ ..] = body
            {
                if !is_int(ty) || !used.insert(name.name.as_str()) {
                    return None;
                }
                let term = self.eval.expression(value, &scope).ok()?;
                scope.insert(name.name.clone(), term);
                body = rest;
            }
            match body {
                [Stmt::Let {
                    name,
                    is_mut: true,
                    ty,
                    value,
                    ..
                }, inner, send]
                    if is_int(ty) && int(value) == Some(0) =>
                {
                    if !used.insert(name.name.as_str()) {
                        return None;
                    }
                    break (name.name.as_str(), inner, send);
                }
                [stmt] => {
                    let (id, n, next) = range(self.eval, &scope, stmt)?;
                    if !used.insert(id) {
                        return None;
                    }
                    scope.insert(id.into(), Term::Arg(dims.len()));
                    dims.push(n);
                    body = next;
                }
                _ => return None,
            }
        };
        let (counter, draws, statements) = range(self.eval, &scope, inner)?;
        if !used.insert(counter) {
            return None;
        }
        let (assign, locals) = statements.split_last()?;
        let mut step = scope.clone();
        let mut domain = None;
        for local in locals {
            let Stmt::Let {
                name,
                is_mut: false,
                ty,
                value,
                ..
            } = local
            else {
                return None;
            };
            if !is_int(ty) || !used.insert(name.name.as_str()) {
                return None;
            }
            let term = match draw(self.typed, value) {
                Some(n) if domain.replace(n).is_none() => Term::Arg(dims.len()),
                Some(_) => return None,
                None => self.eval.expression(value, &step).ok()?,
            };
            step.insert(name.name.clone(), term);
        }
        let Stmt::Assign {
            target,
            op: AssignOp::Eq,
            value: call @ Expr::Call { args, .. },
            ..
        } = assign
        else {
            return None;
        };
        if target.head.name != total || !target.tail.is_empty() {
            return None;
        }
        let CalleeRef::Fn(callee) = resolved(self.typed, call)? else {
            return None;
        };
        let update = *self.eval.functions.get(callee.as_str())?;
        if update.params.len() != args.len() {
            return None;
        }
        let mut slot = None;
        let mut arguments = vec![];
        for (i, arg) in args.iter().enumerate() {
            arguments.push(if name(arg) == Some(total) {
                if slot.replace(i).is_some() {
                    return None;
                }
                Term::Lit(0)
            } else {
                self.eval.expression(arg, &step).ok()?
            });
        }
        let Stmt::Send {
            subject,
            value,
            or_disposition: None,
            ..
        } = send
        else {
            return None;
        };
        let (record, fields) = self.payload(topic)?;
        if name(subject) != Some(topic) || built(value) != Some(record) {
            return None;
        }
        let given = literal(value)?;
        if given.len() != fields.len() {
            return None;
        }
        let mut sent = vec![];
        for field in fields {
            let x = &given.iter().find(|i| i.name.name == field)?.value;
            sent.push((
                field,
                if name(x) == Some(total) {
                    None
                } else {
                    Some(self.eval.expression(x, &scope).ok()?)
                },
            ));
        }
        Some(Work {
            locus: &l.name.name,
            fields: params.len() as u64,
            topic,
            dims,
            sent,
            draws,
            domain: domain?,
            callee: &update.name.name,
            slot: slot?,
            arguments,
        })
    }

    fn collector(&mut self, l: &'a LocusDecl, inits: &[StructInit]) -> Option<Collector<'a>> {
        let [BusMember::Subscribe {
            subject,
            handler,
            ty: None,
            key_filter: None,
            bound: None,
            ..
        }] = self.bus(l)[..]
        else {
            return None;
        };
        let topic = topic(subject)?;
        let [f] = self.methods(l)[..] else {
            return None;
        };
        let [message] = &f.params[..] else {
            return None;
        };
        if !inits.is_empty()
            || self.run(l).is_some()
            || f.name.name != handler.name
            || f.fallible.is_some()
            || f.ret.is_some()
            || !f.decorators.is_empty()
            || f.body.tail.is_some()
        {
            return None;
        }
        // One array of zeros and one counter from zero.
        let params = self.params(l);
        let mut cells = None;
        let mut counter = None;
        for p in &params {
            let ParamInit::Value(init) = &p.init else {
                return None;
            };
            match (&p.ty, init) {
                (
                    Some(TypeExpr::Array {
                        elem,
                        size: Some(size),
                        ..
                    }),
                    Expr::ArrayRepeat { val, count, .. },
                ) if matches!(elem.as_ref(), TypeExpr::Primitive(PrimType::Int, _))
                    && int(val) == Some(0)
                    && int(size) == i64::try_from(*count).ok() =>
                {
                    if cells.replace((p.name.name.as_str(), *count)).is_some() {
                        return None;
                    }
                }
                (Some(TypeExpr::Primitive(PrimType::Int, _)), x) if int(x) == Some(0) => {
                    if counter.replace(p.name.name.as_str()).is_some() {
                        return None;
                    }
                }
                _ => return None,
            }
        }
        let ((cells, size), counter) = (cells?, counter?);
        let (_, fields) = self.payload(topic)?;
        let mut scope: Scope = fields
            .iter()
            .enumerate()
            .map(|(i, f)| (format!("{}.{f}", message.name.name), Term::Arg(i)))
            .collect();
        let mut used = BTreeSet::from([message.name.name.as_str()]);
        let mut body = &f.body.stmts[..];
        while let [Stmt::Let {
            name,
            is_mut: false,
            ty,
            value,
            ..
        }, rest @ ..] = body
        {
            if !is_int(ty) || !used.insert(name.name.as_str()) {
                return None;
            }
            let term = self.eval.expression(value, &scope).ok()?;
            scope.insert(name.name.clone(), term);
            body = rest;
        }
        let [Stmt::Assign {
            target: at,
            op: AssignOp::Eq,
            value: sum,
            ..
        }, Stmt::Assign {
            target: seen,
            op: AssignOp::Eq,
            value: next,
            ..
        }, Stmt::If(last)] = body
        else {
            return None;
        };
        let [LValueSeg::Field(field), LValueSeg::Index(index)] = &at.tail[..] else {
            return None;
        };
        let Expr::Binary {
            op: BinOp::Add,
            left,
            right,
            ..
        } = sum
        else {
            return None;
        };
        let (from, same) = cell_of(left)?;
        let Expr::Field {
            receiver,
            name: added,
            ..
        } = right.as_ref()
        else {
            return None;
        };
        let index = self.eval.expression(index, &scope).ok()?;
        if at.head.name != "self"
            || field.name != cells
            || from != cells
            || self.eval.expression(same, &scope).ok()? != index
            || name(receiver) != Some(message.name.name.as_str())
        {
            return None;
        }
        let one = |x: &Expr, op: BinOp| match x {
            Expr::Binary {
                op: o, left, right, ..
            } if *o == op && own_field(left) == Some(counter) => int(right),
            _ => None,
        };
        if seen.head.name != "self"
            || !matches!(&seen.tail[..], [LValueSeg::Field(f)] if f.name == counter)
            || one(next, BinOp::Add) != Some(1)
            || last.else_block.is_some()
            || last.then_block.tail.is_some()
        {
            return None;
        }
        let expect = u64::try_from(one(&last.cond, BinOp::Eq)?).ok()?;
        let (visit, lines) = last.then_block.stmts.split_last()?;
        let mut header = vec![];
        for line in lines {
            header.push(match printed(self.typed, line)? {
                Expr::Literal(Literal::String(s), _) if !s.chars().any(char::is_control) => {
                    SampledLine::Text(s.clone())
                }
                x => SampledLine::Signed(int(x)?),
            });
        }
        let (id, n, body) = range(self.eval, &Scope::new(), visit)?;
        let [line] = body else { return None };
        let (from, at) = cell_of(printed(self.typed, line)?)?;
        if n != size || from != cells || name(at) != Some(id) {
            return None;
        }
        // The compiler keeps the fields that are used most in front.
        let names: Vec<_> = params.iter().map(|p| p.name.name.clone()).collect();
        let first = *crate::locus_layout::physical_order(l, &names).first()?;
        let before = if names[first] == counter { 0 } else { size };
        Some(Collector {
            locus: &l.name.name,
            handler: &f.name.name,
            topic,
            payload: fields,
            before,
            index,
            added: &added.name,
            size,
            expect,
            header,
        })
    }
}

fn value(t: &Term, at: &[u64]) -> Option<i64> {
    t.bind::<usize, ()>(&mut |i| at.get(*i).map(|n| Term::Lit(*n as i64)).ok_or(()))
        .ok()
        .and_then(|t| number(&t))
}

fn number(t: &Term) -> Option<i64> {
    Some(match t {
        Term::Lit(n) => *n,
        Term::Add(a, b) => number(a)?.wrapping_add(number(b)?),
        Term::Sub(a, b) => number(a)?.wrapping_sub(number(b)?),
        Term::Mul(a, b) => number(a)?.wrapping_mul(number(b)?),
        Term::Neg(a) => number(a)?.wrapping_neg(),
        Term::Shl(a, k) => number(a)?.wrapping_shl(u32::from(*k)),
        _ => return None,
    })
}

fn positions(dims: &[u64]) -> Vec<Vec<u64>> {
    dims.iter().fold(vec![vec![]], |all, n| {
        all.iter()
            .flat_map(|p| (0..*n).map(|i| p.iter().copied().chain([i]).collect()))
            .collect()
    })
}

/// Write a term over the loop indices as one over the coordinates sent.
/// A coordinate stands for the exact term that computes it.
fn through(t: &Term, coords: &[Term], draw: usize) -> Option<Term> {
    if let Some(i) = coords.iter().position(|c| c == t) {
        return Some(Term::Arg(i + 1));
    }
    let both = |a: &Term, b: &Term| {
        Some((
            Box::new(through(a, coords, draw)?),
            Box::new(through(b, coords, draw)?),
        ))
    };
    Some(match t {
        Term::Lit(n) => Term::Lit(*n),
        Term::Arg(i) if *i == draw => Term::Arg(0),
        Term::Add(a, b) => both(a, b).map(|(a, b)| Term::Add(a, b))?,
        Term::Sub(a, b) => both(a, b).map(|(a, b)| Term::Sub(a, b))?,
        Term::Mul(a, b) => both(a, b).map(|(a, b)| Term::Mul(a, b))?,
        _ => return None,
    })
}

/// The fields that place a cell, in the order that makes the collector's
/// index run through a rectangle. The replay checks the order again.
fn order(works: &[Work<'_>], c: &Collector<'_>) -> Option<(Vec<usize>, Vec<u64>)> {
    let fields = (0..works[0].sent.len())
        .filter(|i| works[0].sent[*i].0 != c.added)
        .collect::<Vec<_>>();
    if fields.is_empty() || fields.len() > 3 {
        return None;
    }
    let mut points = BTreeMap::new();
    let mut jobs = 0;
    for w in works {
        if w.dims.iter().try_fold(1u64, |a, n| a.checked_mul(*n))? > CELLS as u64 {
            return None;
        }
        for q in positions(&w.dims) {
            jobs += 1;
            let at = w
                .sent
                .iter()
                .map(|(_, t)| match t {
                    Some(t) => u64::try_from(value(t, &q)?).ok(),
                    None => Some(0),
                })
                .collect::<Option<Vec<_>>>()?;
            let cell = u64::try_from(value(&c.index, &at)?).ok()?;
            if cell >= c.size || points.insert(cell, at.clone()).is_some_and(|old| old != at) {
                return None;
            }
        }
    }
    if jobs != c.expect || points.len() as u64 != c.size || jobs > CELLS as u64 {
        return None;
    }
    let mut orders = vec![vec![]];
    for _ in &fields {
        orders = orders
            .iter()
            .flat_map(|o: &Vec<usize>| {
                fields
                    .iter()
                    .filter(|f| !o.contains(f))
                    .map(|f| o.iter().copied().chain([*f]).collect())
            })
            .collect();
    }
    orders.into_iter().find_map(|o| {
        let axes = o
            .iter()
            .map(|f| points.values().map(|p| p[*f]).max().map(|n| n + 1))
            .collect::<Option<Vec<_>>>()?;
        if axes.iter().try_fold(1u64, |a, n| a.checked_mul(*n))? != c.size {
            return None;
        }
        positions(&axes)
            .iter()
            .zip(points.values())
            .all(|(p, at)| o.iter().map(|f| at[*f]).eq(p.iter().copied()))
            .then_some((o, axes))
    })
}

pub(super) fn project<'a>(
    programs: &[&'a Program],
    eval: &mut Evaluator<'a>,
    typed: &TypedBodies,
) -> Option<SampledOutput> {
    let items = || programs.iter().flat_map(|p| &p.items);
    let mut r = Reader {
        loci: BTreeMap::new(),
        topics: BTreeMap::new(),
        types: BTreeMap::new(),
        eval,
        typed,
    };
    for item in items() {
        let fresh = match item {
            TopDecl::Locus(l) => r.loci.insert(&l.name.name, l).is_none(),
            TopDecl::Topic(t) => r.topics.insert(&t.name.name, t).is_none(),
            TopDecl::Type(t) => r.types.insert(&t.name.name, t).is_none(),
            _ => true,
        };
        if !fresh {
            return None;
        }
    }
    let mut roots = r.loci.values().filter(|l| l.is_main);
    let root = *roots.next()?;
    if roots.next().is_some()
        || !r.plain(root)
        || r.run(root).is_some()
        || !r.methods(root).is_empty()
        || !r.bus(root).is_empty()
    {
        return None;
    }
    let main = *r.eval.functions.get("main")?;
    let [Stmt::Expr(start)] = &main.body.stmts[..] else {
        return None;
    };
    if main.body.tail.is_some()
        || !main.params.is_empty()
        || !main.decorators.is_empty()
        || main.ret.is_some()
        || main.fallible.is_some()
        || main.export
        || main.ffi.is_some()
        || main.rpc.is_some()
        || built(start) != Some(root.name.name.as_str())
        || !literal(start)?.is_empty()
    {
        return None;
    }
    let mut pinned = BTreeSet::new();
    for m in &root.members {
        let LocusMember::Placement(b) = m else {
            continue;
        };
        for e in &b.entries {
            if !e.constraints.is_empty() {
                return None;
            }
            match &e.spec {
                PlacementSpec::Pinned { replicas: None, .. } => {
                    pinned.insert(e.field.name.as_str());
                }
                PlacementSpec::Cooperative { pool: None, .. } => {}
                _ => return None,
            }
        }
    }
    let mut collector = None;
    let mut works = vec![];
    let mut threads = 0;
    for p in r.params(root) {
        let ParamInit::Value(x) = &p.init else {
            return None;
        };
        let l = *r.loci.get(built(x)?)?;
        if l.is_main || !r.plain(l) || p.serve.is_some() {
            return None;
        }
        let inits = literal(x)?;
        if let Some(c) = r.collector(l, inits) {
            // Its cells belong to the one thread that prints them.
            if pinned.contains(p.name.name.as_str()) || collector.replace(c).is_some() {
                return None;
            }
        } else {
            works.push(r.work(l, inits)?);
            threads += u64::from(pinned.contains(p.name.name.as_str()));
        }
    }
    let collector = collector?;
    let first = works.first()?;
    if works.iter().any(|w| {
        w.topic != collector.topic
            || (w.domain, w.callee, w.slot) != (first.domain, first.callee, first.slot)
            || w.sent
                .iter()
                .any(|(field, t)| t.is_none() != (*field == collector.added))
    }) {
        return None;
    }
    let (order, axes) = order(&works, &collector)?;
    let place = |t: &Term| {
        t.bind::<usize, ()>(&mut |i| order.iter().position(|f| f == i).map(Term::Arg).ok_or(()))
            .ok()
    };
    let index = place(&collector.index)?;
    // `order` has the coordinates as positions in the payload.
    let total = collector
        .payload
        .iter()
        .position(|f| *f == collector.added)?;
    let payload = order.iter().chain([&total]).map(|i| *i as u64).collect();
    let mut tasks = vec![];
    let mut arguments: Option<Vec<Term>> = None;
    for w in &works {
        let coords = order
            .iter()
            .map(|f| w.sent[*f].1.clone())
            .collect::<Option<Vec<_>>>()?;
        let closed = w
            .arguments
            .iter()
            .map(|t| through(t, &coords, w.dims.len()))
            .collect::<Option<Vec<_>>>()?;
        if arguments.get_or_insert_with(|| closed.clone()) != &closed {
            return None;
        }
        tasks.push(SampledTask {
            dims: w.dims.clone(),
            coords,
            draws: w.draws,
            arguments: w.arguments.clone(),
            locus: w.locus.into(),
            fields: w.fields,
        });
    }
    // The draws of one cell, over all of its workers.
    let mut shares = BTreeMap::<u64, u64>::new();
    for t in &tasks {
        for q in positions(&t.dims) {
            let at = t
                .coords
                .iter()
                .map(|c| u64::try_from(value(c, &q)?).ok())
                .collect::<Option<Vec<_>>>()?;
            *shares
                .entry(u64::try_from(value(&index, &at)?).ok()?)
                .or_default() += t.draws;
        }
    }
    let draws = *shares.values().next()?;
    if shares.values().any(|n| *n != draws) {
        return None;
    }
    let prefix = collector
        .header
        .iter()
        .map(|line| match line {
            SampledLine::Text(s) => s.clone(),
            SampledLine::Signed(n) => n.to_string(),
        })
        .collect();
    Some(SampledOutput {
        source: Err("several_workers"),
        prefix,
        axes,
        draws,
        domain: first.domain,
        callee: first.callee.into(),
        slot: first.slot,
        arguments: arguments?,
        crew: Some(SampledCrew {
            header: collector.header,
            tasks,
            index,
            size: collector.size,
            expect: collector.expect,
            threads,
            collector: collector.locus.into(),
            handler: collector.handler.into(),
            topic: collector.topic.into(),
            payload,
            counter: collector.before,
        }),
    })
}
