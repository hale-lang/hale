//! Bind the exact external and fallback calls to their typed rows.
//! Only selected source programs with an ordered component transfer
//! supply a recovery contract. There is no model or linked claim credit.
use super::{index, source, ApplicationModel, Buffer};
use crate::verbs::device::Dispatch;
use serde_json::{json, Value};
use std::fmt::Write;

pub(super) const DEVICE: &str =
    include_str!("../../../../../../../../lean/Verification/Device.lean");

pub(super) fn emit(
    definitions: &mut String,
    m: &ApplicationModel,
    sites: &[(usize, usize)],
    id: usize,
    b: &Buffer,
    execution: &Value,
    transfer: &mut Value,
) {
    let Some(complete) = transfer["complete"].as_bool() else {
        return;
    };
    if transfer.get("trajectory").is_none() {
        return;
    }
    let (calls, dependency) = match execution.get("calls") {
        None => (format!("(HaleIR.Buffer.Source.Checked.bind (expected := []) execution_{id} rfl (by decide +kernel))"),
            format!("execution_{id}")),
        Some(c) if c["status"] == "proved" => {
            let proof = format!("buffer_calls_{id}");
            (proof.clone(), proof)
        }
        _ => return,
    };
    let mut routes = Vec::new();
    for (caller, d) in &m.analyses.proof_bodies.devices {
        if d.fallback != m.entities.functions[id].name
            || d.handle != b.widths.len()
            || d.reads != b.reads
        {
            continue;
        }
        let (Some(owner), Some(external), Some(fallback)) = (
            source::function(m, caller),
            source::function(m, &d.external),
            source::function(m, &d.fallback),
        ) else {
            continue;
        };
        if fallback != id
            || owner == id
            || owner == external
            || id == external
            || sites.binary_search(&(owner, external)).is_err()
            || sites.binary_search(&(owner, id)).is_err()
        {
            continue;
        }
        source::include_calls(definitions);
        if !definitions.contains(DEVICE) {
            definitions.push_str(DEVICE);
        }
        let handle = d.handle;
        let success = d.success as u64;
        let route = Dispatch {
            owner,
            external,
            fallback: id,
            handle,
            success: d.success,
        }
        .record(&json!(b.reads), &dependency);
        let name = route["theorem"].as_str().unwrap();
        let reads = d
            .reads
            .iter()
            .map(|(i, j)| format!("({i}, {})", index(*j)))
            .collect::<Vec<_>>()
            .join(", ");
        writeln!(
            definitions,
            "
set_option maxHeartbeats 4000000 in
theorem {name} : HaleIR.Buffer.Scatter.Dispatched lower full
    ⟨{owner}, {external}, {id}, {handle}, [{reads}], {success}#64⟩
    source_{id} assign_{id} expanded_{id} observations_{id} {complete} :=
  HaleIR.Buffer.Scatter.dispatched trajectory_{id} {calls} rfl rfl
    (by decide +kernel) (by decide +kernel) (by decide +kernel)"
        )
        .unwrap();
        routes.push(route);
    }
    if !routes.is_empty() {
        transfer["dispatches"] = Value::Array(routes);
    }
}
