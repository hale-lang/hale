//! Hold the linked entry of a function that reads and writes its
//! caller's arrays to the ordered routine of its source. The source side
//! is the package's `source_F`, which is emitted from the model alone.
//! Lean follows the entry's instructions on native and Wasm targets and
//! checks each access, its order and its value against that routine.
//!
//! What the readers are known not to follow is listed as open with the
//! reason. Anything else they do not follow is refused by Lean.
mod wasm;
pub(super) use wasm::{
    carries_register, record_signature, stream_signature, update_signature, word_signature,
};

use super::*;
use crate::verbs::buffer_reports;

pub(super) mod quantized;

const ENTRY: &str = include_str!("../../../../../../../../lean/Verification/LinkedBuffer.lean");
const ROUTINE: &str = include_str!("../../../../../../../../lean/Verification/LinkedRoutine.lean");
const LIMIT: u64 = 1024;
const MAX_HELPER_DEPTH: usize = 4;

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

/// The code with the displacements of its calls to allowed targets
/// cleared on x86-64. They depend on where the linker put things, and
/// their bytes are no instructions.
fn uncalled(
    target: TargetSpec,
    address: u64,
    code: &[u8],
    allowed: &BTreeSet<u64>,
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
        if code[i] == 0xe8 && allowed.contains(&to) {
            code[i + 1..i + 5].fill(0);
        }
    }
    code
}

/// The opcodes of the two-byte map that work on vector registers.
fn wide(op: u8) -> bool {
    matches!(op, 0x10..=0x17 | 0x28..=0x2f | 0x50..=0x7f | 0xc2..=0xc6 | 0xd0..=0xff)
}

fn rip_rodata(
    code: &[u8],
    disp_at: usize,
    tail: usize,
    base: u64,
    words: usize,
    align: u64,
    rodata: &BTreeSet<u64>,
) -> bool {
    let Some(bytes) = code.get(disp_at..disp_at + 4) else {
        return false;
    };
    let disp = i32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
    let addr = base
        .wrapping_add((disp_at + 4 + tail) as u64)
        .wrapping_add_signed(i64::from(disp));
    addr % align == 0
        && (0..words).all(|k| rodata.contains(&addr.wrapping_add(8 * k as u64)))
}

fn x86_modrm_len(code: &[u8], m_at: usize) -> usize {
    let Some(&m) = code.get(m_at) else {
        return 1;
    };
    let (mode, rm) = (m >> 6, m & 7);
    if mode == 3 {
        1
    } else if mode == 0 && rm == 5 {
        5
    } else {
        let has_sib = rm == 4;
        let sib_disp32 = has_sib && mode == 0 && code.get(m_at + 1).is_some_and(|s| s & 7 == 5);
        let disp = if mode == 1 {
            1
        } else if mode == 2 || sib_disp32 {
            4
        } else {
            0
        };
        1 + usize::from(has_sib) + disp
    }
}

fn has_66_before_0f(code: &[u8], at: usize) -> bool {
    let rex = at > 0 && code[at - 1] & 0xf0 == 0x40;
    let start = at - usize::from(rex);
    start > 0 && code[start - 1] == 0x66
}

/// Whether the reader follows this SSE instruction, given from its
/// `0x0f` byte at `at`. The addresses it needs and the registers it
/// finds unwritten are for Lean to refuse.
fn followed(code: &[u8], at: usize, base: u64, rodata: &BTreeSet<u64>) -> bool {
    let rex = if at > 0 && code[at - 1] & 0xf0 == 0x40 {
        code[at - 1]
    } else {
        0
    };
    let start = at - usize::from(rex != 0);
    let before = if start > 0 { code[start - 1] } else { 0 };
    let op = code.get(at + 1).copied().unwrap_or(0);
    if matches!(op, 0x38 | 0x3a) {
        if before != 0x66 {
            return false;
        }
        let op2 = code.get(at + 2).copied().unwrap_or(0);
        let mode = code.get(at + 3).copied().unwrap_or(0);
        let registers = mode >> 6 == 3;
        let constant = mode & 0xc7 == 5;
        let tail = usize::from(op == 0x3a);
        let aligned_mem = registers
            || (!constant && (mode & 7 == 4) && (rex & 1 == 0))
            || (constant && rip_rodata(code, at + 4, tail, base, 2, 16, rodata));
        return match (op, op2) {
            (0x3a, 0x16) => rex >= 0x48 && !constant,
            (0x3a, 0x22) => {
                rex >= 0x48
                    && (!constant || rip_rodata(code, at + 4, 1, base, 1, 1, rodata))
            }
            (0x38, 0x15 | 0x28 | 0x29 | 0x37) | (0x3a, 0x0d) => aligned_mem,
            _ => false,
        };
    }
    let mode = code.get(at + 2).copied().unwrap_or(0);
    let registers = mode >> 6 == 3;
    let constant = mode & 0xc7 == 5;
    let tail = usize::from(matches!(op, 0x70 | 0x73 | 0xc6));
    let mem8 = !constant || rip_rodata(code, at + 3, tail, base, 1, 1, rodata);
    let mem16_free = !constant || rip_rodata(code, at + 3, tail, base, 2, 1, rodata);
    let mem16_aligned =
        !constant || rip_rodata(code, at + 3, tail, base, 2, 16, rodata);
    let alu16 = registers
        || (!constant && (mode & 7 == 4) && (rex & 1 == 0))
        || (constant && rip_rodata(code, at + 3, tail, base, 2, 16, rodata));
    match before {
        0xf2 => false,
        0xf3 => match op {
            0x6f => mem16_free,
            0x7e => mem8,
            0x7f => !constant,
            _ => false,
        },
        0x66 => match op {
            0x10 => mem16_free,
            0x28 | 0x6f => mem16_aligned,
            0x12 | 0x16 => !registers && mem8,
            0x13 | 0x17 => !registers && !constant,
            0x11 | 0x29 | 0x7f | 0xd6 => !constant,
            // MOVD and MOVQ are read between registers. MOVQ has the
            // forms F3 0F 7E and 66 0F D6 for memory.
            0x6e | 0x7e => registers,
            0x54 | 0x56 | 0x57 | 0x6c | 0x6d | 0xc6 | 0xd4 | 0xdb | 0xeb | 0xef | 0xf4 | 0xfb => {
                alu16
            }
            0x70 => {
                alu16
                    && code
                        .get(at + 2 + x86_modrm_len(code, at + 2))
                        .is_some_and(|i| matches!(i, 0x44 | 0x4e | 0xe4 | 0xee))
            }
            0x73 => registers && matches!((mode >> 3) & 7, 2 | 6),
            _ => false,
        },
        _ => match op {
            0x10 => mem16_free,
            0x28 => mem16_aligned,
            0x12 | 0x16 => mem8,
            0x13 | 0x17 => !registers && !constant,
            0x11 | 0x29 => !constant,
            0x54 | 0x56 | 0x57 => alu16,
            _ => false,
        },
    }
}

/// The same for an instruction with a VEX prefix at `at`.
fn followed_vex(code: &[u8], at: usize, base: u64, rodata: &BTreeSet<u64>) -> bool {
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
    let constant = mode & 0xc7 == 5;
    let tail = usize::from(map == 3 || (map == 1 && matches!(op, 0x70 | 0x73 | 0xc6)));
    let words = if wide { 4 } else { 2 };
    let align = if wide { 32 } else { 16 };
    let mem_vec = !constant || rip_rodata(code, at + p + 2, tail, base, words, 1, rodata);
    let mem_aligned = registers
        || (!wide && !constant)
        || (constant && rip_rodata(code, at + p + 2, tail, base, words, align, rodata));
    let mem8 = !constant || rip_rodata(code, at + p + 2, tail, base, 1, 1, rodata);
    let mem16 = !constant || rip_rodata(code, at + p + 2, tail, base, 2, 1, rodata);
    match (map, op) {
        (1, 0x77) => !wide && pre == 0,
        (1, 0x10 | 0x54 | 0x56 | 0x57) => pre <= 1 && mem_vec,
        (1, 0x11) => pre <= 1 && !constant,
        // The aligned moves. No stack slot is known to be a multiple of 32.
        (1, 0x28) => pre <= 1 && mem_aligned,
        (1, 0x29) => pre <= 1 && !constant && (registers || !wide),
        (1, 0x6f) => (pre == 2 && mem_vec) || (pre == 1 && mem_aligned),
        (1, 0x7f) => !constant && (pre == 2 || (pre == 1 && (registers || !wide))),
        (1, 0x12 | 0x16) => !wide && ((pre == 0 && mem8) || (pre == 1 && !registers && mem8)),
        (1, 0x13 | 0x17) => !wide && pre <= 1 && !registers && !constant,
        (1, 0x6e) => !wide && pre == 1 && registers,
        (1, 0x7e) => !wide && ((pre == 2 && mem8) || (pre == 1 && registers)),
        (1, 0xd6) => !wide && pre == 1 && !constant,
        (1, 0x6c | 0x6d | 0xc6 | 0xd4 | 0xdb | 0xeb | 0xef | 0xf4 | 0xfb) => pre == 1 && mem_vec,
        (1, 0x70) => {
            pre == 1
                && mem_vec
                && code
                    .get(at + p + 1 + x86_modrm_len(code, at + p + 1))
                    .is_some_and(|i| matches!(i, 0x44 | 0x4e | 0xe4 | 0xee))
        }
        (1, 0x73) => pre == 1 && !word && registers && matches!((mode >> 3) & 7, 2 | 6),
        (2, 0x19) => pre == 1 && wide && !word && mem8,
        (2, 0x59) => pre == 1 && !word && mem8,
        (2, 0x28 | 0x29 | 0x37) => pre == 1 && !word && mem_vec,
        (2, 0x45 | 0x47) => pre == 1 && word && (registers || (constant && mem_vec)),
        (3, 0x00 | 0x01) => pre == 1 && wide && word && mem_vec,
        (3, 0x02 | 0x0d | 0x4b) => pre == 1 && !word && mem_vec,
        (3, 0x16) => pre == 1 && !wide && word && !constant,
        (3, 0x22) => pre == 1 && !wide && word && mem8,
        (3, 0x18 | 0x38) => pre == 1 && wide && !word && mem16,
        (3, 0x19 | 0x39) => pre == 1 && wide && !word && !constant,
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
                0x4ee0_8800,
                0x6ee0_8800,
                0x4ee0_9800,
                0x6ee0_9800,
                0x4ee0_a800,
            ],
        )
        || form(0xfff8_fc00, &[0x6f00_e400])
        || form(
            0xffc0_fc00,
            &[
                0x4f40_0400,
                0x6f40_0400,
                0x4f40_1400,
                0x6f40_1400,
                0x4f40_5400,
            ],
        )
        || form(
            0xffe0_fc00,
            &[
                0x4e20_1c00,
                0x4ea0_1c00,
                0x6e20_1c00,
                0x6e60_1c00,
                0x6ea0_1c00,
                0x6ee0_1c00,
                0x4ee0_3400,
                0x4ee0_3c00,
                0x6ee0_3400,
                0x6ee0_3c00,
                0x4ee0_8400,
                0x6ee0_8400,
                0x6ee0_8c00,
                0x4ec0_3800,
                0x4ec0_7800,
                0x6e00_4000,
            ],
        )
}

fn arm_adrp_target(at: u64, w: u32) -> u64 {
    let raw21 = (((w >> 5) & 0x7_ffff) << 2) | ((w >> 29) & 3);
    let signed21 = ((raw21 as i32) << 11) >> 11;
    (at & !0xfff).wrapping_add_signed(i64::from(signed21) * 4096)
}

fn arm_vector_load_words(w: u32) -> Option<(i64, usize)> {
    if w & 0xffc0_0000 == 0x3dc0_0000 {
        Some((i64::from((w >> 10) & 0xfff) * 16, 2))
    } else if w & 0xffc0_0000 == 0xfd40_0000 {
        Some((i64::from((w >> 10) & 0xfff) * 8, 1))
    } else if w & 0xffc0_0000 == 0xad40_0000 {
        let simm7 = (((w >> 15) & 0x7f) as i32) << 25 >> 25;
        Some((i64::from(simm7) * 16, 4))
    } else if w & 0xffff_fc00 == 0x4d40_cc00 {
        Some((0, 1))
    } else if w & 0xffe0_0c00 == 0x3c80_0000 {
        let simm9 = (((w >> 12) & 0x1ff) as i32) << 23 >> 23;
        Some((i64::from(simm9), 2))
    } else if w & 0xffe0_0c00 == 0xfc40_0000 {
        let simm9 = (((w >> 12) & 0x1ff) as i32) << 23 >> 23;
        Some((i64::from(simm9), 1))
    } else {
        None
    }
}

/// Whether the code may use a vector register in a way the reader does
/// not follow.
fn vectors_with_rodata(
    target: TargetSpec,
    base: u64,
    code: &[u8],
    rodata: &BTreeSet<u64>,
) -> bool {
    match target.arch {
        TargetArch::Aarch64 => {
            let mut page_regs: [Option<u64>; 32] = [None; 32];
            code.chunks_exact(4).enumerate().any(|(idx, w)| {
                let w = u32::from_le_bytes([w[0], w[1], w[2], w[3]]);
                let at = base.wrapping_add(4 * idx as u64);
                let vector = w >> 25 & 7 == 7 || (w >> 25 & 5 == 4 && w >> 26 & 1 == 1);
                if w & 0x9f00_0000 == 0x9000_0000 {
                    let rd = (w & 31) as usize;
                    if rd != 31 {
                        page_regs[rd] = Some(arm_adrp_target(at, w));
                    }
                    return false;
                }
                if w & 0xff80_0000 == 0x9100_0000 {
                    let rd = (w & 31) as usize;
                    let rn = ((w >> 5) & 31) as usize;
                    let shift = if (w >> 22) & 1 == 1 { 12 } else { 0 };
                    let imm = u64::from((w >> 10) & 0xfff) << shift;
                    if rd != 31 {
                        page_regs[rd] = page_regs[rn].map(|a| a.wrapping_add(imm));
                    }
                    return false;
                }
                let unfollowed_const = if let Some((off, words)) = arm_vector_load_words(w) {
                    let rn = ((w >> 5) & 31) as usize;
                    if let Some(base_addr) = page_regs[rn] {
                        let addr = base_addr.wrapping_add_signed(off);
                        !(0..words).all(|k| rodata.contains(&addr.wrapping_add(8 * k as u64)))
                    } else {
                        false
                    }
                } else {
                    false
                };
                if !vector {
                    let rd = (w & 31) as usize;
                    if rd < 31
                        && w & 0xfc00_0000 != 0x1400_0000
                        && w & 0xfc00_0000 != 0x9400_0000
                        && w & 0xff00_0000 != 0x5400_0000
                        && w & 0x7e00_0000 != 0x3400_0000
                        && w & 0xff00_001f != 0xeb00_001f
                        && w & 0xff00_001f != 0xab00_001f
                    {
                        page_regs[rd] = None;
                    }
                }
                (vector && !followed_word(w)) || unfollowed_const || w >> 25 & 15 == 2
            })
        }
        TargetArch::X86_64 => {
            let modrm_len = |m_at: usize| x86_modrm_len(code, m_at);
            let vex_len = |at: usize| -> usize {
                let short = code[at] == 0xc5;
                let p = if short { 2 } else { 3 };
                let map = if short { 1 } else { code[at + 1] & 31 };
                let op = code.get(at + p).copied().unwrap_or(0);
                if map == 1 && op == 0x77 {
                    p + 1
                } else {
                    let tail =
                        usize::from(map == 3 || (map == 1 && matches!(op, 0x70 | 0x73 | 0xc6)));
                    p + 1 + modrm_len(at + p + 1) + tail
                }
            };
            let mut i = 0;
            while i < code.len() {
                match code[i..] {
                    [0x0f, op @ (0x38 | 0x3a), ..] if has_66_before_0f(code, i) => {
                        if !followed(code, i, base, rodata) {
                            return true;
                        }
                        i += 3 + modrm_len(i + 3) + usize::from(op == 0x3a);
                    }
                    [0x0f, op, ..] if wide(op) => {
                        if !followed(code, i, base, rodata) {
                            return true;
                        }
                        i += 2 + modrm_len(i + 2) + usize::from(matches!(op, 0x70 | 0x73 | 0xc6));
                    }
                    [0xc5, _, op, ..] if wide(op) => {
                        if !followed_vex(code, i, base, rodata) {
                            return true;
                        }
                        i += vex_len(i);
                    }
                    [0xc4, map, _, op, ..] => {
                        let check = match map & 31 {
                            1 => wide(op),
                            2 => !matches!(op, 0xf2 | 0xf3 | 0xf5..=0xf7),
                            3 => op != 0xf0,
                            _ => false,
                        };
                        if check {
                            if !followed_vex(code, i, base, rodata) {
                                return true;
                            }
                            i += vex_len(i);
                        } else {
                            i += 1;
                        }
                    }
                    [0x62, map, rest, ..]
                        if matches!(map & 15, 1..=3 | 5 | 6) && rest & 4 == 4 =>
                    {
                        return true;
                    }
                    [0x0f, 0x40..=0x4f | 0x90..=0x9f | 0xaf | 0xb6 | 0xb7, ..] => {
                        i += 2 + modrm_len(i + 2);
                    }
                    [0x83 | 0xc1, ..] => {
                        i += 1 + modrm_len(i + 1) + 1;
                    }
                    [0x81 | 0xc7, ..] => {
                        i += 1 + modrm_len(i + 1) + 4;
                    }
                    [0x01 | 0x03 | 0x09 | 0x0b | 0x21 | 0x23 | 0x29 | 0x2b | 0x31 | 0x33
                    | 0x39 | 0x3b | 0x63 | 0x89 | 0x8b | 0x8d | 0xd1, ..] => {
                        i += 1 + modrm_len(i + 1);
                    }
                    _ => i += 1,
                }
            }
            false
        }
        TargetArch::Wasm32 => false,
    }
}

#[cfg(test)]
fn vectors(target: TargetSpec, code: &[u8]) -> bool {
    vectors_with_rodata(target, 0, code, &BTreeSet::new())
}

/// Collect immutable read-only 8-byte words referenced by RIP-relative
/// or ADRP-based constant addressing in `(base, code)`.
fn collect_rodata(
    target: TargetSpec,
    full_bytes: &[u8],
    base: u64,
    code: &[u8],
    rodata: &mut BTreeMap<u64, (u64, [u8; 8])>,
) -> Result<(), String> {
    let mut record_span = |addr: u64, count: usize| -> Result<(), String> {
        for k in 0..count {
            let a = addr.wrapping_add(8 * k as u64);
            if rodata.contains_key(&a) {
                continue;
            }
            if let Some(found) = native_window::readonly_word(target, full_bytes, a)? {
                rodata.insert(a, found);
            } else {
                break;
            }
        }
        Ok(())
    };
    match target.arch {
        TargetArch::X86_64 => {
            for p in 0..code.len().saturating_sub(4) {
                if code[p] & 0xc7 != 0x05 {
                    continue;
                }
                let mut tails = Vec::new();
                if p >= 1
                    && matches!(
                        code[p - 1],
                        0x8d | 0x8b | 0x63 | 0x03 | 0x2b | 0x23 | 0x0b | 0x33 | 0x3b
                    )
                {
                    tails.push(0usize);
                }
                if p >= 1 && matches!(code[p - 1], 0x83 | 0xc1) {
                    tails.push(1);
                }
                if p >= 1 && code[p - 1] == 0x81 {
                    tails.push(4);
                }
                if p >= 2 && code[p - 2] == 0x0f {
                    let op = code[p - 1];
                    tails.push(usize::from(matches!(op, 0x70 | 0x73 | 0xc6)));
                }
                if p >= 3 && code[p - 3] == 0x0f && matches!(code[p - 2], 0x38 | 0x3a) {
                    tails.push(usize::from(code[p - 2] == 0x3a));
                }
                if p >= 3 && code[p - 3] == 0xc5 {
                    let op = code[p - 1];
                    tails.push(usize::from(matches!(op, 0x70 | 0x73 | 0xc6)));
                }
                if p >= 4 && code[p - 4] == 0xc4 {
                    let map = code[p - 3] & 31;
                    let op = code[p - 1];
                    tails.push(usize::from(
                        map == 3 || (map == 1 && matches!(op, 0x70 | 0x73 | 0xc6)),
                    ));
                }
                let disp =
                    i32::from_le_bytes([code[p + 1], code[p + 2], code[p + 3], code[p + 4]]);
                for tail in tails {
                    if p + 5 + tail > code.len() {
                        continue;
                    }
                    let addr = base
                        .wrapping_add((p + 5 + tail) as u64)
                        .wrapping_add_signed(i64::from(disp));
                    record_span(addr, 8)?;
                }
            }
        }
        TargetArch::Aarch64 => {
            let mut page_regs: [Option<u64>; 32] = [None; 32];
            for (idx, chunk) in code.chunks_exact(4).enumerate() {
                let w = u32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]);
                let at = base.wrapping_add(4 * idx as u64);
                if w & 0x9f00_0000 == 0x9000_0000 {
                    let rd = (w & 31) as usize;
                    if rd != 31 {
                        page_regs[rd] = Some(arm_adrp_target(at, w));
                    }
                    continue;
                }
                if w & 0xff80_0000 == 0x9100_0000 {
                    let rd = (w & 31) as usize;
                    let rn = ((w >> 5) & 31) as usize;
                    let shift = if (w >> 22) & 1 == 1 { 12 } else { 0 };
                    let imm = u64::from((w >> 10) & 0xfff) << shift;
                    let next_addr = page_regs[rn].map(|a| a.wrapping_add(imm));
                    if rd != 31 {
                        page_regs[rd] = next_addr;
                    }
                    if let Some(addr) = next_addr {
                        record_span(addr, 8)?;
                    }
                    continue;
                }
                if let Some((off, words)) = arm_vector_load_words(w) {
                    let rn = ((w >> 5) & 31) as usize;
                    if let Some(base_addr) = page_regs[rn] {
                        record_span(base_addr.wrapping_add_signed(off), words.max(4))?;
                    }
                    continue;
                }
                // Scalar loads from an ADRP base.
                if w & 0x3fc0_0000 == 0x3940_0000 || w & 0xffc0_0000 == 0xb980_0000 {
                    let rn = ((w >> 5) & 31) as usize;
                    let scale = (w >> 30) & 3;
                    let off = u64::from((w >> 10) & 0xfff) << scale;
                    if let Some(base_addr) = page_regs[rn] {
                        record_span(base_addr.wrapping_add(off), 2)?;
                    }
                }
                let vector = w >> 25 & 7 == 7 || (w >> 25 & 5 == 4 && w >> 26 & 1 == 1);
                if !vector {
                    let rd = (w & 31) as usize;
                    if rd < 31
                        && w & 0xfc00_0000 != 0x1400_0000
                        && w & 0xfc00_0000 != 0x9400_0000
                        && w & 0xff00_0000 != 0x5400_0000
                        && w & 0x7e00_0000 != 0x3400_0000
                        && w & 0xff00_001f != 0xeb00_001f
                        && w & 0xff00_001f != 0xab00_001f
                    {
                        page_regs[rd] = None;
                    }
                }
            }
        }
        TargetArch::Wasm32 => {}
    }
    Ok(())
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

#[cfg(test)]
fn calls_out(
    target: TargetSpec,
    address: u64,
    code: &[u8],
    runtime: &BTreeMap<String, u64>,
    text: &[std::ops::Range<u64>],
) -> bool {
    let mut used = BTreeMap::new();
    let mut ancestors = BTreeSet::from([address]);
    !walk_calls(
        target,
        address,
        code,
        runtime,
        &BTreeMap::new(),
        text,
        0,
        &mut ancestors,
        &mut used,
    )
}

/// Check that every branch or call in `(address, code)` stays within the
/// window, calls a quiet runtime routine, or directly calls an intra-image
/// private model function within `MAX_HELPER_DEPTH` with no cycles.
fn walk_calls<'a>(
    target: TargetSpec,
    address: u64,
    code: &[u8],
    runtime: &BTreeMap<String, u64>,
    candidates: &BTreeMap<u64, (usize, String, Window<'a>)>,
    text: &[std::ops::Range<u64>],
    depth: usize,
    ancestors: &mut BTreeSet<u64>,
    used_helpers: &mut BTreeMap<u64, (usize, String, Window<'a>)>,
) -> bool {
    let own = address..address + code.len() as u64;
    let is_runtime = |to: u64| runtime.values().any(|r| *r == to);
    match target.arch {
        TargetArch::Aarch64 => {
            for (i, w) in code.chunks_exact(4).enumerate() {
                let w = u32::from_le_bytes([w[0], w[1], w[2], w[3]]);
                if w & 0xffdf_fc1f == 0xd61f_0000 {
                    return false;
                }
                if w & 0x7c00_0000 == 0x1400_0000 {
                    let is_call = (w >> 31) & 1 == 1;
                    let near = i64::from((w << 6) as i32 >> 6) * 4;
                    let at = address + 4 * i as u64;
                    let to = at.wrapping_add_signed(near);
                    if own.contains(&to) || is_runtime(to) {
                        continue;
                    }
                    if is_call && depth < MAX_HELPER_DEPTH && !ancestors.contains(&to) {
                        if let Some((fid, hname, hw)) = candidates.get(&to) {
                            ancestors.insert(to);
                            let ok = walk_calls(
                                target,
                                hw.address,
                                hw.bytes,
                                runtime,
                                candidates,
                                text,
                                depth + 1,
                                ancestors,
                                used_helpers,
                            );
                            ancestors.remove(&to);
                            if !ok {
                                return false;
                            }
                            used_helpers.entry(to).or_insert_with(|| {
                                (
                                    *fid,
                                    hname.clone(),
                                    Window {
                                        address: hw.address,
                                        offset: hw.offset,
                                        bytes: hw.bytes,
                                    },
                                )
                            });
                            continue;
                        }
                    }
                    return false;
                }
            }
            true
        }
        TargetArch::X86_64 => {
            let mut plain = code.to_vec();
            for i in 0..code.len().saturating_sub(4) {
                let w = &code[i..i + 5];
                if !matches!(w[0], 0xe8 | 0xe9) {
                    continue;
                }
                let is_call = w[0] == 0xe8;
                let near = i32::from_le_bytes([w[1], w[2], w[3], w[4]]);
                let next = address + i as u64 + 5;
                let to = next.wrapping_add_signed(near.into());
                if is_runtime(to) {
                    if is_call {
                        plain[i + 1..i + 5].fill(0);
                    }
                    continue;
                }
                if own.contains(&to) || !text.iter().any(|r| r.contains(&to)) {
                    continue;
                }
                if is_call && depth < MAX_HELPER_DEPTH && !ancestors.contains(&to) {
                    if let Some((fid, hname, hw)) = candidates.get(&to) {
                        ancestors.insert(to);
                        let ok = walk_calls(
                            target,
                            hw.address,
                            hw.bytes,
                            runtime,
                            candidates,
                            text,
                            depth + 1,
                            ancestors,
                            used_helpers,
                        );
                        ancestors.remove(&to);
                        if !ok {
                            return false;
                        }
                        used_helpers.entry(to).or_insert_with(|| {
                            (
                                *fid,
                                hname.clone(),
                                Window {
                                    address: hw.address,
                                    offset: hw.offset,
                                    bytes: hw.bytes,
                                },
                            )
                        });
                        plain[i + 1..i + 5].fill(0);
                        continue;
                    }
                }
                return false;
            }
            if plain.windows(2).any(|w| w[0] == 0xff && indirect(w[1])) {
                return false;
            }
            true
        }
        TargetArch::Wasm32 => true,
    }
}

pub(super) fn emit(
    functions: &[usize],
    model: &ApplicationModel,
    target: TargetSpec,
    bytes: &[u8],
    text: &mut String,
) -> Result<(Vec<serde_json::Value>, BTreeSet<usize>), String> {
    if target.arch == TargetArch::Wasm32 {
        return Ok((wasm::emit(functions, model, bytes, text), BTreeSet::new()));
    }
    let Some((read, _, stack, registers)) = scratch_reader(target) else {
        return Ok((Vec::new(), BTreeSet::new()));
    };
    let follow = read.replace("read", "follow");
    let mut runtime = BTreeMap::new();
    for name in RUNTIME {
        if native_window::defined(target, bytes, name, true)? {
            runtime.insert(name.to_owned(), window(target, bytes, name, true)?.address);
        }
    }
    let mut candidates = BTreeMap::new();
    for (fid, f) in model.entities.functions.iter().enumerate() {
        if f.kind != FunctionKind::Free {
            continue;
        }
        if native_window::defined(target, bytes, &f.name, false)? {
            let hw = window_size(target, bytes, &f.name, false, LIMIT)?;
            if (hw.bytes.len() as u64) < LIMIT {
                candidates.insert(hw.address, (fid, f.name.clone(), hw));
            }
        }
    }
    let text_ranges = native_window::code(target, bytes)?;
    let quiet = lean_list(&runtime.values().collect::<Vec<_>>());
    let mut rows = Vec::new();
    let mut linked_ids = BTreeSet::new();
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
        let mut used_helpers = BTreeMap::new();
        let mut ancestors = BTreeSet::from([w.address]);
        if !walk_calls(
            target,
            w.address,
            w.bytes,
            &runtime,
            &candidates,
            &text_ranges,
            0,
            &mut ancestors,
            &mut used_helpers,
        ) {
            rows.push(buffer_reports::unlinked(
                id,
                name,
                "the entry may call a function that has no role here",
            ));
            continue;
        }
        let mut allowed_calls: BTreeSet<u64> = runtime.values().copied().collect();
        allowed_calls.extend(used_helpers.keys().copied());
        let plain = uncalled(target, w.address, w.bytes, &allowed_calls);
        let mut rodata = BTreeMap::new();
        collect_rodata(target, bytes, w.address, &plain, &mut rodata)?;
        let mut helper_plains = Vec::new();
        for (_, (_, _, hw)) in &used_helpers {
            let hp = uncalled(target, hw.address, hw.bytes, &allowed_calls);
            collect_rodata(target, bytes, hw.address, &hp, &mut rodata)?;
            helper_plains.push((hw.address, hp));
        }
        let rodata_addrs: BTreeSet<u64> = rodata.keys().copied().collect();
        if vectors_with_rodata(target, w.address, &plain, &rodata_addrs)
            || helper_plains
                .iter()
                .any(|(ha, hp)| vectors_with_rodata(target, *ha, hp, &rodata_addrs))
        {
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
            text.push_str("\nset_option maxRecDepth 16384\n");
        }
        let regs = lean_list(&registers[..ports]);
        if rodata.is_empty() && used_helpers.is_empty() {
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
        } else {
            let rodata_lean = rodata
                .iter()
                .map(|(addr, (_, raw))| format!("({addr}, {})", u64::from_le_bytes(*raw)))
                .collect::<Vec<_>>()
                .join(", ");
            let helpers_lean = used_helpers
                .iter()
                .map(|(addr, (_, _, hw))| format!("({addr}, {})", lean_list(hw.bytes)))
                .collect::<Vec<_>>()
                .join(", ");
            writeln!(
                text,
                "
def array_rodata_{id} : List (Int × Nat) := [{rodata_lean}]
def array_helpers_{id} : List (Int × List Nat) := [{helpers_lean}]
def array_window_{id} : List Nat := {code}
/-- What the linked entry of `{name}` does, as its instructions give it. -/
def array_tree_{id} : HaleTrace.Tree :=
  HaleTrace.{follow}Ext {address} [] {quiet} array_rodata_{id} array_helpers_{id} array_window_{id}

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
        }
        let rodata_json: Vec<serde_json::Value> = rodata
            .iter()
            .map(|(addr, (off, raw))| {
                json!({
                    "address": addr,
                    "offset": off,
                    "bytes": raw.as_slice()
                })
            })
            .collect();
        let helpers_json: Vec<serde_json::Value> = used_helpers
            .values()
            .map(|(fid, hname, hw)| {
                json!({
                    "function": fid,
                    "symbol": hname,
                    "address": hw.address,
                    "offset": hw.offset,
                    "window": hw.bytes.len() as u64
                })
            })
            .collect();
        linked_ids.insert(id);
        rows.push(buffer_reports::linked_ext(
            id,
            name,
            &registers[..ports],
            &runtime,
            [w.address, w.offset, w.bytes.len() as u64],
            &rodata_json,
            &helpers_json,
        ));
    }
    Ok((rows, linked_ids))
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
        // pmulld; movq xmm0,[rdi], movd xmm0,[rdi] and movq [rdi],xmm0
        // in the forms that are read between registers alone;
        // movdqa of an unbacked constant; pshufd by halves of a word;
        // vmovdqa ymm of memory; vpaddd ymm; vpand of an unbacked constant;
        // vpmulld, map 2; vperm2i128, map 3; vmovdqu64 zmm.
        for code in [
            &[0x66, 0x0f, 0x38, 0x40, 0xc1, 0xc3][..],
            &[0x66, 0x48, 0x0f, 0x6e, 0x07, 0xc3],
            &[0x66, 0x0f, 0x6e, 0x07, 0xc3],
            &[0x66, 0x48, 0x0f, 0x7e, 0x07, 0xc3],
            &[0x66, 0x0f, 0x6f, 0x0d, 0xdf, 0x9a, 0xeb, 0xff, 0xc3],
            &[0x66, 0x0f, 0x70, 0xc1, 0xf5, 0xc3],
            &[0xc5, 0xfd, 0x6f, 0x04, 0x24, 0xc3],
            &[0xc5, 0xfd, 0xfe, 0xc1, 0xc3],
            &[0xc5, 0xfd, 0xdb, 0x05, 0x10, 0, 0, 0, 0xc3],
            &[0xc4, 0xe2, 0x7d, 0x40, 0xc1, 0xc3],
            &[0xc4, 0xe3, 0x7d, 0x46, 0xc1, 0x01, 0xc3],
            &[0x62, 0xf1, 0xfe, 0x48, 0x6f, 0x06, 0xc3],
        ] {
            assert!(x86(code), "{code:x?}");
        }
        // movdqu; movups to [r15]; movq xmm0,[rdi] and movq [rdi],xmm0 in
        // the forms for memory; movq r14,xmm0; pshufd by words; pmuludq;
        // psrlq; pextrq; pinsrq; andn; shlx; rorx; add rsp,16 with pop rbx;
        // mov r13,rax with a load; imul; cmovl; vmovdqu ymm with vzeroupper;
        // vpaddq ymm; vpmuldq ymm; vpsrlvq ymm; vpcmpgtq ymm; vblendvpd ymm;
        // vpextrq; vpbroadcastq ymm; vextracti128; vmovq rax,xmm0.
        for code in [
            &[0xf3, 0x0f, 0x6f, 0x06, 0xc3][..],
            &[0x41, 0x0f, 0x11, 0x07, 0xc3],
            &[0xf3, 0x0f, 0x7e, 0x07, 0xc3],
            &[0x66, 0x0f, 0xd6, 0x07, 0xc3],
            &[0x66, 0x49, 0x0f, 0x7e, 0xc6, 0xc3],
            &[0x66, 0x0f, 0x70, 0xc1, 0xee, 0xc3],
            &[0x66, 0x0f, 0xf4, 0xcd, 0xc3],
            &[0x66, 0x0f, 0x73, 0xd0, 0x04, 0xc3],
            &[0x66, 0x48, 0x0f, 0x3a, 0x16, 0xc0, 0x01, 0xc3],
            &[0x66, 0x48, 0x0f, 0x3a, 0x22, 0xc0, 0x01, 0xc3],
            &[0xc4, 0xe2, 0xf8, 0xf2, 0xc6, 0xc3],
            &[0xc4, 0xe2, 0xf9, 0xf7, 0xc6, 0xc3],
            &[0xc4, 0xe3, 0xfb, 0xf0, 0xc6, 0x07, 0xc3],
            &[0x48, 0x83, 0xc4, 0x10, 0x5b, 0xc3],
            &[0x41, 0x83, 0xc4, 0x02, 0x41, 0xc1, 0xec, 0x02, 0xc3],
            &[0x49, 0x89, 0xc5, 0x48, 0x8b, 0x07, 0xc3],
            &[0x48, 0x0f, 0xaf, 0xc6, 0x48, 0x0f, 0x4c, 0xc6, 0xc3],
            &[
                0xc5, 0xfe, 0x6f, 0x06, 0xc5, 0xfe, 0x7f, 0x02, 0xc5, 0xf8, 0x77, 0xc3,
            ],
            &[0xc5, 0xfd, 0xd4, 0xc1, 0xc3],
            &[0xc4, 0xe2, 0x7d, 0x28, 0xc1, 0xc3],
            &[0xc4, 0xe2, 0xfd, 0x45, 0xc1, 0xc3],
            &[0xc4, 0xe2, 0x7d, 0x37, 0xc1, 0xc3],
            &[0xc4, 0xe3, 0x75, 0x4b, 0xc2, 0x30, 0xc3],
            &[0xc4, 0xe3, 0xf9, 0x16, 0xc0, 0x01, 0xc3],
            &[0xc4, 0xe2, 0x7d, 0x59, 0xc0, 0xc3],
            &[0xc4, 0xe3, 0x7d, 0x39, 0xc1, 0x01, 0xc3],
            &[0xc4, 0xe1, 0xf9, 0x7e, 0xc0, 0xc3],
        ] {
            assert!(!x86(code), "{code:x?}");
        }
        // A call whose displacement reads as punpcklbw is no vector
        // instruction where an allowed call target is what it reaches.
        let linux = TargetSpec::parse("x86_64-unknown-linux-gnu").unwrap();
        let call = [0xe8, 0x0f, 0x63, 0x03, 0x00, 0xc3];
        let reach = |to| BTreeSet::from([to]);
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
        // ldr q0,[x1]; add v0.2d,v0.2d,v1.2d; ushr v0.2d,v0.2d,#4;
        // cmgt v0.2d,v0.2d,v1.2d; bsl v0.16b,v1.16b,v2.16b;
        // movi v0.2d,#0xff; ldr x0,[x1]; add x0,x0,x1; ret.
        let read = [
            0x3dc0_0020,
            0x4ee1_8400,
            0x6f7c_0400,
            0x4ee1_3400,
            0x6e62_1c20,
            0x6f00_e420,
            0xf940_0020,
            0x8b01_0000,
            0xd65f_03c0,
        ];
        assert!(!read.into_iter().any(arm));
        // adrp x8 with ldr q0,[x8] (unbacked constant vs backed rodata), and with ldr q0,[x1].
        let after_page = |load: u32, backed: bool| {
            let code: Vec<u8> = [0xb000_0008u32, load]
                .iter()
                .flat_map(|w| w.to_le_bytes())
                .collect();
            let rodata = if backed {
                BTreeSet::from([0x1000, 0x1008])
            } else {
                BTreeSet::new()
            };
            vectors_with_rodata(
                TargetSpec::parse("aarch64-apple-darwin").unwrap(),
                0,
                &code,
                &rodata,
            )
        };
        assert!(
            after_page(0x3dc0_0100, false)
                && !after_page(0x3dc0_0100, true)
                && !after_page(0x3dc0_0020, false)
        );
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
