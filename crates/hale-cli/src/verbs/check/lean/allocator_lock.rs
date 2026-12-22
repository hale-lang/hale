//! Check the calls made by the ordinary allocator wrapper.
#[path = "artifact/entry/imports.rs"]
mod imports;
#[path = "native_window.rs"]
mod native_window;

use hale_types::target::TargetSpec;
use object::{Object, ObjectSection, ObjectSymbol};
use serde_json::json;
use std::collections::BTreeMap;
use std::io::Read;
use std::path::Path;
use std::process::Command;

const LIMIT: u64 = 128 * 1024 * 1024;
const PUBLIC: &str = "lotus_arena_alloc";
const CORE: &str = "lotus_arena_alloc_nolock";
const LOCK: &str = "pthread_mutex_lock";
const UNLOCK: &str = "pthread_mutex_unlock";
const PIN: &str = include_str!("../../../../../../lean/HaleCore/lean-toolchain");
const SEMANTICS: &str = concat!(
    include_str!("../../../../../../lean/Verification/Machine.lean"),
    "\n",
    include_str!("../../../../../../lean/Verification/ArmReservation.lean"),
    "\n",
    include_str!("../../../../../../lean/Verification/Lock.lean"),
);
const PROOF: &str = include_str!("../../../../../../lean/Verification/LockProof.lean");

fn digest(bytes: &[u8]) -> String {
    openssl::sha::sha256(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn imported(name: &str) -> Option<&'static str> {
    match name {
        LOCK => Some(LOCK),
        UNLOCK => Some(UNLOCK),
        _ => None,
    }
}

/// Bind both calls and the private tail destination to this executable.
/// Keep the source on refusal, but publish a manifest only after replay.
pub fn check(path: &Path, dir: &Path) -> Result<(), Box<dyn std::error::Error>> {
    let mut image = Vec::new();
    std::fs::File::open(path)?
        .take(LIMIT + 1)
        .read_to_end(&mut image)?;
    if image.len() as u64 > LIMIT {
        return Err("executable exceeds the 128 MiB native profile".into());
    }
    let (triple, abi, convention) = match object::FileKind::parse(image.as_slice())? {
        object::FileKind::Elf64 => ("x86_64-unknown-linux-gnu", "sysV", "System V AMD64"),
        object::FileKind::MachO64 => ("aarch64-apple-darwin", "darwin", "AAPCS64"),
        _ => return Err("expected ELF64 or Mach-O64".into()),
    };
    let target = TargetSpec::parse(triple)?;
    let code = native_window::window_size(target, &image, PUBLIC, true, 512)?;
    let core = native_window::window_size(target, &image, CORE, false, 512)?.address;
    let file = object::File::parse(image.as_slice())?;
    let imports = imports::resolve(imported, &file, &image)?;
    let unique = |symbol: &str| {
        let mut it = imports.iter().filter(|(_, name)| name.as_str() == symbol);
        match (it.next(), it.next()) {
            (Some((&pc, _)), None) => Ok(pc),
            _ => Err(format!("missing or ambiguous import {symbol}")),
        }
    };
    let lock = unique(LOCK)?;
    let unlock = unique(UNLOCK)?;
    let mut addresses = [lock, unlock, core, code.address];
    addresses.sort_unstable();
    if addresses.windows(2).any(|p| p[0] == p[1]) {
        return Err("aliased allocator or mutex symbols".into());
    }
    let sha = digest(&image);
    let source = format!(
        "-- SHA-256 of the linked input: {sha}\n{SEMANTICS}\ndef lockABI := HaleLock.{abi}\ndef wrapper : HaleLock.Image := ⟨{}, {core}, {lock}, {unlock}, {:?}⟩\n\n{PROOF}",
        code.address, code.bytes
    );
    std::fs::create_dir(dir)?;
    std::fs::write(dir.join("lean-toolchain"), PIN)?;
    std::fs::write(dir.join("Artifact.lean"), &source)?;
    let status = Command::new("lean")
        .args([
            "-DwarningAsError=true",
            "-o",
            "Artifact.olean",
            "Artifact.lean",
        ])
        .current_dir(dir)
        .status()?;
    if !status.success() {
        return Err("allocator lock proof refused".into());
    }
    let manifest = json!({
        "target": target.triple, "sha256": sha, "symbol": PUBLIC,
        "address": code.address, "offset": code.offset, "window": code.bytes.len(),
        "targets": {(CORE):core, (LOCK):lock, (UNLOCK):unlock},
        "source_sha256": digest(source.as_bytes()), "toolchain": PIN.trim(),
        "evidence": "instruction-semantics", "roots": ["allocator_lock"],
        "requires": ["trusted native symbol, import and executable mappings", convention,
            "admitted instruction semantics", "defined loads and disjoint private stack",
            "stable arena sharing flag", "returning calls that preserve the ABI"],
        "open": ["mutex implementation and success", "private core behavior", "failure continuation after unlock",
            "caller preconditions", "concurrent scheduling"],
        "whole_program": false
    });
    std::fs::write(
        dir.join("MANIFEST.json"),
        serde_json::to_vec_pretty(&manifest)?,
    )?;
    Ok(())
}
