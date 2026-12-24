//! Hold back a missing body or a known unsupported call before it
//! blocks a sibling's proof. This scan never certifies an entry.
//! Lean resolves the symbol again and interprets the original module.
use super::*;
use object::read::Bytes;

fn part<'a>(b: &mut Bytes<'a>) -> Option<Bytes<'a>> {
    let n = usize::try_from(b.read_uleb128().ok()?).ok()?;
    b.read_bytes(n).ok()
}

#[derive(Default)]
struct Bodies<'a> {
    names: BTreeMap<u64, &'a [u8]>,
    code: BTreeMap<u64, Bytes<'a>>,
}

impl<'a> Bodies<'a> {
    fn read(module: &'a [u8]) -> Option<Self> {
        let mut b = Bytes(module.get(8..)?);
        let mut out = Self::default();
        let mut imported = 0;
        while !b.is_empty() {
            let id = *b.read::<u8>().ok()?;
            let mut section = part(&mut b)?;
            match id {
                0 if part(&mut section)?.0 == b"name" => {
                    while !section.is_empty() {
                        let kind = *section.read::<u8>().ok()?;
                        let mut sub = part(&mut section)?;
                        if kind == 1 {
                            for _ in 0..sub.read_uleb128().ok()? {
                                let index = sub.read_uleb128().ok()?;
                                if out.names.insert(index, part(&mut sub)?.0).is_some() {
                                    return None;
                                }
                            }
                        }
                    }
                }
                2 => {
                    imported = section.read_uleb128().ok()?;
                    for _ in 0..imported {
                        part(&mut section)?;
                        part(&mut section)?;
                        if *section.read::<u8>().ok()? != 0 {
                            return None;
                        }
                        section.read_uleb128().ok()?;
                    }
                }
                10 => {
                    for index in 0..section.read_uleb128().ok()? {
                        out.code
                            .insert(imported.checked_add(index)?, part(&mut section)?);
                    }
                }
                _ => {}
            }
        }
        Some(out)
    }

    fn unsupported(&self, symbol: &str) -> Option<&'static str> {
        let mut entries = self
            .names
            .iter()
            .filter(|(_, name)| **name == symbol.as_bytes());
        let Some((index, _)) = entries.next() else {
            return Some("the module has no private entry of its own for it");
        };
        if entries.next().is_some() {
            return None; // Leave an ambiguous name to Lean.
        }
        self.unsupported_body(*index, true)
    }

    fn unsupported_body(&self, index: u64, allow_helper: bool) -> Option<&'static str> {
        let Some(mut body) = self.code.get(&index).copied() else {
            return Some("a linked call has no array runtime contract");
        };
        for _ in 0..body.read_uleb128().ok()? {
            body.read_uleb128().ok()?;
            body.read::<u8>().ok()?;
        }
        while !body.is_empty() {
            match *body.read::<u8>().ok()? {
                0x10 => {
                    let callee = body.read_uleb128().ok()?;
                    if !self
                        .names
                        .get(&callee)
                        .is_some_and(|name| RUNTIME.iter().any(|role| role.as_bytes() == *name))
                    {
                        if !allow_helper || callee == index {
                            return Some("nested array helpers are not supported");
                        }
                        if let Some(reason) = self.unsupported_body(callee, false) {
                            return Some(reason);
                        }
                    }
                }
                0x02 | 0x0c | 0x0d | 0x20..=0x22 => {
                    body.read_uleb128().ok()?;
                }
                0x29 | 0x31 | 0x33 | 0x35 | 0x37 => {
                    body.read_uleb128().ok()?;
                    body.read_uleb128().ok()?;
                }
                0x41 | 0x42 => {
                    body.read_sleb128().ok()?;
                }
                0xfd => return Some("the Wasm array reader does not interpret SIMD"),
                0x00
                | 0x01
                | 0x0b
                | 0x0f
                | 0x1a
                | 0x1b
                | 0x45..=0x5a
                | 0x6a..=0x78
                | 0x7c..=0x8a
                | 0xa7 => {}
                _ => return None,
            }
        }
        None
    }
}

// Wasm functions have a typed parameter list. Recover the body, its
// signature and every allowed runtime target from artifactBytes in Lean.
pub(super) fn emit(
    functions: &[usize],
    model: &ApplicationModel,
    bytes: &[u8],
    text: &mut String,
) -> Vec<serde_json::Value> {
    if functions.is_empty() {
        return Vec::new();
    }
    session::events(text);
    for lib in [
        ENTRY,
        ROUTINE,
        include_str!("../../../../../../../../../lean/Verification/WasmTrace.lean"),
        include_str!("../../../../../../../../../lean/Verification/WasmArray.lean"),
        include_str!("../../../../../../../../../lean/Verification/WasmArrayProof.lean"),
    ] {
        if !text.contains(lib) {
            text.push_str(lib);
        }
    }
    let buffers = replay::buffer::selected(model);
    let multi = |id| {
        buffers
            .get(&id)
            .is_some_and(|b| replay::buffer::multiple(b))
    };
    if functions.iter().copied().any(multi) {
        text.push_str(include_str!(
            "../../../../../../../../../lean/Verification/WasmArrayRange.lean"
        ));
        text.push_str(include_str!(
            "../../../../../../../../../lean/Verification/WasmArrayBytes.lean"
        ));
    }
    let index = Bodies::read(bytes);
    let mut rows = Vec::new();
    for &id in functions {
        let name = &model.entities.functions[id].name;
        if let Some(reason) = index.as_ref().and_then(|b| b.unsupported(name)) {
            rows.push(buffer_reports::unlinked(id, name, reason));
            continue;
        }
        let ports = replay::buffer::ports(model, id);
        if ports >= 64 {
            rows.push(buffer_reports::unlinked(
                id,
                name,
                "too many Wasm parameters",
            ));
            continue;
        }
        // Local zero is the hidden arena. Widths and parameter order
        // come from the same shape as the source routine.
        let registers: Vec<_> = (1..=ports as u32).collect();
        let regs = lean_list(&registers);
        let symbol = lean_list(name.as_bytes());
        let carries = format!("HaleWasm.ArrayCarries source_{id} {regs} array_entry_{id}");
        writeln!(
            text,
            "\ndef array_entry_{id} := HaleWasm.Trace.arrayEntry artifactBytes {symbol} shape_{id}.widths"
        )
        .unwrap();
        let check = if multi(id) {
            "HaleWasm.ArrayRange.sound"
        } else {
            "HaleTrace.Arrays.settled_carries"
        };
        let routine = format!(
            "HaleWasm.array_carries (by decide +kernel)
    ({check} (by
      first
      | decide +kernel
      | fail \"the linked Wasm entry is not shown to carry out its ordered routine\") 128)"
        );
        if multi(id) {
            // The ordinary carries root includes both additional byte
            // proofs in its dependencies. Keep its type and ABI stable.
            writeln!(
                text,
                "
theorem wasm_checked_{id} : {carries} ∧
    HaleWasm.Words array_entry_{id} {regs} assign_{id} expanded_{id} ∧
    HaleWasm.OutputOnly array_entry_{id} {regs} assign_{id} := by
  have carried : {carries} := {routine}
  exact ⟨carried, HaleWasm.ArrayCarries.words carried (by decide +kernel) execution_{id} bytes_{id},
    HaleWasm.outputOnly (by decide +kernel) (by decide +kernel)⟩

theorem carries_{id} : {carries} := wasm_checked_{id}.1"
            )
            .unwrap();
        } else {
            writeln!(text, "\ntheorem carries_{id} : {carries} :=\n  {routine}").unwrap();
        }
        rows.push(buffer_reports::linked_wasm(id, name, &registers));
    }
    rows
}
