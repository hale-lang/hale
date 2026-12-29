//! x86-64 support for recursive native spine workers: six extra words
//! (four in SysV argument registers plus two above the entry return
//! address) and verified read-only ELF `.rodata` slices for PIC relative
//! jump tables formed inside the worker or its deep copier.
use crate::verbs::lean_evidence::lean_list;
use hale_types::target::{TargetArch, TargetOs, TargetSpec};
use object::{Object, ObjectSection, ObjectSegment};
use serde_json::json;
use std::collections::BTreeSet;
use std::fmt::Write;

pub(super) const WORDS: usize = 6;
pub(super) const TABLE_LIMIT: u64 = 256;

pub(super) const ARITH: &str =
    include_str!("../../../../../../../../../../lean/Verification/NativeArithX86.lean");
pub(super) const SPINE: &str =
    include_str!("../../../../../../../../../../lean/Verification/NativeSpineX86.lean");

fn number(bytes: &[u8]) -> String {
    let mut s = String::from("0x0");
    for b in bytes.iter().rev() {
        write!(s, "{b:02x}").unwrap();
    }
    s
}

/// Read an immutable byte slice starting at `address` (up to `TABLE_LIMIT`
/// bytes within its non-writable section) from a 64-bit Linux x86-64 ELF
/// artifact with no overlapping relocations and a unique read-only `PT_LOAD`
/// mapping.
pub(super) fn readonly_slice<'a>(
    target: TargetSpec,
    bytes: &'a [u8],
    address: u64,
) -> Result<Option<(u64, &'a [u8])>, String> {
    if target.arch != TargetArch::X86_64 || target.os != TargetOs::Linux {
        return Ok(None);
    }
    let file =
        object::File::parse(bytes).map_err(|e| format!("cannot read native artifact: {e}"))?;
    if file.format() != object::BinaryFormat::Elf
        || file.architecture() != object::Architecture::X86_64
        || !file.is_little_endian()
        || !file.is_64()
        || !matches!(
            file.kind(),
            object::ObjectKind::Executable | object::ObjectKind::Dynamic
        )
    {
        return Err(format!(
            "artifact does not match the effective target {}",
            target.triple
        ));
    }
    let Some(section) = file
        .sections()
        .find(|s| address >= s.address() && address < s.address().saturating_add(s.size()))
    else {
        return Ok(None);
    };
    if matches!(
        section.kind(),
        object::SectionKind::Data
            | object::SectionKind::UninitializedData
            | object::SectionKind::Tls
            | object::SectionKind::UninitializedTls
            | object::SectionKind::ReadOnlyDataWithRel
    ) {
        return Ok(None);
    }
    if let object::SectionFlags::Elf { sh_flags } = section.flags() {
        // SHF_WRITE == 0x1, SHF_ALLOC == 0x2.
        if sh_flags & 1 != 0 || sh_flags & 2 == 0 {
            return Ok(None);
        }
    }
    let offset_in_sec = address - section.address();
    let len = (section.size() - offset_in_sec).min(TABLE_LIMIT);
    if len < 4 {
        return Ok(None);
    }
    let Some(end) = address.checked_add(len) else {
        return Ok(None);
    };
    let overlaps = |rel_addr: u64| rel_addr < end && rel_addr.saturating_add(8) > address;
    if let Some(mut dyn_rels) = file.dynamic_relocations() {
        if dyn_rels.any(|(rel_addr, _)| overlaps(rel_addr)) {
            return Ok(None);
        }
    }
    for sec in file.sections() {
        let base = sec.address();
        if sec
            .relocations()
            .any(|(off, _)| overlaps(base.wrapping_add(off)))
        {
            return Ok(None);
        }
    }
    let Some((sec_start, sec_filesize)) = section.file_range() else {
        return Ok(None);
    };
    if offset_in_sec.checked_add(len).is_none_or(|n| n > sec_filesize) {
        return Ok(None);
    }
    let Some(offset) = sec_start.checked_add(offset_in_sec) else {
        return Ok(None);
    };
    let Some(data) = section.data_range(address, len).map_err(|e| e.to_string())? else {
        return Ok(None);
    };
    let mut mappings = 0;
    for segment in file.segments() {
        if let Some(mapped) = segment.data_range(address, len).map_err(|e| e.to_string())? {
            let readonly = match segment.flags() {
                // ELF: PF_W == 2, PF_R == 4.
                object::SegmentFlags::Elf { p_flags } => p_flags & 2 == 0 && p_flags & 4 != 0,
                _ => false,
            };
            let mapped_offset = address
                .checked_sub(segment.address())
                .and_then(|d| segment.file_range().0.checked_add(d));
            if !readonly || mapped_offset != Some(offset) || mapped != data {
                return Ok(None);
            }
            mappings += 1;
        }
    }
    if mappings != 1 {
        return Ok(None);
    }
    Ok(Some((offset, data)))
}

/// Extract verified immutable `.rodata` slices for every RIP-relative
/// `LEA` address formed inside `windows` (the x86-64 worker and copier).
pub(super) fn tables(
    target: TargetSpec,
    bytes: &[u8],
    windows: &[(u64, &[u8])],
) -> Result<(String, Vec<serde_json::Value>), String> {
    let mut formed = BTreeSet::new();
    for &(base, code) in windows {
        for (i, b) in code.windows(7).enumerate() {
            if (0x48..=0x4f).contains(&b[0]) && b[1] == 0x8d && (b[2] & 0xc7) == 5 {
                let d = i32::from_le_bytes(b[3..7].try_into().unwrap());
                formed.insert((base + i as u64 + 7).wrapping_add_signed(i64::from(d)));
            }
        }
    }
    let mut lean_rows = Vec::new();
    let mut json_rows = Vec::new();
    for addr in formed {
        let Some((offset, slice)) = readonly_slice(target, bytes, addr)? else {
            continue;
        };
        lean_rows.push(format!("({addr}, {}, {})", slice.len(), number(slice)));
        json_rows.push(json!({
            "address": addr,
            "offset": offset,
            "window": slice.len(),
        }));
    }
    Ok((lean_list(&lean_rows), json_rows))
}

#[cfg(test)]
mod tests {
    use super::super::machine;
    use hale_types::proof::structural::spine::Machine;
    use std::collections::BTreeSet;

    fn sample_machine(inserts: &[(u64, u32)]) -> Machine {
        Machine {
            worker: 0,
            control: 0,
            choices: Vec::new(),
            forwarded: 1,
            inserts: inserts.iter().copied().collect(),
            initial: vec![0, 0],
            phases: Vec::new(),
            helpers: BTreeSet::new(),
            shifts: BTreeSet::new(),
        }
    }

    #[test]
    fn target_specific_native_transition_rules_exclude_x86_lemmas_on_arm64() {
        let arm = machine::native(true);
        let x86 = machine::native(false);
        assert_eq!(arm.rules(), machine::NATIVE.rules());
        assert!(!arm.rules().contains("HaleNative.Arith.X86."));
        assert!(arm.rules().contains("HaleNative.Arith.header31"));
        for rule in [
            "HaleNative.Arith.notShr8Low",
            "HaleNative.Arith.header31",
            "HaleNative.Arith.X86.div31Right",
            "HaleNative.Arith.X86.div31Left",
            "HaleNative.Arith.X86.header31Shl",
        ] {
            assert!(x86.rules().contains(rule), "missing {rule}");
        }

        let plain = sample_machine(&[]);
        assert_eq!(machine::WASM.arithmetic(&plain), ", BitVec.shiftLeft_eq_mul_twoPow");
        assert_eq!(arm.arithmetic(&plain), ", BitVec.shiftLeft_eq_mul_twoPow");
        assert_eq!(x86.arithmetic(&plain), ", BitVec.shiftLeft_eq_mul_twoPow");

        let narrow = sample_machine(&[(3, 2)]);
        let wasm_narrow = machine::WASM.arithmetic(&narrow);
        assert!(wasm_narrow.contains("joinLow _ _ (4#64) (3#64) 2"));
        assert!(!wasm_narrow.contains("joinLowShl"));
        assert!(!wasm_narrow.contains("HaleNative.Arith.X86."));

        let arm_narrow = arm.arithmetic(&narrow);
        assert!(arm_narrow.contains("joinLowShl _ _ (3#64) 2"));
        assert!(arm_narrow.contains("shlMasked _"));
        assert!(!arm_narrow.contains("HaleNative.Arith.X86."));

        let x86_narrow = x86.arithmetic(&narrow);
        for rule in [
            "HaleNative.Arith.X86.doubleShl1",
            "HaleNative.Arith.X86.doubleShl2",
            "HaleNative.Arith.X86.doubleShl3",
            "joinLowShl _ _ (3#64) 2",
            "HaleNative.Arith.X86.maskLow32 _ (3#64)",
            "HaleNative.Arith.X86.mask32BeforeLow _ (3#64)",
            "HaleNative.Arith.X86.orDisjointShlLeft _ _ (3#64) 2",
            "HaleNative.Arith.X86.orDisjointShlRight _ _ (3#64) 2",
            "HaleNative.Arith.X86.xorDisjointShlRight _ _ (3#64) 2",
        ] {
            assert!(x86_narrow.contains(rule), "missing {rule} in {x86_narrow}");
        }

        let wide = sample_machine(&[(0x1_0000_0001, 33)]);
        let x86_wide = x86.arithmetic(&wide);
        assert!(!x86_wide.contains("maskLow32"));
        assert!(!x86_wide.contains("mask32BeforeLow"));
        assert!(x86_wide.contains("HaleNative.Arith.X86.orDisjointShlLeft _ _ (4294967297#64) 33"));
    }
}
