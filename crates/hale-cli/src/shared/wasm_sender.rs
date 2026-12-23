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
        let [Evidence::Session { key, .. }] = proof.as_slice() else {
            continue;
        };
        let [request, reply] = q.topics.as_slice() else {
            continue;
        };
        let (Some(input), Some(output)) = (request.topic, reply.topic) else {
            continue;
        };
        if (0..1 << 31).contains(key) && word_payload(model, output, field) {
            roots.extend(select(model, input, field).into_iter().map(|s| s.symbol));
        }
    }
    roots.sort();
    roots.dedup();
}
