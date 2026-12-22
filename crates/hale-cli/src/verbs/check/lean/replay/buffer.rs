//! Fixed arrays use the same typed expressions as scalar proofs. Keep
//! their read proofs even when the result contract remains open.
use super::{condition, refinement::word};
use hale_model::{
    proof::{Buffer, Condition},
    ApplicationModel, EntityRef, FunctionKind,
};
use hale_types::proof::Evidence;
use serde_json::{json, Value};
use std::{collections::BTreeMap, fmt::Write};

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
) -> Vec<Value> {
    ownership(out);
    out.push_str(include_str!(
        "../../../../../../../lean/Verification/Buffer.lean"
    ));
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
        rows.push(
            json!({"function":id,"theorem":format!("bounds_{id}"),"widths":b.widths,
            "reads":b.reads, "loads":b.loads.len(), "bounds":"proved", "ownership":"conditional",
            "requires":["live_layout","permission_and_loan_for_foreign_holder"]}),
        );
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
) -> (String, String) {
    let (goal, proof) = super::statements(std::slice::from_ref(scalar), ordinal, member, out);
    let name = format!("compute_{ordinal}_{member}");
    let e = word(&src.value);
    let pred = condition(post, None);
    let args = (0..src.reads.len())
        .map(|i| format!(" (ρ ⟨{i}, by decide⟩)"))
        .collect::<String>();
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
    )
}
