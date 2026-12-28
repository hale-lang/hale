//! A closed command over constructor values. `main` runs in the command
//! replay. The functions it calls run from trees the native readers
//! build, on arenas whose addresses have no value. Every linked call of
//! a source function is compared with the calls the source makes.
//!
//! Nothing here knows what the functions compute. The routines are the
//! functions of the command's own dependency list that the artifact
//! still defines, and the copies the compiler emitted for their types.
mod wasm;
pub(in super::super) mod spine;
pub(in super::super) mod native_spine;
pub(in super::super) mod native_frame;
pub(in super::super) mod native_output;
use super::{super::session, *};
use crate::verbs::check::lean::{replay::structural_calls, structural_functions};
use hale_model::proof::structural::{Function, Sort};
use hale_types::proof::{structural::Proof, Evidence};

const ROUTINES: &str = include_str!("../../../../../../../../../lean/Verification/Routines.lean");
const CALLS: &str = include_str!("../../../../../../../../../lean/Verification/Calls.lean");
const PRINT: &str = include_str!("../../../../../../../../../lean/Verification/WasmPrint.lean");

/// The most code one routine, or `main`, may have.
const WINDOW: u64 = 16 * 1024;
/// The most linked functions one command is followed through.
const ROUTINES_LIMIT: usize = 64;
/// Immutable bytes kept from each address a routine forms, for the
/// tables its jumps read.
const TABLE: usize = 256;

/// Services a routine or `main` calls between the start of the runtime
/// and the print, with their roles in `HaleProgram.serve`.
const SERVICES: [(&str, &str); 7] = [
    ("lotus_arena_alloc", "alloc"),
    ("lotus_arena_alloc_reusable", "alloc"),
    ("lotus_arena_create_subregion", "create"),
    ("lotus_arena_destroy", "release"),
    ("lotus_set_caller_arena", "caller"),
    ("lotus_test_failed", "failed"),
    ("lotus_test_note_pass", "pass"),
];

pub(in super::super) struct Source<'a> {
    ordinal: u32,
    proof: Box<Proof<'a>>,
}

pub(in super::super) fn returns_data(source: &Source<'_>) -> bool {
    wasm::returned::supports(&source.proof)
}

/// The first certified claim whose equations describe the command, one
/// that relates the printed word to its reference when there is one.
/// `checks` is the evaluation that certified the source theorems, so a
/// claim is replayed here under the same settings. One with no evidence
/// here has no command to offer, and keeps its source theorem.
pub(in super::super) fn select<'a>(
    checks: &hale_types::proof::Evaluation<'a, '_>,
    table: &ClaimIrTable,
    theorems: &[Theorem],
    target: TargetSpec,
) -> Option<Source<'a>> {
    let mut found = None;
    for t in theorems {
        let Some(ClaimIr::Proof(q)) = table
            .rows
            .iter()
            .find(|r| r.ordinal == t.ordinal)
            .map(|r| &r.law)
        else {
            continue;
        };
        if !matches!(q.predicate, Predicate::Refines(_)) {
            continue;
        }
        for e in checks.evaluate(q).into_iter().flatten() {
            let Evidence::Structural(proof) = e else {
                continue;
            };
            let Some(command) = crate::verbs::check::lean::structural_command(&proof) else {
                continue;
            };
            let related = proof.observation(command).is_some();
            if target.arch == TargetArch::Wasm32 {
                if !related {
                    continue;
                }
                // Prefer the existing ordered application script whenever
                // a later claim supplies it.
                if wasm::script(&proof).is_none() {
                    if wasm::returned::supports(&proof) {
                        found.get_or_insert(Source {
                            ordinal: t.ordinal,
                            proof,
                        });
                    }
                    continue;
                }
            }
            let source = Source {
                ordinal: t.ordinal,
                proof,
            };
            if related {
                return Some(source);
            }
            found.get_or_insert(source);
        }
    }
    found
}

struct Routine<'a> {
    symbol: String,
    function: Option<usize>,
    window: Window<'a>,
}

/// Every place the code could call directly. x86 instructions have no
/// alignment, so some are not calls. Only the address of a function
/// is followed, and a routine nothing calls proves nothing.
fn targets(w: &Window<'_>, arm: bool) -> BTreeSet<u64> {
    if arm {
        w.bytes
            .chunks_exact(4)
            .enumerate()
            .filter_map(|(i, b)| {
                let x = u32::from_le_bytes(b.try_into().unwrap());
                let d = i64::from(((x << 6) as i32) >> 4);
                (x >> 26 == 0x25 || x >> 26 == 0x05)
                    .then(|| (w.address + 4 * i as u64).wrapping_add_signed(d))
            })
            .collect()
    } else {
        w.bytes
            .windows(5)
            .enumerate()
            .filter(|(_, b)| matches!(b[0], 0xe8 | 0xe9))
            .map(|(i, b)| {
                let d = i32::from_le_bytes(b[1..].try_into().unwrap());
                (w.address + i as u64 + 5).wrapping_add_signed(d.into())
            })
            .collect()
    }
}

/// The file-local functions `main` reaches by direct calls: what the
/// compiler emitted for the source, and the helpers it emitted for
/// their types and assertions. The runtime's own are behind `services`
/// or global, and are not followed.
fn routines<'a>(
    proof: &Proof<'_>,
    target: TargetSpec,
    bytes: &'a [u8],
    file: &object::File<'_>,
    main: &Window<'a>,
    arm: bool,
) -> Result<Vec<Routine<'a>>, String> {
    let program = proof.program;
    let named = structural_functions(proof)
        .into_iter()
        .map(|i| (program.functions[i].name.as_str(), i))
        .collect::<BTreeMap<_, _>>();
    let mut local = BTreeMap::new();
    for s in file.symbols() {
        if s.is_definition() && s.is_local() && s.kind() == object::SymbolKind::Text {
            let Ok(name) = s.name() else { continue };
            let name = if arm {
                name.strip_prefix('_').unwrap_or(name)
            } else {
                name
            };
            local.insert(s.address(), name.to_owned());
        }
    }
    let mut found = BTreeMap::new();
    let mut open = targets(main, arm);
    while let Some(address) = open.pop_first() {
        let Some(symbol) = local
            .get(&address)
            .filter(|_| !found.contains_key(&address))
        else {
            continue;
        };
        // A name defined twice names no function of the source.
        let Ok(window) = window_size(target, bytes, symbol, false, WINDOW) else {
            continue;
        };
        open.extend(targets(&window, arm));
        found.insert(
            address,
            Routine {
                symbol: symbol.clone(),
                function: named.get(symbol.as_str()).copied(),
                window,
            },
        );
        if found.len() > ROUTINES_LIMIT {
            return Err("main reaches too many linked functions".into());
        }
    }
    Ok(found.into_values().collect())
}

/// Immutable data at every address the code forms from its own: LEA
/// with a RIP displacement, or ADRP and the ADD or load that completes it. An
/// address found in the middle of an instruction only adds true bytes.
fn tables(
    file: &object::File<'_>,
    w: &Window<'_>,
    arm: bool,
) -> Result<Vec<(u64, Vec<u8>)>, String> {
    let mut formed = BTreeSet::new();
    if arm {
        let words = w
            .bytes
            .chunks_exact(4)
            .map(|b| u32::from_le_bytes(b.try_into().unwrap()))
            .collect::<Vec<_>>();
        for (i, &x) in words.iter().enumerate() {
            let pc = w.address + 4 * i as u64;
            let imm = u64::from(x >> 5 & 0x7ffff) << 2 | u64::from(x >> 29 & 3);
            let signed = ((imm << 43) as i64) >> 43;
            if x & 0x9f00_0000 == 0x1000_0000 {
                formed.insert(pc.wrapping_add_signed(signed));
            } else if x & 0x9f00_0000 == 0x9000_0000 {
                let page = (pc & !4095).wrapping_add_signed(signed << 12);
                for y in words[i + 1..]
                    .iter()
                    .take(16)
                    .filter(|y| **y >> 5 & 31 == x & 31)
                {
                    let imm = u64::from(y >> 10 & 4095);
                    // ADD, or a load of 16, 8 or 4 bytes from the page.
                    let offset = match y & 0xffc0_0000 {
                        0x9100_0000 => imm,
                        0x3dc0_0000 => 16 * imm,
                        0xf940_0000 | 0xfd40_0000 => 8 * imm,
                        0xb940_0000 => 4 * imm,
                        _ => continue,
                    };
                    formed.insert(page + offset);
                }
            }
        }
    } else {
        for (i, b) in w.bytes.windows(7).enumerate() {
            if matches!(b[0], 0x48 | 0x4c) && b[1] == 0x8d && b[2] & 0xc7 == 5 {
                let d = i32::from_le_bytes(b[3..].try_into().unwrap());
                formed.insert((w.address + i as u64 + 7).wrapping_add_signed(d.into()));
            }
        }
    }
    let mut found = Vec::new();
    for a in formed {
        for segment in file.segments().filter(native::immutable) {
            let data = segment.data().map_err(|e| e.to_string())?;
            let Some(rest) = a
                .checked_sub(segment.address())
                .and_then(|o| data.get(o as usize..))
                .filter(|r| !r.is_empty())
            else {
                continue;
            };
            found.push((a, rest[..rest.len().min(TABLE)].to_vec()));
        }
    }
    Ok(found)
}

/// The constants x86-64 code reads with VEX instructions at a RIP
/// displacement, the operands of the floating-point forms the raster
/// reader runs, and how many bytes each reads: eight, and sixteen for
/// VBLENDVPD. A displacement counts from the instruction's end, after an
/// immediate byte where the form has one: VCMPSD's predicate and
/// VBLENDVPD's register. An address found in the middle of another
/// instruction only adds true bytes.
fn vex_operands(w: &Window<'_>) -> BTreeSet<(u64, usize)> {
    let mut formed = BTreeSet::new();
    let b = w.bytes;
    for i in 0..b.len() {
        // The opcode, the ModRM byte and where the displacement starts.
        let (op, modrm, at, map3) = match b[i] {
            0xc5 if i + 8 <= b.len() => (b[i + 2], b[i + 3], i + 4, false),
            0xc4 if i + 9 <= b.len() => (b[i + 3], b[i + 4], i + 5, b[i + 1] & 0x1f == 3),
            _ => continue,
        };
        if modrm & 0xc7 != 5 {
            continue;
        }
        let d = i32::from_le_bytes(b[at..at + 4].try_into().unwrap());
        let blend = map3 && op == 0x4b;
        let extra = u64::from(op == 0xc2 || blend);
        let end = w.address + at as u64 + 4 + extra;
        formed.insert((end.wrapping_add_signed(d.into()), if blend { 16 } else { 8 }));
    }
    formed
}

/// The constants of `vex_operands` as Lean literals, eight bytes each,
/// with the data `constants` gives: what the raster reader of a
/// command that shades in floating point reads.
pub(in super::super) fn float_constants(
    file: &object::File<'_>,
    w: &Window<'_>,
    arm: bool,
) -> Result<String, String> {
    let mut rows = tables(file, w, arm)?;
    if !arm {
        for (a, width) in vex_operands(w) {
            for segment in file.segments().filter(native::immutable) {
                let data = segment.data().map_err(|e| e.to_string())?;
                let Some(bytes) = a
                    .checked_sub(segment.address())
                    .and_then(|o| data.get(o as usize..o as usize + width))
                else {
                    continue;
                };
                rows.push((a, bytes.to_vec()));
            }
        }
    }
    let rows = rows
        .iter()
        .map(|(a, d)| format!("({a},{},{})", d.len(), number(d)))
        .collect::<Vec<_>>();
    Ok(lean_list(&rows))
}

/// The same data as Lean literals: address, size and bytes.
pub(in super::super) fn constants(
    file: &object::File<'_>,
    w: &Window<'_>,
    arm: bool,
) -> Result<String, String> {
    let rows = tables(file, w, arm)?
        .iter()
        .map(|(a, d)| format!("({a},{},{})", d.len(), number(d)))
        .collect::<Vec<_>>();
    Ok(lean_list(&rows))
}

/// The word arguments of a function, by position.
fn words(f: &Function) -> impl Iterator<Item = (usize, &Sort)> {
    f.inputs
        .iter()
        .enumerate()
        .filter(|(_, s)| **s == Sort::Word)
}

fn fixed_words(text: &mut String, f: &Function, i: usize) {
    for (j, _) in words(f) {
        let xs = (0..f.inputs.len())
            .map(|k| if k == j { " x" } else { " _" })
            .collect::<String>();
        writeln!(
            text,
            "/-- Every call the source makes of `{}` has the same word as argument {j}. -/
def fixed{i}_{j} : Bool :=
  match commandCalls.filterMap (fun | ⟨_,.r{i}{xs}⟩ => some x | _ => none) with
  | [] => false
  | x :: rest => rest.all (· == x)",
            f.name
        )
        .unwrap();
    }
}

fn number(bytes: &[u8]) -> String {
    let mut s = String::from("0x0");
    for b in bytes.iter().rev() {
        write!(s, "{b:02x}").unwrap();
    }
    s
}

/// Whether an address holds a source value, for each type of the
/// claim, and what a completed call of a source function has to be.
fn relation(text: &mut String, source: &Source<'_>, ns: &str, linked: &BTreeMap<usize, u64>) {
    let program = source.proof.program;
    let order = &structural_functions(&source.proof);
    let families = order
        .iter()
        .flat_map(|i| {
            let f = &program.functions[*i];
            f.inputs.iter().chain([&f.result])
        })
        .filter_map(|s| match s {
            Sort::Data(k) => Some(*k),
            Sort::Word => None,
        })
        .collect::<BTreeSet<_>>();
    writeln!(text, "\nnamespace {ns}\nopen HaleIR.Structural HaleProgram").unwrap();
    for k in families {
        writeln!(
            text,
            "/-- The address holds this value of `{}`. -/\ndef held{k} (h : HaleCommand.Heap) : D{k} → Option Nat → Bool",
            program.families[k].record
        )
        .unwrap();
        for (tag, (_, fields)) in program.families[k].variants.iter().enumerate() {
            let xs = (0..fields.len())
                .map(|i| format!(" x{i}"))
                .collect::<String>();
            let checks = fields
                .iter()
                .enumerate()
                .map(|(i, s)| match s {
                    Sort::Word => format!("isWord (field h q {i}) x{i} && "),
                    Sort::Data(j) => format!("held{j} h x{i} (field h q {i}) && "),
                })
                .collect::<String>();
            let q = if fields.is_empty() { "_" } else { "q" };
            writeln!(
                text,
                "  | .c{tag}{xs}, p => (p.bind (node h · {tag})).any fun {q} => {checks}true"
            )
            .unwrap();
        }
    }
    // The compiler builds a word that every caller passes into the
    // function, and then no caller sets its register.
    for i in order.iter().filter(|i| linked.contains_key(i)) {
        let f = &program.functions[*i];
        fixed_words(text, f, *i);
    }
    writeln!(
        text,
        "/-- The call was this one: it went to the function's linked address
    with the call's arguments, except for `omitted` words that are the
    same in every source call (`passed`). The answer has the words the
    function may read and the check that it returned the call's value. -/
def answers (t : Nat) (args : List (Option Nat)) (h : HaleCommand.Heap) (omitted : Nat) :
    (Σ A : Type, Request A) → List (List (Option Nat) × Returns)"
    )
    .unwrap();
    let holds = |s: &Sort, heap: &str, value: &str, place: &str| match s {
        Sort::Word => format!("isWord {place} {value}"),
        Sort::Data(k) => format!("held{k} {heap} {value} {place}"),
    };
    for i in order {
        let f = &program.functions[*i];
        let Some(address) = linked.get(i) else {
            writeln!(text, "  | ⟨_,.r{i}{}⟩ => []", " _".repeat(f.inputs.len())).unwrap();
            continue;
        };
        let xs = (0..f.inputs.len())
            .map(|j| format!(" x{j}"))
            .collect::<String>();
        let checks = f
            .inputs
            .iter()
            .enumerate()
            .map(|(j, s)| {
                let same = holds(s, "h", &format!("x{j}"), "w");
                match s {
                    Sort::Word => format!("(fixed{i}_{j},fun w => {same})"),
                    Sort::Data(_) => format!("(false,fun w => {same})"),
                }
            })
            .collect::<Vec<_>>()
            .join(",");
        // The first argument of a linked function is its arena.
        writeln!(
            text,
            "  | ⟨_,.r{i}{xs}⟩ => match t == {address} with
    | true => (passed omitted [{checks}] args.tail).map fun words =>
      (args.take 1 ++ words,fun v next => {})
    | false => []",
            holds(&f.result, "next", &format!("(f{i}{xs})"), "v")
        )
        .unwrap();
    }
    let table = linked
        .iter()
        .map(|(i, address)| {
            let f = &program.functions[*i];
            format!("({address},{})", words(f).count())
        })
        .collect::<Vec<_>>()
        .join(",");
    writeln!(
        text,
        "/-- A call of a source function is one the source command makes. The
    table has each linked address with the number of its arguments that
    are words. -/
def fromSource (t : Nat) (args : List (Option Nat)) (h : HaleCommand.Heap) :
    List (List (Option Nat) × Returns) :=
  match ([{table}] : List (Nat × Nat)).lookup t with
  | some words => ways (fun omitted => commandCalls.flatMap (answers t args h omitted)) (words+1) 0
  | none => [(args,fun _ _ => true)]
end {ns}"
    )
    .unwrap();
}

pub(in super::super) fn emit(
    source: &Source<'_>,
    model: &ApplicationModel,
    target: TargetSpec,
    bytes: &[u8],
    text: &mut String,
    checked: &mut BTreeMap<usize, String>,
    has_machine: bool,
) -> Result<serde_json::Value, String> {
    let ordinal = source.ordinal;
    let calls = structural_calls(&source.proof, ordinal).ok_or("missing structural command")??;
    let ns = &calls.ns;
    let index = model
        .entities
        .functions
        .iter()
        .position(|f| f.kind == FunctionKind::Free && f.name == "main")
        .ok_or("the command has no main")?;
    if target.arch == TargetArch::Wasm32 {
        return wasm::emit(
            source,
            index,
            &calls.text,
            calls.reference.as_ref(),
            text,
            checked,
        );
    }
    let program = source.proof.program;
    let arm = target.arch == TargetArch::Aarch64;
    let file = object::File::parse(bytes).map_err(|e| e.to_string())?;
    let main = window_size(target, bytes, "main", true, WINDOW)?;
    let routines = routines(&source.proof, target, bytes, &file, &main, arm)?;
    let mut roles = Vec::new();
    for (symbol, role) in SERVICES {
        // A service the linker dropped has no caller.
        if native_window::defined(target, bytes, symbol, true)? {
            roles.push((
                window_size(target, bytes, symbol, true, WINDOW)?.address,
                role,
            ));
        }
    }

    if !has_machine {
        machine(text, target);
    }
    session::events(text);
    for theory in [ROUTINES, CALLS, PRINT] {
        text.push_str(theory);
    }
    text.push_str(&calls.text);
    let linked = routines
        .iter()
        .filter_map(|r| Some((r.function?, r.window.address)))
        .collect::<BTreeMap<_, _>>();
    relation(text, source, ns, &linked);

    let quiet = json!(routines
        .iter()
        .map(|r| r.window.address)
        .chain(roles.iter().map(|r| r.0))
        .collect::<Vec<_>>());
    let reader = if arm { "readArm" } else { "readSys" };
    let mut table = Vec::new();
    let mut info = Vec::new();
    for (n, r) in routines.iter().enumerate() {
        let data = constants(&file, &r.window, arm)?;
        writeln!(
            text,
            "\n-- `{}`\ndef routine_{n} : HaleProgram.Routine := HaleProgram.{reader} {quiet}\n  ⟨{},{},{},{}⟩",
            r.symbol,
            r.window.address,
            r.window.bytes.len(),
            number(r.window.bytes),
            data
        )
        .unwrap();
        table.push(format!("({},routine_{n})", r.window.address));
        let mut row = json!({"symbol":r.symbol,"address":r.window.address,
            "offset":r.window.offset,"size":r.window.bytes.len()});
        if let Some(i) = r.function {
            row["function"] = json!(program.functions[i].name);
        }
        info.push(row);
    }
    let order = if arm {
        "[0,1,2,3,4,5,6,7,500,501,502,503,504,505,506,507]"
    } else {
        "[7,6,2,1,8,9,500,501,502,503,504,505,506,507]"
    };
    let services = roles
        .iter()
        .map(|(a, r)| format!("({a},.{r})"))
        .collect::<Vec<_>>();
    writeln!(
        text,
        "\ndef commandProgram : HaleProgram.Program :=\n  ⟨{order},{},\n  {},{ns}.fromSource⟩",
        lean_list(&table),
        lean_list(&services)
    )
    .unwrap();
    let formats = literal_addresses(bytes, b"%lld\n\0")?;
    let run = native::encode(
        runtime_symbols(),
        &formats,
        "[]",
        WINDOW,
        target,
        bytes,
        text,
    )?;
    writeln!(
        text,
        "
def sourceCommand : HaleCommand.Result := ⟨.signed {ns}.sourcePrinted.toNat,[],0,0⟩

def targetCommand : Option HaleCommand.Result :=
  {run} none (some commandProgram.enter) {} 8192 {}

theorem command_checked : HaleCommand.agrees sourceCommand targetCommand := by
  unfold HaleCommand.agrees sourceCommand
  first
    | decide +kernel
    | fail \"the linked command does not print the source's line in the source's steps\"
",
        calls.checks,
        constants(&file, &main, arm)?
    )
    .unwrap();
    let mut command = json!({"function":index,"symbol":"main","theorem":"command_checked",
        "evidence":"instruction-semantics","ordinal":ordinal,"calls":"command_calls",
        "observation":"one signed line, exit code zero, passed assertions, and the arguments and result of every linked call of a source function",
        "requires":"quiescent runtime, valid stack, successful runtime contracts and host calls, and arena blocks that are fresh and disjoint",
        "host":"successful signed decimal formatting with one trailing newline and no other output",
        "assertions":calls.checks,"prints":"command_prints","routines":info,
        "receivers":[],"offsets":[],"storage":[],"commits":0});
    match &calls.reference {
        Some((word, checks)) => {
            let outcome = format!("c_{ordinal}_outcome");
            let passed = (0..*checks).fold("same".to_owned(), |h, _| {
                format!("(HaleIR.Structural.Command.printed_of_check {h})")
            });
            writeln!(
                text,
                "open {ns} in
/-- The word the claim's reference gives the command's data. -/
def referencePrinted : BitVec 64 := {word}

open {ns} in
theorem command_reference : sourcePrinted = referencePrinted := by
  have same := ({outcome} _).mp command_calls.executes
  unfold specifiedResult at same
  exact Option.some.inj {passed}

theorem command_prints :
    HaleIR.PrintsWord HaleWasm.stdout HaleWasm.status (fun _ : Unit => True)
      (fun _ => targetCommand) (fun _ => referencePrinted) :=
  (HaleWasm.prints {ns}.sourcePrinted command_checked rfl rfl).transfer
    (fun _ _ => command_reference)"
            )
            .unwrap();
            command["reference_outcome"] = json!(outcome);
        }
        None => writeln!(
            text,
            "theorem command_prints :
    HaleIR.PrintsWord HaleWasm.stdout HaleWasm.status (fun _ : Unit => True)
      (fun _ => targetCommand) (fun _ => {ns}.sourcePrinted) :=
  HaleWasm.prints {ns}.sourcePrinted command_checked rfl rfl"
        )
        .unwrap(),
    }
    checked.insert(index, "command_checked".into());
    Ok(command)
}
