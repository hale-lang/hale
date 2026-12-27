//! Audit x86-64 read-only jump-table slices attached to native recursive
//! spine entries, both without the linked file (forbidding unrecorded
//! tables) and against the supplied ELF binary's non-writable segments.
use super::Value;
use crate::verbs::lean_evidence::lean_list;
use hale_types::target::{TargetArch, TargetOs, TargetSpec};
use object::{Object, ObjectSection, ObjectSegment};
use std::fmt::Write;

const TABLE_LIMIT: u64 = 256;

fn number(bytes: &[u8]) -> String {
    let mut s = String::from("0x0");
    for b in bytes.iter().rev() {
        write!(s, "{b:02x}").unwrap();
    }
    s
}

fn readonly_slice<'a>(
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

/// Validate `entry["tables"]` shape during manifest audit and enforce
/// `entry.tables = []` whenever the manifest records no tables.
pub(super) fn check_entry(
    arm: bool,
    entry: &Value,
    ns: &str,
    tests: &mut String,
) -> Result<(), String> {
    let Some(raw) = entry.get("tables") else {
        writeln!(tests, "example : {ns}.entry.tables = [] := rfl").unwrap();
        return Ok(());
    };
    if arm {
        return Err("unexpected x86 jump-table slices on ARM64 recursive entry".into());
    }
    let rows = raw
        .as_array()
        .filter(|a| !a.is_empty())
        .ok_or("invalid recursive jump-table slices")?;
    let mut prev = None;
    let mut bounds = Vec::new();
    for r in rows {
        if r.as_object().is_none_or(|o| o.len() != 3) {
            return Err("invalid recursive jump-table row".into());
        }
        let addr = r["address"]
            .as_u64()
            .ok_or("missing recursive jump-table address")?;
        let _off = r["offset"]
            .as_u64()
            .ok_or("missing recursive jump-table offset")?;
        let win = r["window"]
            .as_u64()
            .ok_or("missing recursive jump-table window")?;
        if !(4..=TABLE_LIMIT).contains(&win) || prev.is_some_and(|p| addr <= p) {
            return Err("invalid recursive jump-table bounds".into());
        }
        bounds.push(format!("({addr}, {win})"));
        prev = Some(addr);
    }
    writeln!(
        tests,
        "example : ({ns}.entry.tables.map fun (a, sz, _) => (a, sz)) = {} := rfl",
        lean_list(&bounds)
    )
    .unwrap();
    Ok(())
}

/// Re-extract each recorded jump-table slice from the supplied ELF binary
/// and assert definitional equality against `{ns}.entry.tables`.
pub(super) fn check_input(
    entry: &Value,
    arm: bool,
    spec: TargetSpec,
    bytes: &[u8],
    ns: &str,
    check: &mut String,
) -> Result<(), String> {
    let Some(raw) = entry.get("tables") else {
        writeln!(check, "example : {ns}.entry.tables = [] := rfl").unwrap();
        return Ok(());
    };
    if arm {
        return Err("unexpected x86 jump-table slices on ARM64 recursive entry".into());
    }
    let rows = raw
        .as_array()
        .filter(|a| !a.is_empty())
        .ok_or("invalid recursive jump-table slices")?;
    let mut lean_rows = Vec::new();
    for r in rows {
        let addr = r["address"]
            .as_u64()
            .ok_or("missing recursive jump-table address")?;
        let off = r["offset"]
            .as_u64()
            .ok_or("missing recursive jump-table offset")?;
        let win = r["window"]
            .as_u64()
            .ok_or("missing recursive jump-table window")?;
        let Some((actual_off, slice)) = readonly_slice(spec, bytes, addr)? else {
            return Err("linked recursive table does not match the manifest".into());
        };
        if actual_off != off || (slice.len() as u64) != win {
            return Err("linked recursive table does not match the manifest".into());
        }
        lean_rows.push(format!("({addr}, {}, {})", slice.len(), number(slice)));
    }
    writeln!(
        check,
        "example : {ns}.entry.tables = {} := rfl",
        lean_list(&lean_rows)
    )
    .unwrap();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn jump_table_manifest_checks_reject_arm_and_malformed_rows() {
        let mut out = String::new();
        check_entry(true, &json!({}), "NativeMap0_1", &mut out).unwrap();
        assert!(out.contains("NativeMap0_1.entry.tables = [] := rfl"));

        let valid = json!({
            "tables": [
                {"address": 0x1005034u64, "offset": 0x5034u64, "window": 256u64},
                {"address": 0x100508cu64, "offset": 0x508cu64, "window": 256u64},
            ]
        });
        let mut x86_out = String::new();
        check_entry(false, &valid, "NativeMap2_24", &mut x86_out).unwrap();
        assert!(
            x86_out.contains("(NativeMap2_24.entry.tables.map fun (a, sz, _) => (a, sz)) = [(16797748, 256), (16797836, 256)] := rfl"),
            "{x86_out}"
        );
        assert!(check_entry(true, &valid, "NativeMap2_24", &mut String::new()).is_err());

        for bad in [
            json!({"tables": []}),
            json!({"tables": [{"address": 0x1005034u64, "offset": 0x5034u64, "window": 2u64}]}),
            json!({"tables": [{"address": 0x1005034u64, "offset": 0x5034u64, "window": 512u64}]}),
            json!({"tables": [
                {"address": 0x100508cu64, "offset": 0x508cu64, "window": 64u64},
                {"address": 0x1005034u64, "offset": 0x5034u64, "window": 64u64},
            ]}),
            json!({"tables": [{"address": 0x1005034u64, "offset": 0x5034u64, "window": 64u64, "extra": 1}]}),
        ] {
            assert!(
                check_entry(false, &bad, "NativeMap2_24", &mut String::new()).is_err(),
                "expected refusal for {bad}"
            );
        }
    }
}
