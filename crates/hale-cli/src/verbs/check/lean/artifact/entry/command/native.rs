//! Trusted image projection for native commands. Use import records for
//! libc and defined text symbols for the statically linked runtime. The
//! command evaluator must reach each operation at its actual address.
use super::*;

const CPU: &str = include_str!("../../../../../../../../../lean/Verification/NativeCommand.lean");
const ARM: &str = include_str!("../../../../../../../../../lean/Verification/ArmCommand.lean");
const SYS: &str = include_str!("../../../../../../../../../lean/Verification/SysCommand.lean");

fn imported(name: &str) -> Option<&'static str> {
    match name {
        "printf" => Some("print"),
        "getenv" => Some("getenv"),
        _ => None,
    }
}

fn imports(file: &object::File<'_>, bytes: &[u8]) -> Result<BTreeMap<u64, String>, String> {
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

pub(super) fn encode(
    c: &Command,
    offsets: &[Vec<usize>],
    target: TargetSpec,
    bytes: &[u8],
    text: &mut String,
) -> Result<String, String> {
    let arm = match (target.arch, target.os) {
        (TargetArch::Aarch64, TargetOs::MacOs) => true,
        (TargetArch::X86_64, TargetOs::Linux) => false,
        _ => return Err("unsupported command ABI".into()),
    };
    let main = window_size(target, bytes, "main", true, 4096)?;
    let file = object::File::parse(bytes).map_err(|e| e.to_string())?;
    let mut calls = imports(&file, bytes)?;
    let mut roles = symbols(c);
    roles.insert("lotus_bus_load_config".into(), "configure".into());
    for name in [
        "lotus_io_init",
        "lotus_obs_exec_digest_set",
        "lotus_obs_model_hash_set",
        "lotus_obs_model_id",
        "lotus_obs_entity_id_digest_set",
        "lotus_obs_eager_init",
        "lotus_drain_signals_install",
        "lotus_tree_drain_raise",
        "lotus_bus_ingress_quiesce",
        "lotus_shm_readers_stop",
        "lotus_tree_drain_end",
    ] {
        roles.insert(name.into(), "quiet".into());
    }
    let mut guards = BTreeSet::new();
    let mut globals = BTreeSet::new();
    for s in file.symbols().filter(|s| s.section_index().is_some()) {
        let Ok(name) = s.name() else { continue };
        let name = if arm {
            name.strip_prefix('_').unwrap_or(name)
        } else {
            name
        };
        let a = s.address();
        if s.kind() == object::SymbolKind::Text {
            if let Some(r) = roles.get(name) {
                calls.insert(a, r.clone());
            }
            continue;
        }
        match name {
            "lotus_obs_live" => {
                guards.insert((a, 4));
            }
            "lotus_reclaim_records_live"
            | "lotus_run_tickets_live"
            | "lotus_owner_domain_count" => {
                guards.insert((a, 8));
            }
            "lotus.arena.global" | "lotus.bus_queue.global" | "lotus.main.self" => {
                globals.insert(a);
            }
            "_MergedGlobals" if arm => {
                let section = file
                    .section_by_index(s.section_index().unwrap())
                    .map_err(|e| e.to_string())?;
                if section.kind() == object::SectionKind::UninitializedData {
                    globals.extend([a, a + 8, a + 16]);
                }
            }
            _ => (),
        }
    }
    let services = calls
        .into_iter()
        .map(|(a, r)| format!("({a},.{r})"))
        .collect::<Vec<_>>();
    let guards = guards
        .into_iter()
        .map(|(a, n)| format!("({a},{n})"))
        .collect::<Vec<_>>();
    let fmt = session::literal_addresses(bytes, b"%lld\n\0")?;
    let mut constants = Vec::new();
    if arm {
        // The initial runtime header is loaded as one vector.
        let header = [0u64.to_le_bytes(), 2u64.to_le_bytes()].concat();
        for section in file.sections().filter(|s| {
            matches!(s.name().ok(), Some("__literal16" | "__const"))
                && s.segment_name().ok().flatten() == Some("__TEXT")
        }) {
            for (i, v) in section
                .data()
                .map_err(|e| e.to_string())?
                .chunks_exact(16)
                .enumerate()
            {
                if v == header {
                    constants.push(section.address() + 16 * i as u64);
                }
            }
        }
    }
    text.push_str(CPU);
    text.push_str(if arm { ARM } else { SYS });
    write!(
        text,
        "\ndef commandImage : HaleCommand.Image := ⟨{},{},0x01",
        main.address,
        main.bytes.len()
    )
    .unwrap();
    for b in main.bytes.iter().rev() {
        write!(text, "{b:02x}").unwrap();
    }
    writeln!(
        text,
        ",\n  {},{}, {}, {}, {}, {}, {}, {}⟩",
        lean_list(&services),
        lean_list(&guards),
        json!(globals),
        json!(fmt),
        json!(constants),
        tls_slot(target, bytes, "lotus_wait_frame")?,
        tls_slot(target, bytes, "lotus_domain_now")?,
        json!(offsets)
    )
    .unwrap();
    Ok(format!(
        "HaleCommand.{} commandImage",
        if arm { "arm" } else { "sys" }
    ))
}
