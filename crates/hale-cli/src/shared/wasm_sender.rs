//! Keep the same private Wasm sender symbols for compilation and
//! verification. Selection uses the source model alone.
use hale_model::proof::{
    meaning::{Carrier, Meaning},
    SendWord,
};
use hale_model::{proof::Predicate, ApplicationModel, ClaimIr, ClaimIrTable, TopicId};
use hale_types::proof::{evaluate, Evidence};
use std::collections::BTreeSet;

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

pub(crate) struct Payload {
    pub bytes: usize,
    pub offset: usize,
    pub fields: Vec<(String, Meaning)>,
}

// The shared judgment resolves the identity, guard, reply selector and stored
// index. The payload contract supplies declaration order. Cross-check
// each flat field before using the Wasm ABI for consecutive i64 words.
pub(crate) fn layout(
    model: &ApplicationModel,
    topic: TopicId,
    field: &str,
    cell: Option<&str>,
) -> Option<Payload> {
    let facts = &model.analyses.proof_bodies.meanings;
    let Meaning::Record(record) = &facts.topics.get(&topic)?.ty else {
        return None;
    };
    let fields = facts.records.get(record)?;
    let row = &model.entities.topics[topic.index()];
    let payload = &model.entities.payloads[row.payload.index()];
    if cell.is_some_and(|name| name != record)
        || payload.opaque
        || row.bound.is_some()
        || fields.len() > 4096 / 8
        || facts.topic_key(topic)?.name != field
    {
        return None;
    }
    let mut seen = BTreeSet::new();
    let mut offset = None;
    let mut ordered = Vec::new();
    for (i, slot) in payload.shape.split(';').enumerate() {
        let name = slot.strip_suffix(":i")?;
        if !seen.insert(name) || facts.carrier(&fields.get(name)?.ty)? != Carrier::INT {
            return None;
        }
        ordered.push((name.to_owned(), fields.get(name)?.ty.clone()));
        if name == field {
            offset = Some(8 * i);
        }
    }
    (seen.len() == fields.len()).then_some(Payload {
        bytes: 8 * fields.len(),
        offset: offset?,
        fields: ordered,
    })
}

pub(crate) struct Keyed {
    pub target: Sender,
    pub arity: usize,
    pub key_local: usize,
    pub words: Vec<SendWord>,
}

/// Keep a single ordinary publisher. The source API identifies the
/// endpoints. The linked reader checks the method signature, operand
/// flow, payload bytes, dispatch key and queue drain independently.
pub(crate) fn keyed(
    model: &ApplicationModel,
    input: TopicId,
    field: &str,
    requests: &[&hale_model::Publish],
) -> Option<Keyed> {
    let [request] = requests else { return None };
    let id = request.function;
    let facts = &model.analyses.proof_bodies;
    let types = &facts.meanings;
    let signature = types.functions.get(&id)?;
    let arity = signature.params.len();
    let row = layout(model, input, field, None)?;
    let sends = facts.sends.get(&(id, request.provenance))?;
    if signature.error.is_some()
        || signature.result.ty != Meaning::Unit
        || !(1..=32).contains(&arity)
        || signature
            .params
            .iter()
            .any(|p| types.carrier(&p.ty) != Some(Carrier::INT))
        || sends.len() != row.fields.len()
    {
        return None;
    }

    // The same machine type can represent unrelated domains. Check both
    // the declared field type and the parameter selected at this site.
    let mut words = Vec::with_capacity(sends.len());
    let mut key_local = None;
    for ((name, ty), (slot, word)) in row.fields.iter().zip(sends) {
        if name != slot {
            return None;
        }
        match word {
            SendWord::Param(i) if &signature.params.get(*i)?.ty == ty => {
                if name == field {
                    // The Wasm method receiver occupies local zero.
                    key_local = Some(*i + 1);
                }
            }
            SendWord::Literal(_) if ty == &Meaning::Integer(Carrier::INT) => {}
            _ => return None,
        }
        words.push(*word);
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
        || !model.relations.calls.iter().any(|site| site.to == id)
    {
        return None;
    }
    let (owner, name) = f.name.rsplit_once("::")?;
    Some(Keyed {
        arity,
        key_local: key_local?,
        words,
        target: Sender {
            index: id.index(),
            symbol: format!("{owner}.{name}"),
            subject: subject.clone(),
        },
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
        if let [Evidence::KeyedSession { requests, .. }] = proof.as_slice() {
            roots.extend(keyed(model, input, field, requests).map(|s| s.target.symbol));
            continue;
        }
        if !word_payload(model, output, field) {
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
