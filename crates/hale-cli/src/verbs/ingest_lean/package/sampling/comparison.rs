//! Validate the values in the inventory against the types and definitions in
//! the imported package. A digest or the presence of a proof edge cannot
//! establish what a renderer actually prints or which scene it samples.
use serde::de::DeserializeOwned;
use serde_json::Value;
use std::{fmt::Write, path::Path, process::Command};

const SIGNATURE: &str = r#"import Main
open HaleCore HaleIR HaleIR.Sampling
namespace SamplingInventory

set_option maxRecDepth 4096
set_option maxHeartbeats 4000000

def signature {k : Nat} {m : Model} {g : Group} {spec : Body k}
    {entries : List (Body k)} {slot : Fin k} (_ : Image m g spec entries slot) :=
  (k, g, spec.fn, slot.val)

def members {k : Nat} {m : Model} {g : Group} {spec : Body k}
    {entries : List (Body k)} {slot : Fin k} (_ : Image m g spec entries slot) :=
  entries.map Body.fn

def reference {k : Nat} {m : Model} {g : Group} {spec : Body k}
    {entries : List (Body k)} {slot : Fin k} (_ : Image m g spec entries slot) : Body k :=
  spec
"#;

const SLOTS: &str = r#"def bindings {k : Nat} : {b : Bool} → {n : Nat} → Command.Block k b n → Nat
  | _, _, .bind _ next => bindings next + 1
  | _, _, .draw _ next => bindings next + 1
  | _, _, .assign _ _ => 0

def printed {k : Nat} : {n : Nat} → Command.Ranges k n → Nat × Option Nat
  | _, .loop _ next => printed next
  | _, .cell _ _ step expr => (bindings step, match expr with
      | .arg i => some i.val
      | _ => none)
"#;

// Raw manifest strings never become Lean syntax. Definition names are
// reconstructed from natural indices. Even headers are just code points.
fn field<T: DeserializeOwned>(value: &Value, key: &str) -> Result<T, String> {
    serde_json::from_value(value[key].clone()).map_err(|_| format!("invalid sampling field {key}"))
}

fn nat(value: &Value, key: &str) -> Result<u64, String> {
    field(value, key)
}

fn compare(row: &Value, lean: &mut String) -> Result<(), String> {
    let (id, slot) = (nat(row, "ordinal")?, nat(row, "slot")?);
    let name = format!("c_{id}_sampling_{slot}");
    let (k, g, f) = (
        nat(row, "inputs")?,
        nat(row, "group")?,
        nat(row, "reference")?,
    );
    writeln!(
        lean,
        "example : signature {name} = ({k}, {g}, {f}, {slot}) := rfl"
    )
    .unwrap();
    if let Some(cap) = row.get("capacity") {
        let lo: i64 = field(cap, "minimum")?;
        let hi: i64 = field(cap, "maximum")?;
        let limit = nat(cap, "max_chunk")?;
        let member = nat(cap, "member")?;
        writeln!(
            lean,
            "
example : {member} ∈ members {name} := by decide +kernel
example : Capacity (sample (reference {name}) ⟨{slot}, by decide⟩)
    ({lo}) ({hi}) {limit} := {name}_capacity"
        )
        .unwrap();
    }
    let Some(out) = row.get("output") else {
        return Ok(());
    };
    let sweep = format!("sweep_{id}_{slot}");
    if out["command"] != sweep {
        return Err("invalid sampling command".into());
    }
    let axes: Vec<u64> = field(out, "axes")?;
    let lines: Vec<String> = field(out, "prefix_lines")?;
    let header: Vec<Vec<u32>> = lines
        .iter()
        .map(|line| line.chars().map(u32::from).collect())
        .collect();
    let draws = nat(out, "draws")?;
    let domain = nat(out, "draws_from_zero_below")?;
    let update = nat(out, "member")?;
    writeln!(
        lean,
        "
example : Rendered {sweep} (reference {name}) := {name}_output
example : ({sweep}.axes, {sweep}.draws, {sweep}.domain, {sweep}.update.fn, {sweep}.slot.val) =
    ({axes:?}, {draws}, {domain}, {update}, {slot}) := rfl
example : {sweep}.prefixLines.map (fun line => line.toList.map Char.toNat) =
    {header:?} := by decide +kernel"
    )
    .unwrap();
    if out.get("trace").is_some() {
        writeln!(
            lean,
            "example : Host.Certified {sweep} (reference {name}) := {name}_trace"
        )
        .unwrap();
    }
    if out.get("frames").is_some() {
        writeln!(
            lean,
            "example : Recording.Certified {sweep} := {name}_frames"
        )
        .unwrap();
    }
    let source = &out["source"];
    if source["status"] == "checked" {
        let bindings = nat(source, "bindings")?;
        let printed = nat(source, "printed_slot")?;
        writeln!(
            lean,
            "
example : Command.Projects {sweep}_source {sweep} (reference {name}) := {name}_command
example : printed {sweep}_source.ranges = ({bindings}, some {printed}) := rfl"
        )
        .unwrap();
    }
    if let Some(crew) = out.get("crew") {
        let workers = nat(crew, "workers")?;
        let messages = nat(crew, "messages")?;
        let cells = nat(crew, "cells")?;
        writeln!(
            lean,
            "
example : Fleet.Reduced {sweep} (reference {name}) := {name}_sums
example : Fleet.Renders ({sweep}_crew.crew {domain}) {sweep} (reference {name}) := {name}_crew
example : ({sweep}_crew.tasks.length, {sweep}_crew.expect, {sweep}_crew.size) =
    ({workers}, {messages}, {cells}) := rfl"
        )
        .unwrap();
    }
    let ratio = &out["variance"];
    if ratio["status"] == "checked" {
        let num = nat(ratio, "numerator")?;
        let den = nat(ratio, "denominator")?;
        writeln!(lean,"
example (rounds : Nat) (pos : 0 < rounds) :
    {sweep}.squared (reference {name}) rounds = (({num} : Rat) / {den}) / (↑(rounds * {draws}) : Rat) :=
  {name}_error rounds pos").unwrap();
    }
    let visible = &out["visibility"];
    if visible["status"] != "checked" {
        return Ok(());
    }
    let first = nat(visible, "first")?;
    let later = nat(visible, "later")?;
    let missed = nat(visible, "missed")?;
    let overlap = nat(visible, "overlap")?;
    let boundary = nat(visible, "boundary")?;
    writeln!(
        lean,
        "
example : Visibility.Certified {sweep} (reference {name})
    ⟨{first}, {later}, {missed}, {overlap}, {boundary}⟩ := {name}_visibility"
    )
    .unwrap();
    let Some(depth) = visible.get("depth") else {
        return Ok(());
    };
    let gap = nat(depth, "gap_upper_bound")?;
    writeln!(
        lean,
        "example : Visibility.Depth.Traced {sweep} (reference {name}) {gap} := {name}_depth"
    )
    .unwrap();
    let scene = &visible["scene"];
    if scene["status"] != "checked" {
        return Ok(());
    }
    let camera = format!("camera_{id}_{slot}");
    let steps: Vec<u64> = field(scene, "steps")?;
    let background: i64 = field(scene, "background")?;
    let width = nat(scene, "slab_half_width")?;
    let mut balls = Vec::new();
    for (i, obj) in super::super::rows(scene, "objects")?.iter().enumerate() {
        let center: Vec<i64> = field(obj, "center")?;
        let squared = nat(obj, "squared_radius")?;
        let closed: bool = field(obj, "closed")?;
        let value: i64 = field(obj, "value")?;
        let depth = nat(obj, "depth")?;
        balls.push(format!("⟨{center:?}, {squared}, {closed}, ({value})⟩"));
        writeln!(lean,"example : Visibility.Depth.centers {camera}.halfWidth {i} = {depth} := by decide +kernel").unwrap();
    }
    let objects = balls.join(", ");
    writeln!(
        lean,
        "
example : {camera} = ⟨{axes:?}, {steps:?}, [{objects}], ({background}), {width}⟩ := rfl
example : Visibility.Orthographic.Certified {camera} {sweep} (reference {name}) {gap} :=
  {name}_scene"
    )
    .unwrap();
    if scene.get("host").is_some() {
        writeln!(
            lean,
            "example : Marginal.Transfer {camera} {sweep} (reference {name}) := {name}_marginal"
        )
        .unwrap();
    }
    if scene.get("recording").is_some() {
        writeln!(
            lean,
            "example : Recording.Image {camera} {sweep} (reference {name}) := {name}_recorded"
        )
        .unwrap();
    }
    Ok(())
}

pub(in crate::verbs::ingest_lean::package) fn confirm(
    manifest: &Value,
    lake: &Path,
    dir: &Path,
    out: &Path,
) -> Result<(), String> {
    let Some(rows) = manifest["sampling"].as_array().filter(|xs| !xs.is_empty()) else {
        return Ok(());
    };
    let mut checks = SIGNATURE.to_string();
    if rows
        .iter()
        .any(|row| row["output"]["source"]["status"] == "checked")
    {
        checks.push_str(SLOTS);
    }
    for row in rows {
        compare(row, &mut checks)?;
        if manifest["artifact"]["command"]["sampling"] == row["theorem"] {
            // A dependency edge to artifactBytes could be just its size.
            // Check the full application against the independently bound
            // input, canonical services, draw name and this exact sweep.
            let (id, slot) = (nat(row, "ordinal")?, nat(row, "slot")?);
            let sweep = format!("sweep_{id}_{slot}");
            let command = &manifest["artifact"]["command"];
            if command["observation"] == "any_schedule_sampled_image" {
                // What the threads and the collector were read from is
                // compared with the linked file on its own.
                let threads = (0..nat(&row["output"]["crew"], "workers")?)
                    .map(|i| format!("crewThread_{i}"))
                    .collect::<Vec<_>>()
                    .join(", ");
                writeln!(
                    checks,
                    "example : HaleRaster.Crew.Corresponds {sweep} c_{id}_sampling_{slot}_output
    (HaleRaster.Crew.linked [{threads}] crewCollector) := command_rendered"
                )
                .unwrap();
                continue;
            }
            let wasm = manifest["artifact"]["target"]
                .as_str()
                .is_some_and(|t| t.starts_with("wasm32"));
            // A native reader is applied to the package's own image,
            // code and data, and to the two numbers the row names.
            let float = command["arithmetic"] == "binary64";
            let (space, reader) = if wasm && float {
                (
                    "HaleRaster.Float",
                    crate::verbs::lean_evidence::sampling::wasm_float_reader(id, slot),
                )
            } else if wasm {
                (
                    "HaleWasm.Raster",
                    crate::verbs::lean_evidence::sampling::reader(id, slot),
                )
            } else if float {
                (
                    "HaleRaster.Float",
                    crate::verbs::lean_evidence::sampling::native_float_reader(
                        id,
                        slot,
                        nat(command, "draw")?,
                        nat(command, "cell")?,
                    ),
                )
            } else {
                (
                    "HaleRaster",
                    crate::verbs::lean_evidence::sampling::native_reader(
                        id,
                        slot,
                        nat(command, "draw")?,
                        nat(command, "cell")?,
                    ),
                )
            };
            writeln!(
                checks,
                "example : {space}.Corresponds {sweep}_source {sweep}
    c_{id}_sampling_{slot}_output ({reader}) := command_rendered"
            )
            .unwrap();
        }
    }
    checks.push_str("\nend SamplingInventory\n");
    let helper = out.join("SamplingInventory.lean");
    std::fs::write(&helper, checks).map_err(|e| e.to_string())?;
    let status = Command::new(lake)
        .current_dir(dir)
        .args(["env", "lean"])
        .arg(&helper)
        .status()
        .map_err(|e| e.to_string())?;
    if !status.success() {
        return Err("could not confirm sampling inventory against the imported proofs".into());
    }
    Ok(())
}
