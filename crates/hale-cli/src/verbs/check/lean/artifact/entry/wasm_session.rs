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
    for Law {
        ordinal: n,
        index,
        owner,
        wrapper,
        key,
        subject,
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
    }
}
