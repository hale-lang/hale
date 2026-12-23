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

#[cfg(test)]
mod tests {
    use super::*;
    use hale_frontend::snapshot::{Config, Snapshot};
    use hale_model::ApplicationModel;

    fn model(src: &str) -> ApplicationModel {
        let program = hale_syntax::parse_source(src).unwrap();
        let Ok(snap) = Snapshot::from_program(program, vec![], Config::check(true, false)) else {
            panic!("snapshot")
        };
        snap.demand_model().expect("checked sender").clone()
    }

    #[test]
    fn operands_follow_declarations_and_parameter_positions() {
        let src = include_str!("../../../../../../tests/lean/verification/identity_send.hl");
        for (source, first, second) in [
            (src.to_owned(), 0, 1),
            (
                src.replace("serial: key", "serial: other")
                    .replace("alternate: other", "alternate: key"),
                1,
                0,
            ),
        ] {
            let app = model(&source);
            let [p] = app.relations.publishes.as_slice() else {
                panic!("site")
            };
            let facts = &app.analyses.proof_bodies;
            let m = &facts.meanings;
            assert_eq!(m.functions[&p.function].name, "Sender::send");
            assert_eq!(facts.sends.len(), 1, "{:?}", m.functions[&p.function]);
            assert_eq!(
                facts.sends[&(p.function, p.provenance)],
                [
                    ("alternate".into(), SendWord::Param(second)),
                    ("lane".into(), SendWord::Param(2)),
                    ("serial".into(), SendWord::Param(first)),
                    ("region".into(), SendWord::Literal(7))
                ]
            );
        }
        for bad in [
            src.replace("Records <-", "if key == other { return; } Records <-"),
            src.replace("region: 7", "region: 7 + 1"),
            src.replace("region: Int;", "region: Int = 7;")
                .replace("region: 7, ", ""),
        ] {
            assert_ne!(bad, src);
            let app = model(&bad);
            assert_eq!(app.relations.publishes.len(), 1);
            assert!(app.analyses.proof_bodies.sends.is_empty());
        }
    }

    #[test]
    fn a_guarded_reply_and_a_hook_are_not_straight_line_methods() {
        let app = model(include_str!(
            "../../../../../../tests/lean/verification/identity_wasm.hl"
        ));
        let facts = &app.analyses.proof_bodies;
        assert_eq!(facts.sends.len(), 1);
        let (&(id, site), payload) = facts.sends.iter().next().unwrap();
        assert_eq!(facts.meanings.functions[&id].name, "Gateway::send");
        assert_eq!(payload, &[("id".into(), SendWord::Param(0))]);
        assert!(app
            .relations
            .publishes
            .iter()
            .any(|p| p.function == id && p.provenance == site));
        assert_eq!(facts.keyed_ledgers.len(), 1);
        let other = model(include_str!(
            "../../../../../../tests/lean/verification/identity_session.hl"
        ));
        assert!(other.analyses.proof_bodies.sends.is_empty());
        assert_eq!(other.analyses.proof_bodies.keyed_ledgers.len(), 1);
    }
}
