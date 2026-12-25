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
    types: Option<Bytes<'a>>,
    functions: Option<Bytes<'a>>,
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
                1 => out.types = Some(section),
                3 => out.functions = Some(section),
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
        locals(&mut body)?;
        while !body.is_empty() {
            let op = *body.read::<u8>().ok()?;
            match op {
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
                0xfd => return Some("the Wasm array reader does not interpret SIMD"),
                _ => operands(&mut body, op)?,
            }
        }
        None
    }
}

fn locals(body: &mut Bytes<'_>) -> Option<()> {
    for _ in 0..body.read_uleb128().ok()? {
        body.read_uleb128().ok()?;
        body.read::<u8>().ok()?;
    }
    Some(())
}

fn operands(body: &mut Bytes<'_>, op: u8) -> Option<()> {
    match op {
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
    Some(())
}

// Omit an inlined, specialized or exported wrapper whose physical
// inputs cannot be the requested arena and words. As for the array
// filter, only the checked reader can establish an execution.
pub(in super::super) fn word_signature(bytes: &[u8], symbol: &str, arity: usize) -> Option<bool> {
    signature(bytes, symbol, |params, results| {
        matches!(params, [0x7f, words @ ..] if words.len() == arity && words.iter().all(|b| *b == 0x7e))
            && results == [0x7e]
    })
}

// Arena, new word, history and any control words. Decline a specialized
// signature without treating this filter as instruction evidence.
pub(in super::super) fn update_signature(
    bytes: &[u8],
    symbol: &str,
    controls: usize,
) -> Option<bool> {
    signature(bytes, symbol, |params, results| {
        matches!(params, [0x7f, 0x7e, 0x7f, ws @ ..] if ws.len() == controls && ws.iter().all(|b| *b == 0x7e))
            && results == [0x7f]
    })
}

// Worker arguments exclude the arena. The old history follows the
// first word. A changed order must be checked by the target reader.
pub(in super::super) fn stream_signature(bytes: &[u8], symbol: &str, arity: usize) -> Option<bool> {
    signature(bytes, symbol, |params, results| {
        matches!(params, [0x7f, 0x7f, 0x7e, 0x7f, words @ ..] if words.iter().all(|b| *b == 0x7e))
            && params.len() == arity + 1 && results == [0x7f]
    })
}

fn signature(
    bytes: &[u8],
    symbol: &str,
    check: impl FnOnce(&[u8], &[u8]) -> bool,
) -> Option<bool> {
    let bodies = Bodies::read(bytes)?;
    let mut names = bodies.names.iter().filter(|(_, name)| **name == symbol.as_bytes());
    let (&index, _) = names.next()?;
    if names.next().is_some() {
        return None;
    }
    let offset = index.checked_sub(*bodies.code.keys().next()?)?;
    let mut functions = bodies.functions?;
    if offset >= functions.read_uleb128().ok()? {
        return None;
    }
    for _ in 0..offset {
        functions.read_uleb128().ok()?;
    }
    let signature = functions.read_uleb128().ok()?;
    let mut types = bodies.types?;
    if signature >= types.read_uleb128().ok()? {
        return None;
    }
    for i in 0..=signature {
        if *types.read::<u8>().ok()? != 0x60 {
            return None;
        }
        // Hale emits scalar Wasm value types, each a single byte.
        let params = part(&mut types)?.0;
        let results = part(&mut types)?.0;
        if i == signature {
            return Some(check(params, results));
        }
    }
    None
}

// In a retained-call stream only the update can copy the history.
// A direct call to its distinct copier means at least one arm needs
// an inline construction proof. A missing or ambiguous scan never
// supplies proof of either call layout.
pub(in super::super) fn calls_copier(
    bytes: &[u8],
    worker: &str,
    copier: &str,
) -> Option<bool> {
    let bodies = Bodies::read(bytes)?;
    let index = |name: &str| {
        let mut matches = bodies.names.iter().filter(|(_, s)| **s == name.as_bytes());
        let id = *matches.next()?.0;
        matches.next().is_none().then_some(id)
    };
    let mut body = *bodies.code.get(&index(worker)?)?;
    let copy = index(copier)?;
    locals(&mut body)?;
    while !body.is_empty() {
        match *body.read::<u8>().ok()? {
            0x10 => {
                if body.read_uleb128().ok()? == copy {
                    return Some(true);
                }
            }
            0x0e => {
                // Branch table labels, including the default.
                let n = body.read_uleb128().ok()?;
                for _ in 0..=n {
                    body.read_uleb128().ok()?;
                }
            }
            0x28 | 0x31 | 0x36 => {
                body.read_uleb128().ok()?;
                body.read_uleb128().ok()?;
            }
            op => operands(&mut body, op)?,
        }
    }
    Some(false)
}

// A private name can survive specialization even when all recursive
// calls now pass a constant for the last word. Decline those candidates
// so independent claims can still replay. Only readPlan and the kernel
// check the actual parameter vector and its update.
pub(in super::super) fn carries_register(bytes: &[u8], symbol: &str) -> Option<bool> {
    let bodies = Bodies::read(bytes)?;
    let (index, _) = bodies
        .names
        .iter()
        .find(|(_, s)| **s == symbol.as_bytes())?;
    let mut body = *bodies.code.get(index)?;
    locals(&mut body)?;
    let mut literal = false;
    while !body.is_empty() {
        let op = *body.read::<u8>().ok()?;
        match op {
            0x10 => {
                if body.read_uleb128().ok()? == *index && !literal {
                    return Some(true);
                }
            }
            0x28 | 0x36 => {
                body.read_uleb128().ok()?;
                body.read_uleb128().ok()?;
            }
            _ => operands(&mut body, op)?,
        }
        literal = op == 0x42;
    }
    Some(false)
}

// Wasm functions have a typed parameter list. Recover the body, its
// signature and every allowed runtime target from artifactBytes in Lean.
pub(super) fn emit(
    functions: &[usize],
    model: &ApplicationModel,
    bytes: &[u8],
    text: &mut String,
) -> (Vec<serde_json::Value>, BTreeSet<usize>) {
    if functions.is_empty() {
        return (Vec::new(), BTreeSet::new());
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
    let mut linked = BTreeSet::new();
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
        writeln!(
            text,
            "
def array_entry_{id} := HaleWasm.Trace.arrayEntry artifactBytes {symbol} shape_{id}.widths

theorem carries_{id} : HaleWasm.ArrayCarries source_{id} {regs} array_entry_{id} :=
  HaleWasm.array_carries (by decide +kernel)
    (HaleTrace.Arrays.settled_carries (by
      first
      | decide +kernel
      | fail \"the linked Wasm entry is not shown to carry out its ordered routine\") 128)"
        )
        .unwrap();
        linked.insert(id);
        rows.push(buffer_reports::linked_wasm(id, name, &registers));
    }
    (rows, linked)
}

pub(in crate::verbs::check::lean::artifact::entry) fn emit_run(
    id: usize,
    _name: &str,
    text: &mut String,
) {
    const ADAPTER: &str =
        include_str!("../../../../../../../../../lean/Verification/WasmLinked.lean");
    if !text.contains(ADAPTER) {
        text.push_str(ADAPTER);
    }
    writeln!(
        text,
        "
def linked_run_{id} :
    HaleTrace.Quantized.LinkedRun shape_{id} assign_{id}.port source_{id} :=
  HaleWasm.linkedRun carries_{id} (by decide +kernel) (by decide +kernel)"
    )
    .unwrap();
}
