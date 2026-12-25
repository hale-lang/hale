//! A sampled command on a native target. The source proof is the one a
//! Wasm32 package has. The linked `main` is read by the native
//! rendering reader: the code outside a cell on numbers, a cell once
//! with its draws as inputs. What the reader is told about the image
//! (the draw routine's address, the first instruction of a cell) is
//! found here and checked there by what the code does, so a wrong
//! answer here only makes the reading fail.
use super::*;
use crate::verbs::lean_evidence::sampling::RenderInputs;

const RASTER: &str = include_str!("../../../../../../../../../lean/Verification/Raster.lean");
// The numerical contract of a cell and the rounding it is stated with,
// and the floating-point forms the native reader reads into it.
const ROUNDING: &str =
    include_str!("../../../../../../../../../lean/Verification/Rounding.lean");
const NUMERIC: &str =
    include_str!("../../../../../../../../../lean/Verification/RasterNumeric.lean");
const FLOAT: &str =
    include_str!("../../../../../../../../../lean/Verification/NativeRasterFloat.lean");
const RASTER_FLOAT: &str =
    include_str!("../../../../../../../../../lean/Verification/RasterFloat.lean");
const READER: &str =
    include_str!("../../../../../../../../../lean/Verification/NativeRaster.lean");
const ARM: &str =
    include_str!("../../../../../../../../../lean/Verification/NativeRasterArm.lean");
const SYS: &str =
    include_str!("../../../../../../../../../lean/Verification/NativeRasterSys.lean");
const WINDOW: u64 = 16 * 1024;

/// A direct call or a branch in `main`: where it is, and where it goes.
pub(super) fn transfers(main: &Window<'_>, arm: bool) -> (Vec<(u64, u64)>, Vec<(u64, u64)>) {
    let mut calls = Vec::new();
    let mut branches = Vec::new();
    let b = main.bytes;
    if arm {
        for (i, w) in b.chunks_exact(4).enumerate() {
            let w = u32::from_le_bytes([w[0], w[1], w[2], w[3]]);
            let at = main.address + 4 * i as u64;
            let far = |bits: u32, lo: u32| {
                let v = i64::from(w >> lo & ((1 << bits) - 1));
                let v = v << (64 - bits) >> (64 - bits);
                at.wrapping_add((4 * v) as u64)
            };
            if w >> 26 == 0b10_0101 {
                calls.push((at, far(26, 0)));
            } else if w >> 26 == 0b00_0101 {
                branches.push((at, far(26, 0)));
            } else if w & 0xff00_0010 == 0x5400_0000 || w & 0x7e00_0000 == 0x3400_0000 {
                branches.push((at, far(19, 5)));
            } else if w & 0x7e00_0000 == 0x3600_0000 {
                branches.push((at, far(14, 5)));
            }
        }
    } else {
        // A scan of the bytes: it can take the middle of an instruction
        // for a jump. The reading decides.
        for i in 0..b.len() {
            let at = main.address + i as u64;
            let rel32 = |j: usize| {
                b.get(j..j + 4)
                    .map(|d| i64::from(i32::from_le_bytes([d[0], d[1], d[2], d[3]])))
            };
            match b[i] {
                0xe8 => {
                    if let Some(d) = rel32(i + 1) {
                        calls.push((at, (at + 5).wrapping_add(d as u64)));
                    }
                }
                0xe9 => {
                    if let Some(d) = rel32(i + 1) {
                        branches.push((at, (at + 5).wrapping_add(d as u64)));
                    }
                }
                0xeb | 0x70..=0x7f => {
                    if let Some(d) = b.get(i + 1) {
                        branches.push((at, (at + 2).wrapping_add(i64::from(*d as i8) as u64)));
                    }
                }
                0x0f if b.get(i + 1).is_some_and(|x| (0x80..0x90).contains(x)) => {
                    if let Some(d) = rel32(i + 2) {
                        branches.push((at, (at + 6).wrapping_add(d as u64)));
                    }
                }
                _ => (),
            }
        }
    }
    (calls, branches)
}

/// The first instruction of a cell, as an offset in `main`: the target
/// of the shortest backward branch whose span holds a draw and a print.
fn cell_entry(main: &Window<'_>, arm: bool, draw: u64, print: &[u64]) -> Result<u64, String> {
    let (calls, branches) = transfers(main, arm);
    let inside = |lo: u64, hi: u64, targets: &dyn Fn(u64) -> bool| {
        calls
            .iter()
            .any(|(at, to)| lo <= *at && *at <= hi && targets(*to))
    };
    branches
        .iter()
        .filter(|(at, to)| to < at && *to >= main.address)
        .filter(|(at, to)| {
            inside(*to, *at, &|t| t == draw) && inside(*to, *at, &|t| print.contains(&t))
        })
        .min_by_key(|(at, to)| at - to)
        .map(|(_, to)| to - main.address)
        .ok_or_else(|| "no loop in `main` holds a draw and a printed line".to_owned())
}

/// Whether the loop that holds the cells, from `cell` to its branch
/// back, computes in binary64: scalar or two-lane additions,
/// subtractions, multiplications or divisions, in ARM64's encodings or
/// x86-64's VEX ones. The reading of such a loop is the floating-point
/// one. A scan of x86-64 bytes can take the middle of an instruction for
/// one of these: the reading decides.
fn float_cell(main: &Window<'_>, arm: bool, cell: u64) -> bool {
    let (_, branches) = transfers(main, arm);
    let start = main.address + cell;
    let Some(end) = branches
        .iter()
        .filter(|(at, to)| *to == start && *at > start)
        .map(|(at, _)| *at)
        .max()
    else {
        return false;
    };
    let lo = cell as usize;
    let hi = ((end - main.address) as usize).min(main.bytes.len());
    binary64(&main.bytes[lo..hi], arm)
}

/// Whether code computes in binary64: scalar or two-lane additions,
/// subtractions, multiplications or divisions, in ARM64's encodings or
/// x86-64's VEX ones. A scan of x86-64 bytes can take the middle of an
/// instruction for one of these: the reading decides.
pub(super) fn binary64(b: &[u8], arm: bool) -> bool {
    if arm {
        b.chunks_exact(4).any(|w| {
            let w = u32::from_le_bytes([w[0], w[1], w[2], w[3]]);
            matches!(
                w & 0xffe0_fc00,
                0x1e60_2800 | 0x1e60_3800 | 0x1e60_0800 | 0x1e60_1800
                    | 0x4e60_d400 | 0x4ee0_d400 | 0x6e60_dc00 | 0x6e60_fc00
            )
        })
    } else {
        (0..b.len()).any(|i| {
            let (op, pp) = match b[i] {
                0xc5 if i + 2 < b.len() => (b[i + 2], b[i + 1] & 3),
                0xc4 if i + 3 < b.len() && b[i + 1] & 0x1f == 1 => (b[i + 3], b[i + 2] & 3),
                _ => return false,
            };
            matches!(op, 0x58 | 0x59 | 0x5c | 0x5e) && matches!(pp, 1 | 3)
        })
    }
}

/// The native cell reader and all it is built on.
/// The rounding model and the numerical contract of a cell.
pub(super) fn numeric(text: &mut String) {
    for lib in [ROUNDING, NUMERIC] {
        if !text.contains(lib) {
            text.push_str(lib);
        }
    }
}

/// The reader of cells without a native target.
pub(super) fn shared(text: &mut String) {
    session::events(text);
    // The reader runs the floating-point instructions it reads on
    // rounded numbers. The crew reader states a worker's binary64 print
    // with the native one's forms, on every target.
    for lib in [native::CPU, SCRATCH, RASTER, ROUNDING, RASTER_FLOAT, READER, FLOAT] {
        if !text.contains(lib) {
            text.push_str(lib);
        }
    }
}

/// The native cell reader and all it is built on.
pub(super) fn libraries(text: &mut String, target: TargetSpec, arm: bool) {
    machine(text, target);
    session::events(text);
    // The reader keeps a cell's floating-point registers as rounded
    // numbers, and the floating-point forms come after it.
    for lib in [
        SCRATCH,
        RASTER,
        ROUNDING,
        NUMERIC,
        RASTER_FLOAT,
        READER,
        FLOAT,
        if arm { ARM } else { SYS },
    ] {
        if !text.contains(lib) {
            text.push_str(lib);
        }
    }
}

/// The reader's inputs, from the linked file alone.
pub(in crate::verbs::check::lean::artifact::entry) fn inputs(
    target: TargetSpec,
    bytes: &[u8],
) -> Result<RenderInputs, String> {
    let arm = match (target.arch, target.os) {
        (TargetArch::Aarch64, TargetOs::MacOs) => true,
        (TargetArch::X86_64, TargetOs::Linux) => false,
        _ => return Err("linked sampling has no reader for this target".into()),
    };
    let formats = literal_addresses(bytes, b"%lld\n\0")?;
    let mut image = String::new();
    let run = native::encode(runtime_symbols(), &formats, "[]", WINDOW, target, bytes, &mut image)?;
    let image = image
        .trim()
        .strip_prefix("def commandImage : HaleCommand.Image := ")
        .ok_or("unexpected command image")?
        .to_owned();
    let main = window_size(target, bytes, "main", true, WINDOW)?;
    let file = object::File::parse(bytes).map_err(|e| e.to_string())?;
    let data = program::float_constants(&file, &main, arm)?;
    let name = if arm { "_lotus_rand_next_int" } else { "lotus_rand_next_int" };
    let draw = file
        .symbols()
        .find(|s| s.kind() == object::SymbolKind::Text && s.name().ok() == Some(name))
        .map(|s| s.address())
        .ok_or("the linked file has no draw routine")?;
    let print = imports::resolve(native::imported, &file, bytes)?
        .into_iter()
        .filter_map(|(a, r)| (r == "print").then_some(a))
        .collect::<Vec<_>>();
    let cell = cell_entry(&main, arm, draw, &print)?;
    let float = float_cell(&main, arm, cell);
    // The x86-64 runner is given the thread-pointer offsets the command
    // image was encoded with.
    let target = if arm {
        "HaleRaster.Native.arm".to_owned()
    } else {
        let tls = run
            .strip_prefix("HaleCommand.sys commandImage ")
            .ok_or("unexpected command runner")?;
        format!("HaleRaster.Native.sys {tls} renderData")
    };
    Ok(RenderInputs {
        target,
        image,
        data,
        draw,
        cell,
        float,
    })
}

pub(in crate::verbs::check::lean::artifact::entry) fn emit(
    model: &ApplicationModel,
    rows: &[serde_json::Value],
    subjects: &BTreeSet<usize>,
    checked: &mut BTreeMap<usize, String>,
    text: &mut String,
    target: TargetSpec,
    bytes: &[u8],
) -> Result<serde_json::Value, String> {
    if let Some(row) = rows
        .iter()
        .find(|row| row["output"]["crew"]["status"] == "checked")
    {
        return super::crew::emit(model, row, subjects, checked, text, target, bytes);
    }
    let row = rows
        .iter()
        .find(|row| row["output"]["source"]["status"] == "checked")
        .ok_or("sampled command has no checked source projection")?;
    let out = &row["output"];
    let member = out["member"].as_u64().ok_or("missing sampled member")? as usize;
    if !subjects.contains(&member) || !checked.contains_key(&member) {
        return Err("sampled command has no independent member binding".into());
    }
    let axes = out["axes"].as_array().ok_or("missing sample dimensions")?;
    if axes.len() != 2 || axes.iter().any(|v| v.as_u64().unwrap_or(0) == 0) {
        return Err("linked sampling supports two nonempty axes".into());
    }
    let index = model
        .entities
        .functions
        .iter()
        .position(|f| f.kind == FunctionKind::Free && f.name == "main")
        .ok_or("sampled command has no entry")?;
    let arm = match (target.arch, target.os) {
        (TargetArch::Aarch64, TargetOs::MacOs) => true,
        (TargetArch::X86_64, TargetOs::Linux) => false,
        _ => return Err("linked sampling has no reader for this target".into()),
    };
    let sweep = out["command"].as_str().ok_or("missing sample sweep")?;
    let proof = row["theorem"].as_str().ok_or("missing sample proof")?;

    libraries(text, target, arm);
    let RenderInputs {
        target: reader,
        image,
        data,
        draw,
        cell: enter,
        float,
    } = inputs(target, bytes)?;
    writeln!(text, "\ndef commandImage : HaleCommand.Image := {image}").unwrap();
    let (ordinal, slot) = (
        row["ordinal"].as_u64().ok_or("missing sampling ordinal")?,
        row["slot"].as_u64().ok_or("missing sampling slot")?,
    );
    writeln!(
        text,
        "
def renderData : List (Nat × Nat × Nat) := {data}

def renderTarget : HaleRaster.Native.Target := {reader}"
    )
    .unwrap();
    // Cells that compute in binary64 are read as the floating-point
    // numbers the code has, and held to the sweep's lines exactly.
    if float {
        let read =
            crate::verbs::lean_evidence::sampling::native_float_reader(ordinal, slot, draw, enter);
        writeln!(
            text,
            "
def renderedMachine : Option HaleRaster.Float.Execution :=
  {read}

theorem command_rendered :
    HaleRaster.Float.Corresponds {sweep}_source {sweep} {proof}_output renderedMachine :=
  HaleRaster.Float.certified {proof}_command {proof}_output {proof}_trace renderedMachine
    (by first | decide +kernel | fail \"the linked command was not read as the source's sweep in binary64, or a cell's rounding error is not below a half\")"
        )
        .unwrap();
        checked.insert(index, "command_rendered".into());
        return Ok(crate::verbs::lean_evidence::sampling::linked_native_float(
            index, row, draw, enter,
        ));
    }
    let read = crate::verbs::lean_evidence::sampling::native_reader(ordinal, slot, draw, enter);
    writeln!(
        text,
        "
def renderedMachine : Option HaleRaster.Execution :=
  {read}

theorem command_rendered :
    HaleRaster.Corresponds {sweep}_source {sweep} {proof}_output renderedMachine :=
  HaleRaster.certified {proof}_command {proof}_output {proof}_trace renderedMachine
    (by first | decide +kernel | fail \"the linked command was not read as the source's sweep, or a summand differs from the source on a value of its draw\")"
    )
    .unwrap();
    checked.insert(index, "command_rendered".into());
    Ok(crate::verbs::lean_evidence::sampling::linked_native(
        index, row, draw, enter,
    ))
}
