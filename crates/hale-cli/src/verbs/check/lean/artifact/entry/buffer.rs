//! Hold the linked entry of a function that reads and writes its
//! caller's arrays to the ordered routine of its source. The source side
//! is the package's `source_F`, which is emitted from the model alone.
//! Lean follows the entry's instructions on both native targets and
//! checks each access, its order and its value against that routine.
//!
//! What the readers are known not to follow is listed as open with the
//! reason. Anything else they do not follow is refused by Lean.
use super::*;
use crate::verbs::buffer_reports;

const ENTRY: &str = include_str!("../../../../../../../../lean/Verification/LinkedBuffer.lean");
const ROUTINE: &str = include_str!("../../../../../../../../lean/Verification/LinkedRoutine.lean");
const LIMIT: u64 = 1024;

/// Runtime routines that write to their own arenas and to no array of
/// the caller. The first two bracket a scratch subregion. The third
/// names the arena of the next call.
const RUNTIME: [&str; 3] = [
    "lotus_arena_create_subregion",
    "lotus_arena_destroy",
    "lotus_set_caller_arena",
];

/// The functions a claim's group names whose arrays have an ordered
/// routine in the package.
pub(super) fn select(model: &ApplicationModel, target: TargetSpec) -> Vec<usize> {
    if scratch_reader(target).is_none() {
        return Vec::new();
    }
    replay::buffer::ordered(model)
}

/// Whether the code may use a vector register. A byte of a displacement
/// can look like such an instruction on x86-64, and then the entry is
/// left open without need.
fn vectors(target: TargetSpec, code: &[u8]) -> bool {
    match target.arch {
        // Data processing on vectors, and loads and stores with V set.
        TargetArch::Aarch64 => code.chunks_exact(4).any(|w| {
            let w = u32::from_le_bytes([w[0], w[1], w[2], w[3]]);
            w >> 25 & 7 == 7 || (w >> 25 & 5 == 4 && w >> 26 & 1 == 1)
        }),
        // The two-byte opcodes between the moves of a vector register
        // and the last of its integer operations, less the branches,
        // conditional moves, multiplication and extensions among them.
        // VEX and EVEX prefixes are C4, C5 and 62.
        TargetArch::X86_64 => code.windows(2).any(|w| {
            w[0] == 0x0f && matches!(w[1], 0x10..=0x17 | 0x28..=0x2f | 0x50..=0x7f | 0xc2..=0xc6 | 0xd0..=0xff)
        }),
        TargetArch::Wasm32 => false,
    }
}

pub(super) fn emit(
    functions: &[usize],
    model: &ApplicationModel,
    target: TargetSpec,
    bytes: &[u8],
    text: &mut String,
) -> Result<Vec<serde_json::Value>, String> {
    let Some((read, _, stack, registers)) = scratch_reader(target) else {
        return Ok(Vec::new());
    };
    let follow = read.replace("read", "follow");
    let mut runtime = BTreeMap::new();
    for name in RUNTIME {
        if native_window::defined(target, bytes, name, true)? {
            runtime.insert(name.to_owned(), window(target, bytes, name, true)?.address);
        }
    }
    let quiet = lean_list(&runtime.values().collect::<Vec<_>>());
    let mut rows = Vec::new();
    for &id in functions {
        let name = &model.entities.functions[id].name;
        let ports = replay::buffer::ports(model, id);
        if ports > registers.len() {
            rows.push(buffer_reports::unlinked(
                id,
                name,
                "an argument arrives on the stack",
            ));
            continue;
        }
        if !native_window::defined(target, bytes, name, false)? {
            rows.push(buffer_reports::unlinked(
                id,
                name,
                "the linked file has no entry of its own for it",
            ));
            continue;
        }
        let w = window_size(target, bytes, name, false, LIMIT)?;
        if w.bytes.len() as u64 == LIMIT {
            rows.push(buffer_reports::unlinked(
                id,
                name,
                "the entry is longer than the reader's window",
            ));
            continue;
        }
        if vectors(target, w.bytes) {
            rows.push(buffer_reports::unlinked(
                id,
                name,
                "the entry may use vector registers, which the reader does not follow",
            ));
            continue;
        }
        session::events(text);
        if !text.contains(ENTRY) {
            text.push_str(ENTRY);
            text.push_str(ROUTINE);
        }
        let regs = lean_list(&registers[..ports]);
        writeln!(
            text,
            "
def array_window_{id} : List Nat := {code}
/-- What the linked entry of `{name}` does, as its instructions give it. -/
def array_tree_{id} : HaleTrace.Tree := HaleTrace.{follow} {address} [] {quiet} array_window_{id}

/-- The linked entry of `{name}` carries out `source_{id}`. The premises
    are in `HaleTrace.Carries`: the runtime calls return and change no
    byte of a declared array. -/
theorem carries_{id} :
    HaleTrace.Carries {quiet} {stack} {regs} source_{id} array_tree_{id} :=
  HaleTrace.settled_carries (by decide +kernel) {stack}",
            code = lean_list(w.bytes),
            address = w.address,
        )
        .unwrap();
        rows.push(buffer_reports::linked(
            id,
            name,
            &registers[..ports],
            &runtime,
            [w.address, w.offset, w.bytes.len() as u64],
        ));
    }
    Ok(rows)
}
