//! Standalone runtime evidence for the private reservation path.
//! Every byte in the proof comes from the supplied executable.
#[path = "native_window.rs"]
mod native_window;

use hale_types::target::TargetSpec;
use serde_json::json;
use std::io::Read;
use std::path::Path;
use std::process::Command;

const LIMIT: u64 = 128 * 1024 * 1024;
const SYMBOL: &str = "lotus_arena_alloc_nolock";
const PIN: &str = include_str!("../../../../../../lean/HaleCore/lean-toolchain");
const SEMANTICS: &str = concat!(
    include_str!("../../../../../../lean/Verification/Spans.lean"),
    "\n",
    include_str!("../../../../../../lean/Verification/Arena.lean"),
    "\n",
    include_str!("../../../../../../lean/Verification/Machine.lean"),
    "\n",
    include_str!("../../../../../../lean/Verification/ArenaMachine.lean"),
    "\n",
    include_str!("../../../../../../lean/Verification/ArmReservation.lean"),
);
const PROOF: &str = include_str!("../../../../../../lean/Verification/Reservation.lean");

fn digest(bytes: &[u8]) -> String {
    openssl::sha::sha256(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// Check an ordinary linked runtime independently of application claims.
/// Failed attempts leave their input for diagnosis and no checked manifest.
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
        object::FileKind::MachO64 => ("aarch64-apple-darwin", "Arm.abi", "AAPCS64"),
        _ => return Err("expected ELF64 or Mach-O64".into()),
    };
    let target = TargetSpec::parse(triple)?;
    let code = native_window::window_size(target, &image, SYMBOL, false, 512)?;
    let sha = digest(&image);
    let source = format!(
        "-- SHA-256 of the linked input: {sha}\n{SEMANTICS}\ndef linkedABI := HaleMachine.{abi}\ndef decodedCore : List Nat := {:?}\n\n{PROOF}",
        code.bytes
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
        return Err("arena reservation proof refused".into());
    }
    let manifest = json!({
        "target": target.triple, "sha256": sha, "symbol": SYMBOL,
        "address": code.address, "offset": code.offset, "window": code.bytes.len(),
        "source_sha256": digest(source.as_bytes()), "toolchain": PIN.trim(),
        "evidence": "instruction-semantics",
        "roots": ["arena_exit", "arena_fast_path", "arena_reservation"],
        "requires": ["trusted native symbol and executable mapping", convention, "admitted instruction semantics",
            "defined word loads and a disjoint live stack", "exclusive arena access and a valid head for reservation refinement"],
        "open": ["continuation after a miss", "provider", "locking", "caller preconditions"],
        "whole_program": false
    });
    std::fs::write(
        dir.join("MANIFEST.json"),
        serde_json::to_vec_pretty(&manifest)?,
    )?;
    Ok(())
}
