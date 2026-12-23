//! Wasm32 keyed handlers use the same event monitor and live-session
//! model as native handlers. All indices, types and subject bytes come
//! from the module embedded in the proof.
use super::*;

pub(super) fn emit(
    laws: &[Law],
    text: &mut String,
    entries: &mut Vec<serde_json::Value>,
    bindings: &mut Vec<serde_json::Value>,
) {
    text.push_str(include_str!(
        "../../../../../../../../lean/Verification/WasmTrace.lean"
    ));
    text.push_str(include_str!(
        "../../../../../../../../lean/Verification/WasmSession.lean"
    ));
    if laws.iter().any(|law| !law.senders.is_empty()) {
        text.push_str(include_str!(
            "../../../../../../../../lean/Verification/WasmSubmit.lean"
        ));
    }
    for Law {
        ordinal: n,
        index,
        owner,
        wrapper,
        key,
        subject,
        senders,
    } in laws
    {
        // A Wasm pointer occupies four bytes. The marker is the first
        // field and the retired word follows the aligned runtime header.
        let retired = 24;
        let marker = 4;
        let name = lean_list(wrapper.as_bytes());
        let reclaim = lean_list(format!("__reclaim_{owner}").as_bytes());
        let literal = lean_list(subject.as_bytes());
        writeln!(
            text,
            "
def wrapper_{n} : HaleWasm.Trace.Wrapper :=
  HaleWasm.Trace.session artifactBytes {name} {reclaim} {literal}
def handler_{n} := wrapper_{n}.handler {retired} {marker} {key}

theorem c_{n}_bytes : HaleTrace.live handler_{n} ({key} : BitVec 64) :=
  HaleTrace.live_checked (by decide +kernel) c_{n}.1

/-- The actual zero-test branches implement the shared protocol for
    canonical Boolean byte reads. The other loads and call results
    remain arbitrary. -/
theorem c_{n}_runs (e : HaleTrace.Env)
    (ok : HaleWasm.Trace.Canonical 128 e wrapper_{n}.tree 0 (fun _ => 8)) :
    HaleTrace.accepts (HaleTrace.spec wrapper_{n}.rt 0 ⟨{retired},{marker},{key},{key}⟩ e)
      ((wrapper_{n}.tree.run 128 e 0 fun _ => 8).1)
      ((wrapper_{n}.tree.run 128 e 0 fun _ => 8).2) {{}} = true :=
  HaleWasm.Trace.Wrapper.runs (s := wrapper_{n}) (retired := {retired})
    (off := {marker}) (key := {key}) c_{n}_bytes.1 e ok

/-- On a normal return the model releases its worker, marks the ledger
    and records precisely the publications made by the linked run. -/
theorem c_{n}_serves (e : HaleTrace.Env)
    (ok : HaleWasm.Trace.Canonical 128 e wrapper_{n}.tree 0 (fun _ => 8))
    (ret : (wrapper_{n}.tree.run 128 e 0 fun _ => 8).2 = .ret) :
    let c := HaleTrace.spec wrapper_{n}.rt 0 ⟨{retired},{marker},{key},{key}⟩ e
    let ds := (wrapper_{n}.tree.run 128 e 0 fun _ => 8).1
    ∃ m, HaleTrace.follow c ds {{}} = some m ∧
      (∀ p ∈ HaleTrace.publications c ds, c.good p.1 p.2 = true) ∧
      ∀ (s : HaleSession.Machine) (w : Nat), s.phase = .held w →
        (∀ v, m.rv = some v → v = 0) → s.seen = (m.mv == some 1) →
        (HaleTrace.served ⟨{key}⟩ s w).phase = .idle ∧
        (HaleTrace.served ⟨{key}⟩ s w).seen = true ∧
        (HaleTrace.served ⟨{key}⟩ s w).replies =
          (HaleTrace.publications c ds).map (fun _ => {key}) ++ s.replies := by
  have acc := c_{n}_runs e ok
  rw [ret] at acc
  exact HaleTrace.run_serves ⟨{key}⟩ acc

/-- A root panic after a failed dispatch ends this worker. External
    delivery is constrained only by the runtime contract. -/
theorem c_{n}_abort (e : HaleTrace.Env)
    (ok : HaleWasm.Trace.Canonical 128 e wrapper_{n}.tree 0 (fun _ => 8))
    (halt : (wrapper_{n}.tree.run 128 e 0 fun _ => 8).2 = .halt) :
    HaleTrace.Stops ⟨{key}⟩
      (HaleTrace.spec wrapper_{n}.rt 0 ⟨{retired},{marker},{key},{key}⟩ e)
      (wrapper_{n}.tree.run 128 e 0 fun _ => 8).1 := by
  have accepted := c_{n}_runs e ok
  rw [halt] at accepted
  exact HaleTrace.run_aborts _ rfl accepted"
        )
        .unwrap();
        entries.push(json!({
            "function":index, "symbol":wrapper, "abi":"keyed-handler",
            "evidence":"instruction-semantics", "subject":subject, "key":key,
            "receiver_local":0, "retired_offset":retired, "marker_offset":marker,
            "runtime":{"symbol":"lotus_bus_dispatch_keyed_fallible_flat",
                "theorem":format!("c_{n}_serves"), "execution":format!("c_{n}_runs"),
                "abort":format!("c_{n}_abort")},
            "abort_requires":"held receiver, marker represents the ledger, external deliveries bounded only by the supplied dispatch contract",
            "requires":"validated module, defined accesses, private shadow stack with 4096 bytes of headroom, stable subject data and local route, correct queue and serializer, keyed local dispatch contract, canonical Boolean reads, live serialized receiver, stable marker, successful arena calls, preserved shadow stack pointer and private frame inaccessible to callees unless passed"
        }));
        bindings.push(json!({
            "ordinal":n, "function":index, "symbol":wrapper, "theorem":format!("c_{n}_bytes"),
            "observation":"session-publication", "delivery":"successful keyed local dispatch"
        }));
        for s in senders {
            sender(text, entries, *n, *key, s);
        }
    }
}

fn sender(
    text: &mut String,
    entries: &mut Vec<serde_json::Value>,
    n: u32,
    key: i64,
    s: &crate::shared::wasm_sender::Sender,
) {
    let f = s.index;
    let name = lean_list(s.symbol.as_bytes());
    let subject = lean_list(s.subject.as_bytes());
    let id = format!("c_{n}_s{f}");
    writeln!(
        text,
        "
def {id} := HaleWasm.Trace.sender artifactBytes {name} {subject}

section
open HaleTrace HaleWasm.Trace

/-- Each path has one well-formed request and tests the actual result.
    The drain follows success and the root panic follows failure. -/
theorem {id}_runs (e : Env) :
    Sends (spec {id}.rt 0 ⟨0,0,{key},{key}⟩ e) {id}.drain
      ({id}.tree.run 128 e 0 (fun _ => 8)).1
      ({id}.tree.run 128 e 0 (fun _ => 8)).2 :=
  Sender.checked (s := {id}) (h := ⟨0,0,{key},{key}⟩) (by decide +kernel) e

/-- A returning sender made one submission. This is the effect at the
    insertion point. The drain can change the queue again. -/
theorem {id}_submit (e : Env)
    (ret : ({id}.tree.run 128 e 0 (fun _ => 8)).2 = .ret)
    (s : HaleSession.Machine) :
    Submission (spec {id}.rt 0 ⟨0,0,{key},{key}⟩ e) {id}.drain
      ({id}.tree.run 128 e 0 (fun _ => 8)).1 s := by
  have h := {id}_runs e
  rw [ret] at h
  exact h.submitted s

theorem {id}_stop (e : Env)
    (halt : ({id}.tree.run 128 e 0 (fun _ => 8)).2 = .halt) :
    ∃ r, low 4 r = 0 ∧
      ({id}.tree.run 128 e 0 (fun _ => 8)).1.flatMap
        (observe (spec {id}.rt 0 ⟨0,0,{key},{key}⟩ e) {id}.drain) =
          [.request true r, .panic] := by
  have h := {id}_runs e
  rw [halt] at h
  exact h.terminal

def {id}_route : Route := ⟨{id}, wrapper_{n}, 24, 4, {key}⟩

/-- Count actual dispatches across any number of matched invocations
    with no intervening worker replacement or independent writes. -/
theorem {id}_paired (xs : List Attempt) (s : HaleSession.Machine)
    (idle : s.phase = .idle) (empty : s.pending = 0)
    (ok : {id}_route.Paired s xs) :
    {id}_route.commonQueue = true ∧
    (xs.map {id}_route.requests).sum = xs.length ∧
    (xs.map {id}_route.replies).sum = if s.seen || xs.isEmpty then 0 else 1 :=
  ⟨by decide +kernel, {id}_route.count {id}_runs c_{n}_runs xs s idle empty ok⟩
end"
    )
    .unwrap();
    entries.push(json!({
        "function":f, "symbol":s.symbol, "abi":"keyed-sender",
        "evidence":"instruction-semantics", "subject":s.subject, "key":key,
        "execution":format!("{id}_paired"),
        "pair_requires":"one matched live returning worker per successful submission, serialized on one receiver, initially idle and empty, canonical marker agrees with the previous commit",
        "runtime":{"symbol":"lotus_bus_dispatch_keyed_fallible_flat",
            "theorem":format!("{id}_submit"), "execution":format!("{id}_runs"),
            "abort":format!("{id}_stop")},
        "requires":"validated module, defined accesses, preserved private shadow stack with 4096 bytes of headroom, successful arena calls, stable route and subject, correct and stable queue for dispatch and drain, correct serializer, one local insertion on successful dispatch, separate drain and delivery contracts"
    }));
}
