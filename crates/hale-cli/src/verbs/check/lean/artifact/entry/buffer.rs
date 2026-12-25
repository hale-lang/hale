//! Hold the linked entry of a function that reads and writes its
//! caller's arrays to the ordered routine of its source. The source side
//! is the package's `source_F`, which is emitted from the model alone.
//! Lean follows the entry's instructions on native and Wasm targets and
//! checks each access, its order and its value against that routine.
//!
//! What the readers are known not to follow is listed as open with the
//! reason. Anything else they do not follow is refused by Lean.
mod wasm;
pub(super) use wasm::{carries_register, stream_signature, update_signature, word_signature};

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
    if target.arch != TargetArch::Wasm32 && scratch_reader(target).is_none() {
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

/// Whether the reader follows this SSE instruction, given from its
/// prefix. The addresses it needs and the registers it finds unwritten
/// are for Lean to refuse.
fn followed(code: &[u8], at: usize) -> bool {
    // The byte before 0F, past a REX prefix, says which form it is.
    let rex = at > 0 && code[at - 1] & 0xf0 == 0x40;
    let start = at - usize::from(rex);
    let before = if start > 0 { code[start - 1] } else { 0 };
    let op = code.get(at + 1).copied().unwrap_or(0);
    let mode = code.get(at + 2).copied().unwrap_or(0);
    let registers = mode >> 6 == 3;
    // A constant beside the code is not read.
    let constant = mode & 0xc7 == 5;
    match before {
        0xf2 => false,
        0xf3 => matches!(op, 0x6f | 0x7e | 0x7f) && !constant,
        0x66 => match op {
            0x10 | 0x11 | 0x16 | 0x17 | 0x28 | 0x29 | 0x6f | 0x7f | 0xd6 => !constant,
            // MOVD and MOVQ are read between registers. MOVQ has the
            // forms F3 0F 7E and 66 0F D6 for memory.
            0x6e | 0x7e | 0x54 | 0x56 | 0x57 | 0x6c | 0x6d | 0xc6 | 0xd4 | 0xdb | 0xeb | 0xef
            | 0xfb => registers,
            0x70 => {
                registers
                    && code
                        .get(at + 3)
                        .is_some_and(|i| matches!(i, 0x44 | 0x4e | 0xe4 | 0xee))
            }
            _ => false,
        },
        _ => match op {
            0x10 | 0x11 | 0x16 | 0x17 | 0x28 | 0x29 => !constant,
            0x54 | 0x56 | 0x57 => registers,
            _ => false,
        },
    }
}

/// The same for an instruction with a VEX prefix at `at`.
fn followed_vex(code: &[u8], at: usize) -> bool {
    let byte = |i: usize| code.get(at + i).copied().unwrap_or(0);
    let short = byte(0) == 0xc5;
    let (map, last, p) = if short {
        (1, byte(1), 2)
    } else {
        (byte(1) & 31, byte(2), 3)
    };
    let word = !short && last >> 7 == 1;
    let (wide, pre) = (last >> 2 & 1 == 1, last & 3);
    let (op, mode) = (byte(p), byte(p + 1));
    let registers = mode >> 6 == 3;
    // A constant beside the code is not read.
    let constant = mode & 0xc7 == 5;
    match (map, op) {
        (1, 0x77) => !wide && pre == 0,
        _ if constant => false,
        (1, 0x10 | 0x11 | 0x54 | 0x56 | 0x57) => pre <= 1,
        // The aligned moves. No slot is known to be a multiple of 32.
        (1, 0x28 | 0x29) => pre <= 1 && (registers || !wide),
        (1, 0x6f | 0x7f) => pre == 2 || (pre == 1 && (registers || !wide)),
        (1, 0x12 | 0x16) => !wide && (pre == 0 || (pre == 1 && !registers)),
        (1, 0x13 | 0x17) => !wide && pre <= 1 && !registers,
        (1, 0x6e) => !wide && pre == 1 && registers,
        (1, 0x7e) => !wide && (pre == 2 || (pre == 1 && registers)),
        (1, 0xd6) => !wide && pre == 1,
        (1, 0x6c | 0x6d | 0xc6 | 0xd4 | 0xdb | 0xeb | 0xef | 0xfb) => pre == 1,
        (1, 0x70) => pre == 1 && registers && matches!(byte(p + 2), 0x44 | 0x4e | 0xe4 | 0xee),
        (2, 0x59) => pre == 1 && !word,
        (3, 0x00 | 0x01) => pre == 1 && wide && word,
        (3, 0x18 | 0x19 | 0x38 | 0x39) => pre == 1 && wide && !word,
        _ => false,
    }
}

/// The same for an instruction of ARM64 that works on a vector register.
fn followed_word(w: u32) -> bool {
    let form = |mask: u32, forms: &[u32]| forms.contains(&(w & mask));
    form(0xff80_0000, &[0x3d80_0000, 0xfd00_0000, 0xad00_0000])
        || form(0xffa0_0c00, &[0x3c80_0000, 0xfc00_0000])
        || form(
            0xffff_fc00,
            &[
                0x4d40_cc00,
                0x4e08_3c00,
                0x4e18_3c00,
                0x9e66_0000,
                0x9e67_0000,
                0x4e08_0c00,
                0x4e08_1c00,
                0x4e18_1c00,
                0x4e08_0400,
                0x4e18_0400,
                0x5ef1_b800,
                0x6e08_0400,
                0x6e08_4400,
                0x6e18_0400,
                0x6e18_4400,
            ],
        )
        || form(0xffff_ffe0, &[0x6f00_e400])
        || form(
            0xffe0_fc00,
            &[
                0x4e20_1c00,
                0x4ea0_1c00,
                0x6e20_1c00,
                0x4ee0_8400,
                0x6ee0_8400,
                0x4ec0_3800,
                0x4ec0_7800,
                0x6e00_4000,
            ],
        )
}

/// Whether the code may use a vector register in a way the reader does
/// not follow. A byte of a displacement can look like such an
/// instruction on x86-64, and then the entry is left open without need.
fn vectors(target: TargetSpec, code: &[u8]) -> bool {
    match target.arch {
        // Data processing on vectors, loads and stores with V set, and
        // the scalable vector extension.
        TargetArch::Aarch64 => {
            // The registers that ADRP has given a page. A vector loaded
            // from there is a constant beside the code, which is not read.
            let mut pages = 0u32;
            code.chunks_exact(4).any(|w| {
                let w = u32::from_le_bytes([w[0], w[1], w[2], w[3]]);
                let vector = w >> 25 & 7 == 7 || (w >> 25 & 5 == 4 && w >> 26 & 1 == 1);
                if w & 0x9f00_0000 == 0x9000_0000 {
                    pages |= 1 << (w & 31);
                }
                let load = w & 0xffc0_0000 == 0x3dc0_0000 || w & 0xffc0_0000 == 0xfd40_0000;
                let constant = load && pages >> (w >> 5 & 31) & 1 == 1;
                (vector && !followed_word(w)) || constant || w >> 25 & 15 == 2
            })
        }
        // The two-byte opcodes between the moves of a vector register
        // and the last of its integer operations, less the branches,
        // conditional moves, multiplication and extensions among them.
        // A VEX prefix, C5 or C4, names the same opcodes and those of
        // two further maps, whose few operations on general registers,
        // ANDN among them, are not vector operations. An EVEX prefix,
        // 62, is a vector operation's in every map.
        TargetArch::X86_64 => (0..code.len()).any(|i| match code[i..] {
            [0x0f, op, ..] if wide(op) => !followed(code, i),
            [0xc5, _, op, ..] if wide(op) => !followed_vex(code, i),
            [0xc4, map, _, op, ..] => match map & 31 {
                1 => wide(op) && !followed_vex(code, i),
                2 => !matches!(op, 0xf2 | 0xf3 | 0xf5..=0xf7) && !followed_vex(code, i),
                3 => op != 0xf0 && !followed_vex(code, i),
                _ => false,
            },
            [0x62, map, rest, ..] => matches!(map & 15, 1..=3 | 5 | 6) && rest & 4 == 4,
            _ => false,
        }),
        TargetArch::Wasm32 => false,
    }
}

/// Whether FF with this operand is a call or a jump through a register
/// or a word in memory, a slot of the global offset table among them.
/// The reader follows none. Two forms begin like an instruction that
/// often comes after a negative displacement, a prefix 66 and a NOP:
/// `jmp [rsi+d]` and `call [rax+d]` with four bytes. They are not listed
/// here, and Lean refuses them.
fn indirect(mode: u8) -> bool {
    matches!(mode >> 3 & 7, 2 | 4) && !matches!(mode, 0x66 | 0x90)
}

/// Whether the code may call a function that is not one of the runtime
/// routines above, or leave for one: `memset`, which a compiler makes of
/// a loop, among them. Other bytes on x86-64 can look like such a call,
/// so one counts there where it leads to code, and an entry may still be
/// left open without need.
fn calls_out(
    target: TargetSpec,
    address: u64,
    code: &[u8],
    runtime: &BTreeMap<String, u64>,
    text: &[std::ops::Range<u64>],
) -> bool {
    let own = address..address + code.len() as u64;
    let out = |to: u64| !own.contains(&to) && !runtime.values().any(|r| *r == to);
    match target.arch {
        TargetArch::Aarch64 => code.chunks_exact(4).enumerate().any(|(i, w)| {
            let w = u32::from_le_bytes([w[0], w[1], w[2], w[3]]);
            // BR and BLR, and B or BL.
            let near = i64::from((w << 6) as i32 >> 6) * 4;
            let at = address + 4 * i as u64;
            w & 0xffdf_fc1f == 0xd61f_0000
                || (w & 0x7c00_0000 == 0x1400_0000 && out(at.wrapping_add_signed(near)))
        }),
        TargetArch::X86_64 => {
            let direct = code.windows(5).enumerate().any(|(i, w)| {
                let near = i32::from_le_bytes([w[1], w[2], w[3], w[4]]);
                let next = address + i as u64 + 5;
                let to = next.wrapping_add_signed(near.into());
                matches!(w[0], 0xe8 | 0xe9) && out(to) && text.iter().any(|r| r.contains(&to))
            });
            direct || code.windows(2).any(|w| w[0] == 0xff && indirect(w[1]))
        }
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
    if target.arch == TargetArch::Wasm32 {
        return Ok(wasm::emit(functions, model, bytes, text));
    }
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
    let text_ranges = native_window::code(target, bytes)?;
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
        if calls_out(target, w.address, w.bytes, &runtime, &text_ranges) {
            rows.push(buffer_reports::unlinked(
                id,
                name,
                "the entry may call a function that has no role here",
            ));
            continue;
        }
        let plain = uncalled(target, w.address, w.bytes, &runtime);
        if vectors(target, &plain) {
            rows.push(buffer_reports::unlinked(
                id,
                name,
                "the entry may use vector registers in a way the reader does not follow",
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

    /// A call or a jump to anything but a runtime routine leaves. The
    /// entry stands at 0x1000 and the routine at 0x2000.
    #[test]
    fn a_call_of_a_function_without_a_role_is_told_from_one_of_a_runtime_routine() {
        let runtime = BTreeMap::from([("lotus_arena_destroy".to_owned(), 0x2000)]);
        let out = |triple: &str, code: &[u8]| {
            let target = TargetSpec::parse(triple).unwrap();
            calls_out(target, 0x1000, code, &runtime, &[0x1000..0x4000])
        };
        let x86 = |code: &[u8]| out("x86_64-unknown-linux-gnu", code);
        // call 0x2000; call 0x3000; jmp 0x3000; jmp to the entry itself;
        // and mov rax,rbp before bytes that lead to no code.
        assert!(!x86(&[0xe8, 0xfb, 0x0f, 0, 0, 0xc3]));
        assert!(x86(&[0xe8, 0xfb, 0x1f, 0, 0, 0xc3]));
        assert!(x86(&[0xe9, 0xfb, 0x1f, 0, 0, 0xc3]));
        assert!(!x86(&[0xe9, 0xfb, 0xff, 0xff, 0xff, 0xc3]));
        assert!(!x86(&[0x48, 0x89, 0xe8, 0x48, 0x83, 0xc4, 0x08, 0xc3]));
        let arm = |w: u32| out("aarch64-apple-darwin", &w.to_le_bytes());
        // bl 0x2000; bl 0x9000, a stub outside the code; b 0x3000;
        // b to the entry itself; blr x8; ret.
        assert!(!arm(0x9400_0400));
        assert!(arm(0x9400_2000));
        assert!(arm(0x1400_0800));
        assert!(!arm(0x1400_0000));
        assert!(arm(0xd63f_0100));
        assert!(!arm(0xd65f_03c0));
    }

    #[test]
    fn vector_instructions_are_told_from_the_scalar_ones_beside_them() {
        let x86 =
            |code: &[u8]| vectors(TargetSpec::parse("x86_64-unknown-linux-gnu").unwrap(), code);
        // pmuludq; movq xmm0,[rdi], movd xmm0,[rdi] and movq [rdi],xmm0
        // in the forms that are read between registers alone;
        // movdqa of a constant; pshufd by halves of a word;
        // vmovdqa ymm of memory; vpaddd ymm; vpand of a constant;
        // vpmuldq, map 2; vperm2i128, map 3; vmovdqu64 zmm.
        for code in [
            &[0x66, 0x0f, 0xf4, 0xcd, 0xc3][..],
            &[0x66, 0x48, 0x0f, 0x6e, 0x07, 0xc3],
            &[0x66, 0x0f, 0x6e, 0x07, 0xc3],
            &[0x66, 0x48, 0x0f, 0x7e, 0x07, 0xc3],
            &[0x66, 0x0f, 0x6f, 0x0d, 0xdf, 0x9a, 0xeb, 0xff, 0xc3],
            &[0x66, 0x0f, 0x70, 0xc1, 0xf5, 0xc3],
            &[0xc5, 0xfd, 0x6f, 0x04, 0x24, 0xc3],
            &[0xc5, 0xfd, 0xfe, 0xc1, 0xc3],
            &[0xc5, 0xfd, 0xdb, 0x05, 0x10, 0, 0, 0, 0xc3],
            &[0xc4, 0xe2, 0x7d, 0x28, 0xc1, 0xc3],
            &[0xc4, 0xe3, 0x7d, 0x46, 0xc1, 0x01, 0xc3],
            &[0x62, 0xf1, 0xfe, 0x48, 0x6f, 0x06, 0xc3],
        ] {
            assert!(x86(code), "{code:x?}");
        }
        // movdqu; movups to [r15]; movq xmm0,[rdi] and movq [rdi],xmm0 in
        // the forms for memory; movq r14,xmm0; pshufd by words; andn;
        // shlx; rorx; add rsp,16 with pop rbx; mov r13,rax with a
        // load; imul; cmovl; vmovdqu ymm with vzeroupper; vpaddq ymm;
        // vpbroadcastq ymm; vextracti128; vmovq rax,xmm0.
        for code in [
            &[0xf3, 0x0f, 0x6f, 0x06, 0xc3][..],
            &[0x41, 0x0f, 0x11, 0x07, 0xc3],
            &[0xf3, 0x0f, 0x7e, 0x07, 0xc3],
            &[0x66, 0x0f, 0xd6, 0x07, 0xc3],
            &[0x66, 0x49, 0x0f, 0x7e, 0xc6, 0xc3],
            &[0x66, 0x0f, 0x70, 0xc1, 0xee, 0xc3],
            &[0xc4, 0xe2, 0xf8, 0xf2, 0xc6, 0xc3],
            &[0xc4, 0xe2, 0xf9, 0xf7, 0xc6, 0xc3],
            &[0xc4, 0xe3, 0xfb, 0xf0, 0xc6, 0x07, 0xc3],
            &[0x48, 0x83, 0xc4, 0x10, 0x5b, 0xc3],
            &[0x49, 0x89, 0xc5, 0x48, 0x8b, 0x07, 0xc3],
            &[0x48, 0x0f, 0xaf, 0xc6, 0x48, 0x0f, 0x4c, 0xc6, 0xc3],
            &[
                0xc5, 0xfe, 0x6f, 0x06, 0xc5, 0xfe, 0x7f, 0x02, 0xc5, 0xf8, 0x77, 0xc3,
            ],
            &[0xc5, 0xfd, 0xd4, 0xc1, 0xc3],
            &[0xc4, 0xe2, 0x7d, 0x59, 0xc0, 0xc3],
            &[0xc4, 0xe3, 0x7d, 0x39, 0xc1, 0x01, 0xc3],
            &[0xc4, 0xe1, 0xf9, 0x7e, 0xc0, 0xc3],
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
        // ldr s0,[x1]; add v0.4s,v0.4s,v1.4s; add z0.d,z0.d,z1.d.
        assert!([0xbd40_0020, 0x4ea1_8400, 0x04e1_0000].into_iter().all(arm));
        // ldr q0,[x1]; add v0.2d,v0.2d,v1.2d; ldr x0,[x1];
        // add x0,x0,x1; ret.
        let read = [
            0x3dc0_0020,
            0x4ee1_8400,
            0xf940_0020,
            0x8b01_0000,
            0xd65f_03c0,
        ];
        assert!(!read.into_iter().any(arm));
        // adrp x8 with ldr q0,[x8], a constant, and with ldr q0,[x1].
        let after_page = |load: u32| {
            let code: Vec<u8> = [0x9000_0008u32, load]
                .iter()
                .flat_map(|w| w.to_le_bytes())
                .collect();
            vectors(TargetSpec::parse("aarch64-apple-darwin").unwrap(), &code)
        };
        assert!(after_page(0x3dc0_0100) && !after_page(0x3dc0_0020));
    }

    #[test]
    fn indirect_calls_and_jumps_leave_the_entry() {
        let runtime = BTreeMap::from([("lotus_arena_destroy".to_owned(), 0x9000)]);
        let text = [0x1000..0xa000];
        let linux = TargetSpec::parse("x86_64-unknown-linux-gnu").unwrap();
        let x86 = |code: &[u8]| calls_out(linux, 0x1000, code, &runtime, &text);
        // call and jmp through the slot at rip+0x2000; call r14 and rbx;
        // jmp rax; call [rax+8]; a call of other code.
        for code in [
            &[0xff, 0x15, 0, 0x20, 0, 0, 0xc3][..],
            &[0xff, 0x25, 0, 0x20, 0, 0],
            &[0x41, 0xff, 0xd6, 0xc3],
            &[0xff, 0xd3, 0xc3],
            &[0xff, 0xe0],
            &[0xff, 0x50, 0x08, 0xc3],
            &[0xe8, 0, 0x10, 0, 0, 0xc3],
        ] {
            assert!(x86(code), "{code:x?}");
        }
        // The runtime routine; inc rax; push [rax]; lea rcx,[rax-1] before
        // movdqu; a jump back within the entry.
        for code in [
            &[0xe8, 0xfb, 0x7f, 0, 0, 0xc3][..],
            &[0x48, 0xff, 0xc0, 0xc3],
            &[0xff, 0x30, 0xc3],
            &[0x48, 0x8d, 0x48, 0xff, 0xf3, 0x0f, 0x6f, 0x06, 0xc3],
            &[0x90, 0xe9, 0xfa, 0xff, 0xff, 0xff, 0x66, 0x90],
        ] {
            assert!(!x86(code), "{code:x?}");
        }
        let mac = TargetSpec::parse("aarch64-apple-darwin").unwrap();
        let arm = |w: u32| calls_out(mac, 0x1000, &w.to_le_bytes(), &runtime, &text);
        // br x16; blr x8; and ret; bl to the runtime routine.
        assert!([0xd61f_0200, 0xd63f_0100].into_iter().all(arm));
        assert!(![0xd65f_03c0, 0x9400_2000].into_iter().any(arm));
    }
}
