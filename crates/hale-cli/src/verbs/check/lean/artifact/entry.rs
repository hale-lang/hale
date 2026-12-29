//! Link an existing law to a concrete target entry. Object file parsing
//! is trusted on native: bind the entire file, address and exact executable
//! window. Instruction decoding, normalization and equality are in Lean.
use super::super::{lean_list, replay, Destination, Projection, Theorem};
use hale_model::{
    proof::{Formula, Predicate, Reference, Term},
    ApplicationModel, ClaimIr, ClaimIrTable, FunctionKind,
};
use hale_types::target::{TargetArch, TargetOs, TargetSpec};
use object::{Object, ObjectSection, ObjectSegment, ObjectSymbol};
use serde_json::json;
use std::{
    collections::{BTreeMap, BTreeSet},
    fmt::Write,
    io::Read,
    path::Path,
};

mod buffer;
mod command;
mod handler;
mod heap;
mod imports;
mod record;
mod session;
mod text;
mod wasm_scratch;
mod wasm_service;
const HEAP: &str = include_str!("../../../../../../../lean/Verification/Heap.lean");
const NATIVE_HEAP: &str = include_str!("../../../../../../../lean/Verification/NativeHeap.lean");
const COUNTDOWN: &str = include_str!("../../../../../../../lean/Verification/Countdown.lean");
const WORD: &str = include_str!("../../../../../../../lean/Verification/Word.lean");
const NATIVE: &str = include_str!("../../../../../../../lean/Verification/Native.lean");
const SETTER: &str = include_str!("../../../../../../../lean/Verification/Setter.lean");
const REFERENCE: &str = include_str!("../../../../../../../lean/Verification/Reference.lean");
const WORD_BITS: &str = include_str!("../../../../../../../lean/Verification/WordBits.lean");
const WORD_FINITE: &str = include_str!("../../../../../../../lean/Verification/WordFinite.lean");

/// Whether a model body is in the bit fragment: inputs, literals, and,
/// or, exclusive or, complement and shifts. An entry with such a body
/// is compared with it wire by wire.
fn bitwise(t: &hale_model::proof::Term) -> bool {
    use hale_model::proof::Term;
    match t {
        Term::Lit(_) | Term::Arg(_) => true,
        Term::BitNot(x) => bitwise(x),
        Term::Shl(x, k) | Term::Shr(x, k) => *k < 64 && bitwise(x),
        Term::BitAnd(x, y) | Term::BitOr(x, y) | Term::BitXor(x, y) => bitwise(x) && bitwise(y),
        _ => false,
    }
}
const SCRATCH: &str = include_str!("../../../../../../../lean/Verification/Scratch.lean");
mod wasm_count;
const WASM_ENTRY: &str = concat!(
    include_str!("../../../../../../../lean/Verification/WasmModule.lean"),
    "\n",
    include_str!("../../../../../../../lean/Verification/WasmEntry.lean"),
    "\n",
    include_str!("../../../../../../../lean/Verification/WasmBranch.lean"),
);
const WASM_TABLE: &str = include_str!("../../../../../../../lean/Verification/WasmTable.lean");
const WASM_AGREEMENT: &str =
    include_str!("../../../../../../../lean/Verification/WasmAgreement.lean");
// Unfold a typed comparison directly to the source conditional. A
// large choice table need not be split into paths again after replay.
fn model_tactic(wasm_value: bool) -> &'static str {
    if wasm_value {
        "simp only [HaleIR.eval, ↓HaleIR.eval_choose_eq, ↓HaleWasm.choose_ne, ↓HaleIR.eval_choose_lt, ↓HaleIR.eval_choose_le, gt_iff_lt, ge_iff_le] <;> first | rfl | grind | grind [BitVec.eq_of_toInt_eq]"
    } else {
        MODEL
    }
}

const NATIVE_LIMIT: u64 = 128 * 1024 * 1024;
const WINDOW: u64 = 128;

#[path = "../native_window.rs"]
mod native_window;
mod wasm_keyed;
use native_window::{window_size, Window};

/// What the native rendering reader is applied to, from a linked file.
pub(super) fn render_inputs(
    target: TargetSpec,
    bytes: &[u8],
) -> Result<crate::verbs::lean_evidence::sampling::RenderInputs, String> {
    command::raster::inputs(target, bytes)
}

/// Whether a Wasm32 module's `main` keeps a binary64 local.
pub(super) fn float_main(module: &[u8]) -> bool {
    command::render::float_main(module)
}

/// The same for a command with workers: the definitions of its package
/// and the names of the functions they were read from.
pub(in crate::verbs::check::lean) fn crew_inputs(
    target: TargetSpec,
    bytes: &[u8],
    row: &serde_json::Value,
) -> Result<
    (
        Vec<crate::verbs::lean_evidence::sampling::CrewInput>,
        serde_json::Value,
    ),
    String,
> {
    command::crew::inputs(target, bytes, row)
}

/// Whether a sampled command has workers and a proof about them.
fn crewed(row: &serde_json::Value) -> bool {
    row["output"]["crew"]["status"] == "checked"
}

fn window<'a>(
    target: TargetSpec,
    bytes: &'a [u8],
    name: &str,
    public: bool,
) -> Result<Window<'a>, String> {
    window_size(target, bytes, name, public, WINDOW)
}

// Match the operand in the runtime's TLS load to the linked arena
// variable. Mach-O uses a TLV descriptor. Linux x86-64 uses a negative
// offset from the thread pointer (ELF TLS variant II).
fn tls_slot(target: TargetSpec, bytes: &[u8], variable: &str) -> Result<u64, String> {
    let file = object::File::parse(bytes).map_err(|e| e.to_string())?;
    let mac = target.os == TargetOs::MacOs;
    let name = if mac {
        format!("_{variable}")
    } else {
        variable.to_owned()
    };
    let mut symbols = file.symbols().filter(|s| {
        s.name().ok() == Some(name.as_str()) && s.section_index().is_some() && s.is_global()
    });
    let sym = symbols.next().ok_or("missing runtime TLS symbol")?;
    if symbols.next().is_some() {
        return Err("ambiguous runtime TLS symbol".into());
    }
    if mac && target.arch == TargetArch::Aarch64 {
        let section = file
            .section_by_index(sym.section_index().ok_or("missing TLV section")?)
            .map_err(|e| e.to_string())?;
        if section.name().ok() != Some("__thread_vars") {
            return Err("invalid runtime TLS descriptor".into());
        }
        return Ok(sym.address());
    }
    if target.arch == TargetArch::X86_64 && target.os == TargetOs::Linux {
        use object::read::elf::ProgramHeader;
        let object::File::Elf64(elf) = &file else {
            return Err("expected ELF64".into());
        };
        let endian = elf.endian();
        let mut segments = elf
            .elf_program_headers()
            .iter()
            .filter(|p| p.p_type(endian) == object::elf::PT_TLS);
        let seg = segments.next().ok_or("missing PT_TLS")?;
        let align = seg.p_align(endian);
        if segments.next().is_some()
            || !align.is_power_of_two()
            || seg.p_vaddr(endian) % align != 0
            || sym.kind() != object::SymbolKind::Tls
            || sym.size() != 8
            || sym
                .address()
                .checked_add(8)
                .is_none_or(|v| v > seg.p_memsz(endian))
        {
            return Err("unsupported runtime TLS layout".into());
        }
        let size = seg
            .p_memsz(endian)
            .checked_next_multiple_of(align)
            .ok_or("invalid PT_TLS")?;
        let displacement = i32::try_from((sym.address() as i128) - (size as i128))
            .map_err(|_| "invalid TLS offset")?;
        return Ok(displacement as u32 as u64);
    }
    Err("unsupported native callback TLS model".into())
}

// The loader writes S + A - TLS block size into an initial-exec GOT
// slot. Only project explicit, zero-addend relocations for the two TLS
// definitions already checked by tls_slot. Never use the on-disk word.
fn command_tls_offsets(
    file: &object::File<'_>,
    wait: u64,
    domain: u64,
) -> Result<BTreeMap<u64, u64>, String> {
    use object::{read::elf::ProgramHeader, ObjectSymbolTable, RelocationFlags, RelocationTarget};
    let object::File::Elf64(elf) = file else {
        return Err("expected ELF64".into());
    };
    let endian = elf.endian();
    let mut offsets = BTreeMap::new();
    let mut targets = BTreeSet::new();
    for (slot, rel) in file
        .dynamic_relocations()
        .ok_or("missing ELF relocations")?
    {
        if !targets.insert(slot) {
            return Err("ambiguous relocation target".into());
        }
        if !matches!(
            rel.flags(),
            RelocationFlags::Elf {
                r_type: object::elf::R_X86_64_TPOFF64
            }
        ) {
            continue;
        }
        let RelocationTarget::Symbol(index) = rel.target() else {
            return Err("missing TLS relocation symbol".into());
        };
        let sym = file
            .dynamic_symbol_table()
            .ok_or("missing dynamic symbols")?
            .symbol_by_index(index)
            .map_err(|e| e.to_string())?;
        let name = sym.name().map_err(|e| e.to_string())?;
        let displacement = match name {
            "lotus_wait_frame" => wait,
            "lotus_domain_now" => domain,
            _ => continue,
        };
        if rel.has_implicit_addend()
            || rel.addend() != 0
            || !sym.is_global()
            || sym.is_weak()
            || sym.kind() != object::SymbolKind::Tls
            || sym.size() != 8
            || sym.section_index().is_none()
            || !file.symbols().any(|s| {
                s.is_global()
                    && s.name().ok() == Some(name)
                    && s.section_index() == sym.section_index()
                    && s.address() == sym.address()
            })
        {
            return Err("unsupported command TLS relocation".into());
        }
        let got = file.section_by_name(".got").ok_or("missing GOT")?;
        if slot % 8 != 0
            || got
                .data_range(slot, 8)
                .map_err(|e| e.to_string())?
                .is_none()
            || !elf.elf_program_headers().iter().any(|p| {
                p.p_type(endian) == object::elf::PT_GNU_RELRO
                    && slot
                        .checked_sub(p.p_vaddr(endian))
                        .and_then(|d| d.checked_add(8))
                        .is_some_and(|end| end <= p.p_memsz(endian))
            })
        {
            return Err("expected a protected TLS GOT slot".into());
        }
        offsets.insert(slot, displacement as u32 as i32 as i64 as u64);
    }
    Ok(offsets)
}

#[derive(Clone)]
enum Property {
    Result(String, i64),
    Contract(Formula),
    Named(String),
    Independent(String),
    Pair(usize),
    /// The reference function of a `refines` claim. Only its model body
    /// is read. It need not be linked at all.
    Reference { function: usize, theorem: String },
    Isolation,
    Secure,
    Steps(i64),
    Budget(i64, i64, i64),
    Termination,
    NoWait,
}

struct Binding {
    ordinal: u32,
    /// The function's place among its group's functions in id order,
    /// which is the order of the entries in a `refines` theorem.
    listed: usize,
    member: Option<(usize, usize)>,
    function: usize,
    property: Property,
}

/// How an entry that works in a scratch subregion is read on a native
/// target: the reader, the register the caller's arena arrives in, the
/// stack pointer's number and the registers the arguments arrive in.
/// The other native targets have no reader for one yet.
fn scratch_reader(target: TargetSpec) -> Option<(&'static str, u32, u32, &'static [u32])> {
    match (target.arch, target.os) {
        (TargetArch::X86_64, TargetOs::Linux) => Some(("readSysV", 7, 4, &[6, 2, 1, 8, 9])),
        (TargetArch::Aarch64, TargetOs::MacOs) => Some(("readARM", 0, 31, &[1, 2, 3, 4, 5, 6, 7])),
        _ => None,
    }
}

/// Whether a native entry's linked code calls the routine that opens a
/// subregion. The model marks a counted loop as working in a scratch
/// subregion, and the compiler also opens one around a block that
/// returns early, which the model does not mark. The reader is chosen
/// by what the linked code does. A wrong answer here only chooses a
/// reader that refuses the entry.
fn opens_subregion(target: TargetSpec, bytes: &[u8], name: &str, create: &str) -> bool {
    let (Ok(w), Ok(c)) = (
        window_size(target, bytes, name, false, 512),
        window(target, bytes, create, true),
    ) else {
        return false;
    };
    match target.arch {
        // BL: 100101 and a 26-bit count of words from this instruction.
        TargetArch::Aarch64 => w.bytes.chunks_exact(4).enumerate().any(|(i, word)| {
            let word = u32::from_le_bytes([word[0], word[1], word[2], word[3]]);
            let words = i64::from(word & 0x03ff_ffff) << 38 >> 38;
            word >> 26 == 0b10_0101
                && (w.address + 4 * i as u64).wrapping_add((words * 4) as u64) == c.address
        }),
        // CALL rel32, from the end of the instruction.
        TargetArch::X86_64 => w.bytes.windows(5).enumerate().any(|(i, b)| {
            let rel = i64::from(i32::from_le_bytes([b[1], b[2], b[3], b[4]]));
            b[0] == 0xe8 && (w.address + i as u64 + 5).wrapping_add(rel as u64) == c.address
        }),
        TargetArch::Wasm32 => false,
    }
}

/// The tactic for "a source function's value is its model's". The
/// first way unfolds a choice on a comparison to an `if` on that
/// comparison, which is the text the source function has, so the two
/// sides are the same however deep the choices nest. The second splits
/// cases, which is what a condition of another form needs and what a
/// deep nest exhausts.
const MODEL: &str = "first | (set_option linter.unusedSimpArgs false in simp only [↓ HaleIR.eval_choose_lt, ↓ HaleIR.eval_choose_le, ↓ HaleIR.eval_choose_eq, HaleIR.eval] <;> rfl) | (simp only [HaleIR.eval] <;> first | rfl | grind | grind [BitVec.eq_of_toInt_eq])";

/// The addresses a native function's code calls directly: BL on ARM64,
/// which is exact, and CALL rel32 on x86-64, which is a scan and can
/// name an address that is no call's target.
fn call_targets(target: TargetSpec, w: &Window<'_>) -> Vec<u64> {
    match target.arch {
        TargetArch::Aarch64 => w
            .bytes
            .chunks_exact(4)
            .enumerate()
            .filter_map(|(i, word)| {
                let word = u32::from_le_bytes([word[0], word[1], word[2], word[3]]);
                let words = i64::from(word & 0x03ff_ffff) << 38 >> 38;
                (word >> 26 == 0b10_0101)
                    .then(|| (w.address + 4 * i as u64).wrapping_add((words * 4) as u64))
            })
            .collect(),
        TargetArch::X86_64 => w
            .bytes
            .windows(5)
            .enumerate()
            .filter_map(|(i, b)| {
                let rel = i64::from(i32::from_le_bytes([b[1], b[2], b[3], b[4]]));
                (b[0] == 0xe8).then(|| (w.address + i as u64 + 5).wrapping_add(rel as u64))
            })
            .collect(),
        TargetArch::Wasm32 => Vec::new(),
    }
}

/// The free functions of the model that a native entry's code calls
/// directly, and the ones those call, a few levels down. The trace
/// reader follows a call to one of them into its code, so the entry is
/// read together with them. A runtime routine is never among them: it
/// is no function of the model.
fn near_callees(
    model: &ApplicationModel,
    target: TargetSpec,
    bytes: &[u8],
    name: &str,
) -> Vec<String> {
    let mut found: Vec<String> = Vec::new();
    let mut frontier = vec![name.to_owned()];
    for _ in 0..3 {
        let mut next = Vec::new();
        for caller in &frontier {
            let Ok(w) = window_size(target, bytes, caller, false, 1024) else {
                continue;
            };
            for address in call_targets(target, &w) {
                let Some(callee) = native_window::symbol_at(target, bytes, address) else {
                    continue;
                };
                let free = model
                    .entities
                    .functions
                    .iter()
                    .any(|x| x.kind == FunctionKind::Free && x.name == callee);
                if free && callee != name && !found.contains(&callee) {
                    found.push(callee.clone());
                    next.push(callee);
                }
            }
        }
        frontier = next;
    }
    found
}

/// Decide support before emitting any member of a claim. The hidden
/// arena consumes the first native argument register. A caller beyond
/// that limit still counts as a call site, without an enclosing proof.
fn supported_entry(model: &ApplicationModel, f: usize, target: TargetSpec) -> bool {
    let Some(body) = model
        .analyses
        .proof_bodies
        .functions
        .get(&model.entities.functions[f].name)
    else {
        return false;
    };
    let scratch = !body.scratch || scratch_reader(target).is_some();
    match target.arch {
        TargetArch::Wasm32 => body.inputs.len() <= 32 && !(body.scratch && body.export),
        TargetArch::Aarch64 => !body.export && scratch && body.inputs.len() <= 7,
        TargetArch::X86_64 => !body.export && scratch && body.inputs.len() <= 5,
    }
}

fn select(
    model: &ApplicationModel,
    table: &ClaimIrTable,
    p: &Projection,
    theorems: &[Theorem],
    target: TargetSpec,
) -> Result<Vec<Binding>, String> {
    let mut out = Vec::new();
    for t in theorems {
        let ir = table
            .rows
            .iter()
            .find(|r| r.ordinal == t.ordinal)
            .ok_or("missing claim")?;
        let (group, property) = match &ir.law {
            ClaimIr::Proof(q) => {
                let property = match q.predicate {
                    Predicate::Ensures(ref arg, k) => Property::Result(arg.clone(), k),
                    Predicate::Theorem(ref name) => Property::Named(name.clone()),
                    Predicate::Contract(ref spec) => Property::Contract(spec.clone()),
                    Predicate::Noninterference(ref arg) => Property::Independent(arg.clone()),
                    Predicate::Equivalent => {
                        let other = q.groups[1]
                            .group
                            .ok_or("unresolved reference group")?
                            .index();
                        let [g] = p.group_fns(other) else {
                            return Err("expected a singleton reference function".into());
                        };
                        Property::Pair(*g)
                    }
                    Predicate::Refines(_) => {
                        // One reference law covers the group. Its position in
                        // the evidence can follow a checked source projection
                        // and is independent of the member's function id.
                        use hale_types::proof::{evaluate, Evidence};
                        let Ok(rows) = evaluate(table, model, q) else {
                            continue;
                        };
                        let Some((i, function)) = rows.iter().enumerate().find_map(|(i, row)| {
                            match row {
                                Evidence::Refinement { reference, .. } => Some((i, reference.0.index())),
                                _ => None,
                            }
                        }) else {
                            continue;
                        };
                        let mut theorem = format!("c_{}{}", t.ordinal, ".2".repeat(i));
                        if i + 1 < rows.len() {
                            theorem.push_str(".1");
                        }
                        Property::Reference { function, theorem }
                    }
                    Predicate::ConstantTime(_) => Property::Secure,
                    Predicate::StepBound(limit) => Property::Steps(limit),
                    Predicate::Budget { ns, step, delay } => Property::Budget(ns, step, delay),
                    Predicate::Terminates => Property::Termination,
                    Predicate::DeadlockFree => Property::NoWait,
                    _ => continue,
                };
                (
                    q.groups[0].group.ok_or("unresolved group")?.index(),
                    property,
                )
            }
            _ => {
                let Some(ro) = &t.runs else { continue };
                let Destination::Effects { class, .. } = &ro.d else {
                    continue;
                };
                if class != "syscall" {
                    continue;
                }
                if ro.via != (true, true) || !ro.avoid.is_empty() || ro.during.is_some() {
                    return Err(format!(
                        "`{}` needs an unrestricted reachability claim",
                        t.name
                    ));
                }
                (ro.s, Property::Isolation)
            }
        };
        let roots = p.group_fns(group);
        let eligible = |f: usize| {
            let entity = &model.entities.functions[f];
            entity.kind == FunctionKind::Free
                && model
                    .analyses
                    .proof_bodies
                    .functions
                    .get(&entity.name)
                    .is_some_and(|b| {
                        b.term.is_ok()
                            || (matches!(property, Property::Termination) && b.ranking.is_some())
                            || (matches!(property, Property::NoWait) && b.dependencies.is_some())
                    })
        };
        if let Property::Pair(g) = property {
            if roots.iter().any(|f| eligible(*f)) != eligible(g) {
                return Err(format!(
                    "`{}` requires two integer entries with supported bodies",
                    t.name
                ));
            }
        }
        if !roots.iter().any(|f| eligible(*f)) {
            continue;
        }
        // A `refines` group may hold methods beside free functions, and
        // the model proves each member in its own way. Only a group of
        // free functions with supported bodies has a linked binding.
        // Any other keeps its model theorem, whole, and is no reason to
        // refuse the rest of the package.
        if matches!(property, Property::Reference { .. })
            && (!p.group_loci(group).is_empty() || !roots.iter().all(|f| eligible(*f)))
        {
            continue;
        }
        if !p.group_loci(group).is_empty() || !roots.iter().all(|f| eligible(*f)) {
            return Err(format!(
                "`{}` includes members outside the integer ABI",
                t.name
            ));
        }
        // replay::statement folds source evidence into a right-associated
        // conjunction in model order. Project that same member,
        // independently of the graph projection's sorted function ids.
        let order: Vec<_> = model
            .relations
            .group_members
            .iter()
            .filter(|m| m.group.index() == group)
            .filter_map(|m| match m.member {
                hale_model::EntityRef::Function(f) => Some(f.index()),
                _ => None,
            })
            .collect();
        if order.len() != roots.len() || order.iter().any(|f| !roots.contains(f)) {
            return Err(format!("`{}` has inconsistent entry membership", t.name));
        }
        // An unsupported subject leaves only the claims that depend on it
        // open. Bind the claim for every member or for none: a claim
        // checked on some of its subjects is not a checked claim.
        let pair = match property {
            Property::Pair(g) => Some(g),
            _ => None,
        };
        if !order.iter().copied().chain(pair).all(|f| supported_entry(model, f, target)) {
            continue;
        }
        let mut by_id = roots.to_vec();
        by_id.sort_unstable();
        by_id.dedup();
        for (i, f) in order.into_iter().enumerate() {
            out.push(Binding {
                ordinal: t.ordinal,
                listed: by_id.iter().position(|g| *g == f).unwrap_or(0),
                function: f,
                member: (roots.len() > 1).then_some((i, roots.len())),
                property: property.clone(),
            });
        }
    }
    Ok(out)
}

// Keep the machine arguments separate from any ghost variables
// quantified by a contract. Nullary functions have no Lean binders.
fn arguments(n: usize) -> Vec<String> {
    (0..n).map(|i| format!("x{i}")).collect()
}

fn binders(args: &[String]) -> (String, String) {
    if args.is_empty() {
        return (String::new(), String::new());
    }
    let vars = args.join(" ");
    (format!("∀ {vars} : W, "), format!("fun {vars} => "))
}

fn ranked_source(
    b: &hale_model::proof::Body,
    value: &hale_model::proof::RankedValue,
) -> Result<String, String> {
    let mut source = String::from("(");
    for (i, (r, input)) in value.calls.iter().enumerate() {
        let minimum = r
            .threshold
            .checked_add(i64::from(r.strict))
            .ok_or("threshold overflow")?;
        let finish = r
            .exit
            .map_or("id".into(), |n| format!("(fun _ => ({n} : W))"));
        write!(
            source,
            "let x{} := HaleControl.remaining {minimum} {} {finish} {}; ",
            b.inputs.len() + i,
            r.amount,
            replay::expr(input, None)
        )
        .unwrap();
    }
    write!(source, "{})", replay::expr(&value.result, None)).unwrap();
    Ok(source)
}

pub(super) fn emit<'a>(
    programs: &BTreeMap<std::path::PathBuf, hale_syntax::ast::Program>,
    target: TargetSpec,
    path: &Path,
    model: &'a ApplicationModel,
    checks: &hale_types::proof::Evaluation<'a, '_>,
    table: &ClaimIrTable,
    p: &Projection,
    theorems: &[Theorem],
    model_of: &BTreeMap<u32, String>,
    stable: &std::collections::BTreeSet<hale_model::FunctionId>,
    lifecycle: &[serde_json::Value],
    inferred_states: &[serde_json::Value],
    sampled: &[serde_json::Value],
    transfers: &[serde_json::Value],
    mapped_weights: &[serde_json::Value],
    buffer_pipelines: &[serde_json::Value],
) -> Result<Option<(String, serde_json::Value)>, String> {
    let wasm = target.arch == TargetArch::Wasm32;
    let selected = select(model, table, p, theorems, target)?;
    let (states, reads) = heap::select(model, table, theorems, target)?;
    let sessions = session::select(model, table, theorems, target)?;
    let keyed = if wasm { wasm_keyed::select(model, table, theorems) } else { Vec::new() };
    let strings = text::select(model, p, theorems)?;
    let counts = if wasm { wasm_count::select(model, table, theorems) } else { Vec::new() };
    let services = if wasm {
        wasm_service::select(model, table, stable)
    } else {
        Vec::new()
    };
    let handlers = handler::select(model, target);
    let program = command::program::select(checks, table, theorems, target);
    let arrays = buffer::select(model, target);
    // Recursive member proofs do not require an observable main.
    let refines = theorems.iter().any(|t| {
        table.rows.iter().any(|r| r.ordinal == t.ordinal && matches!(&r.law,
            ClaimIr::Proof(q) if matches!(q.predicate, Predicate::Refines(_))))
    });
    let recursive = wasm && refines;
    // The native readers bind recursive maps of their own (`native_spine`).
    let native_recursive = !wasm && refines;
    if !recursive && !native_recursive && selected.is_empty()
        && program.is_none()
        && counts.is_empty()
        && states.is_empty()
        && reads.is_empty()
        && sessions.is_empty()
        && keyed.is_empty()
        && services.is_empty()
        && strings.is_empty()
        && (wasm || handlers.is_empty())
        && arrays.is_empty()
    {
        return Ok(None);
    }
    let limit = if !wasm {
        NATIVE_LIMIT
    } else if recursive
        || program.as_ref().is_some_and(command::program::returns_data)
        || table.rows.iter().any(|row| {
            matches!(&row.law, ClaimIr::Proof(q) if matches!(q.predicate, Predicate::SessionOnce(_)))
        })
        || sampled.iter().any(crewed)
    {
        // Include the linked helpers of a command returning constructor
        // values. The session profile also retains the entire bus runtime,
        // and so does a command with workers.
        64 * 1024
    } else {
        super::LIMIT
    };
    let mut bytes = Vec::new();
    std::fs::File::open(path)
        .and_then(|f| f.take(limit + 1).read_to_end(&mut bytes))
        .map_err(|e| format!("cannot read {}: {e}", path.display()))?;
    if bytes.len() as u64 > limit {
        return Err(format!("artifact exceeds the {limit} byte profile limit"));
    }
    let digest = openssl::sha::sha256(&bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<String>();
    // Array assignments already import the shared byte heap in Proofs.
    let memory = if replay::buffer::uses_memory(model) {
        ""
    } else {
        concat!(include_str!("../../../../../../../lean/Verification/Memory.lean"), "\n",
            include_str!("../../../../../../../lean/Verification/Storage.lean"))
    };
    let mut text = format!("import Proofs\n\n{WORD}\n{memory}\n{HEAP}\n");
    let render = wasm
        && sampled
            .iter()
            .any(|row| row["output"]["source"]["status"] == "checked" || crewed(row));
    if wasm {
        if !bytes.starts_with(b"\0asm\x01\0\0\0") {
            return Err("expected a Wasm v1 module".into());
        }
        write!(
            text,
            "{}\n{WASM_ENTRY}\ndef artifactBytes : HaleWasm.Bytes := ⟨{}, 0x01",
            super::WASM,
            bytes.len()
        )
        .unwrap();
        for b in bytes.iter().rev() {
            write!(text, "{b:02x}").unwrap();
        }
        text.push_str("⟩\n");
        if render {
            command::render::machine(&mut text);
        }
    } else {
        text.push_str(NATIVE);
        text.push_str(NATIVE_HEAP);
        text.push_str(SETTER);
    }
    writeln!(text,"\n-- SHA-256 of the linked input: {digest}\nopen HaleWord\nset_option maxHeartbeats 6000000\nset_option maxRecDepth 8192").unwrap();
    let mut entries = Vec::new();
    let mut bindings = Vec::new();
    let mut functions = BTreeSet::new();
    let mut refined = BTreeSet::new();
    for Binding {
        function, property, ..
    } in &selected
    {
        functions.insert(*function);
        match property {
            Property::Pair(other) => {
                functions.insert(*other);
                refined.extend([*function, *other]);
            }
            Property::Termination | Property::NoWait
                if model.analyses.proof_bodies.functions
                    [&model.entities.functions[*function].name]
                    .scratch =>
            {
                refined.insert(*function);
            }
            Property::Result(..)
            | Property::Contract(_)
            | Property::Named(_)
            | Property::Reference { .. }
            | Property::Independent(_) => {
                refined.insert(*function);
            }
            _ => {}
        }
    }
    if selected
        .iter()
        .any(|s| matches!(s.property, Property::Reference { .. }))
    {
        text.push_str(REFERENCE);
    }
    // The wire comparison is stated over the model's bit certificates,
    // which a package has only where a claim of its own uses one.
    let bits_ready = theorems.iter().any(|t| {
        table
            .rows
            .iter()
            .find(|r| r.ordinal == t.ordinal)
            .is_some_and(|row| match &row.law {
                ClaimIr::Proof(q) => hale_types::proof::evaluate(table, model, q)
                    .is_ok_and(|evidence| evidence.iter().any(replay::uses_bits)),
                _ => false,
            })
    });
    let by_wires = |f: usize| {
        let b = &model.analyses.proof_bodies.functions[&model.entities.functions[f].name];
        bits_ready
            && b.ranked_value.is_none()
            && !b.inputs.is_empty()
            && b.term.as_ref().is_ok_and(bitwise)
    };
    // The comparison on every value of the bits read is stated over
    // the model's typed expressions, which a package has where a claim
    // of its own is a refinement, uses a bit certificate, or carries
    // buffer projections.
    let typed_ready = bits_ready
        || theorems.iter().any(|t| {
            table
                .rows
                .iter()
                .find(|r| r.ordinal == t.ordinal)
                .is_some_and(|row| match &row.law {
                    ClaimIr::Proof(q) => {
                        matches!(q.predicate, hale_model::proof::Predicate::Refines(_))
                    }
                    _ => false,
                })
        });
    // Array siblings may use the typed comparison. On Wasm this alone
    // must not enable the conditional table and runtime reader.
    let compare_typed = typed_ready
        || !replay::buffer::selected(model).is_empty()
        || !replay::buffer::sequences(model).is_empty();
    let by_values = |f: usize| {
        let b = &model.analyses.proof_bodies.functions[&model.entities.functions[f].name];
        compare_typed && b.ranked_value.is_none() && !b.inputs.is_empty() && b.term.is_ok()
    };
    // Check optimized enclosing entries, including call sites where LLVM
    // eliminated the original call entirely. The claim remains attached to
    // its own subject. The caller gets a full source-to-entry refinement.
    let roots = functions
        .iter()
        .map(|f| model.entities.functions[*f].name.clone())
        .collect();
    let callers = hale_types::proof::inline_callers(model, &roots);
    let mut enclosing = BTreeSet::new();
    for name in callers {
        let Some(f) = model
            .entities
            .functions
            .iter()
            .position(|x| x.kind == FunctionKind::Free && x.name == name)
        else {
            continue;
        };
        if !supported_entry(model, f, target) {
            continue;
        }
        functions.insert(f);
        refined.insert(f);
        enclosing.insert(f);
    }
    let mut has_countdown = false;
    // The entries read as scratch entries, for the claims below.
    let mut scratched = BTreeSet::new();
    let mut conditional_values = BTreeSet::new();
    for &f in &functions {
        let body = &model.analyses.proof_bodies.functions[&model.entities.functions[f].name];
        if body.ranked_value.is_some() {
            refined.insert(f);
            has_countdown = true;
        }
    }
    if has_countdown {
        text.push_str(COUNTDOWN);
    }
    for f in functions {
        let entry = &model.entities.functions[f];
        let b = &model.analyses.proof_bodies.functions[&entry.name];
        let arity = b.inputs.len();
        let abi = match (wasm, b.export) {
            (_, false) => "hale-arena",
            (true, true) => "wasm-export",
            (false, true) => "native-callback",
        };
        let convention = match (wasm, b.export) {
            (false, false) => "hale64",
            (true, false) => "hale32",
            (true, true) => "wasm",
            (false, true) => "callback",
        };
        let mut info = json!({"function":f,"arity":arity,"symbol":entry.name,"abi":abi,"invocation":format!("invoke_{f}")});
        if b.term.is_err() {
            info["control"] = json!(if b.ranking.is_some() {
                "ranked"
            } else {
                "nonblocking-closure"
            });
        }
        if enclosing.contains(&f) || b.ranked_value.is_some() {
            info["enclosing"] = json!(model
                .relations
                .calls
                .iter()
                .filter(|e| e.from.index() == f)
                .map(|e| &model.entities.functions[e.to.index()].name)
                .collect::<BTreeSet<_>>());
            info["refinement"] = json!(format!("refine_{f}"));
        }
        if wasm && b.export {
            info["requires"] = json!("successful _hale_start");
        }
        if b.export {
            info["export"] = json!(entry.name);
        }
        const CREATE: &str = "lotus_arena_create_subregion";
        const RELEASE: &str = "lotus_arena_destroy";
        // On a native target an entry is read as a scratch entry where
        // the model says so, or where its linked code opens a subregion.
        let scratch = b.scratch
            || (!wasm
                && !b.export
                && scratch_reader(target).is_some()
                && opens_subregion(target, &bytes, &entry.name, CREATE));
        if scratch {
            scratched.insert(f);
            if b.export
                || (!wasm && scratch_reader(target).is_none_or(|r| arity > r.3.len()))
                || selected.iter().any(|s| {
                    s.function == f
                        && !matches!(
                            s.property,
                            Property::Result(..)
                                | Property::Named(_)
                                | Property::Contract(_)
                                | Property::Independent(_)
                                | Property::Pair(_)
                                | Property::Reference { .. }
                                | Property::Termination
                                | Property::NoWait
                        )
                })
            {
                return Err(format!("`{}` uses a scratch subregion. Linked replay supports value and progress claims on private functions whose arguments arrive in registers",entry.name));
            }
            info["regions"] = json!({"create":CREATE,"release":RELEASE,"requires":"fresh subregion and successful runtime calls preserving the parent","theorem":format!("scope_{f}")});
        }
        info["evidence"] = json!("instruction-semantics");
        // A table read and a successful arena call are conditional value
        // evidence. Neither can discharge a progress, isolation or cost law.
        let checked_value = wasm
            && typed_ready
            && !b.export
            && !scratch
            && refined.contains(&f)
            && by_values(f)
            && selected.iter().filter(|s| s.function == f).all(|s| {
                matches!(
                    s.property,
                    Property::Result(..)
                        | Property::Named(_)
                        | Property::Contract(_)
                        | Property::Independent(_)
                        | Property::Pair(_)
                        | Property::Reference { .. }
                )
            });
        let definitions = if wasm && b.scratch && b.term.as_ref().is_ok_and(wasm_scratch::supported) {
            let name = lean_list(entry.name.as_bytes());
            wasm_scratch::emit(&mut text, &mut info, f, &name, arity, CREATE, RELEASE)
        } else if wasm {
            let name = lean_list(entry.name.as_bytes());
            let code = if b.scratch {
                format!(
                    "HaleWasm.region artifactBytes {} {} {name} {arity}",
                    lean_list(CREATE.as_bytes()),
                    lean_list(RELEASE.as_bytes())
                )
            } else {
                let decoder = if b.export { "exported" } else { "internal" };
                format!("HaleWasm.{decoder} artifactBytes {name} {arity}")
            };
            // Structured branches can prove a returned value, but the
            // trace-based theorems below still require a fixed-path entry.
            let mut value = format!("entry_{f}.map HaleWord.Entry.value");
            if checked_value {
                for lib in [WORD_FINITE, WASM_TABLE, WASM_AGREEMENT] {
                    if !text.contains(lib) {
                        text.push_str(lib);
                    }
                }
                conditional_values.insert(f);
                info["requires"] = json!(crate::verbs::buffer_reports::WASM_VALUE_REQUIRES);
                value = format!("({value}).orElse (fun _ => HaleWasm.checkedValue artifactBytes {name} {arity})");
            } else if !b.export && !b.scratch {
                value = format!("({value}).orElse (fun _ => HaleWasm.branchValue artifactBytes {name} {arity})");
            }
            if render && !b.export && !b.scratch {
                value = format!("({value}).orElse (fun _ => HaleWasm.Raster.member artifactBytes {name} {arity})");
            }
            format!("def entry_{f} : Option HaleWord.Entry := {code}\ndef linked_{f} : Option HaleWord.Expr := {value}")
        } else if b.export {
            // select() leaves these unbound on native targets.
            return Err(format!(
                "`{}`: a native callback has no interpreted linked proof",
                entry.name
            ));
        } else if scratch {
            // Read as a tree of events, with the two region calls in it.
            let Some((read, arena, stack, registers)) = scratch_reader(target) else {
                return Err(format!(
                    "`{}`: a scratch subregion has a linked proof on Linux x86-64 and macOS ARM64 only",
                    entry.name
                ));
            };
            let w = window_size(target, &bytes, &entry.name, false, 512)?;
            info["address"] = json!(w.address);
            info["offset"] = json!(w.offset);
            info["window"] = json!(w.bytes.len());
            let address = |s: &str| window(target, &bytes, s, true).map(|w| w.address);
            let (create, release) = (address(CREATE)?, address(RELEASE)?);
            info["regions"]["execution"] = json!(format!("scratch_{f}"));
            info["regions"]["targets"] = json!({CREATE: create, RELEASE: release});
            info["registers"] = json!(&registers[..arity]);
            session::events(&mut text);
            if !text.contains(SCRATCH) {
                text.push_str(SCRATCH);
            }
            let regs = lean_list(&registers[..arity]);
            // The model's functions this entry calls are read with it,
            // as one piece of code with the read-only data it forms
            // addresses of. With none, the entry is read by itself.
            let near = near_callees(model, target, &bytes, &entry.name);
            let mut names = vec![entry.name.as_str()];
            names.extend(near.iter().map(String::as_str));
            let image = object::File::parse(&bytes[..]).map_err(|e| e.to_string())?;
            let arm = target.arch == TargetArch::Aarch64;
            let together = native_window::span(target, &bytes, &names, 4096)
                .or_else(|_| native_window::span(target, &bytes, &names[..1], 4096))
                .ok()
                .map(|(whole, addresses)| {
                    command::program::constants(&image, &whole, arm)
                        .map(|data| (whole, addresses, data))
                })
                .transpose()?
                // With no callee and no data the entry is read as before.
                .filter(|(_, addresses, data)| addresses.len() > 1 || data != "[]");
            let (code, tree) = if let Some((whole, addresses, data)) = together {
                if addresses.len() > 1 {
                    info["follows"] = json!(near);
                }
                (
                    lean_list(whole.bytes),
                    format!(
                        "HaleTrace.{read}Near {} {} {data} window_{f} {}",
                        whole.address,
                        lean_list(&addresses[1..]),
                        addresses[0] - whole.address
                    ),
                )
            } else {
                (
                    lean_list(w.bytes),
                    format!("HaleTrace.{read} {} [] window_{f}", w.address),
                )
            };
            // An entry that calls a function of the model first hands
            // the runtime its caller's arena, between the two region
            // calls. Its shape has that call in it. A wrong answer here
            // only chooses a shape the entry does not have.
            const SET: &str = "lotus_set_caller_arena";
            let set = address(SET)
                .ok()
                .filter(|a| call_targets(target, &w).contains(a));
            if let Some(set) = set {
                info["regions"]["targets"][SET] = json!(set);
                info["regions"]["requires"] = json!("fresh subregion, successful runtime calls preserving the parent, and a caller-arena call that changes no region");
                format!(
                    "def window_{f} : List Nat := {code}
def tree_{f} : HaleTrace.Tree := {tree}
def linked_{f} : Option HaleWord.Expr :=
  HaleTrace.bracketSet {create} {release} {set} {arena} {regs} tree_{f}
def entry_{f} : Option HaleWord.Entry := linked_{f}.map fun x => ⟨x, [], 0⟩

/-- Every run of the linked entry makes three calls and no other event:
    it opens a subregion of the arena it was given, hands the runtime
    that same arena as its caller's, and releases the subregion the
    first call returned. Then it returns, and the word it returns is
    `linked_{f}` of its arguments, whatever the registers at entry and
    whatever the three calls return. -/
theorem scratch_{f} :
    HaleTrace.ScratchSet {create} {release} {set} {arena} {stack} {regs} tree_{f} (run linked_{f}) :=
  HaleTrace.bracketSet_checked (by first | decide +kernel | fail \"the linked entry is not a creation in the arena it was given, the hand-over of that arena as its caller's, then on every path the release of that subregion and a return\") {stack}"
                )
            } else {
                format!(
                    "def window_{f} : List Nat := {code}
def tree_{f} : HaleTrace.Tree := {tree}
def linked_{f} : Option HaleWord.Expr :=
  HaleTrace.bracket {create} {release} {arena} {regs} tree_{f}
def entry_{f} : Option HaleWord.Entry := linked_{f}.map fun x => ⟨x, [], 0⟩

/-- Every run of the linked entry makes two calls and no other event:
    it opens a subregion of the arena it was given and releases the
    subregion that call returned. Then it returns, and the word it
    returns is `linked_{f}` of its arguments, whatever the registers at
    entry and whatever the two calls return. -/
theorem scratch_{f} :
    HaleTrace.Scratch {create} {release} {arena} {stack} {regs} tree_{f} (run linked_{f}) :=
  HaleTrace.bracket_checked (by first | decide +kernel | fail \"the linked entry is not a creation in the arena it was given, then on every path the release of that subregion and a return\") {stack}"
                )
            }
        } else {
            let w = window(target, &bytes, &entry.name, b.export)?;
            info["address"] = json!(w.address);
            info["offset"] = json!(w.offset);
            info["window"] = json!(w.bytes.len());
            let arm = target.arch == TargetArch::Aarch64;
            let decoder = if arm { "haleARM" } else { "haleSysV" };
            // An entry is read a second way where the word reader does
            // not follow it: by the trace reader, as a tree of branches
            // and returns that makes no event. The word reader follows
            // straight-line code in the forms it knows, and the trace
            // reader knows more forms, branches and calls of the
            // model's own functions.
            let near = near_callees(model, target, &bytes, &entry.name);
            let tree = scratch_reader(target).filter(|r| arity <= r.3.len());
            if let Some((read, _, stack, registers)) = tree {
                // The entry and the functions it calls, as one piece of
                // code. The reader starts at the entry and follows a
                // call to one of the others into its code.
                let mut names = vec![entry.name.as_str()];
                names.extend(near.iter().map(String::as_str));
                // Callees too far away to read as one piece are not
                // followed: the entry is read by itself, and a call
                // in it stops the reading.
                let (whole, addresses) = native_window::span(target, &bytes, &names, 4096)
                    .or_else(|_| native_window::span(target, &bytes, &names[..1], 4096))?;
                let start = addresses[0] - whole.address;
                let followed = lean_list(&addresses[1..]);
                // The read-only data this code forms addresses of, as
                // the command reader collects it: bytes of the image
                // in a mapping that is not writable.
                let image = object::File::parse(&bytes[..]).map_err(|e| e.to_string())?;
                let data = command::program::constants(&image, &whole, arm)?;
                info["registers"] = json!(&registers[..arity]);
                info["execution"] = json!(format!("pure_{f}"));
                if addresses.len() > 1 {
                    info["follows"] = json!(near);
                }
                session::events(&mut text);
                if !text.contains(SCRATCH) {
                    text.push_str(SCRATCH);
                }
                let regs = lean_list(&registers[..arity]);
                format!(
                    "def entry_{f} : Option HaleWord.Entry := HaleWord.{decoder} {arity} {}
def window_{f} : List Nat := {}
def tree_{f} : HaleTrace.Tree := HaleTrace.{read}Near {} {followed} {data} window_{f} {start}
def linked_{f} : Option HaleWord.Expr :=
  (entry_{f}.map HaleWord.Entry.value).orElse fun _ => HaleTrace.plain {regs} tree_{f}

/-- The word reader followed the entry, or every run of it makes no
    call, load or store, returns, and returns the word its tree gives
    for the arguments, whatever the registers at entry. Where the word
    reader did not follow it, `linked_{f}` is that word. -/
theorem pure_{f} : entry_{f}.isSome = true ∨
    HaleTrace.Pure {stack} {regs} tree_{f} (run (HaleTrace.plain {regs} tree_{f})) := by
  first
    | exact Or.inl (by decide +kernel)
    | exact Or.inr (HaleTrace.plain_checked (by decide +kernel) {stack})
    | fail \"neither reader followed the linked entry\"",
                    lean_list(w.bytes),
                    lean_list(whole.bytes),
                    whole.address,
                )
            } else {
                format!(
                    "def entry_{f} : Option HaleWord.Entry := HaleWord.{decoder} {arity} {}\ndef linked_{f} : Option HaleWord.Expr := entry_{f}.map HaleWord.Entry.value",
                    lean_list(w.bytes)
                )
            }
        };
        entries.push(info);
        writeln!(text, "\n{definitions}").unwrap();
        if refined.contains(&f) {
            let source = if let Some(value) = &b.ranked_value {
                ranked_source(b, value)?
            } else {
                replay::expr(b.term.as_ref().map_err(|s| s.to_string())?, None)
            };
            let select;
            let tactic = if b.ranked_value.is_some() {
                "  simp only [HaleControl.constant_exit, HaleControl.mask_exit]
  simp [run, Expr.eval, Cmp.select, List.getD]
  all_goals (repeat' split) <;> first | rfl | omega | grind"
            } else if source.contains("HaleControl.repeatAdd") {
                "  simp only [HaleControl.repeatAdd_eq]\n  conv => lhs; simp only [run, Expr.eval, Cmp.select, Option.bind_eq_bind, Option.pure_def, Option.bind_some, List.getD, List.getElem?_cons_zero, List.getElem?_cons_succ, Option.getD_some]\n  apply congrArg some\n  simp [BitVec.mul_comm, BitVec.add_comm] <;> grind"
            } else if source.contains("(if ") {
                let reduce = "  conv => lhs; simp only [run, Expr.eval, Cmp.select, Option.bind_eq_bind, Option.pure_def, Option.bind_some, List.getD, List.getElem?_cons_zero, List.getElem?_cons_succ, Option.getD_some]";
                let finish = if render {
                    command::render::SELECT
                } else if by_values(f) {
                    // A native compiler writes `2 * x + b` as a shift
                    // and an OR, and a negative literal comes out of
                    // the evaluator as its bits. Both are put back
                    // before the sides are compared case by case. A
                    // case is closed by `rfl` only where the two sides
                    // are the same text: asked to compute, `rfl` unfolds
                    // a sum with a 64-bit literal one successor at a
                    // time and runs out of depth, which no alternative
                    // after it gets to answer.
                    "    (try (set_option linter.unusedSimpArgs false in simp only [HaleWord.ofFin_lit, HaleWord.bit_or_shl, HaleWord.bit_or_shl'])) <;> (repeat' split) <;> first | with_reducible rfl | (apply BitVec.eq_of_toInt_eq; omega) | grind | rfl"
                } else {
                    "    (repeat' split) <;> first | rfl | (apply BitVec.eq_of_toInt_eq; omega) | grind"
                };
                select = format!("{reduce}\n  all_goals\n    apply congrArg some\n{finish}");
                &select
            } else {
                "  simp [run, Expr.eval, Cmp.select, List.getD] <;> grind"
            };
            let args = arguments(arity);
            let (forall, _) = binders(&args);
            let list = args.join(", ");
            let intro = if arity == 0 {
                String::new()
            } else {
                format!("\n  intro {}", args.join(" "))
            };
            // Reduce only the closed decoder. The equality still quantifies
            // over every word in the ABI, including nonlinear products.
            let mut tactic = format!("  conv => lhs; arg 1; cbv\n{tactic}");
            if by_values(f) {
                // An entry and a body that read few input bits between
                // them are compared on every value of those bits, in
                // the kernel. Where that comparison is carried out it
                // decides: the proof above is tried where it is not,
                // or where it holds and only the step from the typed
                // body to its rendering here did not go through. Where
                // it says nothing because the two read too many bits at
                // once, they are compared by cases of one input before
                // the proof above is tried. Each
                // verdict is asked for with `decide`, which fails its
                // alternative on a false one so that the next is tried.
                // Its error for a false verdict is costly to word and
                // is never shown: the last alternative only reports.
                if !text.contains(WORD_FINITE) {
                    text.push_str(WORD_FINITE);
                }
                let body = replay::refinement::word(b.term.as_ref().map_err(|s| s.to_string())?);
                let at: Vec<_> = (0..arity).map(|i| format!("(ρ ⟨{i}, by decide⟩)")).collect();
                let rest = tactic
                    .lines()
                    .map(|line| format!("    {line}"))
                    .collect::<Vec<_>>()
                    .join("\n");
                let convert = model_tactic(checked_value);
                let agreement = if checked_value && arity > 1 {
                    "HaleWasm.agrees_run"
                } else {
                    "HaleWord.finite_agree"
                };
                tactic = format!(
                    "  first
    | have model : ∀ ρ : HaleIR.Inputs {arity}, (fun {vars} : W => {source}) {applied} =
          HaleIR.eval ρ ({body} : HaleIR.Expr {arity} .word) := by
        intro ρ
        {convert}
      have agreed := {agreement} (code := linked_{f})
        (body := ({body} : HaleIR.Expr {arity} .word)) (by decide +kernel)
        (fun i : Fin {arity} => [{list}].getD i.val 0)
      exact agreed.trans (congrArg some (model _).symm)
    | have _ : HaleWord.unsettled linked_{f} ({body} : HaleIR.Expr {arity} .word) = true := by
        decide +kernel
      have model : ∀ ρ : HaleIR.Inputs {arity}, (fun {vars} : W => {source}) {applied} =
          HaleIR.eval ρ ({body} : HaleIR.Expr {arity} .word) := by
        intro ρ
        {MODEL}
      have agreed := HaleWord.staged_agree (code := linked_{f})
        (body := ({body} : HaleIR.Expr {arity} .word)) (by decide +kernel)
        (fun i : Fin {arity} => [{list}].getD i.val 0)
      exact agreed.trans (congrArg some (model _).symm)
    | have _ : HaleWord.unsettled linked_{f} ({body} : HaleIR.Expr {arity} .word) = true := by
        decide +kernel
{rest}
    | have _ : HaleWord.finiteAgree linked_{f} ({body} : HaleIR.Expr {arity} .word) = true := by
        decide +kernel
{rest}
    | fail \"the linked entry is not shown to compute its body: it differs from the body on some value of the input bits they read, or that comparison says nothing and the general proof did not go through\"",
                    vars = args.join(" "),
                    applied = at.join(" "),
                );
            }
            if by_wires(f) {
                // A body of the bit fragment is compared with the
                // decoded expression on its 64 output wires, in the
                // kernel. Where the comparison decides, nothing else is
                // tried. The proof above is tried only where it says
                // nothing: the reader gave something outside the
                // fragment, or a wire mentions too many input bits.
                if !text.contains(WORD_BITS) {
                    text.push_str(WORD_BITS);
                }
                let body = replay::refinement::word(b.term.as_ref().map_err(|s| s.to_string())?);
                let rest = tactic
                    .lines()
                    .map(|line| format!("    {line}"))
                    .collect::<Vec<_>>()
                    .join("\n");
                // A false verdict has to fail its alternative, so that
                // the next one is tried, and `decide` does: a goal left
                // open at the end of a `by` is only reported, and the
                // proof goes on with it admitted. What `decide` would
                // say of a false verdict is costly to word, since it
                // computes the verdict a second time and slowly, so
                // its alternative is never the last: the last one only
                // reports, and a tampered artifact is refused promptly.
                tactic = format!(
                    "  first
    | exact HaleWord.bits_agree (code := linked_{f}) (body := ({body} : HaleIR.Expr {arity} .word))
        (by decide +kernel) (fun i : Fin {arity} => [{list}].getD i.val 0)
    | have _ : HaleWord.undecided linked_{f} ({body} : HaleIR.Expr {arity} .word) = true := by
        decide +kernel
{rest}
    | fail \"the linked entry is not shown to compute its body: the comparison of output bits takes them for different, or it says nothing and the general proof did not go through\""
                );
            }
            writeln!(
                text,
                "
theorem refine_{f} : noHost linked_{f} ∧ {forall}run linked_{f} [{list}] = some {source} := by
  refine ⟨by unfold noHost; first | decide +kernel | fail \"the linked entry was not read, or it reaches a host call\", ?_⟩{intro}
{tactic}

theorem invoke_{f} (rt : HaleWord.Runtime) (h : ABI.live .{convention} rt) :
    {forall}invoke .{convention} {arity} linked_{f} rt (ABI.pack .{convention} rt [{list}]) = some {source} := by{intro}
  exact (invoke_live (abi := .{convention}) (arity := {arity}) linked_{f} rt [{list}] h rfl).trans (refine_{f}.2 {})",
                args.join(" ")
            )
            .unwrap();
            if scratch {
                let vars = args.join(" ");
                writeln!(
                    text,
                    "
theorem scope_{f} (r : Regions) (child : W) (ok : (r.create child).isSome = true) :
    {forall}r.withChild child linked_{f} [{list}] = some ({source}, r) := by{intro}
  exact Regions.balanced r child linked_{f} [{list}] _ ok (refine_{f}.2 {vars})"
                )
                .unwrap();
            }
        } else {
            writeln!(
                text,
                "
theorem invoke_{f} (rt : HaleWord.Runtime) (h : ABI.live .{convention} rt)
    (xs : List W) (n : xs.length = {arity}) :
    invoke .{convention} {arity} linked_{f} rt (ABI.pack .{convention} rt xs) = run linked_{f} xs :=
  invoke_live linked_{f} rt xs h n"
            )
            .unwrap();
        }
    }
    for Binding {
        ordinal: n,
        listed: at_entry,
        function: f,
        property,
        member,
    } in selected
    {
        let entry = &model.entities.functions[f];
        let b = &model.analyses.proof_bodies.functions[&entry.name];
        let mut source_proof = format!("c_{n}");
        let mut label = source_proof.clone();
        if let Some((i, len)) = member {
            label.push_str(&format!("_f{f}"));
            if !matches!(property, Property::Isolation) {
                source_proof.push_str(&".2".repeat(i));
                if i + 1 < len {
                    source_proof.push_str(".1");
                }
            }
        }
        let mut record = json!({"ordinal":n,"function":f,"symbol":entry.name,"theorem":format!("{label}_bytes")});
        if conditional_values.contains(&f)
            || matches!(property, Property::Pair(g) if conditional_values.contains(&g))
        {
            record["requires"] = json!(crate::verbs::buffer_reports::WASM_VALUE_REQUIRES);
        }
        if b.export {
            record["export"] = json!(entry.name);
        }
        if let Property::Pair(g) = property {
            record["other_function"] = json!(g);
            record["other_symbol"] = json!(model.entities.functions[g].name);
        }
        let arity = b.inputs.len();
        let inputs = arguments(arity);
        let list = inputs.join(", ");
        let vars = inputs.join(" ");
        let (forall, lambda) = binders(&inputs);
        let slot = |name: &str| {
            b.inputs
                .iter()
                .position(|s| s == name)
                .ok_or("missing input in linked claim")
        };
        match property {
            Property::Independent(arg) => {
                let mut changed = inputs.clone();
                changed[slot(&arg)?] = "other".into();
                let other_list = changed.join(", ");
                let other_vars = changed.join(" ");
                writeln!(text,"
theorem {label}_bytes : ∀ {vars} other : W, run linked_{f} [{list}] = run linked_{f} [{other_list}] :=
  fun {vars} other => (refine_{f}.2 {vars}).trans ((congrArg some ({source_proof} {vars} other)).trans (refine_{f}.2 {other_vars}).symm)")
            }
            Property::Pair(g)=>writeln!(text,"
theorem {label}_bytes : {forall}run linked_{f} [{list}] = run linked_{g} [{list}] :=
  {lambda}(refine_{f}.2 {vars}).trans ((congrArg some ({source_proof} {vars})).trans (refine_{g}.2 {vars}).symm)"),
            Property::Reference { function: g, theorem } => {
                let reference = &model.entities.functions[g];
                record["reference_function"] = json!(g);
                record["reference_symbol"] = json!(reference.name);
                let word = |name: &str| {
                    model.analyses.proof_bodies.functions[name]
                        .term
                        .as_ref()
                        .map(replay::refinement::word)
                        .map_err(|why| format!("`{name}` {why}"))
                };
                let (code, spec) = (word(&entry.name)?, word(&reference.name)?);
                let convert = model_tactic(conditional_values.contains(&f));
                // The model's theorem lists the group's entries by
                // function id, each once: `at_entry` is this member's.
                let at: Vec<_> = (0..arity).map(|i| format!("(ρ ⟨{i}, by decide⟩)")).collect();
                let (given, applied) = (at.join(", "), at.join(" "));
                let source = replay::expr(b.term.as_ref().map_err(|s| s.to_string())?, None);
                let body = if arity == 0 {
                    source
                } else {
                    format!("(fun {vars} : W => {source}) {applied}")
                };
                writeln!(text,"
theorem {label}_model (ρ : HaleIR.Inputs {arity}) :
    {body} = HaleIR.eval ρ ({code} : HaleIR.Expr {arity} .word) := by
  {convert}

theorem {label}_bytes : HaleReference.Computes (run linked_{f}) ({spec} : HaleIR.Expr {arity} .word) :=
  HaleReference.computes (code := {code})
    (fun ρ => (show run linked_{f} (List.ofFn ρ) = run linked_{f} [{given}] from rfl).trans
      ((refine_{f}.2 {applied}).trans (congrArg some ({label}_model ρ))))
    (fun ρ => HaleReference.member {theorem} {at_entry} (by decide) (by decide +kernel) (by decide) ρ)")
            }
            Property::Result(arg,mul) => {
                let i = slot(&arg)?;
                writeln!(text,"
theorem {label}_bytes : {forall}run linked_{f} [{list}] = some (x{i} * ({mul} : W)) :=
  {lambda}(refine_{f}.2 {vars}).trans (congrArg some ({source_proof} {vars}))")
            }
            Property::Named(name)=>{
                let (_,goal)=model.analyses.proof_bodies.predicates.get(&name).ok_or("missing named specification")?;
                let body=replay::condition(goal,None);
                writeln!(text,"
theorem {label}_bytes : {forall}∃ x{arity} : W, run linked_{f} [{list}] = some x{arity} ∧ {body} :=
  {lambda}⟨_, refine_{f}.2 {vars}, {source_proof} {vars}⟩")
            }
            Property::Contract(spec) => {
                let mut names = b.inputs.clone();
                names.extend_from_slice(&spec.binders);
                let r = names.len();
                let names_lean = arguments(r);
                let (all, proof) = binders(&names_lean);
                let args = names_lean.join(" ");
                let goal = spec.body.bind(&mut |v| match v {
                    Reference::Count(..) | Reference::Element(..) => Err("needs a list layout"),
                    Reference::Reply(_) => Err("needs a record reply"),
                    Reference::Result => Ok(Term::Arg(r)),
                    Reference::Current(x) | Reference::Old(x) => names
                        .iter()
                        .position(|n| n == x)
                        .map(Term::Arg)
                        .ok_or("unknown contract variable"),
                })?;
                let body = replay::condition(&goal, None);
                writeln!(
                    text,
                    "
theorem {label}_bytes : {all}∃ x{r} : W, run linked_{f} [{list}] = some x{r} ∧ {body} :=
  {proof}⟨_, refine_{f}.2 {vars}, {source_proof} {args}⟩"
                )
            }
            Property::Isolation => {
                let md = &model_of[&n];
                writeln!(
                    text,
                    "
theorem {label}_bytes : claim_{n}.holds {md} ∧ noHost linked_{f} :=
  ⟨c_{n}, by unfold noHost; first | decide +kernel | fail \"the linked entry was not read, or it reaches a host call\"⟩"
                )
            }
            Property::Secure=>writeln!(text,"
theorem {label}_bytes : secure entry_{f} :=
  secure_of_quiet entry_{f} (by unfold noHost; first | decide +kernel | fail \"the linked entry was not read, or it reaches a host call\")"),
            Property::Steps(limit) => {
                record["cost_theorem"] = json!(format!("{label}_cost"));
                writeln!(text,"
theorem {label}_bytes : boundedSteps entry_{f} {limit} :=
  within_of_cost entry_{f} {limit} 1 0 (by unfold noHost; first | decide +kernel | fail \"the linked entry was not read, or it reaches a host call\") (by decide +kernel)

theorem {label}_cost (step delay : Nat) : within entry_{f} (delay + step * {limit}) step delay :=
  within_of_steps {label}_bytes step delay")
            }
            Property::Budget(ns,step,delay)=>writeln!(text,"
theorem {label}_bytes : within entry_{f} {ns} {step} {delay} :=
  within_of_cost entry_{f} {ns} {step} {delay} (by unfold noHost; first | decide +kernel | fail \"the linked entry was not read, or it reaches a host call\") (by decide +kernel)"),
            Property::Termination | Property::NoWait if scratched.contains(&f) => {
                record["requires"]=json!("fresh child, successful nonblocking runtime calls");
                writeln!(text,"
theorem {label}_bytes (r : Regions) (child : W) (ok : (r.create child).isSome = true) :
    {forall}∃ y, r.withChild child linked_{f} [{list}] = some (y,r) :=
  {lambda}⟨_, scope_{f} r child ok {vars}⟩")
            }
            Property::Termination | Property::NoWait => {
                let abi = match (wasm, b.export) {
                    (false, false) => "hale64",
                    (true, false) => "hale32",
                    (true, true) => "wasm",
                    (false, true) => "callback",
                };
                writeln!(text, "
theorem {label}_bytes : noHost linked_{f} ∧
    ∀ (rt : HaleWord.Runtime), ABI.live .{abi} rt → ∀ xs : List W, xs.length = {arity} →
      ∃ y, invoke .{abi} {arity} linked_{f} rt (ABI.pack .{abi} rt xs) = some y := by
  have h : noHost linked_{f} := by unfold noHost; first | decide +kernel | fail \"the linked entry was not read, or it reaches a host call\"
  refine ⟨h, ?_⟩
  intro rt live xs n
  rw [invoke_live linked_{f} rt xs live n]
  exact HaleWord.total linked_{f} h xs")
            },
        }
        .unwrap();
        bindings.push(record);
    }
    // The record reader also consumes the session reader's event
    // semantics. Include that interpreter only once in a mixed package.
    session::emit(
        &sessions,
        target,
        &bytes,
        &mut text,
        &mut entries,
        &mut bindings,
    )?;
    heap::emit(
        &states,
        model,
        target,
        &bytes,
        &mut text,
        &mut entries,
        &mut bindings,
    )?;
    heap::emit_reads(&reads, model, target, &bytes, &mut text, &mut bindings)?;
    wasm_count::emit(&counts, target, model, &mut text, &mut entries, &mut bindings)?;
    wasm_service::emit(&services, model, lifecycle, inferred_states, &mut text, &mut entries);
    wasm_service::claims(&services, model, table, theorems, &mut text, &mut bindings);
    let (methods, held) =
        handler::emit(&handlers, model, target, &bytes, &mut text, &mut entries)?;
    handler::claims(
        &held,
        model,
        table,
        theorems,
        stable,
        &mut text,
        &mut bindings,
    );
    wasm_keyed::emit(&keyed, &mut text, &mut entries, &mut bindings);
    let (buffers, linked_buffers) = buffer::emit(&arrays, model, target, &bytes, &mut text)?;
    let (quantized_transfers, linked_mapped, linked_pipelines) = if wasm {
        buffer::quantized::emit_with_runs(
            &linked_buffers,
            model,
            transfers,
            mapped_weights,
            buffer_pipelines,
            true,
            buffer::wasm::emit_run,
            &mut text,
        )?
    } else {
        buffer::quantized::emit(
            &linked_buffers,
            model,
            transfers,
            mapped_weights,
            buffer_pipelines,
            &mut text,
        )?
    };
    let components = if recursive {
        command::program::spine::emit(
            programs, model, checks, table, theorems, &bytes, &mut text, &mut entries, &mut bindings,
        )
    } else {
        Default::default()
    };
    let mut callers = Vec::new();
    let mut native_writers = Vec::new();
    if native_recursive {
        command::program::native_spine::emit(
            checks, table, theorems, target, &bytes, &mut text, &mut entries, &mut bindings,
        )?;
        // The straight-line callers among the claims' members.
        callers = command::program::native_frame::emit(
            checks, table, theorems, target, &bytes, &mut text, &bindings, &entries,
        )?;
        native_writers = command::program::native_output::emit(
            programs, model, checks, table, theorems, target, &bytes, &mut text, &bindings,
            &entries, &callers,
        )?;
    }
    // Methods that are all open leave nothing to check on the linked
    // file. With no bound claim either, there is no artifact proof to
    // write, as when the program has no such method at all.
    let unbound =
        entries.is_empty() && bindings.is_empty() && sessions.is_empty() && strings.is_empty();
    let followed = buffers.iter().any(|b| b["status"] == "linked");
    if unbound && program.is_none() && !followed && components.is_empty() && callers.is_empty() {
        if let Some(row) = buffers.first() {
            return Err(format!(
                "`{}` has no linked proof: {}",
                row["symbol"].as_str().unwrap_or_default(),
                row["reason"].as_str().unwrap_or_default()
            ));
        }
        return Ok(None);
    }
    let only_text =
        bindings.is_empty() && services.is_empty() && methods.is_empty() && !followed;
    if !strings.is_empty() {
        command::machine(&mut text, target);
        text::emit(
            &strings,
            model,
            target,
            &bytes,
            &mut text,
            &mut entries,
            &mut bindings,
        )?;
    }
    // State the scope of each proof explicitly. These are resolved source
    // call sites, not a guess at LLVM's inline decisions. A site is covered
    // by checking the enclosing entry after all optimizations.
    let mut checked = BTreeMap::new();
    let mut subjects = BTreeSet::new();
    for entry in &entries {
        let f = entry["function"].as_u64().ok_or("missing entry id")? as usize;
        subjects.insert(f);
        if let Some(t) = entry["update"].as_str() {
            checked.insert(f, t.to_owned());
        } else if refined.contains(&f) {
            checked.insert(f, format!("refine_{f}"));
        }
    }
    let command = command::emit(
        model,
        target,
        &bytes,
        &mut text,
        &mut checked,
        &subjects,
        !strings.is_empty(),
    )?;
    // A command that cannot be followed leaves the other bindings as
    // they are, with the reason. Alone, it is the package's only linked
    // evidence, and there is no package without it.
    let mut open = None;
    let command = match (command, &program) {
        (None, Some(source)) => {
            let machine = !strings.is_empty();
            let mut proof = String::new();
            std::mem::swap(&mut proof, &mut text);
            let kept = proof.clone();
            match command::program::emit(source, model, target, &bytes, &mut proof, &mut checked, machine) {
                Ok(info) => {
                    text = proof;
                    Some(info)
                }
                Err(reason) if unbound && !followed && components.is_empty() => {
                    return Err(format!("the linked command has no proof: {reason}"))
                }
                Err(reason) => {
                    text = kept;
                    open = Some(reason);
                    None
                }
            }
        }
        (None, None) if wasm && sampled.iter().any(|r| r.get("output").is_some()) => {
            let mut proof = text.clone();
            let info = match sampled.iter().find(|row| crewed(row)) {
                Some(row) => command::crew::emit(
                    model, row, &subjects, &mut checked, &mut proof, target, &bytes,
                ),
                None => command::render::emit(
                    model, sampled, &subjects, &mut checked, &mut proof, &bytes,
                ),
            };
            match info {
                Ok(info) => {
                    text = proof;
                    Some(info)
                }
                Err(reason) => {
                    open = Some(reason);
                    None
                }
            }
        }
        (None, None) if sampled.iter().any(|r| r.get("output").is_some()) => {
            let mut proof = text.clone();
            match command::raster::emit(
                model, sampled, &subjects, &mut checked, &mut proof, target, &bytes,
            ) {
                Ok(info) => {
                    text = proof;
                    Some(info)
                }
                Err(reason) => {
                    open = Some(reason);
                    None
                }
            }
        }
        (command, _) => command,
    };
    let profile = if unbound && command.is_none() && components.is_empty() {
        "hale-buffer-v1"
    } else if unbound && command.is_some() {
        "hale-command-v1"
    } else if !strings.is_empty() {
        if only_text {
            "hale-string-v1"
        } else {
            "hale-mixed-v1"
        }
    } else if !services.is_empty() {
        "hale-receiver-v1"
    } else if !sessions.is_empty() || !keyed.is_empty() {
        "hale-session-v1"
    } else if states.is_empty() && reads.is_empty() {
        "hale-int64-v3"
    } else {
        "hale-receiver-v1"
    };
    let sites = model
        .relations
        .calls
        .iter()
        .filter(|e| subjects.contains(&e.to.index()))
        .map(|e| {
            json!({"caller":model.entities.functions[e.from.index()].name,"site":e.site,
                       "callee":model.entities.functions[e.to.index()].name,
                       "enclosing_theorem":checked.get(&e.from.index())})
        })
        .collect::<Vec<_>>();
    let model_only = theorems
        .iter()
        .filter(|t| !bindings.iter().any(|b| b["ordinal"] == t.ordinal))
        .map(|t| t.ordinal)
        .collect::<Vec<_>>();
    let mut coverage =
        json!({"model_only_ordinals":model_only,"call_sites":sites,"whole_program":false});
    if let Some(reason) = open {
        coverage["open_command"] = json!(reason);
    }
    let mut meta = json!({"profile":profile,"target":target.triple,"size":bytes.len(),"sha256":digest,"entries":entries,"bindings":bindings,"coverage":coverage});
    // A structural helper may also be a separately claimed public
    // entry. It does not select any caller or add a claim binding.
    if !components.byte_transfers.is_empty() {
        meta["byte_transfers"] = json!(components.byte_transfers);
    }
    if !components.partial_groups.is_empty() {
        meta["partial_groups"] = json!(components.partial_groups);
    }
    if !components.parsers.is_empty() {
        meta["parser_results"] = json!(components.parsers);
    }
    if !components.frame_readers.is_empty() {
        meta["frame_readers"] = json!(components.frame_readers);
    }
    if !components.words.is_empty() {
        meta["word_helpers"] = json!(components.words);
    }
    if !components.updates.is_empty() {
        meta["state_updates"] = json!(components.updates);
    }
    if let Some(info) = command {
        meta["command"] = info;
    }
    if !buffers.is_empty() {
        meta["buffers"] = json!(buffers);
    }
    if !callers.is_empty() {
        meta["callers"] = json!(callers);
    }
    if !native_writers.is_empty() {
        meta["output_writers"] = json!(native_writers);
    }
    if !quantized_transfers.is_empty() {
        meta["quantized_transfers"] = json!(quantized_transfers);
    }
    if !linked_mapped.is_empty() {
        meta["mapped_weights"] = json!(linked_mapped);
    }
    if !linked_pipelines.is_empty() {
        meta["buffer_pipelines"] = json!(linked_pipelines);
    }
    if !methods.is_empty() {
        meta["methods"] = json!(methods);
    }
    Ok(Some((text, meta)))
}
