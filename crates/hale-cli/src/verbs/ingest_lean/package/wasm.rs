//! Read the claimed physical layout back from the compiled Wasm cursor.
use super::{theorem, Command, Path, Value};

// The caller's owner and journal live outside the method's receiver.
// Recover the cursor from the imported definition for every frame local.
// Only numbers, checked identifiers and fixed syntax enter the Lean file.
fn caller_cursor(pair: &Value, text: &mut String) -> Result<(), String> {
    use std::fmt::Write;
    let root = theorem(pair, "theorem")?;
    for key in ["pairs", "arrival", "registered"] {
        if theorem(pair, key)? != format!("{root}_{key}") {
            return Err(format!("mismatched Wasm {key} for {root}"));
        }
    }
    let offset = |n: &Value| {
        n.as_u64()
            .filter(|&n| n > 0)
            .ok_or_else(|| format!("invalid Wasm caller offset for {root}"))
    };
    let link = offset(&pair["receiver_offset"])?;
    let (slot, path) = match pair.get("journal") {
        Some(Value::Null) => (0, "[]".to_owned()),
        Some(Value::Array(parts)) if parts.len() == 2 => {
            let field = parts[0]
                .as_str()
                .filter(|s| !s.is_empty())
                .ok_or_else(|| format!("invalid Wasm caller field for {root}"))?;
            let codes = field.chars().map(u32::from).collect::<Vec<_>>();
            (
                offset(&parts[1])?,
                format!("[String.ofList ({codes:?}.map Char.ofNat)]"),
            )
        }
        _ => return Err(format!("invalid Wasm journal for {root}")),
    };
    writeln!(
        text,
        "example (k : Nat) : {root}_cursor k = ⟨k,{link},{slot},{path}⟩ := rfl"
    )
    .unwrap();
    Ok(())
}

pub(super) fn check_cursors(m: &Value, lake: &Path, dir: &Path, out: &Path) -> Result<(), String> {
    let mut text = String::new();
    for entry in m["artifact"]["entries"].as_array().into_iter().flatten() {
        for pair in entry["caller_segments"].as_array().into_iter().flatten() {
            caller_cursor(pair, &mut text)?;
        }
    }
    if text.is_empty() {
        return Ok(());
    }
    // The caller and its source row can both name the wrong occurrence.
    // Read the source row back from the same imported segment as the proof.
    super::lifecycle::statements(m, &mut text)?;
    let helper = out.join("WasmInventory.lean");
    std::fs::write(&helper, format!("import Main\n{text}")).map_err(|e| e.to_string())?;
    let status = Command::new(lake)
        .current_dir(dir)
        .args(["env", "lean"])
        .arg(&helper)
        .status()
        .map_err(|e| e.to_string())?;
    if !status.success() {
        return Err("Wasm caller layouts do not match the imported cursors or lifecycle rows do not match the imported calls".into());
    }
    Ok(())
}
