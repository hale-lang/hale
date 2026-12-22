//! Map selected native imports to their linked call targets. Used by
//! command and allocator proofs. The native loader and object parser
//! are trusted to preserve these mappings.
use super::*;

pub(super) fn resolve(
    imported: fn(&str) -> Option<&'static str>,
    file: &object::File<'_>,
    bytes: &[u8],
) -> Result<BTreeMap<u64, String>, String> {
    let mut calls = BTreeMap::new();
    let err = |e: object::Error| e.to_string();
    match file {
        object::File::MachO64(m) => {
            let e = m.endian();
            let stubs = m.section_by_name("__stubs").ok_or("missing stubs")?;
            let first = stubs.macho_section().reserved1.get(e) as usize;
            let stride = stubs.macho_section().reserved2.get(e) as u64;
            if stride != 12 || stubs.size() > bytes.len() as u64 {
                return Err("unexpected ARM64 stub layout".into());
            }
            let mut cmds = m.macho_load_commands().map_err(err)?;
            while let Some(cmd) = cmds.next().map_err(err)? {
                let Some(table) = cmd.dysymtab().map_err(err)? else {
                    continue;
                };
                let start = table.indirectsymoff.get(e) as usize;
                let count = table.nindirectsyms.get(e) as usize;
                for i in 0..stubs.size() / stride {
                    let index = first + i as usize;
                    if index >= count {
                        return Err("invalid indirect symbol".into());
                    }
                    let p = start + index * 4;
                    let raw = bytes.get(p..p + 4).ok_or("truncated indirect table")?;
                    let n = u32::from_le_bytes(raw.try_into().unwrap());
                    let sym = file
                        .symbol_by_index(object::SymbolIndex(n as usize))
                        .map_err(err)?;
                    if let Some(role) = sym
                        .name()
                        .ok()
                        .and_then(|s| s.strip_prefix('_'))
                        .and_then(imported)
                    {
                        calls.insert(stubs.address() + i * stride, role.to_owned());
                    }
                }
            }
        }
        object::File::Elf64(_) => {
            let dynsyms = file
                .dynamic_symbols()
                .filter_map(|s| Some((s.index().0, imported(s.name().ok()?)?)))
                .collect::<BTreeMap<_, _>>();
            let rel = file
                .section_by_name(".rela.plt")
                .ok_or("missing PLT relocations")?;
            let mut slots = BTreeMap::new();
            for entry in rel.data().map_err(err)?.chunks_exact(24) {
                let info = u64::from_le_bytes(entry[8..16].try_into().unwrap());
                if info as u32 == object::elf::R_X86_64_JUMP_SLOT {
                    if let Some(&role) = dynsyms.get(&((info >> 32) as usize)) {
                        slots.insert(u64::from_le_bytes(entry[..8].try_into().unwrap()), role);
                    }
                }
            }
            let plt = file.section_by_name(".plt").ok_or("missing PLT")?;
            for (i, stub) in plt.data().map_err(err)?.chunks_exact(16).enumerate() {
                if stub.starts_with(&[0xff, 0x25]) {
                    let addr = plt.address() + i as u64 * 16;
                    let disp = i32::from_le_bytes(stub[2..6].try_into().unwrap());
                    let slot = (addr + 6).wrapping_add_signed(disp as i64);
                    if let Some(&role) = slots.get(&slot) {
                        calls.insert(addr, role.to_owned());
                    }
                }
            }
        }
        _ => return Err("unsupported command ABI".into()),
    }
    Ok(calls)
}
