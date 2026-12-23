//! Bind a claimed partition to the imported theorem, not just to other
//! fields of the same manifest. The inventory has already checked the
//! ordering, scope, complement and references of every reported slot.
use super::{rows, Command, Path, Value};
use std::fmt::Write;

fn natural(value: &Value) -> Result<u64, String> {
    value
        .as_u64()
        .ok_or_else(|| "invalid component index".into())
}

fn signed(value: &Value) -> Result<i64, String> {
    value
        .as_i64()
        .ok_or_else(|| "invalid component bound".into())
}

fn comparison(m: &Value, row: &Value) -> Result<String, String> {
    // Only machine-checked numerals and Booleans are interpolated into Lean.
    let id = natural(&row["function"])?;
    let complete = row["complete"].as_bool().ok_or("missing completeness")?;
    let buffer = rows(m, "buffers")?
        .iter()
        .find(|b| b["function"] == id)
        .ok_or("missing scatter program")?;
    let indices = rows(&buffer["store"], "words")?
        .iter()
        .map(|w| natural(&w["index"]).map(|i| i.to_string()))
        .collect::<Result<Vec<_>, _>>()?
        .join(", ");
    let reports = rows(row, "components")?
        .iter()
        .map(|r| {
            let slot = natural(&r["slot"])?;
            let lo = signed(&r["error"][0])?;
            let hi = signed(&r["error"][1])?;
            Ok(format!("({slot}, ({lo}), ({hi}))"))
        })
        .collect::<Result<Vec<_>, String>>()?
        .join(", ");
    // The first check ties both definitions and the completeness bit
    // to the actual transfer. Check the entire assignment, including
    // slots with no error evidence, in case both index tables changed.
    let mut lean = format!(
        "
example : HaleIR.Buffer.Scatter.Transfer assign_{id} expanded_{id} observations_{id} {complete} :=
  transfer_buffer_{id}
example : assign_{id}.stores.map (fun a => (HaleIR.Buffer.Assignment.subscript a.index).toNat) =
    [{indices}] := by decide +kernel
example : observations_{id}.map (fun r => (r.slot.val, r.lo, r.hi)) =
    [{reports}] := by decide +kernel
"
    );
    if row.get("trajectory").is_some() {
        writeln!(lean, "example : HaleIR.Buffer.Scatter.Trajectory source_{id} assign_{id} expanded_{id} observations_{id} {complete} := trajectory_{id}").unwrap();
    }
    lean.push_str(&super::device::comparison(buffer, row)?);
    Ok(lean)
}

pub(super) fn check(m: &Value, lake: &Path, dir: &Path, out: &Path) -> Result<(), String> {
    let mut checks = String::new();
    for row in m["external_transfers"].as_array().into_iter().flatten() {
        if row["origin"] == "buffer" {
            checks.push_str(&comparison(m, row)?);
        }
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
