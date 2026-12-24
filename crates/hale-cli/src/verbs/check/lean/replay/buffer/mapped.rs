//! Emit conditional contracts for read-only memory-mapped weights alongside
//! Hale-arena activations and outputs (`HaleIR.Buffer.Mapped`).
use super::{reports, word, Buffer};
use hale_model::proof::Term;
use serde_json::{json, Value};
use std::{collections::BTreeMap, fmt::Write};

const SCATTER: &str = include_str!("../../../../../../../../lean/Verification/Scatter.lean");
const MAPPED: &str = include_str!("../../../../../../../../lean/Verification/MappedWeights.lean");
const MAPPED_DISPATCH: &str =
    include_str!("../../../../../../../../lean/Verification/MappedDispatch.lean");
pub(super) const ACCEL_PIPELINE: &str =
    include_str!("../../../../../../../../lean/Verification/AcceleratedPipeline.lean");

pub(super) fn include_mapped_prelude(buffer_definitions: &mut String) {
    if !buffer_definitions.contains(SCATTER) {
        buffer_definitions.push_str(SCATTER);
    }
    if !buffer_definitions.contains(MAPPED) {
        buffer_definitions.push_str(MAPPED);
    }
}

pub(super) fn include_mapped_dispatch_prelude(structural_definitions: &mut String) {
    if !structural_definitions.contains(MAPPED_DISPATCH) {
        if let Some(pos) = structural_definitions.find(super::device::DEVICE) {
            let end = pos + super::device::DEVICE.len();
            structural_definitions.insert_str(end, MAPPED_DISPATCH);
        } else {
            structural_definitions.push_str(MAPPED_DISPATCH);
        }
    }
}

pub(super) fn include_accel_prelude(structural_definitions: &mut String) {
    if !structural_definitions.contains(ACCEL_PIPELINE) {
        structural_definitions.push_str(ACCEL_PIPELINE);
    }
}

pub(super) fn eligible_ports(widths: &[Option<usize>], excluded: &[usize]) -> Vec<usize> {
    widths
        .iter()
        .enumerate()
        .filter_map(|(p, w)| (w.is_some() && !excluded.contains(&p)).then_some(p))
        .collect()
}

pub(super) fn emit(
    buffer_definitions: &mut String,
    structural_definitions: &mut String,
    sources: &BTreeMap<usize, &Buffer>,
    transfers: &[Value],
) -> Vec<Value> {
    let mut rows = Vec::new();
    for t in transfers {
        let Some(id) = t["function"].as_u64().and_then(|n| usize::try_from(n).ok()) else {
            continue;
        };
        let Some(&buf) = sources.get(&id) else {
            continue;
        };
        let Some(assign) = &buf.assignment else {
            continue;
        };
        if t.get("written").is_none() {
            continue;
        }
        let out_port = assign.port;
        let eligible = eligible_ports(&buf.widths, &[out_port]);
        if eligible.is_empty() {
            continue;
        }
        let Some(transfer_thm) = t["theorem"].as_str() else {
            continue;
        };
        include_mapped_prelude(buffer_definitions);

        if t["origin"] == "buffer" {
            let mapped_thm = format!("mapped_{transfer_thm}");
            writeln!(
                buffer_definitions,
                "
theorem {mapped_thm} {{mapped : List Nat}} (hunmapped : {out_port} ∉ mapped) :
    HaleIR.Buffer.Mapped.ScatterTransfer {transfer_thm} mapped :=
  HaleIR.Buffer.Mapped.scatterTransfer {transfer_thm} hunmapped"
            )
            .unwrap();
            let mut dispatch_rows = Vec::new();
            for d in t["dispatches"].as_array().into_iter().flatten() {
                let (Some(owner), Some(external), Some(disp_thm)) = (
                    d["owner"].as_u64(),
                    d["external"].as_u64(),
                    d["theorem"].as_str(),
                ) else {
                    continue;
                };
                include_mapped_dispatch_prelude(structural_definitions);
                let mapped_disp = format!("mapped_{disp_thm}");
                writeln!(
                    structural_definitions,
                    "
theorem {mapped_disp} {{mapped : List Nat}} (hunmapped : {out_port} ∉ mapped) :
    HaleIR.Buffer.Mapped.DispatchedMapped {disp_thm} mapped :=
  HaleIR.Buffer.Mapped.dispatchedMapped (mapped := mapped) {disp_thm} hunmapped"
                )
                .unwrap();
                dispatch_rows.push(json!({
                    "owner": owner,
                    "external": external,
                    "dispatch": disp_thm,
                    "theorem": mapped_disp
                }));
            }
            rows.push(reports::mapped_transfer(
                id,
                transfer_thm,
                &mapped_thm,
                out_port,
                &eligible,
                &dispatch_rows,
            ));
        } else {
            let Some([lo_v, hi_v]) = t["source_error"].as_array().map(Vec::as_slice) else {
                continue;
            };
            let (Some(lo), Some(hi)) = (lo_v.as_i64(), hi_v.as_i64()) else {
                continue;
            };
            let Term::Sub(reference, _) = &buf.value else {
                continue;
            };
            let left = word(reference);
            let mapped_thm = format!("mapped_{transfer_thm}");
            writeln!(
                structural_definitions,
                "
theorem {mapped_thm} {{mapped : List Nat}} (hunmapped : {out_port} ∉ mapped) :
    HaleIR.Buffer.Mapped.WordTransfer assign_{id} expanded_{id} {left} mapped ({lo}) ({hi}) :=
  HaleIR.Buffer.Mapped.wordTransfer {transfer_thm} hunmapped"
            )
            .unwrap();
            rows.push(reports::mapped_transfer(
                id,
                transfer_thm,
                &mapped_thm,
                out_port,
                &eligible,
                &[],
            ));
        }
    }
    rows
}
