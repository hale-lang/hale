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

/// Whether the module's `main` keeps a binary64 local. The integer
/// reader refuses such a `main` outright, and it is read in binary64.
/// `main` is found as the readers find it (`forwarded`): the export
/// named `main` is a wrapper whose second call, after the constructors,
/// is the command's body.
pub(in crate::verbs::check::lean::artifact::entry) fn float_main(module: &[u8]) -> bool {
    use object::read::Bytes;
    fn part<'a>(b: &mut Bytes<'a>) -> Option<Bytes<'a>> {
        let n = usize::try_from(b.read_uleb128().ok()?).ok()?;
        b.read_bytes(n).ok()
    }
    fn locals(body: &mut Bytes<'_>) -> Option<Vec<u8>> {
        let mut kinds = Vec::new();
        for _ in 0..body.read_uleb128().ok()? {
            body.read_uleb128().ok()?;
            kinds.push(*body.read::<u8>().ok()?);
        }
        Some(kinds)
    }
    let scan = || -> Option<bool> {
        if !module.starts_with(b"\0asm\x01\0\0\0") {
            return None;
        }
        let mut b = Bytes(module.get(8..)?);
        let (mut imported, mut export, mut code) = (0u64, None, Vec::new());
        while !b.is_empty() {
            let id = *b.read::<u8>().ok()?;
            let mut section = part(&mut b)?;
            match id {
                2 => {
                    for _ in 0..section.read_uleb128().ok()? {
                        part(&mut section)?;
                        part(&mut section)?;
                        if *section.read::<u8>().ok()? != 0 {
                            return None;
                        }
                        section.read_uleb128().ok()?;
                        imported += 1;
                    }
                }
                7 => {
                    for _ in 0..section.read_uleb128().ok()? {
                        let name = part(&mut section)?;
                        let kind = *section.read::<u8>().ok()?;
                        let index = section.read_uleb128().ok()?;
                        if name.0 == b"main" && kind == 0 {
                            export = Some(index);
                        }
                    }
                }
                10 => {
                    for _ in 0..section.read_uleb128().ok()? {
                        code.push(part(&mut section)?);
                    }
                }
                _ => {}
            }
        }
        let body = |index: u64| -> Option<Bytes<'_>> {
            code.get(usize::try_from(index.checked_sub(imported)?).ok()?).copied()
        };
        // The wrapper: locals, then only the moves and the two calls the
        // readers follow.
        let mut wrapper = body(export?)?;
        locals(&mut wrapper)?;
        let mut calls = Vec::new();
        loop {
            match *wrapper.read::<u8>().ok()? {
                0x0b => break,
                0x01 | 0x1a => {}
                0x10 => calls.push(wrapper.read_uleb128().ok()?),
                0x20..=0x22 => {
                    wrapper.read_uleb128().ok()?;
                }
                _ => return None,
            }
        }
        let [_, command] = calls[..] else {
            return None;
        };
        Some(locals(&mut body(command)?)?.contains(&0x7c))
    };
    scan().unwrap_or(false)
}

pub(in crate::verbs::check::lean::artifact::entry) fn emit(
    model: &ApplicationModel,
    rows: &[serde_json::Value],
    subjects: &BTreeSet<usize>,
    checked: &mut BTreeMap<usize, String>,
    text: &mut String,
    bytes: &[u8],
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
    let (ordinal, slot) = (
        row["ordinal"].as_u64().ok_or("missing sampling ordinal")?,
        row["slot"].as_u64().ok_or("missing sampling slot")?,
    );
    // A `main` with binary64 locals is read as the numbers its cells
    // compute, and held to the sweep's lines exactly.
    if float_main(bytes) {
        for lib in [
            include_str!("../../../../../../../../../lean/Verification/Rounding.lean"),
            include_str!("../../../../../../../../../lean/Verification/RasterFloat.lean"),
            include_str!("../../../../../../../../../lean/Verification/WasmRasterFloat.lean"),
        ] {
            if !text.contains(lib) {
                text.push_str(lib);
            }
        }
        let reader = crate::verbs::lean_evidence::sampling::wasm_float_reader(ordinal, slot);
        writeln!(
            text,
            "
def renderedMachine : Option HaleRaster.Float.Execution :=
  {reader}

theorem command_rendered :
    HaleRaster.Float.Corresponds {sweep}_source {sweep} {proof}_output renderedMachine :=
  HaleRaster.Float.certified {proof}_command {proof}_output {proof}_trace renderedMachine
    (by first | decide +kernel | fail \"the linked command was not read as the source's sweep in binary64, or a cell's rounding error is not below a half\")"
        )
        .unwrap();
        checked.insert(index, "command_rendered".into());
        return Ok(crate::verbs::lean_evidence::sampling::linked_float(index, row));
    }
    let reader = crate::verbs::lean_evidence::sampling::reader(ordinal, slot);
    writeln!(
        text,
        "
def renderedMachine : Option HaleWasm.Raster.Execution :=
  {reader}

theorem command_rendered :
    HaleWasm.Raster.Corresponds {sweep}_source {sweep} {proof}_output renderedMachine :=
  HaleWasm.Raster.certified {proof}_command {proof}_output {proof}_trace renderedMachine
    (by decide +kernel)"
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
