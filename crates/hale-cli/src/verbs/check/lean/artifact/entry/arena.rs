//! Check the existing-chunk branch of the real runtime allocator.
//! This is a separate theorem. It does not discharge an arbitrary caller's
//! preconditions or certify chunk acquisition, retirement or lock behavior.
use super::*;

const ARENA: &str = include_str!("../../../../../../../../lean/Verification/Arena.lean");
const MACH: &str = include_str!("../../../../../../../../lean/Verification/NativeArena.lean");
const WASM: &str = include_str!("../../../../../../../../lean/Verification/WasmArena.lean");
const ENTRY: &str = "lotus_arena_alloc";
const CORE: &str = "lotus_arena_alloc_nolock";

pub(super) fn emit(
    target: TargetSpec,
    bytes: &[u8],
    text: &mut String,
) -> Result<serde_json::Value, String> {
    let wasm = target.arch == TargetArch::Wasm32;
    text.push_str(ARENA);
    text.push_str(if wasm { WASM } else { MACH });
    let mut meta = json!({
        "symbol":ENTRY, "implementation":CORE, "theorem":"arena_private_chunk",
        "requires":"exclusive live private arena with an existing mapped chunk, valid power-of-two alignment and no address overflow",
        "scope":"check capacity, aligned reservation, cursor store, disjointness of successive commits"
    });
    let code = if wasm {
        format!(
            "HaleWasm.arena artifactBytes {} {}",
            lean_list(ENTRY.as_bytes()),
            lean_list(CORE.as_bytes())
        )
    } else {
        let entry = window_size(target, bytes, ENTRY, true, 144)?;
        let core = window_size(target, bytes, CORE, false, 320)?;
        for (name, w) in [("entry", &entry), ("core", &core)] {
            meta[name] = json!({"address":w.address,"offset":w.offset,"window":w.bytes.len()});
        }
        let decoder = if target.arch == TargetArch::Aarch64 {
            "arenaARM"
        } else {
            "arenaSysV"
        };
        format!(
            "HaleWord.{decoder} {} {} {} {}",
            entry.address,
            core.address,
            lean_list(entry.bytes),
            lean_list(core.bytes)
        )
    };
    let width = if wasm { 4 } else { 8 };
    meta["chunk"] = json!({"header_bytes":5*width,"used":width,"capacity":2*width});
    writeln!(
        text,
        "
def decodedAllocator : Option HaleArena.Layout := {code}

theorem arena_private_chunk : HaleArena.certified decodedAllocator ⟨{},{},{},{}⟩ :=
  HaleArena.checked (by decide +kernel)",
        8 * width,
        5 * width,
        width,
        2 * width
    )
    .unwrap();
    Ok(meta)
}
