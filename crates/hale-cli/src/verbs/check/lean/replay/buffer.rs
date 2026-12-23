//! Fixed arrays use the same typed expressions as scalar proofs. Keep
//! their read proofs even when the result contract remains open.
use super::{condition, refinement::word};
use crate::verbs::device::FITS;
use hale_model::{
    proof::{Buffer, Condition},
    ApplicationModel, EntityRef, FunctionKind,
};
use hale_types::proof::Evidence;
use serde_json::{json, Value};
use std::{collections::BTreeMap, fmt::Write};

mod device;
mod scatter;
mod source;

pub(in crate::verbs::check::lean) fn multiple(src: &Buffer) -> bool {
    src.assignment.as_ref().is_some_and(|a| a.stores.len() > 1)
}

// Both the application specialization and the target decoder use
// exactly these definitions, once per package.
pub(in crate::verbs::check::lean) const BYTE_MEMORY: &str = concat!(
    include_str!("../../../../../../../lean/Verification/Spans.lean"),
    "\n",
    include_str!("../../../../../../../lean/Verification/Memory.lean"),
    "\n",
    include_str!("../../../../../../../lean/Verification/Storage.lean"),
);

pub(in crate::verbs::check::lean) fn uses_memory(m: &ApplicationModel) -> bool {
    selected(m).values().any(|b| b.assignment.is_some())
}

pub(in crate::verbs::check::lean) fn selected(m: &ApplicationModel) -> BTreeMap<usize, &Buffer> {
    m.relations
        .group_members
        .iter()
        .filter_map(|row| {
            let EntityRef::Function(id) = row.member else {
                return None;
            };
            let f = &m.entities.functions[id.index()];
            if f.kind != FunctionKind::Free {
                return None;
            }
            let buf = m
                .analyses
                .proof_bodies
                .buffers
                .get(&f.name)?
                .as_ref()
                .ok()?;
            Some((id.index(), buf))
        })
        .collect()
}

pub(in crate::verbs::check::lean) fn ownership(out: &mut String) {
    let handles = include_str!("../../../../../../../lean/HaleCore/Language/Handles.lean");
    let regions = include_str!("../../../../../../../lean/HaleCore/Language/Regions.lean");
    out.push_str(handles.strip_prefix("import HaleCore.Semantics\n").unwrap());
    out.push_str(regions.strip_prefix("import Language.Handles\n").unwrap());
}

fn index(x: Option<usize>) -> String {
    x.map_or_else(|| "none".to_owned(), |j| format!("some {j}"))
}

pub(in crate::verbs::check::lean) fn shapes(
    out: &mut String,
    sources: BTreeMap<usize, &Buffer>,
    transfers: &mut Vec<Value>,
    model: &ApplicationModel,
    sites: Option<&[(usize, usize)]>,
    definitions: &mut String,
) -> Vec<Value> {
    ownership(out);
    out.push_str(include_str!(
        "../../../../../../../lean/Verification/Buffer.lean"
    ));
    out.push_str(include_str!(
        "../../../../../../../lean/Verification/External.lean"
    ));
    if sources.values().any(|b| b.assignment.is_some()) {
        out.push_str(BYTE_MEMORY);
        out.push_str(include_str!(
            "../../../../../../../lean/Verification/Assignment.lean"
        ));
        out.push_str(include_str!(
            "../../../../../../../lean/Verification/BufferMemory.lean"
        ));
    }
    if sources.values().any(|b| multiple(b)) {
        out.push_str(include_str!(
            "../../../../../../../lean/Verification/Scatter.lean"
        ));
    }
    if sources.values().any(|b| matches!(b.source, Some(Ok(_)))) {
        out.push_str(include_str!(
            "../../../../../../../lean/Verification/BufferSource.lean"
        ));
        if sources
            .values()
            .any(|b| multiple(b) && matches!(b.source, Some(Ok(_))))
        {
            out.push_str(include_str!(
                "../../../../../../../lean/Verification/BufferTrajectory.lean"
            ));
        }
    }
    let mut rows = Vec::new();
    for (id, b) in sources {
        let widths = b
            .widths
            .iter()
            .map(|w| index(*w))
            .collect::<Vec<_>>()
            .join(", ");
        let reads = b
            .reads
            .iter()
            .map(|(i, j)| format!("({i}, {})", index(*j)))
            .collect::<Vec<_>>()
            .join(", ");
        let loads = b
            .loads
            .iter()
            .map(|(p, i, slot)| format!("⟨{p}, {}, {slot}⟩", word(i)))
            .collect::<Vec<_>>()
            .join(", ");
        writeln!(
            out,
            "\ndef shape_{id} : HaleIR.Buffer.Shape := ⟨[{widths}], [{reads}], [{loads}]⟩
theorem bounds_{id} : HaleIR.Buffer.Safe shape_{id} :=
  HaleIR.Buffer.checked (by decide +kernel)"
        )
        .unwrap();
        let mut row = json!({"function":id,"theorem":format!("bounds_{id}"),"widths":b.widths,
            "reads":b.reads, "loads":b.loads.len(), "bounds":"proved", "ownership":"conditional",
            "requires":["live_layout","permission_and_loan_for_foreign_holder"]});
        if let Some(update) = &b.assignment {
            if multiple(b) {
                row["store"] = scatter::shape(out, id, b, update);
                row["execution"] = source::emit(out, model, id, b, sites, definitions);
                if let Some(mut transfer) = scatter::transfer(
                    out,
                    id,
                    b.reads.len(),
                    update,
                    row["execution"]["status"] == "proved",
                ) {
                    if let Some(sites) = sites {
                        device::emit(
                            definitions,
                            model,
                            sites,
                            id,
                            b,
                            &row["execution"],
                            &mut transfer,
                        );
                    }
                    transfers.push(transfer);
                }
                rows.push(row);
                continue;
            }
            let store = &update.stores[0];
            let port = update.port;
            let width = b.widths[port].expect("checked array destination");
            let index = word(&store.index);
            let value = word(&store.value);
            let post = word(&update.result);
            let expanded = word(&b.value);
            let reads = store
                .readback
                .iter()
                .map(word)
                .collect::<Vec<_>>()
                .join(", ");
            writeln!(
                out,
                "
def assign_{id} : HaleIR.Buffer.Assignment shape_{id} :=
  ⟨{port}, {width}, {index}, {value}, [{reads}], {post}⟩
def expanded_{id} : HaleIR.Expr shape_{id}.reads.length .word := {expanded}
theorem store_{id} : HaleIR.Buffer.Assignment.Safe assign_{id} expanded_{id} :=
  HaleIR.Buffer.Assignment.checked assign_{id} bounds_{id}
    (by decide +kernel) (by decide +kernel) (fun _ => rfl)
theorem bytes_{id} : HaleIR.Buffer.LittleEndian.Projected assign_{id} expanded_{id} :=
  HaleIR.Buffer.LittleEndian.checked store_{id}"
            )
            .unwrap();
            row["store"] = json!({
                "theorem":format!("store_{id}"),"port":port,
                "index":store.index.eval(&|_| unreachable!("closed index")),
                "readback_count":store.readback.len(),"bounds":"proved",
                "written":{"status":"conditional","requires":["round_trip_codec"]},
                "little_endian":{"theorem":format!("bytes_{id}"),"status":"conditional",
                    "requires":[FITS]},
                "preservation":{"status":"conditional","requires":[
                    "round_trip_codec","layout","private_output","separate_input_allocations"
                ]}
            });
            row["execution"] = source::emit(out, model, id, b, sites, definitions);
        }
        rows.push(row);
    }
    rows
}

pub(super) fn statement(
    out: &mut String,
    ordinal: u32,
    member: usize,
    id: usize,
    src: &Buffer,
    post: &Condition<usize>,
    scalar: &Evidence<'_>,
) -> (String, String, Vec<Value>) {
    let (goal, proof, adapters) = super::statements(
        std::slice::from_ref(scalar),
        ordinal,
        member,
        out,
        Some((id, src)),
        None,
    );
    let name = format!("compute_{ordinal}_{member}");
    let e = word(&src.value);
    let pred = condition(post, None);
    let args = (0..src.reads.len())
        .map(|i| format!(" (ρ ⟨{i}, by decide⟩)"))
        .collect::<String>();
    if src.assignment.is_some() {
        let namespace = if multiple(src) {
            "Scatter"
        } else {
            "Assignment"
        };
        return (
            format!("(HaleIR.Buffer.{namespace}.Ensures assign_{id} expanded_{id} (fun x0 => {pred}))"),
            format!(
                "HaleIR.Buffer.{namespace}.ensures store_{id} (by intro ρ; have h : {goal} := ({proof}); exact h{args})"
            ),
            adapters,
        );
    }
    writeln!(
        out,
        "\ndef {name} : HaleIR.Expr shape_{id}.reads.length .word := {e}"
    )
    .unwrap();
    (
        format!("(HaleIR.Buffer.Ensures shape_{id} {name} (fun x0 => {pred}))"),
        format!(
            "HaleIR.Buffer.ensures bounds_{id} (by intro ρ; have h : {goal} := ({proof}); exact h{args})"
        ),
        adapters,
    )
}

pub(super) fn transfer(
    out: &mut String,
    ordinal: u32,
    member: usize,
    id: usize,
    src: &Buffer,
    deltas: &[super::interval::Delta<'_>],
) -> Option<Value> {
    use hale_model::proof::Term;
    if multiple(src) {
        // The function's component comparisons are independent of a
        // successful scalar claim and emitted with the shape.
        return None;
    }
    // Only the comparison of the complete returned operands has
    // this meaning. A tightened bound buried inside a larger term
    // does not describe the return value.
    let Term::Sub(reference, approx) = &src.value else {
        return None;
    };
    let delta = deltas.iter().find(|d| d.term == &src.value)?;
    let (name, lo, hi) = (&delta.name, delta.lo, delta.hi);
    let (left, right) = (word(reference), word(approx));
    let actual = (0..src.reads.len())
        .map(|j| format!(" (ρ ⟨{j}, by decide⟩)"))
        .collect::<String>();
    let root = format!("transfer_{ordinal}_{member}");
    let (goal, proof) = if let Some(store) = &src.assignment {
        // An unrelated side effect provides no evidence for a written
        // approximation. Require the actual right operand.
        if &store.stores[0].value != approx.as_ref() {
            return None;
        }
        (
            format!("LittleEndian.Transfer assign_{id} expanded_{id} {left}"),
            format!("LittleEndian.compose store_{id} bytes_{id} rfl"),
        )
    } else {
        (
            format!("Transfer shape_{id} {left} {right}"),
            format!("compose bounds_{id}"),
        )
    };
    writeln!(
        out,
        "
theorem {root} : HaleIR.Buffer.{goal} ({lo}) ({hi}) :=
  HaleIR.Buffer.{proof} (fun ρ => ({name}{actual}).2.2)"
    )
    .unwrap();
    let mut row = json!({
        "ordinal":ordinal, "member":member, "function":id, "theorem":root,
        "source_error":[lo,hi], "source":"proved",
        "success":{"status":"conditional", "requires":["signed_error_relative_to_right_operand"]},
        "preservation":{"status":"conditional", "requires":["layout","writes_exclude_input_allocations"]},
        "single_word_frame":{"status":"conditional","requires":[
            "layout","index_in_bounds","allocated_word","permission","private_output",
            "separate_input_allocations","writes_only_output_word"
        ]},
        "failure":"no_value_guarantee",
        "fallback":{"status":"conditional","requires":["layout","writes_exclude_input_allocations"],"error":[lo,hi]}
    });
    if src.assignment.is_some() {
        row["little_endian"] = json!({
            "theorem":format!("bytes_{id}"),"status":"conditional","requires":[FITS],
            "observation":"decoded_destination_word","error":[lo,hi],
            "ownership_requires":["layout","private_output","separate_input_allocations"],
            "fallback_requires":["layout","writes_exclude_input_allocations"]
        });
        row["written"] = json!({
            "theorem":format!("store_{id}"),"status":"conditional",
            "requires":["round_trip_codec"],"error":[lo,hi],
            "fallback":{"status":"conditional","error":[lo,hi],"requires":[
                "layout","writes_exclude_input_allocations","round_trip_codec"
            ]}
        });
    }
    Some(row)
}
