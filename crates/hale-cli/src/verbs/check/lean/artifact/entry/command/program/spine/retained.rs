//! A strictly applied pass can survive even when its enclosing caller
//! does not. Reuse its induction at both source call sites, keeping the
//! registers, input and outer observation specific to each use.
use super::*;
use crate::verbs::lean_evidence::label;
use replay::structural_term as term;

pub(super) fn emit(
    out: &mut String,
    bytes: &[u8],
    proof: &Proof<'_>,
    n: u32,
    f: usize,
    site: &spine::ReaderUse,
    root: &str,
) -> Option<serde_json::Value> {
    let p = proof.program;
    let path = spine::payload_prefix(proof, site)?;
    let step = path.last()?;
    let i = step.function;
    let fun = &p.functions[i];
    let caller = &p.functions[site.path[0]];
    let [Value::Slot(input), args @ ..] = step.args else {
        return None;
    };
    if step.input != 0 || *input != caller.inputs.len() || !candidate(bytes, &fun.name) {
        return None;
    }
    let pass = spine::register_pass(p, i)?;
    let k = proof.capacity.as_ref()?.result;
    let words = pass.machine.forwarded;
    if !(1..30).contains(&words) || args.len() != words {
        return None;
    }
    let stage = json!({"worker":i, "symbol":fun.name, "forwarded_words":words,
        "requires":["live_immutable_reader_result"]});
    let ns = format!("LinkedMap{n}_{f}");
    let worker = format!("c_{n}_f{f}_after_{i}");
    let key = label("retained", &stage);
    if !out.contains(&format!("theorem _root_.{worker}_map ")) {
        machine::library(out);
        writeln!(
            out,
            "
namespace {ns}.After{i}
open HaleWasm HaleWasm.Heap.Spine HaleIR.Equations{n}
def {key} : HaleWasm.Heap.Spine.Entry :=
  ⟨{}, {}, {}, {}, {words}⟩
def entry := {key}
namespace Input
abbrev image := {ns}.Output.image
end Input
namespace Output
abbrev image := {ns}.Output.image
end Output
set_option maxRecDepth 32768",
            lean_list(fun.name.as_bytes()),
            lean_list(copier(p, k).as_bytes()),
            layout(p, k),
            layout(p, k)
        )
        .unwrap();
        copy(&worker, out, p, k);
        machine::registers(
            &worker,
            &worker,
            out,
            p,
            k,
            &pass.machine,
            &pass.steps,
            None,
        );
        writeln!(out, "end {ns}.After{i}").unwrap();
    }
    let reference = proof.spec.1;
    let values = site
        .arguments
        .iter()
        .map(term)
        .collect::<Vec<_>>()
        .join(" ");
    let regs = args.iter().map(term).collect::<Vec<_>>().join(" ");
    let (bind, inputs) = caller::arguments(&caller.inputs);
    let next = format!("{worker}_map (f{reference} {values}) {regs}");
    writeln!(
        out,
        "
open HaleIR.Equations{n} in
theorem {root}_through{bind} :
    (type_of% ({root}{inputs}).2.1.1) ∧
    (type_of% ({next})) ∧
    (type_of% ({root}_delivered{inputs})) :=
  ⟨({root}{inputs}).2.1.1, {next}, {root}_delivered{inputs}⟩"
    )
    .unwrap();
    let mut stage = stage;
    stage["theorem"] = json!(format!("{root}_through"));
    Some(stage)
}
