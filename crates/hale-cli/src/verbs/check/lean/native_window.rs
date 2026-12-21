//! Bind a symbol to a single executable, non-writable mapping.
//! The loader and the native object reader are trusted.
use hale_types::target::{TargetArch, TargetOs, TargetSpec};
use object::{Object, ObjectSection, ObjectSegment, ObjectSymbol};

pub(crate) struct Window<'a> {
    pub(crate) address: u64,
    pub(crate) offset: u64,
    pub(crate) bytes: &'a [u8],
}

pub(crate) fn window_size<'a>(
    target: TargetSpec,
    bytes: &'a [u8],
    name: &str,
    public: bool,
    limit: u64,
) -> Result<Window<'a>, String> {
    let file =
        object::File::parse(bytes).map_err(|e| format!("cannot read native artifact: {e}"))?;
    let arch = match target.arch {
        TargetArch::Aarch64 => object::Architecture::Aarch64,
        TargetArch::X86_64 => object::Architecture::X86_64,
        _ => return Err("unknown native entry ABI".into()),
    };
    let (format, symbol) = match target.os {
        TargetOs::MacOs => (object::BinaryFormat::MachO, format!("_{name}")),
        TargetOs::Linux => (object::BinaryFormat::Elf, name.to_owned()),
        _ => return Err("unsupported native object format".into()),
    };
    if file.format() != format
        || file.architecture() != arch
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
    let mut matches = file.symbols().filter(|s| {
        s.name().ok() == Some(&symbol)
            && s.is_definition()
            && s.kind() == object::SymbolKind::Text
            && (if public { s.is_global() } else { s.is_local() })
    });
    let entry = matches
        .next()
        .ok_or_else(|| format!("missing function `{symbol}` (need an unstripped linked file)"))?;
    if matches.next().is_some() {
        return Err(format!("ambiguous function `{symbol}`"));
    }
    let address = entry.address();
    if target.arch == TargetArch::Aarch64 && address % 4 != 0 {
        return Err("unaligned ARM64 entry".into());
    }
    let section = file
        .section_by_index(entry.section_index().ok_or("no text section")?)
        .map_err(|e| e.to_string())?;
    if section.kind() != object::SectionKind::Text {
        return Err("symbol outside text".into());
    }
    let offset_in_section = address
        .checked_sub(section.address())
        .ok_or("entry before text")?;
    let remaining = section
        .size()
        .checked_sub(offset_in_section)
        .ok_or("entry outside text")?;
    // Mach-O has no symbol size. Never run through a second named entry.
    let next = file
        .symbols()
        .filter(|s| s.section_index() == entry.section_index() && s.address() > address)
        .map(|s| s.address() - address)
        .min()
        .unwrap_or(remaining);
    let size = if entry.size() == 0 {
        remaining
    } else {
        entry.size()
    }
    .min(remaining)
    .min(next)
    .min(limit);
    if size == 0 {
        return Err("empty entry".into());
    }
    let (start, filesize) = section.file_range().ok_or("text has no file range")?;
    if offset_in_section
        .checked_add(size)
        .is_none_or(|n| n > filesize)
    {
        return Err("non-file-backed entry".into());
    }
    let offset = start
        .checked_add(offset_in_section)
        .ok_or("invalid entry offset")?;
    let data = section
        .data_range(address, size)
        .map_err(|e| e.to_string())?
        .ok_or("truncated entry")?;
    let mut mappings = 0;
    for segment in file.segments() {
        if let Some(mapped) = segment
            .data_range(address, size)
            .map_err(|e| e.to_string())?
        {
            let exec = match segment.flags() {
                object::SegmentFlags::Elf { p_flags } => p_flags & 3 == 1,
                object::SegmentFlags::MachO { initprot, .. } => initprot & 6 == 4,
                _ => false,
            };
            let mapped_offset = address
                .checked_sub(segment.address())
                .and_then(|d| segment.file_range().0.checked_add(d));
            if !exec || mapped_offset != Some(offset) || mapped != data {
                return Err("entry does not match the executable, non-writable mapping".into());
            }
            mappings += 1;
        }
    }
    if mappings != 1 {
        return Err("expected one executable mapping for the entry".into());
    }
    Ok(Window {
        address,
        offset,
        bytes: data,
    })
}
