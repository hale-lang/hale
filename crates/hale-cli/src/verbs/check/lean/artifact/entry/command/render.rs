//! A sampled command has one source proof for the whole schedule.
//! Keep the ordinary member refinements and sampling inventory intact.
use super::*;

pub(in crate::verbs::check::lean::artifact::entry) fn machine(text: &mut String) {
    for lib in [
        text::TEXT,
        CORE,
        WASM,
        include_str!("../../../../../../../../../lean/Verification/WasmRender.lean"),
        include_str!("../../../../../../../../../lean/Verification/WasmSelect.lean"),
    ] {
        if !text.contains(lib) {
            text.push_str(lib);
        }
    }
}

pub(in crate::verbs::check::lean::artifact::entry) fn emit(
    model: &ApplicationModel,
    rows: &[serde_json::Value],
    subjects: &BTreeSet<usize>,
    checked: &mut BTreeMap<usize, String>,
    text: &mut String,
) -> Result<serde_json::Value, String> {
    let row = rows
        .iter()
        .find(|row| row["output"]["source"]["status"] == "checked")
        .ok_or("sampled command has no checked source projection")?;
    let out = &row["output"];
    let member = out["member"].as_u64().ok_or("missing sampled member")? as usize;
    if !subjects.contains(&member) || !checked.contains_key(&member) {
        return Err("sampled command has no independent member binding".into());
    }
    let axes = out["axes"].as_array().ok_or("missing sample dimensions")?;
    if axes.len() != 2 || axes.iter().any(|v| v.as_u64().unwrap_or(0) == 0) {
        return Err("linked sampling supports two nonempty axes".into());
    }
    let index = model
        .entities
        .functions
        .iter()
        .position(|f| f.kind == FunctionKind::Free && f.name == "main")
        .ok_or("sampled command has no entry")?;
    let sweep = out["command"].as_str().ok_or("missing sample sweep")?;
    let proof = row["theorem"].as_str().ok_or("missing sample proof")?;
    text.push_str(include_str!(
        "../../../../../../../../../lean/Verification/WasmRaster.lean"
    ));
    text.push_str(include_str!(
        "../../../../../../../../../lean/Verification/WasmRenderProof.lean"
    ));
    let names = runtime_symbols()
        .into_iter()
        .map(|(s, r)| format!("({},.{r})", lean_list(s.as_bytes())))
        .collect::<Vec<_>>();
    writeln!(
        text,
        "
def renderedMachine : Option HaleWasm.Raster.Execution :=
  HaleWasm.Raster.readCommand artifactBytes {} {}
    {sweep}.prefixLines {sweep}.axes {sweep}.domain {sweep}.draws

theorem command_rendered :
    HaleWasm.Raster.Corresponds {sweep}_source {sweep} {proof}_output renderedMachine :=
  HaleWasm.Raster.certified {proof}_command {proof}_output {proof}_trace renderedMachine
    (by decide +kernel)",
        lean_list(&names),
        lean_list(b"lotus_rand_next_int")
    )
    .unwrap();
    checked.insert(index, "command_rendered".into());
    Ok(crate::verbs::lean_evidence::sampling::linked(index, row))
}

// The cell is inlined into main. Its standalone members still need
// an all-input proof, including inputs outside the sample support.
pub(in crate::verbs::check::lean::artifact::entry) const SELECT: &str = "    first
      | try simp only [HaleWasm.lowBit]
        try simp only [HaleWasm.mergeSelect]
        try simp only [HaleWasm.doubled, BitVec.sub_eq_add_neg, BitVec.add_assoc,
          HaleWasm.selectGT, HaleWasm.selectGTNum, HaleWasm.selectLE, HaleWasm.scaleSelect,
          HaleWasm.negSelect, HaleWasm.addSelect]
        all_goals rfl
      | (repeat' split) <;> first | rfl | (apply BitVec.eq_of_toInt_eq; omega) | grind";
