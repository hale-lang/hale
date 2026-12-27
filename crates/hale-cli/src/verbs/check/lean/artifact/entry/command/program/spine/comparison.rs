//! A second execution on the same input, observed through the
//! specification's own limiter. No invocation of a linked limiter
//! or simultaneous storage of both results is required.
use super::super::super::super::buffer;
use super::*;
use spine::ObservedReader;

pub(super) fn bind<'a>(
    row: &mut serde_json::Value,
    label: &str,
    p: &Program,
    m: &spine::Machine,
    r: &'a ObservedReader,
    bytes: &[u8],
) -> Option<&'a ObservedReader> {
    let peer = &r.machine;
    let symbol = &p.functions[peer.worker].name;
    if m.forwarded != 1
        || m.worker == peer.worker
        || row["symbol"] == *symbol
        || row.get("capacity").is_none()
        || !buffer::record_signature(bytes, symbol, true, peer.initial.len())?
    {
        return None;
    }
    row["reader_comparison"] = json!({
        "adapter": r.adapter, "observer": r.observer, "worker": peer.worker,
        "symbol": symbol, "initial_words": peer.initial,
        "theorem": format!("{label}_observed")
    });
    Some(r)
}

pub(super) fn emit(
    out: &mut String,
    stages: &mut machine::Stages,
    p: &Program,
    k: usize,
    j: usize,
    n: u32,
    label: &str,
    ns: &str,
    r: &ObservedReader,
    relation: &str,
) {
    let peer = &r.machine;
    let scalar = format!("{label}_reader");
    let scope = format!("{ns}.Reader");
    let entry = format!(
        "⟨{},{},{},{},0⟩",
        lean_list(p.functions[peer.worker].name.as_bytes()),
        lean_list(copier(p, j).as_bytes()),
        layout(p, k),
        layout(p, j)
    );
    writeln!(
        out,
        "
namespace {scope}
open HaleWasm HaleWasm.Heap.Spine HaleIR.Equations{n}
def entry : HaleWasm.Heap.Spine.Entry := {entry}"
    )
    .unwrap();
    copy(&scalar, out, p, j);
    machine::worker(machine::WASM,
        (stages, &entry, &scope),
        &scalar,
        &scalar,
        out,
        p,
        k,
        r.adapter,
        peer,
    );
    let full = format!("(f{} x)", r.adapter);
    let limited = format!("(f{} {full} x1)", r.observer);
    let words = machine::words(peer);
    writeln!(out, "end {scope}
open HaleIR.Equations{n} {ns} in
theorem {label}_observed (x : D{k}) (x1 : BitVec 64) :
    HaleWasm.Heap.Spine.Processes artifactBytes {scope}.entry {words} ({ns}.Input.image x) ({ns}.Output.image {full}) ∧
    HaleWasm.Heap.Spine.{relation} ({ns}.Input.image x) ({ns}.Output.image {limited}) ∧
    span {limited} ≤ x1.toNat :=
  ⟨{scalar}_map x, {label}_bytes x x1⟩").unwrap();
}
