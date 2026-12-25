//! Trusted image projection for native commands. Use import records for
//! libc and defined text symbols for the statically linked runtime. The
//! command evaluator must reach each operation at its actual address.
use super::*;

pub(super) const CPU: &str = include_str!("../../../../../../../../../lean/Verification/NativeCommand.lean");
const ARM: &str = include_str!("../../../../../../../../../lean/Verification/ArmCommand.lean");
const SYS: &str = include_str!("../../../../../../../../../lean/Verification/SysCommand.lean");

pub(super) fn machine(text: &mut String, target: TargetSpec) {
    text.push_str(CPU);
    text.push_str(if target.arch == TargetArch::Aarch64 {
        ARM
    } else {
        SYS
    });
}

pub(super) fn imported(name: &str) -> Option<&'static str> {
    match name {
        "printf" => Some("print"),
        "puts" => Some("putLine"),
        "getenv" => Some("getenv"),
        _ => None,
    }
}

pub(super) fn encode(
    mut roles: BTreeMap<String, String>,
    formats: &[u64],
    layout: &str,
    window: u64,
    target: TargetSpec,
    bytes: &[u8],
    text: &mut String,
) -> Result<String, String> {
    let arm = match (target.arch, target.os) {
        (TargetArch::Aarch64, TargetOs::MacOs) => true,
        (TargetArch::X86_64, TargetOs::Linux) => false,
        _ => return Err("unsupported command ABI".into()),
    };
    let main = window_size(target, bytes, "main", true, window)?;
    let file = object::File::parse(bytes).map_err(|e| e.to_string())?;
    let mut calls = imports::resolve(imported, &file, bytes)?;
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
            | "lotus_owner_domain_count"
            // The word a loop tests before it goes round again.
            | "lotus_process_draining_flag" => {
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
    let wait = tls_slot(target, bytes, "lotus_wait_frame")?;
    let domain = tls_slot(target, bytes, "lotus_domain_now")?;
    // ARM uses TLV descriptor addresses. Linux uses 32-bit displacements.
    // A store to the wait frame must never change the assumed quiet domain.
    if wait.abs_diff(domain) < 8 || (arm && wait.min(domain) < 1 << 32) {
        return Err("unsupported command TLS slots".into());
    }
    writeln!(
        text,
        ",\n  {},{}, {}, {}, {}, {}, {}, {}⟩",
        lean_list(&services),
        lean_list(&guards),
        json!(globals),
        json!(formats),
        json!(constants),
        wait,
        domain,
        layout
    )
    .unwrap();
    if arm {
        return Ok("HaleCommand.arm commandImage".into());
    }
    let offsets = command_tls_offsets(&file, wait, domain)?
        .into_iter()
        .map(|(slot, word)| format!("({slot},{word})"))
        .collect::<Vec<_>>();
    Ok(format!(
        "HaleCommand.sys commandImage {}",
        lean_list(&offsets)
    ))
}

/// Mapped readable and never writable.
pub(super) fn immutable(segment: &object::Segment<'_, '_>) -> bool {
    match segment.flags() {
        object::SegmentFlags::Elf { p_flags } => p_flags & 6 == 4,
        object::SegmentFlags::MachO { initprot, .. } => initprot & 3 == 1,
        _ => false,
    }
}

/// Every address of `literal` in an immutable mapped segment. The command
/// replay accepts a format or input pointer only at one of these.
pub(in super::super) fn literal_addresses(
    bytes: &[u8],
    literal: &[u8],
) -> Result<Vec<u64>, String> {
    let file = object::File::parse(bytes).map_err(|e| e.to_string())?;
    let mut addresses = vec![];
    for segment in file.segments() {
        if !immutable(&segment) {
            continue;
        }
        let data = segment.data().map_err(|e| e.to_string())?;
        for (i, w) in data.windows(literal.len()).enumerate() {
            if w == literal {
                addresses.push(
                    segment
                        .address()
                        .checked_add(i as u64)
                        .ok_or("unmapped literal")?,
                );
                if addresses.len() > 128 {
                    return Err("ambiguous literal data".into());
                }
            }
        }
    }
    Ok(addresses)
}
