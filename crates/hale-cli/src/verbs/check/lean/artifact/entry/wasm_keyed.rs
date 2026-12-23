//! Runtime-keyed private sets and maps. Resolve the same checked publication,
//! subscriber and collection as the shared multi-key history theorem.
use super::*;
use crate::shared::wasm_sender;
use hale_model::proof::{
    meaning::{Carrier, Meaning},
    DeliveryWord, Membership,
};
use hale_model::TopicId;
use hale_types::proof::{evaluate, Evidence};

struct Payload {
    bytes: usize,
    offset: usize,
    fields: Vec<(String, Meaning)>,
}

// The shared judgment resolves the identity, guard, reply selector and stored
// index. The payload contract supplies declaration order. Cross-check
// each flat field before using the Wasm ABI for consecutive i64 words.
fn layout(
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

// Retain the source of each word separately, even when two fields
// have the same declared identity and identical machine layout.
fn projection(
    input: &Payload,
    output: &Payload,
    reply: &BTreeMap<String, DeliveryWord>,
) -> Option<Vec<String>> {
    if reply.len() != output.fields.len() {
        return None;
    }
    output
        .fields
        .iter()
        .map(|(name, ty)| match reply.get(name)? {
            DeliveryWord::Field(field) => {
                let i = input
                    .fields
                    .iter()
                    .position(|(n, t)| n == field && t == ty)?;
                Some(format!(".field {}", 8 * i))
            }
            DeliveryWord::Literal(n) if *ty == Meaning::Integer(Carrier::INT) => {
                Some(format!(".literal (BitVec.ofInt 64 ({n}))"))
            }
            _ => None,
        })
        .collect()
}

pub(super) struct Law {
    ordinal: u32,
    handler: usize,
    wrapper: String,
    reclaim: String,
    reply: String,
    slot: String,
    collection: String,
    index: String,
    identity: Option<String>,
    cell: String,
    sender: Option<wasm_sender::Sender>,
    input: Payload,
    output: Payload,
    copied: bool,
    projection: Vec<String>,
}

pub(super) fn select(
    model: &ApplicationModel,
    table: &ClaimIrTable,
    theorems: &[Theorem],
) -> Vec<Law> {
    theorems
        .iter()
        .filter_map(|t| {
            let row = table.rows.iter().find(|r| r.ordinal == t.ordinal)?;
            let ClaimIr::Proof(q) = &row.law else {
                return None;
            };
            let Predicate::SessionOnce(_) = &q.predicate else {
                return None;
            };
            let evidence = evaluate(table, model, q).ok()?;
            let [Evidence::KeyedSession {
                handler,
                key,
                rule,
                requests,
                reply,
                worker,
                listener,
            }] = evidence.as_slice()
            else {
                return None;
            };
            let input = worker.declared_topic?;
            let output = reply.declared_topic?;
            let subject = &model.entities.subjects[reply.subject.index()].pattern;
            let method = &model.entities.functions[handler.index()];
            let owner = &model.entities.loci[method.owner?.index()];
            let [child] = owner.params.as_slice() else {
                return None;
            };
            let collection = &model.entities.loci[child.decl?.index()];
            let request = layout(model, input, key, Some(&rule.cell))?;
            let response = layout(model, output, key, None)?;
            let copied = rule.storage == Membership::HashMap;
            if (!copied && request.bytes != 8)
                || child.name != rule.slot
                || collection.name != rule.collection
                || !collection.params.is_empty()
                || rule.index != *key
                || worker.handler != *handler
                || listener.declared_topic != Some(output)
                || subject.is_empty()
                || subject.as_bytes().contains(&0)
            {
                return None;
            }
            let (_, name) = method.name.rsplit_once("::")?;
            Some(Law {
                ordinal: t.ordinal,
                handler: handler.index(),
                wrapper: format!("__hwrap_{}_{name}", owner.name),
                reclaim: format!("__reclaim_{}", owner.name),
                reply: subject.clone(),
                slot: child.name.clone(),
                collection: collection.name.clone(),
                index: rule.index.clone(),
                cell: rule.cell.clone(),
                identity: rule.identity.clone(),
                sender: (!copied && response.bytes == 8)
                    .then(|| wasm_sender::keyed(model, input, key, requests))
                    .flatten(),
                projection: projection(&request, &response, &rule.reply)?,
                input: request,
                output: response,
                copied,
            })
        })
        .collect()
}

pub(super) fn emit(
    laws: &[Law],
    text: &mut String,
    entries: &mut Vec<serde_json::Value>,
    bindings: &mut Vec<serde_json::Value>,
) {
    if laws.is_empty() {
        return;
    }
    session::readers(text);
    for reader in [
        include_str!("../../../../../../../../lean/Verification/WasmTrace.lean"),
        include_str!("../../../../../../../../lean/Verification/WasmSession.lean"),
        include_str!("../../../../../../../../lean/Verification/WasmSubmit.lean"),
        include_str!("../../../../../../../../lean/Verification/WasmKeyed.lean"),
        include_str!("../../../../../../../../lean/Verification/WasmKeyedHost.lean"),
    ] {
        if !text.contains(reader) {
            text.push_str(reader);
        }
    }
    for law in laws {
        let n = law.ordinal;
        let raw = if law.identity.is_some() {
            format!("c_{n}.raw")
        } else {
            format!("c_{n}")
        };
        let wrapper = lean_list(law.wrapper.as_bytes());
        let reclaim = lean_list(law.reclaim.as_bytes());
        let rep = lean_list(law.reply.as_bytes());
        let prove = include_str!("../../../../../../../../lean/Verification/WasmKeyedProof.lean")
            .replace("workerEntry", &format!("worker_{n}"));
        let request_size = law.input.bytes;
        let key_offset = law.input.offset;
        let reply_size = law.output.bytes;
        let reply_offset = law.output.offset;
        let copied = law.copied;
        let fields = law.projection.join(", ");
        // Cooperative Wasm32 ABI. The single child pointer follows the
        // arena. The child has no ordinary params and one inline table.
        writeln!(
            text,
            "
section
open HaleTrace HaleWasm.Trace HaleWasm.Trace.Keyed

def layout_{n} : Layout := ⟨4,24,40,96,{request_size},{key_offset},{reply_size},{reply_offset},{copied},[{fields}]⟩
def worker_{n} := (Keyed.worker artifactBytes {wrapper} {reclaim} {rep}).getD
  ⟨⟨⟨0,0,[],[]⟩,.stuck 0⟩,0,0,0,0⟩
set_option cbv.maxSteps 900000 in
theorem c_{n}_handler : Follows layout_{n} worker_{n} ∧ worker_{n}.has ≠ worker_{n}.insert ∧
    CanHandle layout_{n} worker_{n} := by
  unfold layout_{n}
{prove}
theorem c_{n}_runs : Follows layout_{n} worker_{n} := c_{n}_handler.1

theorem c_{n}_accepts : Admits layout_{n} worker_{n} :=
  admits c_{n}_runs c_{n}_handler.2.1 c_{n}_handler.2.2

theorem c_{n}_receives {{e : HaleTrace.Env}} {{x : Input}}
    {{s t : HaleHistory.Keyed.State}} {{value : HaleTrace.W → HaleTrace.W}}
    (active : Active layout_{n} x e (worker_{n}.wrapper.tree.run 128 e 0 (fun _ => 8)).1)
    (key : layout_{n}.copied = false → value x.message = x.id)
    (host : Contract worker_{n} (x.handle layout_{n}) value
      (worker_{n}.wrapper.tree.run 128 e 0 (fun _ => 8)).1 s t) :
    t = HaleHistory.Keyed.step HaleHistory.Keyed.direct s x.id .deliver ∧
    (∀ y, x.id ≠ y → t.atKey y = s.atKey y) ∧
    t.replies.map some = observed worker_{n} e
      (worker_{n}.wrapper.tree.run 128 e 0 (fun _ => 8)).1 ++ s.replies.map some ∧
    ∀ p ∈ packets worker_{n} e (worker_{n}.wrapper.tree.run 128 e 0 (fun _ => 8)).1,
      Published layout_{n} x p.1 p.2 := by
  have order := (c_{n}_runs.2 e x active).2
  obtain ⟨step,others,replies⟩ := order.delivery c_{n}_runs.1 key host {raw}
  exact ⟨step,others,replies,order.published c_{n}_runs.1⟩
end"
        )
        .unwrap();
        let pairing = if law.sender.is_some() {
            ", paired queue copy and delivery"
        } else {
            ""
        };
        let mut worker = json!({
            "function":law.handler,"symbol":law.wrapper,"abi":"keyed-handler",
            "subject":law.reply,"evidence":"instruction-semantics","message_local":1,
            "ledger":{"slot":law.slot,"collection":law.collection,"index":law.index,
                "child_offset":4,"table_offset":96,"cell":law.cell,"identity":law.identity,"key_bytes":8,
                "key_offset":key_offset,"value_bytes":request_size,"copied":copied},
            "reply_bytes":reply_size,"reply_offset":reply_offset,
            "invocation":format!("c_{n}_accepts"),
            "retired_offset":24,"drain_offset":40,"execution":format!("c_{n}_runs"),
            "runtime":{"symbol":"lotus_bus_dispatch_keyed_flat","execution":format!("c_{n}_receives")},
            "requires":format!("validated module, defined accesses, stable nonaliasing receiver and queue copy, private shadow stack with 4096 bytes headroom, successful arena calls preserving observations, intact subject data, local delivery on the registered queue without remote fanout, one live serialized receiver without reentry, private initially empty collection, successful membership and insertion by Int contents, publication, no interruption between publication and insertion, transport supplied separately{pairing}")
        });
        // A delivered message can still be checked if the publisher's
        // parameter has a different nominal type or there are several senders.
        let Some(sender) = &law.sender else {
            entries.push(worker);
            continue;
        };
        let send = lean_list(sender.symbol.as_bytes());
        let req = lean_list(sender.subject.as_bytes());
        let submit = include_str!("../../../../../../../../lean/Verification/WasmKeyedSend.lean")
            .replace("senderEntry", &format!("sender_{n}"));
        writeln!(text, "
section
open HaleTrace HaleWasm.Trace HaleWasm.Trace.Keyed
def sender_{n} := (Keyed.sender artifactBytes {send} {req}).getD
  ⟨⟨0,0,[],[]⟩,0,.stuck 0⟩

set_option cbv.maxSteps 900000 in
theorem c_{n}_publisher : Submits sender_{n} ∧ CanSubmit sender_{n} := by
{submit}
theorem c_{n}_submit : Submits sender_{n} := c_{n}_publisher.1

theorem c_{n}_possible (h : HaleHistory.Keyed.History) :
    ∃ owner child queue actual, Matched layout_{n} sender_{n} worker_{n} owner child queue
        HaleHistory.Keyed.direct h (HaleHistory.Keyed.run HaleHistory.Keyed.direct h) actual ∧
      actual = (HaleHistory.Keyed.run HaleHistory.Keyed.direct h).replies.map some :=
  realizations {raw} c_{n}_submit c_{n}_runs c_{n}_publisher.2 c_{n}_handler.2.2 c_{n}_handler.2.1 h

theorem c_{n}_queue : Route.sameQueue sender_{n} worker_{n}.wrapper = true := by
  decide +kernel

theorem c_{n}_paired {{owner child queue : HaleTrace.W}} {{p : Pair}} {{s t : HaleHistory.Keyed.State}}
    (live : Live layout_{n} sender_{n} worker_{n} owner child queue p s t) :
    let k := p.send.reg 1
    p.input.id = k ∧
    (∃ args frame, outgoing sender_{n} p.send = [(args,frame)] ∧ args[5]? = some k) ∧
    (worker_{n}.wrapper.tree.run 128 p.handle 0 (fun _ => 8)).2 = .ret ∧
    t = HaleHistory.Keyed.step HaleHistory.Keyed.direct s k .deliver ∧
    (∀ y, k ≠ y → t.atKey y = s.atKey y) ∧
    t.replies.map some = replies worker_{n} p ++ s.replies.map some :=
  live.delivers {raw} c_{n}_submit c_{n}_runs

theorem c_{n}_bytes {{owner child queue : HaleTrace.W}} {{h : HaleHistory.Keyed.History}}
    {{t : HaleHistory.Keyed.State}} {{actual : List (Option HaleTrace.W)}}
    (matched : Matched layout_{n} sender_{n} worker_{n} owner child queue HaleHistory.Keyed.direct h t actual) :
    Route.sameQueue sender_{n} worker_{n}.wrapper = true ∧
    t = HaleHistory.Keyed.run HaleHistory.Keyed.direct h ∧
    actual = t.replies.map some ∧ t.replies = t.ledger ∧ t.ledger.Nodup ∧
    ∀ k, HaleHistory.Keyed.Exact (t.atKey k) k (HaleHistory.Keyed.restrict k h) :=
  ⟨c_{n}_queue, histories {raw} c_{n}_submit c_{n}_runs matched⟩
end"
        )
        .unwrap();
        let binding = if let Some(identity) = &law.identity {
            let domain = super::super::super::lean_string(identity);
            writeln!(text, "
section
open HaleWasm.Trace.Keyed HaleHistory.Keyed

theorem c_{n}_identity {{owner child queue : HaleTrace.W}}
    {{h : List (Identity {domain} × HaleHistory.Event)}} {{t : State}}
    {{actual : List (Option HaleTrace.W)}}
    (matched : Matched layout_{n} sender_{n} worker_{n} owner child queue direct (forget h) t actual) :
    HaleWasm.Trace.Route.sameQueue sender_{n} worker_{n}.wrapper = true ∧
    t = HaleHistory.Keyed.run direct (forget h) ∧ actual = t.replies.map some ∧
    ∀ k : Identity {domain},
      let atId := t.atKey k.bits
      let ids := atId.replies.map (Identity.mk (domain := {domain}))
      ids = (if HaleHistory.Event.deliver ∈ events k h then [k] else []) ∧
      (atId.acked = true → ids = [k]) :=
  ⟨c_{n}_queue, identifiedHistory c_{n} c_{n}_submit c_{n}_runs matched⟩
end").unwrap();
            format!("c_{n}_identity")
        } else {
            format!("c_{n}_bytes")
        };
        entries.push(json!({
            "function":sender.index,"symbol":sender.symbol,"abi":"keyed-sender",
            "subject":sender.subject,"key_local":1,"identity":law.identity,"evidence":"instruction-semantics",
            "execution":format!("c_{n}_submit"),"dispatch":format!("c_{n}_queue"),
            "requires":"validated module, defined accesses, stable subject data and queue, preserved private shadow stack with 4096 bytes headroom, successful arena calls, correct local dispatch and serializer"
        }));
        worker["invocation"] = json!(format!("c_{n}_possible"));
        worker["refinement"] = json!(format!("c_{n}_bytes"));
        worker["runtime"]["theorem"] = json!(format!("c_{n}_paired"));
        entries.push(worker);
        bindings.push(json!({
            "ordinal":n,"function":law.handler,"symbol":law.wrapper,
            "theorem":binding,"observation":"session-publication",
            "delivery":"paired local dispatch in a single live session"
        }));
    }
}
