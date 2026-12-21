//! Check the private allocator through head growth. The provider,
//! retirement and shared locking retain separate contracts.
use super::*;

const ARENA: &str = include_str!("../../../../../../../../lean/Verification/Arena.lean");
const MACH: &str = include_str!("../../../../../../../../lean/Verification/NativeArena.lean");
const WASM: &str = include_str!("../../../../../../../../lean/Verification/WasmArena.lean");
const ENTRY: &str = "lotus_arena_alloc";
const CORE: &str = "lotus_arena_alloc_nolock";
const PROVIDER: &str = "lotus_arena_new_chunk_for";
const GROWTH: &str = include_str!("../../../../../../../../lean/Verification/Growth.lean");

pub(super) fn emit(
    target: TargetSpec,
    bytes: &[u8],
    text: &mut String,
) -> Result<serde_json::Value, String> {
    let wasm = target.arch == TargetArch::Wasm32;
    text.push_str(ARENA);
    text.push_str(GROWTH);
    text.push_str(if wasm { WASM } else { MACH });
    let mut meta = json!({
        "symbol":ENTRY, "implementation":CORE, "theorem":"arena_private_chunk",
        "requires":"exclusive live private arena, valid power-of-two alignment, mapped chunks and no address overflow",
        "growth":{"theorem":"arena_growth","provider":PROVIDER,
            "requires":"representable accounting, provider returns a disjoint empty mapped chunk of requested capacity",
            "scope":"fixed-size refusal, budget decision, head replacement and first reservation"},
        "scope":"check capacity, aligned reservation, cursor store, disjointness of successive commits"
    });
    let code = if wasm {
        format!(
            "HaleWasm.arena artifactBytes {} {} {}",
            lean_list(ENTRY.as_bytes()),
            lean_list(CORE.as_bytes()),
            lean_list(PROVIDER.as_bytes())
        )
    } else {
        let entry = window_size(target, bytes, ENTRY, true, 144)?;
        let core = window_size(target, bytes, CORE, false, 320)?;
        let provider = window_size(target, bytes, PROVIDER, false, 1)?;
        meta["growth"]["provider_address"] = json!(provider.address);
        for (name, w) in [("entry", &entry), ("core", &core)] {
            meta[name] = json!({"address":w.address,"offset":w.offset,"window":w.bytes.len()});
        }
        let decoder = if target.arch == TargetArch::Aarch64 {
            "arenaARM"
        } else {
            "arenaSysV"
        };
        format!(
            "HaleWord.{decoder} {} {} {} {} {}",
            entry.address,
            core.address,
            provider.address,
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
  HaleArena.checked (by decide +kernel)

theorem arena_growth : HaleArena.growth decodedAllocator ⟨{0},{1},{2},{3}⟩ :=
  HaleArena.growth_checked arena_private_chunk.1",
        8 * width,
        5 * width,
        width,
        2 * width
    )
    .unwrap();
    Ok(meta)
}
