//! Keep the same private Wasm sender symbols for compilation and
//! verification. Selection uses the source model alone.
use hale_model::{proof::Predicate, ApplicationModel, ClaimIr, ClaimIrTable, TopicId};
use hale_types::proof::{evaluate, Evidence};

/// Use the declared payload, including fields defaulted at the send.
pub(crate) fn word_payload(model: &ApplicationModel, topic: TopicId, field: &str) -> bool {
    let row = &model.entities.topics[topic.index()];
    let ty = &model.entities.payloads[row.payload.index()];
    !ty.opaque && ty.shape == format!("{field}:i")
}

pub(crate) struct Sender {
    pub index: usize,
    pub symbol: String,
    pub subject: String,
}

pub(crate) fn select(model: &ApplicationModel, input: TopicId, field: &str) -> Vec<Sender> {
    let topic = &model.entities.topics[input.index()];
    let subject = &model.entities.subjects[topic.subject.index()].pattern;
    if !word_payload(model, input, field) || subject.is_empty() || subject.as_bytes().contains(&0) {
        return vec![];
    }
    let facts = &model.analyses.proof_bodies;
    model
        .relations
        .publishes
        .iter()
        .filter_map(|p| {
            let id = p.function;
            if p.declared_topic != Some(input)
                || !facts.senders.contains(&id)
                || !model.relations.calls.iter().any(|site| site.to == id)
            {
                return None;
            }
            let f = &model.entities.functions[id.index()];
            let (owner, name) = f.name.rsplit_once("::")?;
            Some(Sender {
                index: id.index(),
                symbol: format!("{owner}.{name}"),
                subject: subject.clone(),
            })
        })
        .collect()
}

/// Keep a single ordinary publisher. The source API identifies the
/// endpoints. The linked reader checks the method signature, operand
/// flow, payload bytes, dispatch key and queue drain independently.
pub(crate) fn keyed(
    model: &ApplicationModel,
    input: TopicId,
    field: &str,
    requests: &[&hale_model::Publish],
) -> Option<Sender> {
    let [request] = requests else { return None };
    // The shared session judgment has checked the two topic fields,
    // their matching subscriptions and the collection index. Check the
    // caller-facing type before erasing the sender's argument to i64.
    let id = request.function;
    let types = &model.analyses.proof_bodies.meanings;
    let signature = types.functions.get(&id)?;
    let [arg] = signature.params.as_slice() else {
        return None;
    };
    if signature.error.is_some()
        || signature.result.ty != hale_model::proof::meaning::Meaning::Unit
        || arg.ty != types.topic_key(input)?.ty
    {
        return None;
    }
    let f = &model.entities.functions[id.index()];
    let topic = &model.entities.topics[input.index()];
    let subject = &model.entities.subjects[topic.subject.index()].pattern;
    if f.kind != hale_model::FunctionKind::Method
        || request.in_loop
        || request.declared_topic != Some(input)
        || request.disposition != hale_model::PublishDisposition::Default
        || request.subject != topic.subject
        || subject.is_empty()
        || subject.as_bytes().contains(&0)
        || !word_payload(model, input, field)
        || !model.relations.calls.iter().any(|site| site.to == id)
    {
        return None;
    }
    let (owner, name) = f.name.rsplit_once("::")?;
    Some(Sender {
        index: id.index(),
        symbol: format!("{owner}.{name}"),
        subject: subject.clone(),
    })
}

pub(super) fn retain(roots: &mut Vec<String>, model: &ApplicationModel, table: &ClaimIrTable) {
    for row in &table.rows {
        let ClaimIr::Proof(q) = &row.law else {
            continue;
        };
        let Predicate::SessionOnce(field) = &q.predicate else {
            continue;
        };
        let Ok(proof) = evaluate(table, model, q) else {
            continue;
        };
        let [request, reply] = q.topics.as_slice() else {
            continue;
        };
        let (Some(input), Some(output)) = (request.topic, reply.topic) else {
            continue;
        };
        if !word_payload(model, output, field) {
            continue;
        }
        if let [Evidence::KeyedSession { requests, rule, .. }] = proof.as_slice() {
            if rule.storage == hale_model::proof::Membership::Set {
                roots.extend(keyed(model, input, field, requests).map(|s| s.symbol));
            }
            continue;
        }
        let [Evidence::Session { key, .. }] = proof.as_slice() else {
            continue;
        };
        if (0..1 << 31).contains(key) {
            roots.extend(select(model, input, field).into_iter().map(|s| s.symbol));
        }
    }
    roots.sort();
    roots.dedup();
}
