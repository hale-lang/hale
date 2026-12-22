//! A post-state slot is attached to the element that produced it.
//! Keep the scalar contract and the per-element observations distinct.
use super::super::interval::Delta;
use super::{word, Buffer, FITS};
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
    json!({
        "theorem":format!("store_{id}"),"port":port,"words":writes,
        "bounds":"proved","distinct":"proved",
        "written":{"status":"conditional","requires":["round_trip_codec"]},
        "little_endian":{"theorem":format!("bytes_{id}"),"status":"conditional","requires":[FITS]},
        "preservation":{"status":"conditional","requires":[
            "round_trip_codec","layout","private_output","separate_input_allocations"
        ]}
    })
}

// Discover only explicit comparisons to a post-state slot. Correlation
// of two independently bounded expressions would be insufficient.
fn comparisons<'a>(t: &'a Term, inputs: usize, refs: &mut [Vec<&'a Term>]) {
    if let Term::Sub(left, right) = t {
        if let Term::Arg(i) = **right {
            if let Some(slot) = i.checked_sub(inputs) {
                if left
                    .bind(&mut |j| (*j < inputs).then_some(Term::Arg(*j)).ok_or(()))
                    .is_ok()
                {
                    refs[slot].push(left);
                }
            }
        }
    }
    if let Term::Add(a, b) | Term::Sub(a, b) | Term::Mul(a, b) = t {
        comparisons(a, inputs, refs);
        comparisons(b, inputs, refs);
    }
}

pub(super) fn transfer(
    out: &mut String,
    ordinal: u32,
    member: usize,
    id: usize,
    inputs: usize,
    update: &Assignment,
    deltas: &[Delta<'_>],
) -> Option<Value> {
    let mut refs = vec![Vec::new(); update.stores.len()];
    comparisons(&update.result, inputs, &mut refs);
    let actual = (0..inputs)
        .map(|j| format!(" (ρ ⟨{j}, by decide⟩)"))
        .collect::<String>();
    let mut entries = Vec::new();
    let mut proofs = Vec::new();
    let mut rows = Vec::new();
    let mut unresolved = Vec::new();
    for (i, cell) in update.stores.iter().enumerate() {
        let comparison = deltas.iter().find_map(|d| {
            let Term::Sub(left, right) = &d.term else {
                return None;
            };
            (&cell.value == right.as_ref() && refs[i].contains(&left.as_ref())).then_some((left, d))
        });
        let Some((left, d)) = comparison else {
            unresolved.push(i);
            continue;
        };
        let (reference, name, lo, hi) = (word(left), &d.name, d.lo, d.hi);
        entries.push(format!("⟨⟨{i}, by decide⟩, {reference}, ({lo}), ({hi})⟩"));
        proofs.push(format!("(fun ρ => ({name}{actual}).2.2)"));
        rows.push(json!({"slot":i,"index":index(cell),"error":[lo,hi]}));
    }
    if entries.is_empty() {
        return None;
    }
    let complete = unresolved.is_empty();
    let root = format!("transfer_{ordinal}_{member}");
    let reports = format!("observations_{ordinal}_{member}");
    let entries = entries.join(", ");
    let proofs = all(proofs);
    writeln!(
        out,
        "
def {reports} : List (HaleIR.Buffer.Scatter.Comparison assign_{id}) := [{entries}]
theorem {root} : HaleIR.Buffer.Scatter.Transfer assign_{id} expanded_{id} {reports} {complete} :=
  HaleIR.Buffer.Scatter.compose store_{id} bytes_{id} (by decide +kernel) {proofs}"
    )
    .unwrap();
    Some(json!({
        "ordinal":ordinal,"member":member,"function":id,"theorem":root,
        "scope":"written_components","components":rows,"complete":complete,
        "unresolved_slots":unresolved,"source":"proved",
        "success":{"status":"conditional","requires":["signed_error_per_observed_word"]},
        "device":{"status":"conditional","observation":"one_status_and_decoded_destination_words",
            "requires":[FITS,"signed_error_per_observed_word"]},
        "output_frame":{"status":"conditional","requires":[
            "layout","private_output","separate_input_allocations","writes_only_output_words"
        ]},
        "failure":"no_value_guarantee",
        "preservation":{"status":"conditional","requires":["layout","writes_exclude_input_allocations"]},
        "fallback":{"status":"conditional","requires":["layout","writes_exclude_input_allocations"]},
        "written":{"theorem":format!("store_{id}"),"status":"conditional","requires":["round_trip_codec"]},
        "little_endian":{"theorem":format!("bytes_{id}"),"status":"conditional","requires":[FITS],
            "observation":"decoded_destination_words",
            "ownership_requires":["layout","private_output","separate_input_allocations"],
            "fallback_requires":["layout","writes_exclude_input_allocations"]}
    }))
}
