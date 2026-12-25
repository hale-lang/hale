//! Bind a symbol to a single executable, non-writable mapping.
//! The loader and the native object reader are trusted.
use hale_types::target::{TargetArch, TargetOs, TargetSpec};
use object::{Object, ObjectSection, ObjectSegment, ObjectSymbol};

pub(crate) struct Window<'a> {
    pub(crate) address: u64,
    pub(crate) offset: u64,
    pub(crate) bytes: &'a [u8],
}

/// The file read as an object of the target, and the name the target
/// gives the symbol. A file that is not a linked artifact of this
/// target is an error here, before any symbol is looked for.
fn artifact<'a>(
    target: TargetSpec,
    bytes: &'a [u8],
    name: &str,
) -> Result<(object::File<'a>, String), String> {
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
    Ok((file, symbol))
}

/// The address ranges of the artifact's code.
#[allow(dead_code)]
pub(crate) fn code(target: TargetSpec, bytes: &[u8]) -> Result<Vec<std::ops::Range<u64>>, String> {
    let (file, _) = artifact(target, bytes, "")?;
    Ok(file
        .sections()
        .filter(|s| s.kind() == object::SectionKind::Text)
        .map(|s| s.address()..s.address() + s.size())
        .collect())
}

/// The function's definitions in the artifact: text symbols of that
/// name with the asked visibility.
fn definitions<'a, 'f>(
    file: &'f object::File<'a>,
    symbol: &'f str,
    public: bool,
) -> impl Iterator<Item = object::Symbol<'a, 'f>> {
    file.symbols().filter(move |s| {
        s.name().ok() == Some(symbol)
            && s.is_definition()
            && s.kind() == object::SymbolKind::Text
            && (if public { s.is_global() } else { s.is_local() })
    })
}

/// Whether the artifact defines the function. The file is held to the
/// target first, so a file that is not an artifact of this target is
/// an error and not an absent function, and so is a function defined
/// twice.
#[allow(dead_code)]
pub(crate) fn defined(
    target: TargetSpec,
    bytes: &[u8],
    name: &str,
    public: bool,
) -> Result<bool, String> {
    let (file, symbol) = artifact(target, bytes, name)?;
    let mut matches = definitions(&file, &symbol, public);
    if matches.next().is_none() {
        return Ok(false);
    }
    if matches.next().is_some() {
        return Err(format!("ambiguous function `{symbol}`"));
    }
    Ok(true)
}

pub(crate) fn window_size<'a>(
    target: TargetSpec,
    bytes: &'a [u8],
    name: &str,
    public: bool,
    limit: u64,
) -> Result<Window<'a>, String> {
    let (file, symbol) = artifact(target, bytes, name)?;
    let mut matches = definitions(&file, &symbol, public);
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

/// The name of the private function defined at exactly `address`, as
/// the source names it.
#[allow(dead_code)]
pub(crate) fn symbol_at(target: TargetSpec, bytes: &[u8], address: u64) -> Option<String> {
    let (file, _) = artifact(target, bytes, "").ok()?;
    let mut names = file.symbols().filter(|s| {
        s.address() == address
            && s.is_definition()
            && s.kind() == object::SymbolKind::Text
            && s.is_local()
    });
    let name = names.next()?.name().ok()?.to_owned();
    if names.next().is_some() {
        return None;
    }
    Some(match target.os {
        TargetOs::MacOs => name.strip_prefix('_')?.to_owned(),
        _ => name,
    })
}

/// The code of several private functions as one window: from the start
/// of the first to the end of the last, with everything between them,
/// and the address of each. They have to lie in one piece of code no
/// longer than `limit`, in the executable, non-writable mapping. Each
/// function is held to the checks of `window_size` by itself first.
#[allow(dead_code)]
pub(crate) fn span<'a>(
    target: TargetSpec,
    bytes: &'a [u8],
    names: &[&str],
    limit: u64,
) -> Result<(Window<'a>, Vec<u64>), String> {
    let mut parts = Vec::new();
    for name in names {
        let w = window_size(target, bytes, name, false, limit)?;
        parts.push((w.address, w.offset, w.bytes.len() as u64));
    }
    let low = parts.iter().map(|p| p.0).min().ok_or("no function")?;
    let high = parts.iter().map(|p| p.0 + p.2).max().ok_or("no function")?;
    let size = high - low;
    if size > limit {
        return Err("the functions are too far apart to read as one piece of code".into());
    }
    // The lowest function's place in the file is the window's, and the
    // window has to be the file's bytes from there on: every function
    // sits at its own offset inside it.
    let first = parts.iter().find(|p| p.0 == low).ok_or("no function")?;
    let offset = first.1;
    let end = offset.checked_add(size).ok_or("invalid window")?;
    let data = bytes
        .get(offset as usize..end as usize)
        .ok_or("truncated window")?;
    for (address, at, length) in &parts {
        if at.checked_sub(offset) != Some(address - low)
            || data
                .get((address - low) as usize..(address - low + length) as usize)
                .is_none()
        {
            return Err("the functions are not one piece of the file".into());
        }
    }
    let (file, _) = artifact(target, bytes, "")?;
    let mut mappings = 0;
    for segment in file.segments() {
        if let Some(mapped) = segment.data_range(low, size).map_err(|e| e.to_string())? {
            let exec = match segment.flags() {
                object::SegmentFlags::Elf { p_flags } => p_flags & 3 == 1,
                object::SegmentFlags::MachO { initprot, .. } => initprot & 6 == 4,
                _ => false,
            };
            let mapped_offset = low
                .checked_sub(segment.address())
                .and_then(|d| segment.file_range().0.checked_add(d));
            if !exec || mapped_offset != Some(offset) || mapped != data {
                return Err("window does not match the executable, non-writable mapping".into());
            }
            mappings += 1;
        }
    }
    if mappings != 1 {
        return Err("expected one executable mapping for the window".into());
    }
    Ok((
        Window {
            address: low,
            offset,
            bytes: data,
        },
        parts.iter().map(|p| p.0).collect(),
    ))
}

/// Read an immutable 8-byte word at `address` from a file-backed,
/// non-writable loadable segment with no overlapping relocation.
#[allow(dead_code)]
pub(crate) fn readonly_word(
    target: TargetSpec,
    bytes: &[u8],
    address: u64,
) -> Result<Option<(u64, [u8; 8])>, String> {
    let (file, _) = artifact(target, bytes, "")?;
    let Some(end) = address.checked_add(8) else {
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
    let Some(section) = file.sections().find(|s| {
        address >= s.address()
            && address
                .checked_sub(s.address())
                .and_then(|d| d.checked_add(8))
                .is_some_and(|lim| lim <= s.size())
    }) else {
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
    let Some((sec_start, sec_filesize)) = section.file_range() else {
        return Ok(None);
    };
    let offset_in_sec = address - section.address();
    if offset_in_sec.checked_add(8).is_none_or(|n| n > sec_filesize) {
        return Ok(None);
    }
    let Some(offset) = sec_start.checked_add(offset_in_sec) else {
        return Ok(None);
    };
    let Some(data) = section.data_range(address, 8).map_err(|e| e.to_string())? else {
        return Ok(None);
    };
    let Ok(word): Result<[u8; 8], _> = data.try_into() else {
        return Ok(None);
    };
    let mut mappings = 0;
    for segment in file.segments() {
        if let Some(mapped) = segment.data_range(address, 8).map_err(|e| e.to_string())? {
            let readonly = match segment.flags() {
                // ELF: PF_W == 2, PF_R == 4.
                object::SegmentFlags::Elf { p_flags } => p_flags & 2 == 0 && p_flags & 4 != 0,
                // Mach-O: VM_PROT_READ == 1, VM_PROT_WRITE == 2.
                object::SegmentFlags::MachO {
                    initprot, maxprot, ..
                } => initprot & 2 == 0 && maxprot & 2 == 0 && initprot & 1 != 0,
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
    Ok(Some((offset, word)))
}
