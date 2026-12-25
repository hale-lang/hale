//! Emit linked preservation theorems for quantized buffer transfers,
//! read-only memory-mapped weights, optional external accelerator
//! fallbacks, and multi-stage quantized pipelines over the shared
//! `HaleTrace.Quantized.LinkedRun` interface.
use crate::verbs::buffer_reports;
use hale_model::ApplicationModel;
use serde_json::{json, Value};
use std::{collections::BTreeSet, fmt::Write};

const LINKED_QUANTIZED: &str =
    include_str!("../../../../../../../../../lean/Verification/LinkedQuantized.lean");
const LINKED_SCATTER: &str =
    include_str!("../../../../../../../../../lean/Verification/LinkedScatter.lean");
const LINKED_MAPPED: &str =
    include_str!("../../../../../../../../../lean/Verification/LinkedMapped.lean");
const LINKED_MAPPED_DISPATCH: &str =
    include_str!("../../../../../../../../../lean/Verification/LinkedMappedDispatch.lean");
const LINKED_PIPELINE: &str =
    include_str!("../../../../../../../../../lean/Verification/LinkedPipeline.lean");
const LINKED_ACCEL_PIPELINE: &str =
    include_str!("../../../../../../../../../lean/Verification/LinkedAcceleratedPipeline.lean");

fn ensure(text: &mut String, part: &str) {
    if !text.contains(part) {
        text.push_str(part);
    }
}

fn emit_native_run(id: usize, name: &str, text: &mut String) {
    writeln!(
        text,
        "
def linked_run_{id} :
    HaleTrace.Quantized.LinkedRun shape_{id} assign_{id}.port source_{id} :=
  HaleTrace.Quantized.nativeLinkedRun carries_{id} (by
    first
    | decide +kernel
    | fail \"the linked entry of `{name}` is not shown to confine stores to its output port\")"
    )
    .unwrap();
}

pub(in crate::verbs::check::lean::artifact::entry) fn emit(
    linked_ids: &BTreeSet<usize>,
    model: &ApplicationModel,
    transfers: &[Value],
    mapped_weights: &[Value],
    buffer_pipelines: &[Value],
    text: &mut String,
) -> Result<(Vec<Value>, Vec<Value>, Vec<Value>), String> {
    emit_with_runs(
        linked_ids,
        model,
        transfers,
        mapped_weights,
        buffer_pipelines,
        false,
        emit_native_run,
        text,
    )
}

#[allow(clippy::too_many_arguments)]
pub(in crate::verbs::check::lean::artifact::entry) fn emit_with_runs(
    linked_ids: &BTreeSet<usize>,
    model: &ApplicationModel,
    transfers: &[Value],
    mapped_weights: &[Value],
    buffer_pipelines: &[Value],
    wasm: bool,
    mut emit_run: impl FnMut(usize, &str, &mut String),
    text: &mut String,
) -> Result<(Vec<Value>, Vec<Value>, Vec<Value>), String> {
    if linked_ids.is_empty() {
        return Ok((Vec::new(), Vec::new(), Vec::new()));
    }
    let mut emitted_runs = BTreeSet::new();
    let mut ensure_run = |id: usize, out: &mut String| {
        ensure(out, LINKED_QUANTIZED);
        if emitted_runs.insert(id) {
            let name = &model.entities.functions[id].name;
            emit_run(id, name, out);
        }
    };
    let mut out_transfers = Vec::new();
    let mut out_mapped = Vec::new();
    let mut out_pipelines = Vec::new();

    for row in transfers {
        if row.get("written").is_none() {
            continue;
        }
        let Some(id) = row["function"].as_u64().and_then(|n| usize::try_from(n).ok()) else {
            continue;
        };
        if !linked_ids.contains(&id) {
            continue;
        }
        let Some(transfer_thm) = row["theorem"].as_str() else {
            continue;
        };
        let scatter = row["origin"] == "buffer";
        ensure_run(id, text);
        if scatter {
            ensure(text, LINKED_SCATTER);
            writeln!(
                text,
                "
theorem linked_{transfer_thm} :
    HaleTrace.Quantized.LinkedScatterTransfer linked_run_{id} execution_{id} {transfer_thm} :=
  HaleTrace.Quantized.linkedScatterTransfer linked_run_{id} execution_{id} {transfer_thm}"
            )
            .unwrap();
        } else {
            writeln!(
                text,
                "
theorem linked_{transfer_thm} :
    HaleTrace.Quantized.LinkedWordTransfer linked_run_{id} execution_{id} {transfer_thm} :=
  HaleTrace.Quantized.linkedWordTransfer linked_run_{id} execution_{id} {transfer_thm}"
            )
            .unwrap();
        }
        out_transfers.push(buffer_reports::linked_transfer(id, transfer_thm, scatter, wasm));
    }

    for row in mapped_weights {
        let Some(id) = row["function"].as_u64().and_then(|n| usize::try_from(n).ok()) else {
            continue;
        };
        if !linked_ids.contains(&id) {
            continue;
        }
        let (Some(transfer_thm), Some(mapped_thm)) =
            (row["transfer"].as_str(), row["theorem"].as_str())
        else {
            continue;
        };
        let out_port = row["output_port"]
            .as_u64()
            .and_then(|n| usize::try_from(n).ok())
            .ok_or("invalid mapped_weights output_port")?;
        let eligible: Vec<usize> = serde_json::from_value(row["eligible_ports"].clone())
            .map_err(|_| "invalid mapped_weights eligible_ports")?;
        ensure_run(id, text);
        ensure(text, LINKED_SCATTER);
        ensure(text, LINKED_MAPPED);
        if transfer_thm.starts_with("transfer_buffer_") {
            writeln!(
                text,
                "
theorem linked_{mapped_thm} {{mapped : List Nat}} (hunmapped : {out_port} ∉ mapped) :
    HaleTrace.Quantized.LinkedMappedScatter linked_run_{id} execution_{id} mapped
      ({mapped_thm} hunmapped) :=
  HaleTrace.Quantized.linkedMappedScatter linked_run_{id} execution_{id}
    ({mapped_thm} hunmapped)"
            )
            .unwrap();
        } else {
            writeln!(
                text,
                "
theorem linked_{mapped_thm} {{mapped : List Nat}} (hunmapped : {out_port} ∉ mapped) :
    HaleTrace.Quantized.LinkedMappedWord linked_run_{id} execution_{id} mapped
      ({mapped_thm} hunmapped) :=
  HaleTrace.Quantized.linkedMappedWord linked_run_{id} execution_{id}
    ({mapped_thm} hunmapped)"
            )
            .unwrap();
        }
        let mut linked_dispatches = Vec::new();
        for d in row["dispatches"].as_array().into_iter().flatten() {
            let (Some(owner), Some(external), Some(mdisp_thm)) = (
                d["owner"].as_u64(),
                d["external"].as_u64(),
                d["theorem"].as_str(),
            ) else {
                continue;
            };
            ensure(text, LINKED_MAPPED_DISPATCH);
            writeln!(
                text,
                "
theorem linked_{mdisp_thm} {{mapped : List Nat}} (hunmapped : {out_port} ∉ mapped) :
    HaleTrace.Quantized.LinkedMappedDispatch linked_run_{id} mapped
      (@{mdisp_thm} mapped hunmapped) :=
  HaleTrace.Quantized.linkedMappedDispatch linked_run_{id}
    (@{mdisp_thm} mapped hunmapped)"
            )
            .unwrap();
            linked_dispatches.push(json!({
                "owner": owner,
                "external": external,
                "source": mdisp_thm,
                "theorem": format!("linked_{mdisp_thm}")
            }));
        }
        out_mapped.push(buffer_reports::linked_mapped_transfer(
            id,
            mapped_thm,
            out_port,
            &eligible,
            &linked_dispatches,
            wasm,
        ));
    }

    for row in buffer_pipelines {
        let (Some(pipe_id), Some(s1), Some(s2)) = (
            row["function"].as_u64().and_then(|n| usize::try_from(n).ok()),
            row["stage1"].as_u64().and_then(|n| usize::try_from(n).ok()),
            row["stage2"].as_u64().and_then(|n| usize::try_from(n).ok()),
        ) else {
            continue;
        };
        if !linked_ids.contains(&s1) || !linked_ids.contains(&s2) {
            continue;
        }
        let mid_port = row["mid_port"]
            .as_u64()
            .and_then(|n| usize::try_from(n).ok())
            .ok_or("invalid pipeline mid_port")?;
        let out_port = row["out_port"]
            .as_u64()
            .and_then(|n| usize::try_from(n).ok())
            .ok_or("invalid pipeline out_port")?;
        ensure_run(s1, text);
        ensure_run(s2, text);
        ensure(text, LINKED_SCATTER);
        ensure(text, LINKED_PIPELINE);
        writeln!(
            text,
            "
theorem linked_pipeline_{pipe_id} :
    HaleTrace.Quantized.LinkedPipeline linked_run_{s1} execution_{s1}
      linked_run_{s2} execution_{s2} pipeline_{pipe_id} :=
  HaleTrace.Quantized.linkedPipeline linked_run_{s1} execution_{s1}
    linked_run_{s2} execution_{s2} pipeline_{pipe_id} (by decide +kernel)"
        )
        .unwrap();
        let accel = if let Some(acc) = row.get("accelerated_stage1") {
            let accel_thm = acc["theorem"]
                .as_str()
                .ok_or("invalid pipeline accelerated_stage1 theorem")?;
            let w_id = acc["wrapper"].as_u64().ok_or("invalid accel wrapper")?;
            let ext_id = acc["external"].as_u64().ok_or("invalid accel external")?;
            let success = acc["success_status"]
                .as_i64()
                .ok_or("invalid accel success_status")?;
            ensure(text, LINKED_ACCEL_PIPELINE);
            writeln!(
                text,
                "
theorem linked_{accel_thm} :
    HaleTrace.Quantized.LinkedAcceleratedPipeline linked_run_{s1}
      linked_run_{s2} execution_{s2} {accel_thm} :=
  HaleTrace.Quantized.linkedAcceleratedPipeline linked_run_{s1}
    linked_run_{s2} execution_{s2} {accel_thm} (by decide +kernel)"
            )
            .unwrap();
            Some(json!({
                "source": accel_thm,
                "theorem": format!("linked_{accel_thm}"),
                "wrapper": w_id,
                "external": ext_id,
                "fallback": s1,
                "success_status": success,
                "status": "conditional",
                "independent_stage2_saturation_on_untrusted_device": "proved_under_frame",
                "recovery_on_device_failure": "proved_under_frame_and_mapped_placement"
            }))
        } else {
            None
        };
        out_pipelines.push(buffer_reports::linked_pipeline_report(
            pipe_id, s1, s2, mid_port, out_port, accel, wasm,
        ));
    }

    Ok((out_transfers, out_mapped, out_pipelines))
}
