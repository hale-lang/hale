//! Check each reported prefix against the imported instruction witness.
//! A missing list inventory must still supply a scalar proof.
use super::super::{rows, Command, Path, Value};
use std::fmt::Write;

fn index(v: &Value) -> Result<usize, String> {
    v.as_u64()
        .and_then(|n| n.try_into().ok())
        .ok_or_else(|| "invalid frame component".into())
}

fn compare(m: &Value, proof: &Value, link: &Value, text: &mut String) -> Result<(), String> {
    let id = index(&link["function"])?;
    let locus = index(&proof["locus_id"])?;
    let callee = index(&link["callee"])?;
    let target = rows(m, "method_projections")?
        .iter()
        .find(|t| t["function"] == callee)
        .ok_or("missing child frame")?;
    let writes = rows(link, "write_rows")?;
    let count = writes.len();
    let fields = rows(target, "fields")?.len();
    let args = rows(target, "arguments")?.len();
    // Check the receiver/argument split used to classify destinations
    // against the callee itself. Changing both slot counts can preserve
    // the total width while relabeling a receiver field as an argument.
    let state = "BitVec 64 × ".repeat(fields);
    let input = "BitVec 64 × ".repeat(args);
    writeln!(
        text,
        "
example (s : {state}Unit) (a : {input}Unit) : {state}Unit :=
  (Functional.execute_{callee} s a).1"
    )
    .unwrap();
    let mut boundaries = vec![true; count];
    if link.get("list_writes").is_some() {
        batches(target, link, id, callee, locus, &mut boundaries, text)?;
    } else {
        writeln!(
            text,
            "
example : ∀ s b, HaleIR.Covers frame_reachable_{locus} (frame_view_{id} s b)
    Functional.writes_{callee} (frame_input_{id} s b)
    (frame_steps_{id} s b) := frame_checked_{id}"
        )
        .unwrap();
    }
    // Even a correct partition can mislabel a local as a commit. At each
    // boundary consult the destination of the actual last instruction.
    let commits = writes.iter().map(|row| !row.is_null()).collect::<Vec<_>>();
    writeln!(
        text,
        "
example : Functional.writes_{callee}.length = {count} := by decide +kernel
example : List.zipWith Bool.and {boundaries:?}
    (Functional.writes_{callee}.map fun w => decide (w.slot.val < {fields})) =
    {commits:?} := by decide +kernel"
    )
    .unwrap();
    Ok(())
}

fn batches(
    target: &Value,
    link: &Value,
    id: usize,
    callee: usize,
    locus: usize,
    boundaries: &mut [bool],
    text: &mut String,
) -> Result<(), String> {
    let count = boundaries.len();
    // Include ordinary one-instruction steps and private saves. The
    // inventory has already checked nonoverlap and the final transition.
    let mut widths = Vec::new();
    let mut cursor = 0;
    for pair in rows(link, "list_writes")? {
        let (a, b) = (index(&pair[0])?, index(&pair[1])?);
        if cursor > a || a >= b || b > count {
            return Err("invalid list batch".into());
        }
        widths.resize(widths.len() + a - cursor, 1);
        boundaries[a..b - 1].fill(false);
        widths.push(b - a);
        cursor = b;
    }
    widths.resize(widths.len() + count - cursor, 1);
    let locals = rows(target, "fields")?.len() + rows(target, "arguments")?.len();
    let lists = rows(target, "lists")?
        .iter()
        .map(|list| Ok((index(&list["count_slot"])?, index(&list["capacity"])?)))
        .collect::<Result<Vec<_>, String>>()?;
    // Only checked natural numbers enter this file. Pin the actual
    // witness before computing its list of widths on arbitrary inputs.
    writeln!(
        text,
        "
example : ∀ s b, HaleIR.Batches frame_reachable_{locus} (frame_view_{id} s b)
    {locals} {lists:?} Functional.writes_{callee} (frame_input_{id} s b)
    (frame_steps_{id} s b) := frame_checked_{id}
example : ∀ s b, (frame_steps_{id} s b).map Prod.fst = {widths:?} := by
  intros
  rfl"
    )
    .unwrap();
    Ok(())
}

pub(in crate::verbs::ingest_lean::package) fn check(
    m: &Value,
    lake: &Path,
    dir: &Path,
    out: &Path,
) -> Result<(), String> {
    let mut text = String::new();
    for state in m["saturation"]["states"].as_array().into_iter().flatten() {
        let proof = &state["induction"];
        for link in proof["prefixes"].as_array().into_iter().flatten() {
            compare(m, proof, link, &mut text)?;
        }
    }
    if text.is_empty() {
        return Ok(());
    }
    let helper = out.join("FrameInventory.lean");
    std::fs::write(&helper, format!("import Main\n{text}")).map_err(|e| e.to_string())?;
    let status = Command::new(lake)
        .current_dir(dir)
        .args(["env", "lean"])
        .arg(&helper)
        .status()
        .map_err(|e| e.to_string())?;
    if !status.success() {
        return Err("commit boundaries do not match the imported frame".into());
    }
    Ok(())
}
