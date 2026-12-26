//! A sampled command whose cells are computed by several workers. The
//! source proof has a crew: tasks, a collector and the reference. On a
//! native target each task's thread and the collector's handler are
//! found in the linked file by their symbols, and a wrong hint makes a
//! reading fail. A Wasm32 module has one thread and its `main` calls the
//! workers. There the reader is given names, and finds the rest in the
//! module. The readers in NativeCrew.lean and WasmCrew.lean say what the
//! code sends, adds and prints, and one theorem for each worker and one
//! for the handler compare it with the source.
use super::raster::{binary64, libraries, numeric, shared, transfers};
use super::*;
use crate::verbs::lean_evidence::lean_list;
use crate::verbs::lean_evidence::sampling::CrewInput;
use object::{Object, ObjectSymbol};
use serde_json::Value;

const LINKED: &str = include_str!("../../../../../../../../../lean/Verification/LinkedCrew.lean");
const READER: &str = include_str!("../../../../../../../../../lean/Verification/NativeCrew.lean");
const MODULE: &str = include_str!("../../../../../../../../../lean/Verification/WasmCrew.lean");
// Workers that shade in floating point: what a cell's jobs may be off
// by, in any order, from the numerical contract of their draws.
const SHADED: &str = include_str!("../../../../../../../../../lean/Verification/FleetNumeric.lean");
const LIMIT: u64 = 64 * 1024;

/// Services that a worker, its thread's entry or the handler calls and
/// that are no step of a crew.
const QUIET: [&str; 10] = [
    "lotus_arena_create_subregion",
    "lotus_arena_destroy",
    "lotus_caller_arena_or_global",
    "lotus_set_caller_arena",
    "lotus_bus_queue_drain",
    "lotus_obs_note_publisher",
    "lotus_obs_note_consumer_locus",
    "lotus_domain_here",
    "lotus_pinned_start_ready",
    "lotus_pinned_start_await_go",
];

struct Symbols<'a> {
    file: object::File<'a>,
    arm: bool,
}

impl<'a> Symbols<'a> {
    fn plain<'n>(&self, name: &'n str) -> &'n str {
        if self.arm {
            name.strip_prefix('_').unwrap_or(name)
        } else {
            name
        }
    }

    fn address(&self, name: &str) -> Result<u64, String> {
        let mut found = self
            .file
            .symbols()
            .filter(|s| s.section_index().is_some())
            .filter(|s| s.name().is_ok_and(|n| self.plain(n) == name))
            .map(|s| s.address());
        match (found.next(), found.next()) {
            (Some(a), None) => Ok(a),
            _ => Err(format!("the linked file has no single `{name}`")),
        }
    }

    /// The threads' entries for one locus, in the order they were made.
    /// LLVM numbers every entry after the first.
    fn entries(&self, locus: &str) -> Vec<String> {
        let base = format!("__pinned_main_{locus}");
        let mut found = self
            .file
            .symbols()
            .filter_map(|s| Some(self.plain(s.name().ok()?).to_owned()))
            .filter_map(|n| {
                let rest = n.strip_prefix(&base)?;
                let at = if rest.is_empty() {
                    0
                } else {
                    rest.strip_prefix('.')?.parse::<u64>().ok()?
                };
                Some((at, n))
            })
            .collect::<BTreeMap<_, _>>()
            .into_values()
            .collect::<Vec<_>>();
        found.dedup();
        found
    }
}

/// Where the cells of a worker start, as offsets in its `run`: one for
/// each send. In a loop that draws and sends it is the target of the
/// shortest backward branch around both. After an earlier send it is the
/// next instruction, where the loop is unrolled. The first cell starts
/// at the latest after the last service that is called before a draw.
fn starts(run: &Window<'_>, arm: bool, draw: u64, send: u64, quiet: &[u64]) -> Vec<u64> {
    let (calls, branches) = transfers(run, arm);
    let width = if arm { 4 } else { 5 };
    let sites = |to: u64| calls.iter().filter(move |c| c.1 == to).map(|c| c.0);
    let first = sites(draw).min().unwrap_or(run.address);
    let mut after = calls
        .iter()
        .filter(|(at, to)| *at < first && quiet.contains(to))
        .map(|(at, _)| at + width)
        .max()
        .unwrap_or(run.address);
    let mut found = vec![];
    let mut looped = true;
    for at in sites(send).collect::<BTreeSet<_>>() {
        let head = branches
            .iter()
            .filter(|(from, to)| *to >= run.address && *to < at && at < *from)
            .filter(|(from, to)| sites(draw).any(|d| to < &d && d < *from))
            .min_by_key(|(from, to)| from - to)
            .map(|(_, to)| *to);
        looped = head.is_some_and(|head| head >= after);
        let head = head.unwrap_or(after);
        found.push(head.max(after) - run.address);
        after = at + width;
    }
    // Outside a loop, the code after the last send returns, or it is a cell whose send is
    // earlier in the code.
    if !looped {
        found.push(after - run.address);
    }
    found
}

/// The subject number a worker sends under: the literal last put in the
/// second argument's register before its first send. The service finds
/// the subscribers by it.
fn subject(run: &Window<'_>, arm: bool, send: u64) -> Option<u64> {
    let (calls, _) = transfers(run, arm);
    let at = calls.iter().filter(|c| c.1 == send).map(|c| c.0).min()?;
    let code = &run.bytes[..usize::try_from(at - run.address).ok()?];
    let word = |b: &[u8]| u32::from_le_bytes([b[0], b[1], b[2], b[3]]);
    if arm {
        code.rchunks_exact(4).take(32).map(word).find_map(|w| {
            if w == 0x2a1f_03e1 {
                Some(0) // MOV W1,WZR.
            } else {
                (w & 0xffe0_001f == 0x5280_0001).then_some(u64::from(w >> 5 & 0xffff))
            }
        })
    } else {
        (code.len().saturating_sub(96)..code.len())
            .rev()
            .find_map(|i| {
                let b = &code[i..];
                if b.starts_with(&[0x31, 0xf6]) {
                    Some(0) // XOR ESI,ESI.
                } else {
                    (b[0] == 0xbe && b.len() >= 5).then(|| u64::from(word(&b[1..])))
                }
            })
    }
}

/// What the readers are applied to, and the names of the code they
/// read, from the linked file and the names in the source crew's row.
pub(in crate::verbs::check::lean::artifact::entry) fn inputs(
    target: TargetSpec,
    bytes: &[u8],
    row: &Value,
) -> Result<(Vec<CrewInput>, Value), String> {
    let out = &row["output"];
    let crew = &out["crew"];
    if target.arch == TargetArch::Wasm32 {
        return module(row);
    }
    let arm = match (target.arch, target.os) {
        (TargetArch::Aarch64, TargetOs::MacOs) => true,
        (TargetArch::X86_64, TargetOs::Linux) => false,
        _ => return Err("linked workers have no reader for this target".into()),
    };
    let text = |v: &Value| {
        v.as_str()
            .map(str::to_owned)
            .ok_or("missing name in a crew")
    };
    let number = |v: &Value| v.as_u64().ok_or("missing number in a crew");
    let tasks = crew["tasks"].as_array().ok_or("missing crew tasks")?;
    if crew["threads"].as_u64() != Some(tasks.len() as u64) {
        return Err("the workers do not all have a thread of their own".into());
    }
    let file = object::File::parse(bytes).map_err(|e| e.to_string())?;
    let symbols = Symbols { file, arm };
    let all = |names: &[&str]| -> Vec<u64> {
        names
            .iter()
            .filter_map(|n| symbols.address(n).ok())
            .collect()
    };
    let window = |name: &str| window_size(target, bytes, name, false, LIMIT);
    let image = |w: &Window<'_>| {
        let mut s = format!("⟨{},{},0x0", w.address, w.bytes.len());
        for b in w.bytes.iter().rev() {
            write!(s, "{b:02x}").unwrap();
        }
        s + ",[],[],[],[],[],0,0,[]⟩"
    };
    const IMAGE: &str = "HaleCommand.Image";
    let draw = symbols.address("lotus_rand_next_int")?;
    let send = symbols.address("lotus_bus_dispatch_static")?;
    let quiet = all(&QUIET);
    let topic = json!(text(&crew["topic"])?);
    let (ordinal, slot) = (number(&row["ordinal"])?, number(&row["slot"])?);
    let sweep = format!("sweep_{ordinal}_{slot}");

    let mut defs: Vec<CrewInput> = vec![];
    let mut code = vec![];
    let mut runs = BTreeMap::new();
    // Whether a worker computes in binary64, which adds a premise to the row.
    let mut float = false;
    let mut taken = BTreeMap::<String, usize>::new();
    let mut threads = vec![];
    let mut id = None;
    for (i, t) in tasks.iter().enumerate() {
        let locus = text(&t["locus"])?;
        // The locus holds its arena, then its fields, then the counts of
        // its restarts and their bound, then the quarantine word.
        let zero = 8 * (number(&t["fields"])? + 3);
        let run = format!("{locus}.run");
        if !runs.contains_key(&locus) {
            let w = window(&run)?;
            let cells = starts(&w, arm, draw, send, &quiet);
            if cells.is_empty() || cells.len() > 64 {
                return Err(format!("`{run}` has no direct sends, or too many"));
            }
            let number = subject(&w, arm, send)
                .ok_or_else(|| format!("the subject number of `{run}` was not found"))?;
            if *id.get_or_insert(number) != number {
                return Err("the workers send under different subject numbers".into());
            }
            let at = runs.len();
            defs.push((format!("crewRun_{at}"), IMAGE, image(&w)));
            defs.push((
                format!("crewData_{at}"),
                "List (Nat × Nat × Nat)",
                program::constants(&symbols.file, &w, arm)?,
            ));
            float |= binary64(w.bytes, arm);
            // The binary64 constants an x86-64 `run` reads relative to its
            // instruction pointer. ARM64 forms their addresses, which the
            // data above covers.
            if !arm {
                defs.push((
                    format!("crewFloats_{at}"),
                    "List (Nat × Nat × Nat)",
                    program::float_constants(&symbols.file, &w, arm)?,
                ));
            }
            runs.insert(locus.clone(), (at, cells));
        }
        let (at, cells) = runs[&locus].clone();
        let entries = symbols.entries(&locus);
        let next = taken.entry(locus.clone()).or_default();
        let entry = entries
            .get(*next)
            .ok_or_else(|| format!("no thread entry for worker {i}"))?;
        *next += 1;
        defs.push((format!("crewEntry_{i}"), IMAGE, image(&window(entry)?)));
        threads.push((i, at, zero, cells.clone(), number(&t["draws"])?));
        code.push(json!({"entry":entry, "run":run, "cells":cells}));
    }
    for (locus, n) in &taken {
        if symbols.entries(locus).len() != *n {
            return Err(format!(
                "`{locus}` has a thread that is no worker of the crew"
            ));
        }
    }
    let collector = text(&crew["collector"])?;
    let handler = format!("__hwrap_{collector}_{}", text(&crew["handler"])?);
    let w = window(&handler)?;
    let cells = number(&crew["cells"])?;
    // The same layout. Its fields are the cells and the counter. It is
    // neither quarantined nor asked to drain.
    let zero = [8 * (cells + 4), 8 * (cells + 6)];
    let counter = 8 * (number(&crew["counter"])? + 1);
    defs.push(("crewHandler".into(), IMAGE, image(&w)));
    defs.push((
        "crewPrints".into(),
        "List (Nat × Nat × Nat)",
        program::constants(&symbols.file, &w, arm)?,
    ));
    let locals = if arm {
        vec![tls_slot(target, bytes, "lotus_wait_frame")?]
    } else {
        vec![]
    };
    defs.push((
        "crewQuiet".into(),
        "HaleRaster.Crew.Quiet",
        format!(
            "⟨{},[({},4),({},8)],{}⟩",
            lean_list(&quiet),
            symbols.address("lotus_obs_live")?,
            symbols.address("lotus_process_draining_flag")?,
            lean_list(&locals),
        ),
    ));
    defs.push((
        "crewOrder".into(),
        "List Nat",
        json!(crew["payload"]).to_string(),
    ));
    let (arch, forms) = if arm {
        ("HaleRaster.Native.arm.arch", "HaleRaster.Crew.armForms")
    } else {
        (
            "(HaleRaster.Native.sys []).arch",
            "HaleRaster.Crew.sysForms",
        )
    };
    let id = id.ok_or("a crew without workers")?;
    for (i, at, zero, starts, draws) in threads {
        let arch = if arm {
            arch.to_owned()
        } else {
            format!("(HaleRaster.Native.sys [] crewFloats_{at}).arch")
        };
        defs.push((
            format!("crewThread_{i}"),
            "Option HaleRaster.Crew.Worked",
            format!(
                "HaleRaster.Crew.threaded {arch} {forms} crewQuiet [{zero}] crewEntry_{i} crewRun_{at}
    ⟨{draw},{sweep}.domain,{send},{id},{topic},{draws},{},crewData_{at},crewOrder⟩ {}",
                lean_list(&starts),
                number(&crew["messages"])?
            ),
        ));
    }
    let roles = imports::resolve(native::imported, &symbols.file, bytes)?;
    let role = |r: &str| {
        roles
            .iter()
            .filter_map(|(a, x)| (x == r).then_some(*a))
            .collect::<Vec<_>>()
    };
    defs.push((
        "crewCollector".into(),
        "Option HaleRaster.Crew.Handled",
        format!(
            "HaleRaster.Crew.collected {arch} {forms} crewQuiet {} {counter} crewHandler
    {} {} crewPrints crewOrder {sweep}.prefixLines",
            lean_list(&zero),
            lean_list(&role("putLine")),
            lean_list(&role("print"))
        ),
    ));
    Ok((
        defs,
        if float {
            json!({"threads":code, "handler":handler, "subject":id, "arithmetic":"binary64"})
        } else {
            json!({"threads":code, "handler":handler, "subject":id})
        },
    ))
}

/// What the reader of a Wasm32 module is applied to.
fn module(row: &Value) -> Result<(Vec<CrewInput>, Value), String> {
    let crew = &row["output"]["crew"];
    let text = |v: &Value| {
        v.as_str()
            .map(str::to_owned)
            .ok_or("missing name in a crew")
    };
    let number = |v: &Value| v.as_u64().ok_or("missing number in a crew");
    let tasks = crew["tasks"].as_array().ok_or("missing crew tasks")?;
    if crew["threads"].as_u64() != Some(0) {
        return Err("a Wasm32 module has no threads for the workers".into());
    }
    let sweep = format!(
        "sweep_{}_{}",
        number(&row["ordinal"])?,
        number(&row["slot"])?
    );
    let topic = json!(text(&crew["topic"])?);
    let mut runs = BTreeMap::new();
    let mut defs: Vec<CrewInput> = vec![];
    let mut workers = vec![];
    for (i, t) in tasks.iter().enumerate() {
        let run = format!("__coop_pool_run_{}", text(&t["locus"])?);
        // The quarantine word and the word that asks a locus to drain.
        let fields = number(&t["fields"])?;
        runs.insert(run.clone(), [8 * (fields + 3), 8 * (fields + 5)]);
        defs.push((
            format!("crewThread_{i}"),
            "Option HaleRaster.Crew.Worked",
            format!(
                "HaleRaster.Crew.Linear.threaded artifactBytes crewMain {} {i} {} {topic}
    {sweep}.domain {} {} {}",
                tasks.len(),
                json!(run),
                number(&t["draws"])?,
                crew["payload"],
                number(&crew["messages"])?
            ),
        ));
        workers.push(run);
    }
    let runs = runs
        .iter()
        .map(|(run, zero)| format!("({}, {zero:?})", json!(run)))
        .collect::<Vec<_>>()
        .join(", ");
    defs.insert(
        0,
        (
            "crewMain".into(),
            "Option HaleRaster.Crew.Linear.Launch",
            format!("HaleRaster.Crew.Linear.started artifactBytes [{runs}]"),
        ),
    );
    let handler = format!(
        "__hwrap_{}_{}",
        text(&crew["collector"])?,
        text(&crew["handler"])?
    );
    let cells = number(&crew["cells"])?;
    defs.push((
        "crewCollector".into(),
        "Option HaleRaster.Crew.Handled",
        format!(
            "HaleRaster.Crew.Linear.collected artifactBytes crewMain {:?} {} {}
    {} {sweep}.prefixLines",
            [8 * (cells + 4), 8 * (cells + 6)],
            8 * (number(&crew["counter"])? + 1),
            json!(handler),
            crew["payload"],
        ),
    ));
    Ok((defs, json!({"workers":workers, "handler":handler})))
}

pub(in crate::verbs::check::lean::artifact::entry) fn emit(
    model: &ApplicationModel,
    row: &Value,
    subjects: &BTreeSet<usize>,
    checked: &mut BTreeMap<usize, String>,
    text: &mut String,
    target: TargetSpec,
    bytes: &[u8],
) -> Result<Value, String> {
    let out = &row["output"];
    let member = out["member"].as_u64().ok_or("missing sampled member")? as usize;
    if !subjects.contains(&member) || !checked.contains_key(&member) {
        return Err("sampled command has no independent member binding".into());
    }
    let index = model
        .entities
        .functions
        .iter()
        .position(|f| f.kind == FunctionKind::Free && f.name == "main")
        .ok_or("sampled command has no entry")?;
    let (defs, code) = inputs(target, bytes, row)?;
    let wasm = target.arch == TargetArch::Wasm32;
    let own: &[&str] = if wasm {
        super::render::machine(text);
        shared(text);
        &[LINKED, READER, MODULE]
    } else {
        libraries(text, target, target.arch == TargetArch::Aarch64);
        &[LINKED, READER]
    };
    let shaded = row["output"]["visibility"]["status"] == "checked";
    if shaded {
        numeric(text);
    }
    for &lib in own.iter().chain(if shaded { &[SHADED][..] } else { &[] }) {
        if !text.contains(lib) {
            text.push_str(lib);
        }
    }
    for (name, ty, value) in defs {
        write!(text, "\ndef {name} : {ty} :=\n  {value}\n").unwrap();
    }
    let sweep = out["command"].as_str().ok_or("missing sample sweep")?;
    let proof = row["theorem"].as_str().ok_or("missing sample proof")?;
    let entry = out["crew"]["entry"].as_str().ok_or("missing crew")?;
    let axes = out["axes"]
        .as_array()
        .ok_or("missing sample dimensions")?
        .len();
    let workers = out["crew"]["tasks"].as_array().map_or(0, Vec::len);
    // A crew whose code is integer arithmetic proves, of each worker, that
    // no cell of it computes in binary64; one in binary64 has that premise.
    // The package's theorem then names its arithmetic on its own.
    let float = code["arithmetic"] == "binary64";
    let (works, staffed) = if float {
        ("Works", "crew_thread_{i}")
    } else {
        ("WorksInteger", "crew_thread_{i}.works")
    };
    let mut staff = String::from("trivial");
    for i in (0..workers).rev() {
        let thread = staffed.replace("{i}", &i.to_string());
        staff = format!("⟨{thread}, {staff}⟩");
    }
    for i in 0..workers {
        write!(
            text,
            "
theorem crew_thread_{i} :
    HaleRaster.Crew.{works} {sweep} {proof}_output {axes} {entry}_{i} crewThread_{i} := by
  unfold HaleRaster.Crew.{works}
  first | decide +kernel | fail \"the linked code of worker {i} was not read as the source's task, or a summand differs from the source on a value of its draw\"
"
        )
        .unwrap();
    }
    let list = (0..workers)
        .map(|i| format!("crewThread_{i}"))
        .collect::<Vec<_>>()
        .join(", ");
    write!(
        text,
        "
theorem crew_collector : crewCollector.any (·.matches {sweep} {axes} {entry}) = true := by
  first | decide +kernel | fail \"the linked handler was not read as the source's collector\"

theorem command_rendered :
    HaleRaster.Crew.Corresponds {sweep} {proof}_output
      (HaleRaster.Crew.linked [{list}] crewCollector) :=
  HaleRaster.Crew.certified {proof}_output (by decide +kernel : {entry}.partitions {sweep} = true)
    {staff} crew_collector
"
    )
    .unwrap();
    checked.insert(index, "command_rendered".into());
    Ok(crate::verbs::lean_evidence::sampling::linked_crew(
        index, row, &code, wasm,
    ))
}
