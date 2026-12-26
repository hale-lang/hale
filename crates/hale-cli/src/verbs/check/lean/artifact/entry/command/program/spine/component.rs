//! A retained word helper can be proved independently of the recursive
//! frame that calls it. It is never a claim binding or a command route.
use super::*;

pub(super) fn emit(
    n: u32,
    proof: &Proof<'_>,
    bytes: &[u8],
    out: &mut String,
    entries: &mut Vec<serde_json::Value>,
) {
    for (member, guard) in &proof.state_guards {
        for (i, order) in guard.word_helpers(proof.program) {
            let f = &proof.program.functions[i];
            let arity = f.inputs.len();
            if !(1..=31).contains(&arity)
                || super::super::super::super::buffer::word_signature(bytes, &f.name, arity)
                    != Some(true)
            {
                continue;
            }
            if !out.contains(TRACE) {
                wasm::libraries(out, false);
                out.push_str(TRACE);
            }
            machine::library(out);
            let root = format!("structural_words_{n}_{member}_{i}");
            let entry = json!({"profile":"structural-word","symbol":f.name,
                "arity":arity,"abi":"hale-arena","evidence":"instruction-semantics",
                "ordinal":n,"structural_member":member,"structural_worker":guard.worker,
                "structural_helper":i,"word_execution":root,
                "requires":"validated Wasm32 module, faithful private symbols, live arena, sufficient resources and successful noninterfering scratch operations"});
            let key = crate::verbs::lean_evidence::label("words", &entry);
            let args = (0..arity).map(|k| format!("x{k}")).collect::<Vec<_>>();
            let vars = args.join(" ");
            let vector = lean_list(&args);
            let symbol = lean_list(f.name.as_bytes());
            let plan = format!("((readWords artifactBytes {key} {arity}).getD .reject)");
            writeln!(
                out,
                "
section
open HaleWasm.Heap.Spine HaleIR.Equations{n}
set_option cbv.maxSteps 1000000
set_option linter.unusedSimpArgs false
def {key} : List Nat := {symbol}
theorem {root}_equation ({vars} : BitVec 64) :
    act {vector} {plan} = some (.stop ⟨0, [some (f{i} {vars})]⟩) := by
  conv => lhs; arg 2; checkedPlan"
            )
            .unwrap();
            accumulator::simplify(out, &order.into_iter().collect(), &Default::default(), true);
            writeln!(
                out,
                "theorem {root} ({vars} value : BitVec 64) :
    act {vector} {plan} = some (.stop ⟨0, [some value]⟩) ↔
      HaleIR.Structural.Runs source (.call (.r{i} {vars})) value := by
  rw [{root}_equation, (run_{i} {vars}).projects value]
  simp [eq_comm]
end"
            )
            .unwrap();
            entries.push(entry);
        }
    }
}
