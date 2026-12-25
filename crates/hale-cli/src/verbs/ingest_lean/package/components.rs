//! Bind the reported input footprint, destinations, numerical bounds and
//! conditional premises to the imported proof. The inventory has checked
//! the slot partition, ordering and root names before entering this pass.
use super::{rows, Command, Path, Value};
use crate::verbs::buffer_reports;
use serde::de::DeserializeOwned;
use std::{collections::BTreeMap, fmt::Write};

// Only typed integer literals and Booleans reach the Lean source.
fn field<T: DeserializeOwned>(row: &Value, key: &str) -> Result<T, String> {
    serde_json::from_value(row[key].clone()).map_err(|_| format!("invalid buffer {key}"))
}

fn index(row: &Value, key: &str) -> Result<usize, String> {
    field(row, key)
}

fn optional(value: &Option<usize>) -> String {
    value.map_or_else(|| "none".into(), |n| format!("some {n}"))
}

// Optional nested evidence (execution, calls, etc.) is checked separately.
fn contract(row: &Value, expected: Value) -> Result<(), String> {
    for (key, value) in expected.as_object().expect("buffer report") {
        if row.get(key) != Some(value) {
            return Err(format!("invalid buffer contract for {key}"));
        }
    }
    Ok(())
}

fn buffer(row: &Value, lean: &mut String) -> Result<(), String> {
    let id = index(row, "function")?;
    let widths: Vec<Option<usize>> = field(row, "widths")?;
    let reads: Vec<(usize, Option<usize>)> = field(row, "reads")?;
    let loads = index(row, "loads")?;
    contract(row, buffer_reports::shape(id, &widths, &reads, loads))?;
    let widths = widths.iter().map(optional).collect::<Vec<_>>().join(", ");
    let reads = reads
        .iter()
        .map(|(p, i)| format!("({p}, {})", optional(i)))
        .collect::<Vec<_>>()
        .join(", ");
    writeln!(
        lean,
        "
example : HaleIR.Buffer.Safe shape_{id} := bounds_{id}
example : (shape_{id}.widths, shape_{id}.reads, shape_{id}.loads.length) =
    ([{widths}], [{reads}], {loads}) := rfl"
    )
    .unwrap();
    let Some(store) = row.get("store") else {
        return Ok(());
    };
    let port = index(store, "port")?;
    let (family, bytes, update) = if store.get("words").is_some() {
        let fields = rows(store, "words")?;
        contract(store, buffer_reports::vector(id, port, fields))?;
        let words = fields
            .iter()
            .map(|cell| {
                let offset = index(cell, "index")?;
                let count = index(cell, "readback_count")?;
                Ok(format!("({offset}, {count})"))
            })
            .collect::<Result<Vec<_>, String>>()?
            .join(", ");
        writeln!(
            lean,
            "
example : assign_{id}.stores.map (fun a =>
    ((HaleIR.Buffer.Assignment.subscript a.index).toNat, a.readback.length)) =
    [{words}] := by decide +kernel"
        )
        .unwrap();
        ("Scatter", "Scatter", format!("assign_{id}.update"))
    } else {
        let offset = index(store, "index")?;
        let count = index(store, "readback_count")?;
        contract(
            store,
            buffer_reports::word(
                id,
                port,
                offset.try_into().map_err(|_| "invalid destination index")?,
                count,
            ),
        )?;
        writeln!(
            lean,
            "
example : ((HaleIR.Buffer.Assignment.subscript assign_{id}.index).toNat,
    assign_{id}.readback.length) = ({offset}, {count}) := by decide +kernel"
        )
        .unwrap();
        (
            "Assignment",
            "LittleEndian",
            format!("(HaleIR.Buffer.LittleEndian.update assign_{id})"),
        )
    };
    writeln!(
        lean,
        "
example : assign_{id}.port = {port} := rfl
example : HaleIR.Buffer.{family}.Safe assign_{id} expanded_{id} := store_{id}
example : HaleIR.Buffer.{bytes}.Projected assign_{id} expanded_{id} := bytes_{id}"
    )
    .unwrap();
    if row["execution"]["status"] == "proved" {
        contract(&row["execution"], buffer_reports::execution(id))?;
        writeln!(
            lean,
            "
example : HaleIR.Buffer.Source.Checked source_{id}
    (fun _ codec m => assign_{id}.run codec m) expanded_{id} {update} := execution_{id}"
        )
        .unwrap();
    }
    Ok(())
}

/// A routine without a symbolic buffer: its arrays and its totality.
fn routine(row: &Value, lean: &mut String) -> Result<(), String> {
    if row["status"] != "proved" {
        return Ok(());
    }
    let id = index(row, "function")?;
    let widths: Vec<Option<usize>> = field(row, "widths")?;
    contract(row, buffer_reports::sequence(id, &widths))?;
    let widths = widths.iter().map(optional).collect::<Vec<_>>().join(", ");
    writeln!(
        lean,
        "
example : HaleTrace.Arrays.Returns source_{id} := returns_{id}
example : shape_{id}.widths = [{widths}] := rfl"
    )
    .unwrap();
    Ok(())
}

/// The report of a linked entry, against the premises of the theorem.
pub(super) fn linked(row: &Value, id: u64, target: &str) -> Result<(), String> {
    if target.starts_with("wasm32-") {
        let symbol: String = field(row, "symbol")?;
        let registers: Vec<u32> = field(row, "registers")?;
        return contract(row, buffer_reports::linked_wasm(id as usize, &symbol, &registers));
    }
    let registers: Vec<u32> = field(row, "registers")?;
    let runtime: BTreeMap<String, u64> = field(&row["runtime"], "targets")?;
    let symbol: String = field(row, "symbol")?;
    let place = [field(row, "address")?, field(row, "offset")?, field(row, "window")?];
    let mut rodata_checked = Vec::new();
    if row.get("rodata").is_some() {
        let items = rows(row, "rodata")?;
        if items.is_empty() {
            return Err("empty linked buffer rodata".into());
        }
        let mut prev_addr = None;
        for r in items {
            let addr: u64 = field(r, "address")?;
            let off: u64 = field(r, "offset")?;
            let bytes: [u8; 8] = field(r, "bytes")?;
            if prev_addr.is_some_and(|p| addr <= p) {
                return Err("unsorted or duplicate linked buffer rodata address".into());
            }
            prev_addr = Some(addr);
            rodata_checked.push(serde_json::json!({
                "address": addr,
                "offset": off,
                "bytes": bytes.as_slice()
            }));
        }
    }
    let mut helpers_checked = Vec::new();
    if row.get("helpers").is_some() {
        let items = rows(row, "helpers")?;
        if items.is_empty() {
            return Err("empty linked buffer helpers".into());
        }
        let mut prev_addr = None;
        for h in items {
            let fn_id: usize = field(h, "function")?;
            let hsym: String = field(h, "symbol")?;
            let addr: u64 = field(h, "address")?;
            let off: u64 = field(h, "offset")?;
            let win: u64 = field(h, "window")?;
            if hsym.is_empty() || win == 0 || prev_addr.is_some_and(|p| addr <= p) {
                return Err("invalid or unsorted linked buffer helper".into());
            }
            prev_addr = Some(addr);
            helpers_checked.push(serde_json::json!({
                "function": fn_id,
                "symbol": hsym,
                "address": addr,
                "offset": off,
                "window": win
            }));
        }
    }
    let expected = buffer_reports::linked_ext(
        id as usize,
        &symbol,
        &registers,
        &runtime,
        place,
        &rodata_checked,
        &helpers_checked,
    );
    if row != &expected {
        return Err("invalid linked buffer contract".into());
    }
    Ok(())
}

/// The theorem is about these registers, these runtime addresses and the
/// code read at this address, for the reader of the artifact's target.
fn entry(row: &Value, target: &str, lean: &mut String) -> Result<(), String> {
    let id = index(row, "function")?;
    if target.starts_with("wasm32-") {
        let registers: Vec<u32> = field(row, "registers")?;
        let symbol: String = field(row, "symbol")?;
        let bytes = symbol.as_bytes();
        writeln!(
            lean,
            "
example : HaleWasm.ArrayCarries source_{id} {registers:?}
    (HaleWasm.Trace.arrayEntry artifactBytes {bytes:?} shape_{id}.widths) := carries_{id}"
        )
        .unwrap();
        return Ok(());
    }
    let (reader, stack) = if target.starts_with("aarch64") {
        ("followARM", 31)
    } else if target.starts_with("x86_64") {
        ("followSysV", 4)
    } else {
        return Err("no reader for a linked buffer entry on this target".into());
    };
    let registers: Vec<u32> = field(row, "registers")?;
    let runtime: BTreeMap<String, u64> = field(&row["runtime"], "targets")?;
    let quiet: Vec<u64> = runtime.into_values().collect();
    let address: u64 = field(row, "address")?;
    let window = index(row, "window")?;
    if row.get("rodata").is_none() && row.get("helpers").is_none() {
        writeln!(
            lean,
            "
example : array_window_{id}.length = {window} := by decide +kernel
example : HaleTrace.Arrays.Carries {quiet:?} {stack} {registers:?} source_{id}
    (HaleTrace.{reader} {address} [] {quiet:?} array_window_{id}) := carries_{id}"
        )
        .unwrap();
    } else {
        let ro_str = match row.get("rodata") {
            None => String::new(),
            Some(_) => rows(row, "rodata")?
                .iter()
                .map(|r| {
                    let addr: u64 = field(r, "address")?;
                    let raw: [u8; 8] = field(r, "bytes")?;
                    Ok(format!("({addr}, {})", u64::from_le_bytes(raw)))
                })
                .collect::<Result<Vec<_>, String>>()?
                .join(", "),
        };
        let h_str = match row.get("helpers") {
            None => String::new(),
            Some(_) => rows(row, "helpers")?
                .iter()
                .map(|h| {
                    let addr: u64 = field(h, "address")?;
                    let win: usize = index(h, "window")?;
                    Ok(format!("({addr}, {win})"))
                })
                .collect::<Result<Vec<_>, String>>()?
                .join(", "),
        };
        writeln!(
            lean,
            "
example : array_window_{id}.length = {window} := by decide +kernel
example : array_rodata_{id} = [{ro_str}] := rfl
example : array_helpers_{id}.map (fun p => (p.1, p.2.length)) = [{h_str}] := by decide +kernel
example : HaleTrace.Arrays.Carries {quiet:?} {stack} {registers:?} source_{id}
    (HaleTrace.{reader}Ext {address} [] {quiet:?} array_rodata_{id} array_helpers_{id} array_window_{id}) := carries_{id}"
        )
        .unwrap();
    }
    Ok(())
}

// A dependency on carries_F alone does not determine a LinkedRun. Check
// its invocation premise and exact MeetsRW execution over the verified
// reader tree for every linked stage.
fn array_runs(artifact: &Value, lean: &mut String) -> Result<(), String> {
    let target = artifact["target"].as_str().unwrap_or_default();
    let mut runs = std::collections::BTreeSet::new();
    for key in ["quantized_transfers", "mapped_weights", "buffer_pipelines"] {
        let stages: &[&str] = if key == "buffer_pipelines" {
            &["stage1", "stage2"]
        } else {
            &["function"]
        };
        for row in artifact[key].as_array().into_iter().flatten() {
            for stage in stages {
                runs.insert(index(row, stage)?);
            }
        }
    }
    if runs.is_empty() {
        return Ok(());
    }
    let buffers = rows(artifact, "buffers")?;
    for id in runs {
        let row = buffers
            .iter()
            .find(|r| r["function"] == id && r["status"] == "linked")
            .ok_or("missing linked buffer for quantized run")?;
        let registers: Vec<u32> = field(row, "registers")?;
        if target.starts_with("wasm32-") {
            use crate::verbs::lean_evidence::lean_list;
            let regs = lean_list(&registers);
            let symbol = row["symbol"].as_str().ok_or("missing Wasm array symbol")?;
            let name = lean_list(symbol.as_bytes());
            writeln!(
                lean,
                "
example : linked_run_{id}.Ctx = HaleTrace.Env := rfl
example : array_entry_{id} =
    HaleWasm.Trace.arrayEntry artifactBytes {name} shape_{id}.widths := rfl
example (e : HaleTrace.Env) (v : HaleIR.Buffer.View) :
    linked_run_{id}.Ready e v = (HaleTrace.Arrays.Placed {regs} v e.reg ∧
      ∀ a, HaleTrace.Arrays.Declared shape_{id}.widths v a →
        a.toNat < array_entry_{id}.bytes) := rfl
example (e : HaleTrace.Env) (R Wset : HaleTrace.W → Prop)
    (m : HaleTrace.Arrays.Heap) (post : HaleTrace.W → HaleTrace.Arrays.Heap → Prop) :
    linked_run_{id}.Exec e R Wset m post =
      HaleTrace.Quantized.MeetsRW R Wset array_entry_{id}.quiet 128 post
        array_entry_{id}.machine e 0 (fun _ => 8) m := rfl"
            )
            .unwrap();
            continue;
        }
        let (reader, stack) = if target.starts_with("aarch64") {
            ("followARM", 31)
        } else if target.starts_with("x86_64") {
            ("followSysV", 4)
        } else {
            return Err("no reader for a linked quantized run on this target".into());
        };
        let runtime: BTreeMap<String, u64> = field(&row["runtime"], "targets")?;
        let quiet: Vec<u64> = runtime.into_values().collect();
        let address: u64 = field(row, "address")?;
        let tree_expr = if row.get("rodata").is_none() && row.get("helpers").is_none() {
            format!("HaleTrace.{reader} {address} [] {quiet:?} array_window_{id}")
        } else {
            format!(
                "HaleTrace.{reader}Ext {address} [] {quiet:?} array_rodata_{id} array_helpers_{id} array_window_{id}"
            )
        };
        writeln!(
            lean,
            "
example : linked_run_{id}.Ctx = HaleTrace.Env := rfl
example (e : HaleTrace.Env) (v : HaleIR.Buffer.View) :
    linked_run_{id}.Ready e v = HaleTrace.Arrays.Placed {registers:?} v e.reg := rfl
example (e : HaleTrace.Env) (R Wset : HaleTrace.W → Prop)
    (m : HaleTrace.Arrays.Heap) (post : HaleTrace.W → HaleTrace.Arrays.Heap → Prop) :
    linked_run_{id}.Exec e R Wset m post =
      HaleTrace.Quantized.MeetsRW R Wset {quiet:?} {stack} post
        ({tree_expr}) e 0 (fun _ => 8) m := rfl"
        )
        .unwrap();
    }
    Ok(())
}

fn components(row: &Value, lean: &mut String) -> Result<(), String> {
    let id = index(row, "function")?;
    let complete: bool = field(row, "complete")?;
    let missing: Vec<usize> = field(row, "unresolved_slots")?;
    let fields = rows(row, "components")?;
    let ordered = row.get("trajectory").is_some();
    contract(
        row,
        buffer_reports::components(id, fields, &missing, ordered),
    )?;
    let reports = fields
        .iter()
        .map(|r| {
            let slot = index(r, "slot")?;
            let [lo, hi]: [i64; 2] = field(r, "error")?;
            Ok(format!("({slot}, ({lo}), ({hi}))"))
        })
        .collect::<Result<Vec<_>, String>>()?
        .join(", ");
    writeln!(
        lean,
        "
example : HaleIR.Buffer.Scatter.Transfer assign_{id} expanded_{id} observations_{id} {complete} :=
  transfer_buffer_{id}
example : ∀ r ∈ observations_{id}, r.Declared := transfer_buffer_{id}.declared
example : observations_{id}.map (fun r => (r.slot.val, r.lo, r.hi)) =
    [{reports}] := by decide +kernel"
    )
    .unwrap();
    lean.push_str(&super::device::comparison(row)?);
    if ordered {
        writeln!(lean, "example : HaleIR.Buffer.Scatter.Trajectory source_{id} assign_{id} expanded_{id} observations_{id} {complete} := trajectory_{id}").unwrap();
    }
    Ok(())
}

// Recover both operands from the actual declared computation. A matching
// interval alone would also fit a theorem about a different subtraction.
const OPERANDS: &str = "
namespace BufferInventory
open HaleIR

def left {n : Nat} (e : Expr n .word) : Expr n .word :=
  match e with | .sub x _ => x | _ => e

def right {n : Nat} (e : Expr n .word) : Expr n .word :=
  match e with | .sub _ y => y | _ => e

end BufferInventory
";

fn scalar(row: &Value, lean: &mut String) -> Result<(), String> {
    let id = index(row, "function")?;
    let ordinal: u64 = field(row, "ordinal")?;
    let member = index(row, "member")?;
    let [lo, hi]: [i64; 2] = field(row, "source_error")?;
    let written = row.get("written").is_some();
    contract(
        row,
        buffer_reports::scalar(ordinal, member, id, [lo, hi], written),
    )?;
    if written {
        writeln!(
            lean,
            "
example : expanded_{id} = .sub (BufferInventory.left expanded_{id}) assign_{id}.value := rfl
example : HaleIR.Buffer.LittleEndian.Transfer assign_{id} expanded_{id}
    (BufferInventory.left expanded_{id}) ({lo}) ({hi}) := transfer_{ordinal}_{member}"
        )
        .unwrap();
    } else {
        let e = format!("compute_{ordinal}_{member}");
        writeln!(
            lean,
            "
example : {e} = .sub (BufferInventory.left {e}) (BufferInventory.right {e}) := rfl
example : HaleIR.Buffer.Transfer shape_{id} (BufferInventory.left {e})
    (BufferInventory.right {e}) ({lo}) ({hi}) := transfer_{ordinal}_{member}"
        )
        .unwrap();
    }
    Ok(())
}

fn mapped_check(row: &Value, m: &Value, lean: &mut String) -> Result<(), String> {
    let id = index(row, "function")?;
    let out_port = index(row, "output_port")?;
    let eligible: Vec<usize> = field(row, "eligible_ports")?;
    let transfer_thm = super::theorem(row, "transfer")?;
    let mapped_thm = super::theorem(row, "theorem")?;
    let eligible_str = eligible
        .iter()
        .map(usize::to_string)
        .collect::<Vec<_>>()
        .join(", ");
    writeln!(
        lean,
        "
example : assign_{id}.port = {out_port} := rfl
example : ((List.range shape_{id}.widths.length).filter
    (fun p => p != {out_port} && (match shape_{id}.widths[p]? with | some (some _) => true | _ => false))) =
    [{eligible_str}] := by decide +kernel"
    )
    .unwrap();
    if transfer_thm.starts_with("transfer_buffer_") {
        writeln!(
            lean,
            "example {{mapped : List Nat}} (h : {out_port} ∉ mapped) :
    HaleIR.Buffer.Mapped.ScatterTransfer {transfer_thm} mapped := {mapped_thm} h"
        )
        .unwrap();
    } else {
        let t_row = m["external_transfers"]
            .as_array()
            .and_then(|ts| ts.iter().find(|t| t["theorem"].as_str() == Some(transfer_thm)))
            .ok_or("missing underlying scalar transfer for mapped weights")?;
        let [lo, hi]: [i64; 2] = field(t_row, "source_error")?;
        writeln!(
            lean,
            "example {{mapped : List Nat}} (h : {out_port} ∉ mapped) :
    HaleIR.Buffer.Mapped.WordTransfer assign_{id} expanded_{id}
      (BufferInventory.left expanded_{id}) mapped ({lo}) ({hi}) := {mapped_thm} h"
        )
        .unwrap();
    }
    for d in row["dispatches"].as_array().into_iter().flatten() {
        let disp_thm = super::theorem(d, "dispatch")?;
        let mdisp = super::theorem(d, "theorem")?;
        writeln!(
            lean,
            "example {{mapped : List Nat}} (h : {out_port} ∉ mapped) :
    HaleIR.Buffer.Mapped.DispatchedMapped {disp_thm} mapped := @{mdisp} mapped h"
        )
        .unwrap();
    }
    Ok(())
}

fn pipeline_check(row: &Value, m: &Value, lean: &mut String) -> Result<(), String> {
    let id = index(row, "function")?;
    let s1 = index(row, "stage1")?;
    let s2 = index(row, "stage2")?;
    let mid_port = index(row, "mid_port")?;
    let out_port = index(row, "out_port")?;
    let ports1: Vec<usize> = field(row, "ports1")?;
    let ports2: Vec<usize> = field(row, "ports2")?;
    let widths: Vec<Option<usize>> = field(row, "widths")?;
    let reads: Vec<(usize, Option<usize>)> = field(row, "reads")?;
    let eligible: Vec<usize> = field(row, "eligible_mapped_ports")?;
    let widths_str = widths.iter().map(optional).collect::<Vec<_>>().join(", ");
    let reads_str = reads
        .iter()
        .map(|(p, i)| format!("({p}, {})", optional(i)))
        .collect::<Vec<_>>()
        .join(", ");
    let ports1_str = ports1
        .iter()
        .map(usize::to_string)
        .collect::<Vec<_>>()
        .join(", ");
    let ports2_str = ports2
        .iter()
        .map(usize::to_string)
        .collect::<Vec<_>>()
        .join(", ");
    let eligible_str = eligible
        .iter()
        .map(usize::to_string)
        .collect::<Vec<_>>()
        .join(", ");
    let e2e = rows(row, "end_to_end")?
        .iter()
        .map(|r| {
            let slot = index(r, "slot")?;
            let idx = index(r, "index")?;
            let [lo, hi]: [i64; 2] = field(r, "error")?;
            Ok(format!("({slot}, {idx}, ({lo}), ({hi}))"))
        })
        .collect::<Result<Vec<_>, String>>()?
        .join(", ");
    let out_ranges = rows(row, "output_ranges")?
        .iter()
        .map(|r| {
            let slot = index(r, "slot")?;
            let idx = index(r, "index")?;
            let [lo, hi]: [i64; 2] = field(r, "range")?;
            Ok(format!("({slot}, {idx}, ({lo}), ({hi}))"))
        })
        .collect::<Result<Vec<_>, String>>()?
        .join(", ");
    writeln!(
        lean,
        "
example : (pipe_shape_{id}.widths, pipe_shape_{id}.reads) = ([{widths_str}], [{reads_str}]) := rfl
example : ((List.range pipe_shape_{id}.widths.length).filter
    (fun p => p != {mid_port} && p != {out_port} &&
      (match pipe_shape_{id}.widths[p]? with | some (some _) => true | _ => false))) =
    [{eligible_str}] := by decide +kernel
example : HaleIR.Buffer.Pipeline.Composed [{widths_str}]
    assign_{s1} expanded_{s1} [{ports1_str}]
    assign_{s2} expanded_{s2} [{ports2_str}]
    {mid_port} {out_port} pipe_map1_{id} pipe_src2_{id}
    pipe_end_to_end_{id} pipe_ranges_{id} := pipeline_{id}
example : pipe_end_to_end_{id}.map (fun r =>
    (r.slot.val, (HaleIR.Buffer.Assignment.subscript r.field.index).toNat, r.lo, r.hi)) =
    [{e2e}] := by decide +kernel
example : pipe_ranges_{id}.map (fun g =>
    (g.slot.val, (HaleIR.Buffer.Assignment.subscript g.field.index).toNat, g.lo, g.hi)) =
    [{out_ranges}] := by decide +kernel"
    )
    .unwrap();
    if let Some(acc) = row.get("accelerated_stage1") {
        let accel_thm = super::theorem(acc, "theorem")?;
        let w_id = index(acc, "wrapper")?;
        let ext_id = index(acc, "external")?;
        let success = acc["success_status"].as_i64().ok_or("invalid accel status")? as u64;
        let complete = m["external_transfers"]
            .as_array()
            .and_then(|ts| ts.iter().find(|t| t["origin"] == "buffer" && t["function"] == s1))
            .and_then(|t| t["complete"].as_bool())
            .ok_or("missing stage1 transfer completeness for accelerated pipeline")?;
        writeln!(
            lean,
            "
example : HaleIR.Buffer.Scatter.Dispatched lower full
    ⟨{w_id}, {ext_id}, {s1}, shape_{s1}.widths.length, shape_{s1}.reads, {success}#64⟩
    source_{s1} assign_{s1} expanded_{s1} observations_{s1} {complete} := dispatch_{w_id}_{ext_id}_{s1}
example : HaleIR.Buffer.Pipeline.AcceleratedComposed pipeline_{id} dispatch_{w_id}_{ext_id}_{s1} := {accel_thm}"
        )
        .unwrap();
    }
    Ok(())
}

pub(super) fn check(m: &Value, lake: &Path, dir: &Path, out: &Path) -> Result<(), String> {
    let mut checks = String::new();
    for row in m["buffers"].as_array().into_iter().flatten() {
        buffer(row, &mut checks)?;
    }
    for row in m["array_routines"].as_array().into_iter().flatten() {
        routine(row, &mut checks)?;
    }
    let mut operands = false;
    for row in m["external_transfers"].as_array().into_iter().flatten() {
        if row["origin"] == "buffer" {
            components(row, &mut checks)?;
        } else {
            if !operands {
                checks.push_str(OPERANDS);
                operands = true;
            }
            scalar(row, &mut checks)?;
        }
    }
    for row in m["mapped_weights"].as_array().into_iter().flatten() {
        if !row["transfer"]
            .as_str()
            .is_some_and(|s| s.starts_with("transfer_buffer_"))
            && !operands
        {
            checks.push_str(OPERANDS);
            operands = true;
        }
        mapped_check(row, m, &mut checks)?;
    }
    for row in m["buffer_pipelines"].as_array().into_iter().flatten() {
        pipeline_check(row, m, &mut checks)?;
    }

    let artifact = &m["artifact"];
    for row in artifact["buffers"].as_array().into_iter().flatten() {
        if row["status"] == "linked" {
            entry(row, artifact["target"].as_str().unwrap_or_default(), &mut checks)?;
        }
    }
    array_runs(artifact, &mut checks)?;
    for row in artifact["quantized_transfers"].as_array().into_iter().flatten() {
        let id = index(row, "function")?;
        let transfer_thm = super::theorem(row, "transfer")?;
        let thm = super::theorem(row, "theorem")?;
        if row["kind"] == "scatter" {
            writeln!(
                checks,
                "
example : HaleTrace.Quantized.LinkedScatterTransfer linked_run_{id} execution_{id} {transfer_thm} := {thm}"
            )
            .unwrap();
        } else {
            writeln!(
                checks,
                "
example : HaleTrace.Quantized.LinkedWordTransfer linked_run_{id} execution_{id} {transfer_thm} := {thm}"
            )
            .unwrap();
        }
    }
    for row in artifact["mapped_weights"].as_array().into_iter().flatten() {
        let id = index(row, "function")?;
        let out_port = index(row, "output_port")?;
        let src = super::theorem(row, "source")?;
        let thm = super::theorem(row, "theorem")?;
        let cls = if src.starts_with("mapped_transfer_buffer_") {
            "LinkedMappedScatter"
        } else {
            "LinkedMappedWord"
        };
        writeln!(
            checks,
            "
example {{mapped : List Nat}} (h : {out_port} ∉ mapped) :
    HaleTrace.Quantized.{cls} linked_run_{id} execution_{id} mapped ({src} h) := {thm} h"
        )
        .unwrap();
        for d in row["dispatches"].as_array().into_iter().flatten() {
            let dsrc = super::theorem(d, "source")?;
            let dthm = super::theorem(d, "theorem")?;
            writeln!(
                checks,
                "
example {{mapped : List Nat}} (h : {out_port} ∉ mapped) :
    HaleTrace.Quantized.LinkedMappedDispatch linked_run_{id} mapped (@{dsrc} mapped h) := {dthm} h"
            )
            .unwrap();
        }
    }
    for row in artifact["buffer_pipelines"].as_array().into_iter().flatten() {
        let pipe_id = index(row, "function")?;
        let s1 = index(row, "stage1")?;
        let s2 = index(row, "stage2")?;
        let src = super::theorem(row, "source")?;
        let thm = super::theorem(row, "theorem")?;
        writeln!(
            checks,
            "
example : HaleTrace.Quantized.LinkedPipeline linked_run_{s1} execution_{s1}
    linked_run_{s2} execution_{s2} {src} := {thm}"
        )
        .unwrap();
        if let Some(acc) = row.get("accelerated_stage1") {
            let asrc = super::theorem(acc, "source")?;
            let athm = super::theorem(acc, "theorem")?;
            writeln!(
                checks,
                "
example : HaleTrace.Quantized.LinkedAcceleratedPipeline linked_run_{s1}
    linked_run_{s2} execution_{s2} {asrc} := {athm}"
            )
            .unwrap();
        }
        let _ = pipe_id;
    }
    if checks.is_empty() {
        return Ok(());
    }
    let helper = out.join("Components.lean");
    std::fs::write(&helper, format!("import Main\n{checks}")).map_err(|e| e.to_string())?;
    let status = Command::new(lake)
        .current_dir(dir)
        .args(["env", "lean"])
        .arg(&helper)
        .status()
        .map_err(|e| e.to_string())?;
    if !status.success() {
        return Err("could not confirm component coverage against the imported transfer".into());
    }
    Ok(())
}

// Distinct applications can have definitionally equal shapes and even
// identical computations. Check the declaration selected by each direct
// argument as well as the definitional comparison above.
pub(super) fn links(
    m: &Value,
    declarations: &super::BTreeMap<String, super::Decl>,
) -> Result<(), String> {
    let uses = |name: &str, target: &str| {
        declarations
            .get(name)
            .is_some_and(|d| d.type_uses.contains(target))
    };
    for row in m["external_transfers"].as_array().into_iter().flatten() {
        let name = super::theorem(row, "theorem")?;
        let id = index(row, "function")?;
        let shape = format!("shape_{id}");
        let assign = format!("assign_{id}");
        let written = row.get("written").is_some();
        if !uses(name, &shape) || (written && !uses(name, &assign)) {
            return Err(format!("transfer function mismatch for {name}"));
        }
        if row["origin"] == "buffer" {
            continue;
        }
        let claim = super::ordinal(row)?;
        let member = index(row, "member")?;
        let computation = if written {
            assign
        } else {
            format!("compute_{claim}_{member}")
        };
        if !uses(&format!("c_{claim}"), &computation) || !uses(&computation, &shape) {
            return Err(format!("transfer claim mismatch for {name}"));
        }
    }
    for row in m["mapped_weights"].as_array().into_iter().flatten() {
        let name = super::theorem(row, "theorem")?;
        let id = index(row, "function")?;
        if !uses(name, &format!("assign_{id}")) {
            return Err(format!("mapped transfer function mismatch for {name}"));
        }
    }
    for row in m["buffer_pipelines"].as_array().into_iter().flatten() {
        let name = super::theorem(row, "theorem")?;
        let id = index(row, "function")?;
        let s1 = index(row, "stage1")?;
        let s2 = index(row, "stage2")?;
        if !uses(name, &format!("assign_{s1}"))
            || !uses(name, &format!("assign_{s2}"))
            || !uses(name, &format!("pipe_end_to_end_{id}"))
        {
            return Err(format!("pipeline stage mismatch for {name}"));
        }
    }
    let a = &m["artifact"];
    for row in a["quantized_transfers"].as_array().into_iter().flatten() {
        let name = super::theorem(row, "theorem")?;
        let id = index(row, "function")?;
        let transfer = super::theorem(row, "transfer")?;
        if !uses(name, &format!("linked_run_{id}"))
            || !uses(name, &format!("execution_{id}"))
            || !uses(name, transfer)
        {
            return Err(format!("linked transfer type mismatch for {name}"));
        }
    }
    for row in a["mapped_weights"].as_array().into_iter().flatten() {
        let name = super::theorem(row, "theorem")?;
        let id = index(row, "function")?;
        let src = super::theorem(row, "source")?;
        if !uses(name, &format!("linked_run_{id}"))
            || !uses(name, &format!("execution_{id}"))
            || !uses(name, src)
        {
            return Err(format!("linked mapped_weights type mismatch for {name}"));
        }
        for d in row["dispatches"].as_array().into_iter().flatten() {
            let dname = super::theorem(d, "theorem")?;
            let dsrc = super::theorem(d, "source")?;
            if !uses(dname, &format!("linked_run_{id}")) || !uses(dname, dsrc) {
                return Err(format!("linked mapped dispatch type mismatch for {dname}"));
            }
        }
    }
    for row in a["buffer_pipelines"].as_array().into_iter().flatten() {
        let name = super::theorem(row, "theorem")?;
        let src = super::theorem(row, "source")?;
        let s1 = index(row, "stage1")?;
        let s2 = index(row, "stage2")?;
        if !uses(name, &format!("linked_run_{s1}"))
            || !uses(name, &format!("linked_run_{s2}"))
            || !uses(name, src)
        {
            return Err(format!("linked pipeline type mismatch for {name}"));
        }
        if let Some(acc) = row.get("accelerated_stage1") {
            let aname = super::theorem(acc, "theorem")?;
            let asrc = super::theorem(acc, "source")?;
            if !uses(aname, &format!("linked_run_{s1}"))
                || !uses(aname, &format!("linked_run_{s2}"))
                || !uses(aname, asrc)
            {
                return Err(format!("linked accelerated pipeline type mismatch for {aname}"));
            }
        }
    }
    Ok(())
}
