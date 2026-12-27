//! Transfer a bounded execution to the caller's publication contract.
//! Its memory is the adapter's destination, outside the traced private heap.
use super::*;
use crate::verbs::check::lean::byte_premises;
use std::fmt::Write;

#[allow(clippy::too_many_arguments)]
pub(super) fn emit(
    programs: &BTreeMap<std::path::PathBuf, hale_syntax::ast::Program>,
    model: &ApplicationModel,
    out: &mut String,
    bytes: &[u8],
    transfers: &mut Vec<serde_json::Value>,
    proof: &Proof<'_>,
    n: u32,
    position: usize,
    binding: &serde_json::Value,
    run: &str,
) {
    let Some(bound) = &proof.capacity else { return };
    let Some(capacity) = binding.get("capacity").and_then(|v| v.as_str()) else {
        return;
    };
    let (ready, premises, requires) = if proof.bytes.as_ref().is_some_and(|p| p.unconditional()) {
        (
            format!("{capacity}_bytes"),
            &[][..],
            json!(["address_and_room_fit"]),
        )
    } else if let Some(slots) = byte_premises(proof) {
        (
            "conditionalReady".to_string(),
            slots,
            json!(["conditional_word_fit", "address_and_room_fit"]),
        )
    } else {
        return;
    };
    let (id, i, _) = &proof.entries[position];
    let f = id.index();
    let label = format!("c_{n}_f{f}");
    let root = format!("{label}_publish");
    let reference = proof.spec.1;
    let types = &proof.program.functions[*i].inputs;
    let mut vars = Vec::new();
    let mut bind = String::new();
    for (slot, ty) in types.iter().enumerate() {
        let arg = if slot == 0 {
            "x".to_string()
        } else {
            format!("x{slot}")
        };
        let t = match ty {
            Sort::Word => "BitVec 64".to_owned(),
            Sort::Data(k) => format!("D{k}"),
        };
        write!(bind, " ({arg} : {t})").unwrap();
        vars.push(arg);
    }
    let mut assumptions = String::new();
    let mut hypotheses = String::new();
    for &slot in premises {
        let arg = &vars[slot];
        let premise = match types[slot] {
            Sort::Word => format!("{arg}.toNat < 256"),
            Sort::Data(k) if k == bound.result => format!("Exact (words {arg})"),
            Sort::Data(k) => format!("selected_{k} {arg}"),
        };
        write!(assumptions, "{premise} → ").unwrap();
        write!(hypotheses, " h{slot}").unwrap();
    }
    let member = ".2".repeat(position);
    let args = vars.join(" ");
    let tuple = vars.join(", ");
    let room = &vars[bound.budget];
    writeln!(
        out,
        "
open HaleIR.Equations{n} HaleIR.Structural.Output in
theorem {root}{bind} :
    {run} ∧
    ({assumptions}∀ m b off, Fits 32 b off {room}.toNat →
      ∃ after, publish stream (f{reference} {args}) m 32 b off {room}.toNat =
        some (after, span (f{reference} {args}), terminal (f{reference} {args})) ∧
        Written stream (f{reference} {args}) m after 32 b off {room}.toNat) := by
  refine ⟨({label}_bytes {args}).1, ?_⟩
  intro{hypotheses} m b off fit
  have ready := {ready}{member}.1 {args}{hypotheses}
  obtain ⟨after, wrote, valid⟩ := ready.write (run_{i} {args}) m fit
  have same : f{i} {args} = f{reference} {args} := returns_{i} ({tuple}) trivial
  rw [same] at wrote
  exact ⟨after, wrote, valid⟩"
    )
    .unwrap();
    let mut row = json!({
        "ordinal": n, "function": f, "theorem":root, "binding":binding["theorem"],
        "scope":"caller", "bits":32, "requires":requires
    });
    let sites = caller::emit(out, bytes, proof, n, *i, f, &label);
    if !sites.is_empty() {
        row["source_calls"] = sites.into();
    }
    let writers = output_buffer::emit(
        programs,
        model,
        out,
        bytes,
        proof,
        n,
        position,
        &ready,
        premises,
        &bind,
        &vars,
        &assumptions,
        &hypotheses,
        run,
    );
    if !writers.is_empty() {
        row["output_writers"] = writers.into();
    }
    transfers.push(row);
}
