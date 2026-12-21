//! Check both wrapper branches and the core through head growth.
//! The mutex service and the chunk provider retain explicit contracts.
use super::*;

const ARENA: &str = include_str!("../../../../../../../../lean/Verification/Arena.lean");
const MACH: &str = include_str!("../../../../../../../../lean/Verification/NativeArena.lean");
const WASM: &str = include_str!("../../../../../../../../lean/Verification/WasmArena.lean");
const POOL: &str = include_str!("../../../../../../../../lean/Verification/Pool.lean");
const READER: &str = include_str!("../../../../../../../../lean/Verification/ArenaReader.lean");
const MACHINE: &str = include_str!("../../../../../../../../lean/Verification/Machine.lean");
const BRIDGE: &str =
    include_str!("../../../../../../../../lean/Verification/ArenaMachine.lean");
const SHARED: &str = include_str!("../../../../../../../../lean/Verification/SharedArena.lean");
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
    text.push_str(POOL);
    text.push_str(READER);
    text.push_str(SHARED);
    text.push_str(if wasm { WASM } else { MACH });
    let mut meta = json!({
        "symbol":ENTRY, "implementation":CORE, "theorem":"arena_private_chunk",
        "requires":"exclusive live private arena, valid power-of-two alignment, mapped chunks and no address overflow",
        "growth":{"theorem":"arena_growth","provider":PROVIDER,
            "requires":"representable accounting, provider returns a disjoint empty mapped chunk of requested capacity",
            "scope":"fixed-size refusal, budget decision, head replacement and first reservation"},
        "scope":"check capacity, aligned reservation, cursor store, disjointness of successive commits"
    });
    // How the linked bytes are related to the model: a fixed
    // instruction sequence here, instruction semantics in `reservation`.
    meta["evidence"] = json!("template");
    meta["growth"]["evidence"] = json!("template");
    let mut semantic = None;
    let gate = if wasm { ".singleAgent" } else { "(.mutex 88)" };
    meta["serialization"] = json!({"theorem":"arena_serialized","evidence":"template",
        "scope":"successful reservations, lazy first head, growth, disjoint live chunks and cumulative byte limits",
        "provider":"empty mapped chunk of requested capacity disjoint from every live chunk",
        "requires":if wasm {"one non-reentrant agent with unshared linear memory"} else {"successful POSIX mutex operations on a live shared arena"}});
    if !wasm {
        meta["serialization"]["reader"] = json!({
            "scope":"model of shared payload membership, including the walk past eight chunks",
            "requires":"acquired published head, immutable next and capacity, no reset or reclamation",
            "linked_reader_checked":false
        });
    }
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
        let file = object::File::parse(bytes).map_err(|e| e.to_string())?;
        let calls = imports::resolve(
            |name| match name {
                "pthread_mutex_lock" => Some("lock"),
                "pthread_mutex_unlock" => Some("unlock"),
                _ => None,
            },
            &file,
            bytes,
        )?;
        let resolve = |role: &str| {
            let mut found = calls
                .iter()
                .filter_map(|(&addr, r)| (r == role).then_some(addr));
            let addr = found
                .next()
                .ok_or_else(|| format!("missing mutex {role} import"))?;
            if found.next().is_some() {
                return Err(format!("ambiguous mutex {role} import"));
            }
            Ok(addr)
        };
        let lock = resolve("lock")?;
        let unlock = resolve("unlock")?;
        if target.arch != TargetArch::Aarch64 {
            semantic = Some(lean_list(core.bytes));
        }
        meta["serialization"]["mutex_offset"] = json!(88);
        meta["serialization"]["lock"] = json!(lock);
        meta["serialization"]["unlock"] = json!(unlock);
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
            "HaleWord.{decoder} {} {} {} {lock} {unlock} {} {}",
            entry.address,
            core.address,
            provider.address,
            lean_list(entry.bytes),
            lean_list(core.bytes)
        )
    };
    if let Some(core) = &semantic {
        text.push_str(MACHINE);
        text.push_str(BRIDGE);
        // Interpret the linked reservation path from every entry state.
        // The template above still covers growth and the lock wrapper.
        writeln!(
            text,
            "
def decodedCore : List Nat := {core}

set_option maxRecDepth 8192 in
set_option maxHeartbeats 4000000 in
theorem arena_fast_path : HaleMachine.checked decodedCore ⟨40,8,16⟩ := by
  intro mem ρ
  conv => lhs; arg 3; cbv
  conv => rhs; arg 2; cbv
  simp only [HaleMachine.Tree.run, HaleMachine.Test.holds, HaleMachine.Term.eval,
    HaleMachine.writes, HaleMachine.fast, HaleMachine.bumpW, HaleMachine.sizeW,
    HaleMachine.alignW, List.map]
  grind

theorem arena_reservation : HaleMachine.reserves decodedCore :=
  HaleMachine.reserves_checked arena_fast_path"
        )
        .unwrap();
        meta["reservation"] = json!({"theorem":"arena_reservation","refinement":"arena_fast_path",
            "evidence":"instruction-semantics","symbol":CORE,
            "scope":"null arena, null head, capacity miss with no store, and a hit returning the model's pointer after one store of its cursor, for every entry memory and register state",
            "requires":"admitted semantics of the decoded instructions, 64-bit loads from entry memory, a head chunk satisfying the model's validity condition"});
    }
    let width = if wasm { 4 } else { 8 };
    meta["chunk"] = json!({"header_bytes":5*width,"used":width,"capacity":2*width});
    writeln!(
        text,
        "
def decodedArena : Option (HaleArena.Layout × HaleArena.Gate) := {code}
def decodedAllocator : Option HaleArena.Layout := decodedArena.map Prod.fst

theorem arena_serialized : HaleArena.serialized decodedArena ⟨{0},{1},{2},{3}⟩ {gate} :=
  HaleArena.serialized_checked (by decide +kernel)

theorem arena_private_chunk : HaleArena.certified decodedAllocator ⟨{},{},{},{}⟩ :=
  HaleArena.checked (by unfold decodedAllocator; rw [arena_serialized.1]; rfl)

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
