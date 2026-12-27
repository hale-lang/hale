//! Fixed arrays use the same typed expressions as scalar proofs. Keep
//! their read proofs even when the result contract remains open.
use super::{
    condition,
    refinement::{term_has_if, word},
};
use crate::verbs::buffer_reports as reports;
use hale_model::{
    proof::{Buffer, Condition},
    ApplicationModel, EntityRef, FunctionKind,
};
use hale_types::proof::Evidence;
use serde_json::Value;
use std::{collections::BTreeMap, fmt::Write};

mod device;
mod mapped;
pub(in crate::verbs::check::lean) mod pipeline;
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
    selected(m).values().any(|b| b.assignment.is_some()) || !sequences(m).is_empty()
}

pub(in crate::verbs::check::lean) fn selected(m: &ApplicationModel) -> BTreeMap<usize, &Buffer> {
    named(m, |name| m.analyses.proof_bodies.buffers.get(name)?.as_ref().ok())
}

/// The array functions of claim groups that have ordered steps and no
/// symbolic buffer.
pub(in crate::verbs::check::lean) fn sequences(
    m: &ApplicationModel,
) -> BTreeMap<usize, &hale_model::proof::Sequence> {
    named(m, |name| m.analyses.proof_bodies.sequences.get(name))
}

fn named<'a, T>(
    m: &'a ApplicationModel,
    get: impl Fn(&str) -> Option<&'a T>,
) -> BTreeMap<usize, &'a T> {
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
            Some((id.index(), get(&f.name)?))
        })
        .collect()
}

/// The functions whose package has an ordered routine, `source_F`.
pub(in crate::verbs::check::lean) fn ordered(m: &ApplicationModel) -> Vec<usize> {
    selected(m)
        .into_iter()
        .filter(|(_, b)| b.assignment.is_some())
        .filter(|(_, b)| matches!(&b.source, Some(Ok(s))
            if hale_types::proof::bounds::read(s) && source::resolved(m, s)))
        .map(|(id, _)| id)
        .chain(sequences(m).into_iter().filter_map(|(id, s)| {
            (hale_types::proof::bounds::hold(s) && source::resolved(m, &s.source)).then_some(id)
        }))
        .collect()
}

/// How many arguments the function takes, arrays and scalars together.
pub(in crate::verbs::check::lean) fn ports(m: &ApplicationModel, id: usize) -> usize {
    selected(m)
        .get(&id)
        .map(|b| b.widths.len())
        .or_else(|| sequences(m).get(&id).map(|s| s.widths.len()))
        .unwrap_or(0)
}

/// The steps of a routine on terms, and its accesses in bounds from the
/// tests of each path. Linked entries are held to routines with the same
/// definitions, so `Artifact.lean` leaves out what `Proofs.lean` has.
pub(in crate::verbs::check::lean) const TRACE: [&str; 4] = [
    include_str!("../../../../../../../lean/Verification/Events.lean"),
    include_str!("../../../../../../../lean/Verification/NativeEvents.lean"),
    include_str!("../../../../../../../lean/Verification/LinkedBuffer.lean"),
    include_str!("../../../../../../../lean/Verification/LinkedRoutine.lean"),
];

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
    claimed: bool,
) -> (Vec<Value>, Vec<Value>, Vec<Value>, Vec<Value>) {
    let ordered = sequences(model);
    ownership(out);
    out.push_str(include_str!(
        "../../../../../../../lean/Verification/Buffer.lean"
    ));
    out.push_str(include_str!(
        "../../../../../../../lean/Verification/External.lean"
    ));
    if !ordered.is_empty() || sources.values().any(|b| b.assignment.is_some()) {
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
    if !ordered.is_empty() || sources.values().any(|b| matches!(b.source, Some(Ok(_)))) {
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
    if !ordered.is_empty() || claimed {
        TRACE.iter().for_each(|part| out.push_str(part));
    }
    let steps = ordered.iter().map(|(id, s)| source::sequence(out, model, *id, s)).collect();
    let mut rows = Vec::new();
    for (&id, &b) in &sources {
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
        let mut row = reports::shape(id, &b.widths, &b.reads, b.loads.len());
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
            row["store"] = reports::word(
                id,
                port,
                store.index.eval(&|_| unreachable!("closed index")),
                store.readback.len(),
            );
            row["execution"] = source::emit(out, model, id, b, sites, definitions);
        }
        rows.push(row);
    }
    let mapped_rows = mapped::emit(out, definitions, &sources, transfers);
    let pipeline_rows = pipeline::emit_all(out, definitions, &sources, model, sites);
    (rows, steps, mapped_rows, pipeline_rows)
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
        &mut Default::default(),
    );
    let name = format!("compute_{ordinal}_{member}");
    let e = word(&src.value);
    let pred = condition(post, None);
    let args = (0..src.reads.len())
        .map(|i| format!(" (ρ ⟨{i}, by decide⟩)"))
        .collect::<String>();
    let body_proof = if !term_has_if(&src.value) {
        format!("by intro ρ; have h : {goal} := ({proof}); exact h{args}")
    } else {
        format!(
            "by intro ρ; have h : {goal} := ({proof}); rw [HaleIR.eval_eq_evalProp]; exact h{args}"
        )
    };
    if src.assignment.is_some() {
        let namespace = if multiple(src) {
            "Scatter"
        } else {
            "Assignment"
        };
        return (
            format!("(HaleIR.Buffer.{namespace}.Ensures assign_{id} expanded_{id} (fun x0 => {pred}))"),
            format!("HaleIR.Buffer.{namespace}.ensures store_{id} ({body_proof})"),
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
        format!("HaleIR.Buffer.ensures bounds_{id} ({body_proof})"),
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
    let delta_proof = if term_has_if(reference) || term_has_if(approx) {
        if actual.is_empty() {
            format!("(fun _ => by refine HaleIR.diff_evalProp ?_; exact {name}.2.2)")
        } else {
            format!("(fun ρ => by refine HaleIR.diff_evalProp ?_; exact ({name}{actual}).2.2)")
        }
    } else if actual.is_empty() {
        format!("(fun _ => {name}.2.2)")
    } else {
        format!("(fun ρ => ({name}{actual}).2.2)")
    };
    writeln!(
        out,
        "
theorem {root} : HaleIR.Buffer.{goal} ({lo}) ({hi}) :=
  HaleIR.Buffer.{proof} {delta_proof}"
    )
    .unwrap();
    Some(reports::scalar(
        u64::from(ordinal),
        member,
        id,
        [lo, hi],
        src.assignment.is_some(),
    ))
}
