//! Consume the same checked caller rows that the application proof emits.
//! Only a direct child and an optional private Int on the hook owner
//! have a layout here. An unknown field size may never be guessed.
use super::super::super::super::lean_string;
use super::*;
use serde_json::Value;

fn location(
    model: &ApplicationModel,
    svc: &Service,
    row: &Value,
) -> Option<(usize, Option<(String, usize)>)> {
    let owner = model.entities.loci.get(row["owner"].as_u64()? as usize)?;
    let [child] = row["receiver"].as_array()?.as_slice() else {
        return None;
    };
    let name = child.as_str()?;
    let child_id = owner.params.iter().find(|p| p.name == name)?.decl?;
    if child_id.index() != svc.locus {
        return None;
    }
    let change = if row["increment"].is_null() {
        None
    } else {
        let [field] = row["increment"]["path"].as_array()?.as_slice() else {
            return None;
        };
        Some(field.as_str()?)
    };
    let mut offset = 4usize;
    let mut link = None;
    let mut journal = None;
    for (field, size) in model.analyses.proof_bodies.layouts.get(&owner.name)? {
        let bytes = match size {
            Some(n) => *n as usize,
            None if owner
                .params
                .iter()
                .any(|p| p.name == *field && p.decl.is_some()) =>
            {
                4
            }
            None => return None,
        };
        offset = offset.checked_next_multiple_of(bytes)?;
        if field == name && size.is_none() {
            link = Some(offset);
        }
        if Some(field.as_str()) == change && *size == Some(8) {
            journal = Some((field.clone(), offset));
        }
        if let Some(link) = link {
            if change.is_none() || journal.is_some() {
                return Some((link, journal));
            }
        }
        offset = offset.checked_add(bytes)?;
    }
    None
}

pub(super) fn emit(
    model: &ApplicationModel,
    svc: &Service,
    rows: &[Value],
    retry: Option<&Value>,
    text: &mut String,
    meta: &mut Value,
) {
    let Some(law) = &svc.law else { return };
    let id = svc.id;
    // A composed store view exists only with the checked adapter chain.
    // A standalone method still exposes both steps of its own model.
    let session = retry.and_then(|row| row.get("session"));
    let (store, project) = if let Some(session) = session {
        let agreement = session["agreement"].as_str().expect("emitted retry view");
        (
            format!("pack_{id} method_{id}"),
            format!("{agreement}.step"),
        )
    } else {
        (
            format!("id (Dispatch.wrap Functional.method_{id})"),
            "(fun _ _ => rfl)".to_owned(),
        )
    };
    let mut proofs = vec![];
    for row in rows.iter().filter(|row| row["function"] == id) {
        let Some((link, journal)) = location(model, svc, row) else {
            continue;
        };
        let source = row["theorem"].as_str().unwrap();
        let hook = row["hook"].as_u64().unwrap();
        let word = row["request"].as_i64().unwrap() as u64;
        let theorem = format!("wasm_{source}");
        let cursor = match &journal {
            Some((field, at)) => format!("⟨k,{link},{at},[{}]⟩", lean_string(field)),
            None => format!("⟨k,{link},0,[]⟩"),
        };
        let check = format!("Dispatch.selected artifactBytes lifecycleTrace_{hook} {source}_segment ({theorem}_cursor k)");
        const BRIDGE: &str =
            include_str!("../../../../../../../../../lean/Verification/WasmLifecycle.lean");
        if !text.contains(BRIDGE) {
            text.push_str(BRIDGE);
            text.push_str(include_str!(
                "../../../../../../../../../lean/Verification/WasmPlayback.lean"
            ));
            text.push_str(include_str!(
                "../../../../../../../../../lean/Verification/WasmPair.lean"
            ));
            text.push_str(include_str!(
                "../../../../../../../../../lean/Verification/WasmPrefix.lean"
            ));
        }
        writeln!(text,"
open HaleWasm.Trace in
def {theorem}_cursor (k : Nat) : Dispatch.Cursor := {cursor}
open HaleWasm.Trace in
def {theorem}_pairs (k : Nat) :=
  service_{id}_intervals.map (List.filter ({check}))

open HaleWasm.Trace in
def {theorem}_arrival (k : Nat) :=
  service_{id}_intervals.bind (Dispatch.capture artifactBytes wasmServiceCalls
    lifecycleTrace_{hook} {source}_segment (({word} : BitVec 64), ()) ({theorem}_cursor k))

open HaleWasm.Trace in
def {theorem}_registered :=
  service_{id}_intervals.bind (Dispatch.discover artifactBytes wasmServiceCalls
    lifecycleTrace_{hook} {source}_segment (({word} : BitVec 64), ()) ({theorem}_cursor 0))

open WasmService{id} HaleWasm.Trace in
def {theorem}_outcome :=
  service_{id}_intervals.bind (Dispatch.replayPair artifactBytes wasmServiceCalls
    locations serviceTree lifecycleTrace_{hook} {source}_segment
    (({word} : BitVec 64), ()) ({theorem}_cursor 0))

open WasmService{id} HaleWasm.Trace in
theorem {theorem} (xs : List Interval) (found : service_{id}_intervals = some xs) :
    Dispatch.Automatic artifactBytes wasmServiceCalls locations serviceTree view
      Functional.invoke_{id} Functional.method_{id} lifecycleTrace_{hook} {source}_segment
      {id} (({word} : BitVec 64), ()) ({theorem}_cursor 0) xs ∧
    Dispatch.Replayed artifactBytes wasmServiceCalls locations serviceTree view
      Functional.invoke_{id} Functional.method_{id} lifecycleTrace_{hook} {source}_segment
      {id} (({word} : BitVec 64), ()) ({theorem}_cursor 0) xs {store} ∧
    ∀ k, xs.any ({check}) = true →
    (∃ i ∈ xs, {check} i = true) ∧
    Dispatch.Preserves artifactBytes locations serviceTree view Functional.invoke_{id} Functional.method_{id}
      lifecycleTrace_{hook} {source}_segment {id} (({word} : BitVec 64), ()) ({theorem}_cursor k) xs ∧
    Dispatch.AtEntry artifactBytes wasmServiceCalls locations serviceTree view
      Functional.invoke_{id} Functional.method_{id} lifecycleTrace_{hook} {source}_segment
      {id} (({word} : BitVec 64), ()) ({theorem}_cursor k) xs := by
  obtain ⟨_,dispatch,entry⟩ := service_{id}_dispatch xs found
  have kept := Dispatch.preserve {source} {law} depends dispatch
  refine ⟨Dispatch.automatic entry kept,
    Dispatch.Automatic.replayed (Dispatch.automatic entry kept) answered reads depends {project}, ?_⟩
  intro k supported
  have atLocal := kept ({theorem}_cursor k)
  exact ⟨List.any_eq_true.mp supported,atLocal,Dispatch.atEntry entry atLocal⟩

def {theorem}_available : {{ yes : Bool // {theorem}_outcome.isSome = yes }} := by
  first
  | exact ⟨true, by decide +kernel⟩
  | exact ⟨false, by decide +kernel⟩

open WasmService{id} HaleWasm.Trace in
theorem {theorem}_verified :
    Dispatch.Verified service_{id}_intervals
      (Dispatch.replayPair artifactBytes wasmServiceCalls locations serviceTree
        lifecycleTrace_{hook} {source}_segment (({word} : BitVec 64), ()) ({theorem}_cursor 0))
      (fun xs => Dispatch.Completed artifactBytes wasmServiceCalls locations serviceTree view
        Functional.invoke_{id} Functional.method_{id} lifecycleTrace_{hook} {source}_segment
        {id} (({word} : BitVec 64), ()) ({theorem}_cursor 0) xs {store})
      {theorem}_available.val :=
  Dispatch.verified {theorem}_available.property (fun xs h => ({theorem} xs h).2.1)
").unwrap();
        // A checked local pair and the provider schedule are separate.
        // The adapter compares them using the same two concrete receipts.
        if let (Some(transfer), Some(provider)) = (retry, session) {
            const ROUTED: &str =
                include_str!("../../../../../../../../../lean/Verification/WasmRouted.lean");
            if !text.contains(ROUTED) {
                text.push_str(ROUTED);
            }
            let projection = transfer["projection"].as_str().expect("checked projection");
            let checked = transfer["theorem"].as_str().expect("checked transfer");
            let leaf = provider["operation"].as_u64().expect("storage operation");
            let law = provider["theorem"].as_str().expect("provider session");
            let premises = provider_parameters(id, leaf);
            writeln!(
                text,
                "
open WasmService{id} HaleWasm.Trace HaleCore.Retry HaleCore.Retry.Partition in
theorem {theorem}_routed {premises} :
    Dispatch.Verified service_{id}_intervals
      (Dispatch.replayPair artifactBytes wasmServiceCalls locations serviceTree
        lifecycleTrace_{hook} {source}_segment (({word} : BitVec 64), ()) ({theorem}_cursor 0))
      (fun xs y => Dispatch.RoutedReplay artifactBytes wasmServiceCalls locations serviceTree view
        lifecycleTrace_{hook} {source}_segment (({word} : BitVec 64), ()) ({theorem}_cursor 0) xs y
        (events_{id} events ∘ pack_{id}) (events_{id} stopped ∘ pack_{id})
        (fun t k => unpack_{id} ((boundary_{id} b).observe (read t k))) traffic inner)
      {theorem}_available.val :=
  Dispatch.Verified.map {theorem}_verified fun _ _ ok =>
    Dispatch.Completed.routed (p := {projection}) ok
      ({law} b h run events stopped info read traffic inner routing) {checked}.1
"
            )
            .unwrap();
        }
        proofs.push(json!({
            "theorem":theorem, "source":source,
            "pairs":format!("{theorem}_pairs"),"arrival":format!("{theorem}_arrival"),
            "registered":format!("{theorem}_registered"),
            "outcome":format!("{theorem}_outcome"),
            "verified":format!("{theorem}_verified"),
            "store":session.map(|s| json!({
                "operation":s["operation"], "agreement":s["agreement"],
                "routed":format!("{theorem}_routed"),
                "provider":s["provider"], "session":s["theorem"],
                "scope":"both logical updates and returned words via the checked adapter chain. A physical provider requires Implements and ReportsWith for this operation, and Routes for its queue. No restart guarantee"
            })),
            "replay":"a successful outcome checks earlier calls to this receiver and both attempts, retaining the actual requests, receipts, ordered events and repository post-states with separate delivery notices. Caller writes between calls must miss observed words and retained receipts. Assumes initialized prefix memory, successful fresh subregions and aligned allocations, truthful TLS and membership queries, and a quiescent startup queue. Runtime metadata is disjoint from application bytes. Transport supplies loss or delivery separately",
            "prefix":"automatic discovery checks the installed root, queue, unique registered stack owner, its i32 frame local, live arena and exact child allocation. For the interval selected by both source sites, successful replay from main checks the source request, the receiver from its child slot and any initial journal word. Requires the dispatch prefix premises and faithful startup registration",
            "hook":hook,"position":row["position"],"ordinal":row["ordinal"],
            "sites":[row["first_site"],row["second_site"]],
            "receiver_offset":link,"journal":journal,
            "requires":"mapped run hook and preserved direct site order, reached selected pair on this receiver, live owner local at the specified layout, runtime frames and stores protecting its link and private word across each method, checked input word and disjoint request, serialized interval and delivery assumptions",
            "observes":"both completed reply words and ordered events, source reply bindings and private word at entry and exit. A lost acknowledgement needs a transport observation. Caller use of saved values is outside this interval"
        }));
    }
    if !proofs.is_empty() {
        meta["caller_segments"] = json!(proofs);
    }
}
