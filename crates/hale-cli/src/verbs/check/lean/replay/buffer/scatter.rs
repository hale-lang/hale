//! A post-state slot is attached to the element that produced it.
//! Keep the scalar contract and the per-element observations distinct.
use super::super::{interval, refinement::term_has_if};
use super::{reports, word, Buffer};
use hale_model::proof::{Assignment, Term, WordStore};
use serde_json::{json, Value};
use std::fmt::Write;

fn all(proofs: Vec<String>) -> String {
    proofs
        .into_iter()
        .rev()
        .fold("(List.forall_mem_nil _)".to_owned(), |tail, p| {
            format!("(List.forall_mem_cons.mpr ⟨{p}, {tail}⟩)")
        })
}

fn index(cell: &WordStore) -> i64 {
    cell.index.eval(&|_| unreachable!("closed subscript"))
}

pub(super) fn shape(out: &mut String, id: usize, src: &Buffer, update: &Assignment) -> Value {
    let mut fields = Vec::new();
    let mut proofs = Vec::new();
    let mut writes = Vec::new();
    let port = update.port;
    let width = src.widths[port].expect("array parameter");
    let slot = src.reads.len();
    for (i, cell) in update.stores.iter().enumerate() {
        let field = format!("word_{id}_{i}");
        let proof = format!("safe_{id}_{i}");
        let reads = cell
            .readback
            .iter()
            .map(word)
            .collect::<Vec<_>>()
            .join(", ");
        let address = word(&cell.index);
        let value = word(&cell.value);
        // The observation of this one operation is its assigned word.
        // The program result below uses the entire updated memory.
        writeln!(
            out,
            "
def {field} : HaleIR.Buffer.Assignment shape_{id} :=
  ⟨{port}, {width}, {address}, {value}, [{reads}], (.arg ⟨{slot}, by decide⟩)⟩
theorem {proof} : {field}.Safe {field}.value :=
  HaleIR.Buffer.Assignment.checked {field} bounds_{id}
    (by decide +kernel) (by decide +kernel) (fun _ => rfl)"
        )
        .unwrap();
        fields.push(field);
        proofs.push(proof);
        writes.push(json!({"slot":i,"index":index(cell),"readback_count":cell.readback.len()}));
    }
    let fields = fields.join(", ");
    let proofs = all(proofs);
    let post = word(&update.result);
    let expanded = word(&src.value);
    writeln!(
        out,
        "
def assign_{id} : HaleIR.Buffer.Scatter.Program shape_{id} :=
  ⟨{port}, [{fields}], {post}⟩
def expanded_{id} : HaleIR.Expr shape_{id}.reads.length .word := {expanded}
theorem store_{id} : HaleIR.Buffer.Scatter.Safe assign_{id} expanded_{id} :=
  HaleIR.Buffer.Scatter.checked bounds_{id} {proofs} (by decide +kernel) (fun _ => rfl)
theorem bytes_{id} : HaleIR.Buffer.Scatter.Projected assign_{id} expanded_{id} :=
  HaleIR.Buffer.Scatter.project store_{id}"
    )
    .unwrap();
    reports::vector(id, port, &writes)
}

pub(super) fn transfer(
    out: &mut String,
    id: usize,
    inputs: usize,
    update: &Assignment,
    ordered: bool,
) -> Option<Value> {
    let observations = hale_types::proof::interval::written(update, inputs);
    let deltas = interval::written(out, id, inputs, &observations);
    let actual = (0..inputs)
        .map(|j| format!(" (ρ ⟨{j}, by decide⟩)"))
        .collect::<String>();
    let mut entries = Vec::new();
    let mut proofs = Vec::new();
    let mut rows = Vec::new();
    let mut unresolved = Vec::new();
    for (i, cell) in update.stores.iter().enumerate() {
        let Some((term, _)) = &observations[i] else {
            unresolved.push(i);
            continue;
        };
        let Term::Sub(left, right) = term else {
            unreachable!("checked difference")
        };
        let d = deltas
            .iter()
            .find(|d| d.term == term)
            .expect("emitted component");
        let (reference, name, lo, hi) = (word(left), &d.name, d.lo, d.hi);
        entries.push(format!("⟨⟨{i}, by decide⟩, {reference}, ({lo}), ({hi})⟩"));
        let app = if actual.is_empty() {
            format!("{name}.2.2")
        } else {
            format!("({name}{actual}).2.2")
        };
        if term_has_if(left) || term_has_if(right) {
            proofs.push(format!(
                "(fun ρ => by refine HaleIR.diff_evalProp ?_; exact {app})"
            ));
        } else {
            proofs.push(format!("(fun ρ => {app})"));
        }
        rows.push(json!({"slot":i,"index":index(cell),"error":[lo,hi]}));
    }
    if entries.is_empty() {
        return None;
    }
    let complete = unresolved.is_empty();
    let root = format!("transfer_buffer_{id}");
    let reports = format!("observations_{id}");
    let declared = all(vec!["⟨rfl, rfl⟩".to_owned(); entries.len()]);
    let entries = entries.join(", ");
    let proofs = all(proofs);
    writeln!(
        out,
        "
def {reports} : List (HaleIR.Buffer.Scatter.Comparison assign_{id}) := [{entries}]
theorem {root} : HaleIR.Buffer.Scatter.Transfer assign_{id} expanded_{id} {reports} {complete} :=
  HaleIR.Buffer.Scatter.compose store_{id} bytes_{id} (by decide +kernel) {declared} {proofs}"
    )
    .unwrap();
    if ordered {
        writeln!(
            out,
            "theorem trajectory_{id} :
    HaleIR.Buffer.Scatter.Trajectory source_{id} assign_{id} expanded_{id} {reports} {complete} :=
  HaleIR.Buffer.Scatter.trajectory execution_{id} {root}"
        )
        .unwrap();
    }
    Some(reports::components(id, &rows, &unresolved, ordered))
}
