//! A standalone, unconditional send. Keep parameter positions and
//! declaration order, independent of field initializer order. A site
//! describes the payload on invocation. It does not imply delivery.
use super::{fields, Domain, Sites};
use hale_model::{
    proof::{meaning::Meaning, Facts, SendWord},
    FunctionId, ProvenanceId, Publish, PublishDisposition,
};
use hale_syntax::{ast::*, Span};

pub(in crate::proof) fn project(
    f: &FnDecl,
    id: FunctionId,
    facts: &mut Facts,
    sites: &Sites<'_>,
    publishes: &[Publish],
    spans: &[(ProvenanceId, Span)],
) -> Option<()> {
    let [Stmt::Send {
        subject,
        value: Expr::Struct { path, inits, .. },
        or_disposition: None,
        span,
        ..
    }] = f.body.stmts.as_slice()
    else {
        return None;
    };
    if f.body.tail.is_some()
        || f.ret.is_some()
        || f.fallible.is_some()
        || f.ffi.is_some()
        || f.rpc.is_some()
        || !f.generics.is_empty()
        || f.decorators
            .iter()
            .any(|d| !matches!(d.name.as_str(), "unbounded" | "bounded_by" | "effects"))
        || f.params.iter().any(|p| p.default.is_some())
    {
        return None;
    }
    let m = &facts.meanings;
    let sig = m.functions.get(&id)?;
    if sig.params.len() != f.params.len()
        || sig.error.is_some()
        || !sig
            .params
            .iter()
            .zip(&f.params)
            .all(|(p, x)| p.name == x.name.name)
        || m.conversions.get(&id).is_some_and(|cs| !cs.is_empty())
    {
        return None;
    }
    let mut candidates = publishes.iter().filter(|p| p.function == id);
    let send = candidates.next()?;
    if candidates.next().is_some()
        || send.site != 0
        || send.in_loop
        || send.disposition != PublishDisposition::Default
    {
        return None;
    }
    let mut hits = spans.iter().filter(|(p, _)| *p == send.provenance);
    let (_, at) = hits.next()?;
    if hits.next().is_some() || span.start > at.start || span.end < at.end {
        return None;
    }
    let declared = m.topics.get(&send.declared_topic?)?;
    let subject = match subject {
        Expr::Ident(x) => &x.name,
        Expr::Path(q) => sites.resolve(q)?,
        _ => return None,
    };
    let Meaning::Record(name) = &declared.ty else {
        return None;
    };
    if declared.name != subject || sites.resolve(path)? != name {
        return None;
    }
    let schema = fields(sites, m, name)?;
    if schema.len() != inits.len() {
        return None;
    }
    let mut report = Vec::with_capacity(schema.len());
    for field in schema {
        let key = &field.name.name;
        let ty = &m.records.get(name)?.get(key)?.ty;
        let mut values = inits.iter().filter(|i| i.name.name == *key);
        let e = &values.next()?.value;
        if values.next().is_some() {
            return None;
        }
        let at = e.span();
        let result = m.expression(id, at.start.0, at.end.0)?;
        let value = match e {
            Expr::Ident(x) => {
                let mut matches = sig
                    .params
                    .iter()
                    .enumerate()
                    .filter(|(_, p)| p.name == x.name);
                let (i, p) = matches.next()?;
                if matches.next().is_some() || &p.ty != ty || result != ty {
                    return None;
                }
                SendWord::Param(i)
            }
            Expr::Literal(Literal::Int(n), _)
                if result == ty && Domain::resolve(m, ty).is_some() =>
            {
                SendWord::Literal(*n)
            }
            _ => return None,
        };
        report.push((key.clone(), value));
    }
    facts.sends.insert((id, send.provenance), report);
    Some(())
}
