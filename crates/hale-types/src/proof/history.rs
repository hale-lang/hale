//! Projection of a serialized, per-key reply ledger. The supported
//! session ends on worker replacement. No persistent storage is inferred.
use super::{state::Sites, Evidence, Refusal};
use hale_model::{
    proof::{Goal, Ledger},
    ApplicationModel, Capacity, KeyPredicate, KeyValue, PublishDisposition, Trigger,
};
use hale_syntax::ast::*;
use Refusal::{Invalid, Missing, Violated};

/// Eligibility of a complete sender step, independent of its caller
/// and the compiled form. Resolve its publication by function id.
pub(super) fn sender(l: &LocusDecl, f: &FnDecl) -> bool {
    !l.export
        && l.annotations.is_empty()
        && l.generics.is_empty()
        && !f.export
        && f.decorators.is_empty()
        && f.generics.is_empty()
        && f.params.is_empty()
        && f.ret.is_none()
        && f.fallible.is_none()
        && f.rpc.is_none()
        && f.ffi.is_none()
        && f.body.tail.is_none()
        && matches!(f.body.stmts.as_slice(), [Stmt::Send {
            value: Expr::Struct { inits, .. },
            or_disposition: Some(OrDisposition::Raise(_)),
            ..
        }] if inits.len() == 1 && inits.iter().all(|i| matches!(i.value, Expr::Literal(Literal::Int(_), _))))
}

pub(super) fn ledger(l: &LocusDecl, sites: &Sites<'_>) -> Option<(String, Ledger)> {
    if l.export
        || !l.annotations.is_empty()
        || !l.generics.is_empty()
        || sites
            .literals
            .get(l.name.name.as_str())
            .is_some_and(|v| v.iter().any(|i| !i.is_empty()))
    {
        return None;
    }
    let (mut flag, mut handler) = (None, None);
    for item in &l.members {
        match item {
            LocusMember::Params(pb) if flag.is_none() => {
                let [p] = pb.params.as_slice() else {
                    return None;
                };
                if p.serve.is_some()
                    || sites.external.contains(p.name.name.as_str())
                    || !matches!(p.ty, Some(TypeExpr::Primitive(PrimType::Bool, _)))
                {
                    return None;
                }
                let ParamInit::Value(Expr::Literal(Literal::Bool(initial), _)) = &p.init else {
                    return None;
                };
                flag = Some((&p.name.name, *initial))
            }
            LocusMember::Fn(f)
                if handler.is_none()
                    && f.params.len() == 1
                    && f.decorators.is_empty()
                    && f.rpc.is_none()
                    && f.ffi.is_none()
                    && f.fallible.is_none()
                    && f.generics.is_empty()
                    && f.body.tail.is_none() =>
            {
                handler = Some(f)
            }
            LocusMember::Lifecycle(lc)
                if lc.synthesized && lc.body.stmts.is_empty() && lc.body.tail.is_none() => {}
            LocusMember::Bus(_) => {}
            _ => return None,
        }
    }
    let (name, initial) = flag?;
    let f = handler?;
    let [Stmt::If(test), Stmt::Send {
        value: Expr::Struct { inits, .. },
        or_disposition: Some(OrDisposition::Raise(_)),
        ..
    }, Stmt::Assign {
        target,
        op: AssignOp::Eq,
        value: Expr::Literal(Literal::Bool(mark), _),
        ..
    }] = &f.body.stmts[..]
    else {
        return None;
    };
    if !matches!(test.then_block.stmts.as_slice(), [Stmt::Return(None, _)])
        || test.then_block.tail.is_some()
        || test.else_block.is_some()
        || target.head.name != "self"
        || !matches!(target.tail.as_slice(),[LValueSeg::Field(id)] if &id.name==name)
    {
        return None;
    }
    let suppress = match &test.cond {
        Expr::Field {
            receiver, name: id, ..
        } if matches!(receiver.as_ref(), Expr::KwSelf(_)) && &id.name == name => true,
        Expr::Literal(Literal::Bool(false), _) => false,
        _ => return None,
    };
    let fields = inits
        .iter()
        .map(|i| {
            let Expr::Literal(Literal::Int(n), _) = &i.value else {
                return None;
            };
            Some((i.name.name.clone(), *n))
        })
        .collect::<Option<_>>()?;
    Some((
        format!("{}::{}", l.name.name, f.name.name),
        Ledger {
            initial,
            suppress,
            mark: *mark,
            fields,
        },
    ))
}

pub(super) fn session<'a>(
    m: &'a ApplicationModel,
    q: &Goal,
    key: &str,
) -> Result<Vec<Evidence<'a>>, Refusal> {
    let e = &m.entities;
    let r = &m.relations;
    let request = q.topics[0]
        .topic
        .ok_or_else(|| Invalid("missing request topic".into()))?;
    let reply = q.topics[1]
        .topic
        .ok_or_else(|| Invalid("missing reply topic".into()))?;
    let (input, output) = (&e.topics[request.index()], &e.topics[reply.index()]);
    if input.subject == output.subject {
        return Err(Invalid("expected two distinct subjects".into()));
    }
    if !e.bindings.is_empty()
        || input.bound.is_some()
        || output.bound.is_some()
        || r.transitions.iter().any(|t| {
            t.unknown.is_some()
                || matches!(t.trigger, Trigger::Failure { .. } | Trigger::Ingress { .. })
        })
        || e.subjects.iter().any(|s| !s.exact)
    {
        return Err(Missing(
            "session needs closed local unbounded routes without recovery or ingress".into(),
        ));
    }
    let endpoint = |topic: hale_model::TopicId| {
        let subject = e.topics[topic.index()].subject;
        let mut rows = r.subscribes.iter().filter(|s| s.subject == subject);
        let s = rows.next()?;
        if rows.next().is_some()
            || s.declared_topic != Some(topic)
            || s.capacity != Capacity::Unbounded
        {
            return None;
        }
        let KeyPredicate::EqLiteral(KeyValue::Int(k)) = &s.key_predicate else {
            return None;
        };
        let owner = e.functions[s.handler.index()].owner?;
        if e.locus_instances.iter().filter(|i| i.decl == owner).count() != 1
            || r.transitions.iter().any(|t| t.spawns.contains(&owner))
        {
            return None;
        }
        Some((s.handler, *k))
    };
    let missing =
        || Missing("session needs one static receiver per topic with the same literal key".into());
    let (handler, k) = endpoint(request).ok_or_else(missing)?;
    let (_, out_key) = endpoint(reply).ok_or_else(missing)?;
    if k != out_key {
        return Err(missing());
    }
    if r.calls.iter().any(|c| c.to == handler)
        || r.subscribes.iter().filter(|s| s.handler == handler).count() != 1
    {
        return Err(Missing(
            "reply handler must be exclusive to the request subscription".into(),
        ));
    }
    let requests: Vec<_> = r
        .publishes
        .iter()
        .filter(|p| p.subject == input.subject)
        .collect();
    let replies: Vec<_> = r
        .publishes
        .iter()
        .filter(|p| p.subject == output.subject)
        .collect();
    let [send] = replies.as_slice() else {
        return Err(Missing("expected one reply site".into()));
    };
    let published = |id| {
        m.analyses
            .proof_bodies
            .published
            .get(&id)
            .and_then(|fields| fields.get(key))
            .copied()
    };
    if requests.is_empty()
        || requests
            .iter()
            .any(|p| p.declared_topic != Some(request) || published(p.provenance) != Some(k))
        || send.function != handler
        || send.declared_topic != Some(reply)
        || send.disposition != PublishDisposition::Raise
        || send.in_loop
    {
        return Err(Missing(
            "request identity or exclusive fail-closed reply path is unproved".into(),
        ));
    }
    let rule = m
        .analyses
        .proof_bodies
        .ledgers
        .get(&e.functions[handler.index()].name)
        .ok_or_else(|| {
            Missing("needs a guarded reply followed by a private ledger write".into())
        })?;
    let n = *rule
        .fields
        .get(key)
        .ok_or_else(|| Missing("expected an explicit reply identity".into()))?;
    if n != k {
        return Err(Violated(format!("request {k} produces reply {n}")));
    }
    if rule.initial && rule.suppress {
        return Err(Violated(format!("first delivery of {k} is suppressed")));
    }
    if !rule.suppress || !rule.mark {
        return Err(Violated(format!(
            "two deliveries of {k} yield duplicate replies"
        )));
    }
    if published(send.provenance) != Some(k) {
        return Err(Missing("unresolved reply domain".into()));
    }
    Ok(vec![Evidence::Session {
        key: k,
        rule,
        reply: n,
    }])
}
