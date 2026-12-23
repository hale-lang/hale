//! Project private membership operations, independently of any claim,
//! endpoint name, caller or request value. Interpret both outcomes of
//! the initial lookup. No other guard, publication or mutation escapes.
pub(in crate::proof) mod send;
use super::Sites;
use crate::typed_bodies::{AccessKind, CalleeRef, TypedBodies, ViewTypes};
use hale_model::proof::meaning::{Carrier, Kind, Meaning, Meanings};
use hale_model::proof::{DeliveryWord, Goal, KeyedLedger, Membership};
use hale_model::{KeyDomain, KeyValue};
use hale_syntax::ast::*;
use std::collections::BTreeMap;

type Record = BTreeMap<String, DeliveryWord>;

/// A publication of a bare integer cannot witness a nominal identity,
/// even when the observed bits coincide. The canonical name is resolved
/// once, before consulting either the route or the representation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::proof) enum Domain<'a> {
    Int,
    Identity(&'a str),
}

impl<'a> Domain<'a> {
    fn resolve(meanings: &Meanings, ty: &'a Meaning) -> Option<Self> {
        match ty {
            Meaning::Integer(Carrier::INT) => Some(Self::Int),
            Meaning::Scalar(name) => {
                let s = meanings.scalar(ty)?;
                (s.declaration == *name
                    && s.identity.as_ref() == Some(name)
                    && s.kind == Kind::Identity
                    && s.carrier == Carrier::INT
                    && s.range.is_none())
                .then_some(Self::Identity(name))
            }
            _ => None,
        }
    }

    fn identity(self) -> Option<&'a str> {
        match self {
            Self::Int => None,
            Self::Identity(name) => Some(name),
        }
    }

    fn name(self) -> &'a str {
        self.identity().unwrap_or("Int")
    }

    pub(super) fn accepts(self, domain: Option<&KeyDomain>) -> bool {
        match domain {
            Some(KeyDomain::AnyOfType(t)) => t == self.name(),
            Some(KeyDomain::Exact(values)) if self == Self::Int => {
                !values.is_empty() && values.iter().all(|v| matches!(v, KeyValue::Int(_)))
            }
            Some(KeyDomain::IntRange { min, max }) => self == Self::Int && min <= max,
            _ => false,
        }
    }

    pub(super) fn index_matches(self, meanings: &Meanings, rule: &KeyedLedger) -> bool {
        rule.identity.as_deref() == self.identity()
            && meanings
                .records
                .get(&rule.cell)
                .and_then(|fields| fields.get(&rule.index))
                .and_then(|slot| Domain::resolve(meanings, &slot.ty))
                == Some(self)
    }
}

pub(in crate::proof) fn correlation<'a>(
    meanings: &'a Meanings,
    q: &Goal,
    key: &str,
    declared: &str,
) -> Option<Domain<'a>> {
    let mut resolved = None;
    for topic in &q.topics {
        let field = meanings.topic_key(topic.topic?)?;
        let domain = Domain::resolve(meanings, &field.ty)?;
        if field.name != key
            || domain.name() != declared
            || resolved.replace(domain).is_some_and(|x| x != domain)
        {
            return None;
        }
    }
    resolved
}

struct Handler<'a> {
    meanings: &'a Meanings,
    sites: &'a Sites<'a>,
    types: &'a ViewTypes,
    param: &'a str,
    payload: &'a str,
    slot: &'a str,
    collection: &'a str,
    index: &'a str,
    storage: Membership,
}

fn named<'a>(sites: &'a Sites<'_>, ty: &'a TypeExpr) -> Option<&'a str> {
    let TypeExpr::Named {
        path, generic_args, ..
    } = ty
    else {
        return None;
    };
    if !generic_args.is_empty() {
        return None;
    }
    sites.resolve(path)
}

fn fields<'a>(sites: &'a Sites<'_>, meanings: &Meanings, name: &str) -> Option<&'a [StructField]> {
    let [decl] = sites.types.get(name)?.as_slice() else {
        return None;
    };
    let TypeDeclBody::Struct(fields) = &decl.body else {
        return None;
    };
    let slots = meanings.records.get(name)?;
    if !decl.generics.is_empty()
        || slots.len() != fields.len()
        || !fields.iter().all(|f| {
            slots
                .get(&f.name.name)
                .and_then(|slot| Domain::resolve(meanings, &slot.ty))
                .is_some()
        })
    {
        return None;
    }
    Some(fields)
}

pub(in crate::proof) fn project(
    l: &LocusDecl,
    sites: &Sites<'_>,
    typed: &TypedBodies,
    publications: &[(hale_model::ProvenanceId, hale_syntax::Span)],
    meanings: &Meanings,
) -> Option<(String, KeyedLedger)> {
    if l.export
        || l.form.is_some()
        || !l.annotations.is_empty()
        || !l.generics.is_empty()
        || sites
            .literals
            .get(l.name.name.as_str())
            .is_some_and(|v| v.iter().any(|i| !i.is_empty()))
    {
        return None;
    }
    let (mut slot, mut method) = (None, None);
    for member in &l.members {
        match member {
            LocusMember::Params(block) if slot.is_none() => {
                let [p] = block.params.as_slice() else {
                    return None;
                };
                slot = Some(p);
            }
            LocusMember::Fn(f) if method.is_none() => method = Some(f),
            LocusMember::Lifecycle(lc)
                if lc.synthesized && lc.body.stmts.is_empty() && lc.body.tail.is_none() => {}
            LocusMember::Bus(_) => {}
            _ => return None,
        }
    }
    let (p, f) = (slot?, method?);
    let [arg] = f.params.as_slice() else {
        return None;
    };
    let ParamInit::Value(Expr::Struct { path, inits, .. }) = &p.init else {
        return None;
    };
    let collection = named(sites, p.ty.as_ref()?)?;
    if p.serve.is_some()
        || !inits.is_empty()
        || sites.resolve(path)? != collection
        || f.decorators
            .iter()
            .any(|d| !matches!(d.name.as_str(), "unbounded" | "bounded_by" | "effects"))
        || f.rpc.is_some()
        || f.ffi.is_some()
        || f.fallible.is_some()
        || !f.generics.is_empty()
        || arg.default.is_some()
        || sites.external.contains(p.name.name.as_str())
    {
        return None;
    }
    let [decl] = sites.loci.get(collection)?.as_slice() else {
        return None;
    };
    let form = decl.form.as_ref()?;
    if !decl.generics.is_empty() || !form.args.is_empty() {
        return None;
    }
    let storage = match form.name.name.as_str() {
        "set" => Membership::Set,
        "hashmap" => Membership::HashMap,
        _ => return None,
    };
    let mut index = None;
    for m in &decl.members {
        match m {
            LocusMember::Capacity(c) if index.is_none() => {
                let [cell] = c.slots.as_slice() else {
                    return None;
                };
                if cell.kind != CapacitySlotKind::Pool || cell.as_parent_for.is_some() {
                    return None;
                }
                index = Some((
                    named(sites, &cell.elem_ty)?,
                    cell.indexed_by.as_ref()?.name.as_str(),
                ));
            }
            LocusMember::Lifecycle(lc)
                if lc.synthesized && lc.body.stmts.is_empty() && lc.body.tail.is_none() => {}
            _ => return None,
        }
    }
    // A read through a second receiver could let the collection escape,
    // even with no visible assignment to the slot itself.
    let mut reads = 0;
    for (body, a) in typed.param_accesses() {
        if a.locus != l.name.name || a.param != p.name.name {
            continue;
        }
        if body.0 != f.id.0
            || a.receiver.decl.0 != l.id.0
            || a.receiver.universe != crate::placement::SiteUniverse::User
            || a.reader.as_ref() != Some(&a.receiver)
            || !matches!(a.kind, AccessKind::Read)
        {
            return None;
        }
        reads += 1;
    }
    if reads != 2 {
        return None;
    }
    let payload = named(sites, &arg.ty)?;
    fields(sites, meanings, payload)?;
    let (cell, index) = index?;
    fields(sites, meanings, cell)?;
    let domain = Domain::resolve(meanings, &meanings.records.get(cell)?.get(index)?.ty)?;
    let first = f.body.stmts.first()?;
    let expr = match first {
        Stmt::If(test) => &test.cond,
        Stmt::Let { value, .. } => value,
        _ => return None,
    };
    let types = typed
        .views()
        .values()
        .flatten()
        .find(|t| t.has_expr(expr))?;
    let h = Handler {
        meanings,
        sites,
        types,
        param: &arg.name.name,
        payload,
        slot: &p.name.name,
        collection,
        storage,
        index,
    };
    let mut hit = Path::default();
    let mut miss = Path::default();
    h.walk(&f.body, true, &mut hit)?;
    h.walk(&f.body, false, &mut miss)?;
    if hit.guard != miss.guard || hit.reply.is_some() || hit.insert.is_some() {
        return None;
    }
    let span = miss.publication?;
    let mut matching = publications
        .iter()
        .filter(|(_, s)| span.start <= s.start && span.end >= s.end);
    let (publication, _) = *matching.next()?;
    if matching.next().is_some() {
        return None;
    }
    Some((
        format!("{}::{}", l.name.name, f.name.name),
        KeyedLedger {
            publication,
            slot: h.slot.into(),
            collection: collection.into(),
            cell: cell.into(),
            identity: domain.identity().map(String::from),
            storage,
            index: h.index.into(),
            guard: miss.guard?,
            reply: miss.reply?,
            insert: miss.insert?,
        },
    ))
}

#[derive(Default)]
struct Path {
    words: Record,
    guard: Option<DeliveryWord>,
    reply: Option<Record>,
    publication: Option<hale_syntax::Span>,
    insert: Option<DeliveryWord>,
}

impl Handler<'_> {
    fn word(&self, e: &Expr, path: &Path) -> Option<DeliveryWord> {
        match e {
            Expr::Ident(x) => path.words.get(&x.name).cloned(),
            Expr::Field { receiver, name, .. } if matches!(&**receiver, Expr::Ident(x) if x.name == self.param) => {
                Some(DeliveryWord::Field(name.name.clone()))
            }
            Expr::Literal(Literal::Int(n), _) => Some(DeliveryWord::Literal(*n)),
            _ => None,
        }
    }

    fn record(&self, e: &Expr, state: &Path) -> Option<Record> {
        match e {
            Expr::Ident(x) if x.name == self.param => Some(
                fields(self.sites, self.meanings, self.payload)?
                    .iter()
                    .map(|f| {
                        (
                            f.name.name.clone(),
                            DeliveryWord::Field(f.name.name.clone()),
                        )
                    })
                    .collect(),
            ),
            Expr::Struct { path, inits, .. } => {
                let fs = fields(self.sites, self.meanings, self.sites.resolve(path)?)?;
                // Implicit defaults may execute arbitrary code.
                if fs.len() != inits.len() {
                    return None;
                }
                let result: Record = inits
                    .iter()
                    .map(|f| Some((f.name.name.clone(), self.word(&f.value, state)?)))
                    .collect::<Option<_>>()?;
                (result.len() == fs.len()).then_some(result)
            }
            _ => None,
        }
    }

    fn operation<'e>(&self, expr: &'e Expr, lookup: bool) -> Option<&'e Expr> {
        let Expr::Call { callee, args, .. } = expr else {
            return None;
        };
        let [arg] = args.as_slice() else { return None };
        let Expr::Field { receiver, name, .. } = &**callee else {
            return None;
        };
        let expected = match (self.storage, lookup) {
            (Membership::Set, true) => "contains",
            (Membership::Set, false) => "insert",
            (Membership::HashMap, true) => "has",
            (Membership::HashMap, false) => "set",
        };
        if name.name != expected
            || !matches!(self.types.callee(expr), Some(CalleeRef::FormOp(owner)) if owner == self.collection)
            || !matches!(&**receiver, Expr::Field { receiver, name, .. }
                if name.name == self.slot && matches!(&**receiver, Expr::KwSelf(_)))
        {
            return None;
        }
        Some(arg)
    }

    // The return value says whether this path exits the method.
    fn walk(&self, block: &Block, present: bool, path: &mut Path) -> Option<bool> {
        if block.tail.is_some() {
            return None;
        }
        for stmt in &block.stmts {
            match stmt {
                Stmt::Let {
                    name,
                    is_mut: false,
                    value,
                    ..
                } if name.name != self.param && !path.words.contains_key(&name.name) => {
                    let w = self.word(value, path)?;
                    path.words.insert(name.name.clone(), w);
                }
                Stmt::If(test) if path.guard.is_none() && test.else_block.is_none() => {
                    let (cond, take) = match &test.cond {
                        Expr::Unary {
                            op: UnaryOp::Not,
                            operand,
                            ..
                        } => (&**operand, !present),
                        e => (e, present),
                    };
                    path.guard = Some(self.word(self.operation(cond, true)?, path)?);
                    if take {
                        let old = path.words.clone();
                        if self.walk(&test.then_block, present, path)? {
                            return Some(true);
                        }
                        path.words = old;
                    }
                }
                Stmt::Send {
                    value,
                    or_disposition: None,
                    subject: Expr::Ident(_) | Expr::Path(_),
                    span,
                    ..
                } if path.guard.is_some() && path.reply.is_none() => {
                    path.reply = Some(self.record(value, path)?);
                    path.publication = Some(*span);
                }
                Stmt::Expr(call) if path.reply.is_some() && path.insert.is_none() => {
                    let record = self.record(self.operation(call, false)?, path)?;
                    path.insert = Some(record.get(self.index)?.clone());
                }
                Stmt::Return(None, _) => return Some(true),
                _ => return None,
            }
        }
        Some(false)
    }
}
