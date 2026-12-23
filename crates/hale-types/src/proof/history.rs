//! Projection of a serialized, per-key reply ledger. The supported
//! session ends on worker replacement. No persistent storage is inferred.
pub(super) mod keyed;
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
    domain: keyed::Domain<'_>,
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
        use crate::model_query::{
            endpoint_incomplete, instance_domains, unresolved_publishers, Direction,
        };
        if endpoint_incomplete(m, subject, Direction::Downstream)
            || endpoint_incomplete(m, subject, Direction::Upstream)
            || !unresolved_publishers(m, &e.subjects[subject.index()].pattern).is_empty()
        {
            return None;
        }
        let mut rows = r.subscribes.iter().filter(|s| s.subject == subject);
        let s = rows.next()?;
        if rows.next().is_some()
            || s.declared_topic != Some(topic)
            || s.capacity != Capacity::Unbounded
        {
            return None;
        }
        let owner = e.functions[s.handler.index()].owner?;
        let domains = instance_domains(m, &[owner].into_iter().collect());
        if domains.placed.len() != 1
            || !domains.holes.is_empty()
            || !domains.missing_placement.is_empty()
            || e.locus_instances.iter().filter(|i| i.decl == owner).count() != 1
            || r.transitions.iter().any(|t| t.spawns.contains(&owner))
        {
            return None;
        }
        Some(s)
    };
    let missing = || Missing("session needs one static receiver per topic".into());
    let worker = endpoint(request).ok_or_else(missing)?;
    let listener = endpoint(reply).ok_or_else(missing)?;
    let (handler, in_key) = (worker.handler, &worker.key_predicate);
    if in_key != &listener.key_predicate {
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
    if requests.is_empty()
        || requests.iter().any(|p| p.declared_topic != Some(request))
        || send.function != handler
        || send.declared_topic != Some(reply)
        || send.in_loop
    {
        return Err(Missing(
            "unresolved requests or exclusive reply path".into(),
        ));
    }
    // A public API entry or a call in a default can reach the method
    // without a direct call edge. Only a delivery at this subscription
    // may reach the reply site, once at most.
    let mut producers = r.transitions.iter().filter_map(|t| {
        t.outputs
            .iter()
            .find(|o| o.subject == output.subject)
            .map(|o| (&t.trigger, o))
    });
    if !matches!(producers.next(), Some((Trigger::Deliver { subject, handler: f, site }, o))
            if *subject == input.subject && *f == handler && *site == worker.site
                && o.hi == Some(1) && o.site == send.provenance)
        || producers.next().is_some()
    {
        return Err(Missing(
            "reply requires an exclusive request delivery transition".into(),
        ));
    }
    if in_key == &KeyPredicate::Fallback {
        for topic in [input, output] {
            if !matches!(topic.key.as_ref(), Some(k) if k.on_unmatched == hale_model::KeyOnUnmatched::Fallback)
            {
                return Err(Missing("session needs exhaustive key routing".into()));
            }
        }
        if !requests.iter().all(|p| domain.accepts(p.key_domain.as_ref()))
            || !domain.accepts(send.key_domain.as_ref())
            || send.disposition != PublishDisposition::Default
        {
            return Err(Missing(
                "unresolved integer publication or reply disposition".into(),
            ));
        }
        let rule = m
            .analyses
            .proof_bodies
            .keyed_ledgers
            .get(&e.functions[handler.index()].name)
            .ok_or_else(|| Missing("needs a private per-key lookup, reply and insertion".into()))?;
        if rule.publication != send.provenance
            || r.publishes.iter().filter(|p| p.function == handler).count() != 1
        {
            return Err(Missing(
                "handler and observed reply name different publication sites".into(),
            ));
        }
        let meanings = &m.analyses.proof_bodies.meanings;
        // Match the resolved payload type at each handler boundary, then
        // re-read the actual pool index. Field spelling alone is insufficient.
        let receives = |topic, function| {
            let payload = meanings.topics.get(&topic)?;
            let [arg] = meanings.functions.get(&function)?.params.as_slice() else {
                return None;
            };
            (payload.ty == arg.ty).then_some(())
        };
        if receives(request, handler).is_none()
            || receives(reply, listener.handler).is_none()
            || !domain.index_matches(meanings, rule)
        {
            return Err(Missing("session needs matching payload and index identities".into()));
        }
        let same = |w: &hale_model::proof::DeliveryWord| matches!(w, hale_model::proof::DeliveryWord::Field(f) if f == key);
        if !same(&rule.guard) || !same(&rule.insert) || !rule.reply.get(key).is_some_and(same) {
            return Err(Missing(format!(
                "lookup, reply and insertion must preserve the incoming {key}"
            )));
        }
        return Ok(vec![Evidence::KeyedSession {
            handler,
            rule,
            key: &input.key.as_ref().ok_or_else(missing)?.field,
            requests,
            reply: send,
            worker,
            listener,
        }]);
    }
    if domain != keyed::Domain::Int {
        return Err(Missing("a nominal identity needs exhaustive key routing".into()));
    }
    let KeyPredicate::EqLiteral(KeyValue::Int(k)) = *in_key else {
        return Err(missing());
    };
    let published = |id| {
        m.analyses
            .proof_bodies
            .published
            .get(&id)
            .and_then(|fields| fields.get(key))
            .copied()
    };
    if requests.iter().any(|p| published(p.provenance) != Some(k))
        || send.disposition != PublishDisposition::Raise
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
