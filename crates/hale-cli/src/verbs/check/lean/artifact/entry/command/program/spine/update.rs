//! A checked state transition on arbitrary prior history. The new word
//! and the old state may both differ from the closed command's inputs.
use super::super::super::super::buffer;
use super::*;
use replay::structural_term as term;

pub(super) fn emit(
    n: u32,
    proof: &Proof<'_>,
    bytes: &[u8],
    out: &mut String,
    updates: &mut Vec<serde_json::Value>,
) {
    let p = proof.program;
    for (member, guard) in &proof.state_guards {
        let k = guard.family;
        let copy_name = copier(p, k);
        for &i in &guard.updates {
            let symbol = &p.functions[i].name;
            if !candidate(bytes, &copy_name)
                || buffer::update_signature(bytes, symbol) != Some(true)
            {
                continue;
            }
            let Some(update) = guard.prepend(p, i) else {
                continue;
            };
            let pass = update.pass.machine.worker;
            let worker = &p.functions[pass].name;
            if buffer::carries_register(bytes, worker) != Some(true) {
                continue;
            }
            if !out.contains(TRACE) {
                wasm::libraries(out, false);
                out.push_str(TRACE);
            }
            machine::library(out);
            let root = format!("structural_update_{n}_{member}_{i}");
            let ns = format!("LinkedUpdate{n}_{member}_{i}");
            let entry = json!({"profile":"structural-update","symbol":symbol,
                "arity":3,"abi":"hale-arena","evidence":"instruction-semantics",
                "ordinal":n,"structural_member":member,"structural_worker":guard.worker,
                "structural_helper":i,"update_execution":root,
                "pass":pass,"pass_symbol":worker,"copier":copy_name,"requires":REQUIRES});
            let key = crate::verbs::lean_evidence::label("update", &entry);
            let fields = layout(p, k);
            writeln!(
                out,
                "\nnamespace {ns}\nopen HaleWasm HaleWasm.Heap.Spine HaleIR.Equations{n}"
            )
            .unwrap();
            images(out, p, k, k, false);
            writeln!(
                out,
                "def {key} : List Nat := {}
def entry : HaleWasm.Heap.Spine.Entry := ⟨{},{},{fields},{fields},1⟩",
                lean_list(symbol.as_bytes()),
                lean_list(worker.as_bytes()),
                lean_list(copy_name.as_bytes())
            )
            .unwrap();
            copy(&root, out, p, k);
            machine::induction(&root, &root, out, p, k, &update.pass, true);
            let empty = guard.empty;
            let tag = update.tag;
            let bound = term(&Value::Lit(guard.stop));
            let value = term(&update.head);
            writeln!(
                out,
                "
theorem action (x0 w : BitVec 64) :
    act [x0,w] ((readUpdate artifactBytes {key} entry).getD .reject) =
      if w = {bound} then some (.stop ⟨{empty},[]⟩)
      else some (.resume [w] (some ⟨{tag},[some {value},none]⟩)) := by
  conv => lhs; arg 2; checkedPlan"
            )
            .unwrap();
            accumulator::simplify_action(
                out,
                ", BitVec.and_comm, BitVec.or_comm, BitVec.xor_comm, BitVec.mul_comm",
                "history update",
            );
            writeln!(
                out,
                "
theorem _root_.{root} (x0 : BitVec 64) (h : D{k}) (w : BitVec 64) :
    HaleIR.Structural.Runs source (.call (.r{i} x0 h w)) (f{i} x0 h w) ∧
    Updates artifactBytes {key} entry [x0,w] (Input.image h) (Output.image (f{i} x0 h w)) := by
  refine ⟨run_{i} x0 h w, ?_⟩
  have step := action x0 w
  by_cases stop : w = {bound}
  · simp only [f{i}, ite_eq_left stop] at step ⊢
    exact .stop (r := ⟨{empty},[]⟩) rfl step rfl
  · simp only [f{i}, ite_eq_right stop] at step ⊢
    exact .copy (r := ⟨{tag},[some {value},none]⟩) rfl step rfl
      ({root}_all h w (fun eq => (stop eq).elim))
      ({root}_copy (D{k}.c{tag} {value} (f{pass} h w)))
end {ns}"
            )
            .unwrap();
            updates.push(entry);
        }
    }
}
