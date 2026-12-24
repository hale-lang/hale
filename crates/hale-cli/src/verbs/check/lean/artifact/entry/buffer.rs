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

/// The code with the displacements of its calls to runtime routines
/// cleared on x86-64. They depend on where the linker put things, and
/// their bytes are no instructions.
fn uncalled(
    target: TargetSpec,
    address: u64,
    code: &[u8],
    runtime: &BTreeMap<String, u64>,
) -> Vec<u8> {
    let mut code = code.to_vec();
    if target.arch != TargetArch::X86_64 {
        return code;
    }
    for i in 0..code.len().saturating_sub(4) {
        let Ok(near) = code[i + 1..i + 5].try_into().map(i32::from_le_bytes) else {
            continue;
        };
        let to = address
            .wrapping_add(i as u64 + 5)
            .wrapping_add_signed(near.into());
        if code[i] == 0xe8 && runtime.values().any(|r| *r == to) {
            code[i + 1..i + 5].fill(0);
        }
    }
    code
}

/// The opcodes of the two-byte map that work on vector registers.
fn wide(op: u8) -> bool {
    matches!(op, 0x10..=0x17 | 0x28..=0x2f | 0x50..=0x7f | 0xc2..=0xc6 | 0xd0..=0xff)
}

/// Whether the code may use a vector register. A byte of a displacement
/// can look like such an instruction on x86-64, and then the entry is
/// left open without need.
fn vectors(target: TargetSpec, code: &[u8]) -> bool {
    match target.arch {
        // Data processing on vectors, loads and stores with V set, and
        // the scalable vector extension.
        TargetArch::Aarch64 => code.chunks_exact(4).any(|w| {
            let w = u32::from_le_bytes([w[0], w[1], w[2], w[3]]);
            w >> 25 & 7 == 7 || (w >> 25 & 5 == 4 && w >> 26 & 1 == 1) || w >> 25 & 15 == 2
        }),
        // The two-byte opcodes between the moves of a vector register
        // and the last of its integer operations, less the branches,
        // conditional moves, multiplication and extensions among them.
        // A VEX prefix, C5 or C4, names the same opcodes and those of
        // two further maps, whose few operations on general registers,
        // ANDN among them, are not vector operations. An EVEX prefix,
        // 62, is a vector operation's in every map.
        TargetArch::X86_64 => (0..code.len()).any(|i| match code[i..] {
            [0x0f, op, ..] | [0xc5, _, op, ..] if wide(op) => true,
            [0xc4, map, _, op, ..] => match map & 31 {
                1 => wide(op),
                2 => !matches!(op, 0xf2 | 0xf3 | 0xf5..=0xf7),
                3 => op != 0xf0,
                _ => false,
            },
            [0x62, map, rest, ..] => matches!(map & 15, 1..=3 | 5 | 6) && rest & 4 == 4,
            _ => false,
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
        if vectors(target, &uncalled(target, w.address, w.bytes, &runtime)) {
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
    are in `HaleTrace.Arrays.Carries`: the runtime calls return and change no
    byte of a declared array. -/
theorem carries_{id} :
    HaleTrace.Arrays.Carries {quiet} {stack} {regs} source_{id} array_tree_{id} :=
  HaleTrace.Arrays.settled_carries (by
    first
    | decide +kernel
    | fail \"the linked entry of `{name}` is not shown to carry out its routine\") {stack}",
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vector_instructions_are_told_from_the_scalar_ones_beside_them() {
        let x86 =
            |code: &[u8]| vectors(TargetSpec::parse("x86_64-unknown-linux-gnu").unwrap(), code);
        // movdqu; vmovdqu ymm with vzeroupper; vpbroadcastq ymm, map 2;
        // vextracti128, map 3; vmovdqu64 zmm.
        for code in [
            &[0xf3, 0x0f, 0x6f, 0x06, 0xc3][..],
            &[
                0xc5, 0xfe, 0x6f, 0x06, 0xc5, 0xfe, 0x7f, 0x02, 0xc5, 0xf8, 0x77, 0xc3,
            ],
            &[0xc4, 0xe2, 0x7d, 0x59, 0xc0, 0xc3],
            &[0xc4, 0xe3, 0x7d, 0x39, 0xc1, 0x01, 0xc3],
            &[0x62, 0xf1, 0xfe, 0x48, 0x6f, 0x06, 0xc3],
        ] {
            assert!(x86(code), "{code:x?}");
        }
        // andn; shlx; rorx; add rsp,16 with pop rbx; mov r13,rax with a
        // load; imul; cmovl.
        for code in [
            &[0xc4, 0xe2, 0xf8, 0xf2, 0xc6, 0xc3][..],
            &[0xc4, 0xe2, 0xf9, 0xf7, 0xc6, 0xc3],
            &[0xc4, 0xe3, 0xfb, 0xf0, 0xc6, 0x07, 0xc3],
            &[0x48, 0x83, 0xc4, 0x10, 0x5b, 0xc3],
            &[0x49, 0x89, 0xc5, 0x48, 0x8b, 0x07, 0xc3],
            &[0x48, 0x0f, 0xaf, 0xc6, 0x48, 0x0f, 0x4c, 0xc6, 0xc3],
        ] {
            assert!(!x86(code), "{code:x?}");
        }
        // A call whose displacement reads as punpcklbw is no vector
        // instruction where a runtime routine is what it reaches.
        let linux = TargetSpec::parse("x86_64-unknown-linux-gnu").unwrap();
        let call = [0xe8, 0x0f, 0x63, 0x03, 0x00, 0xc3];
        let reach = |to| BTreeMap::from([("lotus_set_caller_arena".to_owned(), to)]);
        let seen = |to| vectors(linux, &uncalled(linux, 0x29c4c, &call, &reach(to)));
        assert!(!seen(0x5ff60) && seen(0x5ff61));
        let arm = |w: u32| {
            vectors(
                TargetSpec::parse("aarch64-apple-darwin").unwrap(),
                &w.to_le_bytes(),
            )
        };
        // ldr q0,[x1]; add v0.2d,v0.2d,v1.2d; add z0.d,z0.d,z1.d.
        assert!([0x3dc0_0020, 0x4ee1_8400, 0x04e1_0000].into_iter().all(arm));
        // ldr x0,[x1]; add x0,x0,x1; ret.
        assert!(![0xf940_0020, 0x8b01_0000, 0xd65f_03c0].into_iter().any(arm));
    }
}
