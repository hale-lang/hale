//! Check universal recursive maps read from a linked native file
//! (`HaleNative.Spine`) against the imported group, and, when the linked
//! file is supplied, the windows and runtime addresses the reader was
//! given against that file. A projection, copy theorem or closed command
//! cannot occupy a member slot.
#[path = "native_spine_x86.rs"]
mod x86;
use super::{native_window, ordinal, rows, theorem, BTreeMap, Decl, Value};
use std::collections::BTreeSet;
use hale_types::proof::structural::Capacity;
use crate::verbs::lean_evidence::{label, lean_list};
use std::fmt::Write;

/// The premises of a native recursive binding, as the emitter states them.
const REQUIRES: &str = "linked native file, faithful private symbols, live parent arena, well-formed immutable constructor input, sufficient stack, successful fresh aligned disjoint allocations and noninterfering arena operations";
/// The most code a worker or its copier may have.
const CODE: u64 = 16 * 1024;
const ALLOCS: [&str; 2] = ["lotus_arena_alloc", "lotus_arena_alloc_reusable"];
const ROLES: [(&str, &str); 3] = [
    ("create", "lotus_arena_create_subregion"),
    ("set", "lotus_set_caller_arena"),
    ("release", "lotus_arena_destroy"),
];

/// Whether the package's recursive bindings are native: its target is
/// not Wasm32 and an entry carries a worker window.
pub(super) fn native(m: &Value) -> bool {
    let a = &m["artifact"];
    !a["target"].as_str().is_some_and(|t| t.starts_with("wasm32"))
        && a["entries"]
            .as_array()
            .into_iter()
            .flatten()
            .any(|e| e.get("worker").is_some())
}

fn ns_of(invocation: &str) -> Result<(u64, u64), String> {
    let rest = invocation
        .strip_prefix("c_")
        .and_then(|s| s.strip_suffix("_map"))
        .ok_or("invalid native recursive invocation")?;
    let (id, f) = rest.split_once("_f").ok_or("invalid native recursive invocation")?;
    Ok((
        id.parse().map_err(|_| "invalid native recursive invocation")?,
        f.parse().map_err(|_| "invalid native recursive invocation")?,
    ))
}

pub(super) fn checks(m: &Value, ds: &BTreeMap<String, Decl>) -> Result<String, String> {
    let a = &m["artifact"];
    let arm = a["target"].as_str().is_some_and(|t| t.starts_with("aarch64"));
    let mut groups: BTreeMap<u64, (u64, usize, BTreeMap<u64, String>)> = BTreeMap::new();
    let mut tests = String::new();
    for row in a["bindings"].as_array().into_iter().flatten() {
        // A writer read by a worker with words: the reader is checked as
        // an initialized worker, and its prior stage below.
        let composed = row["observation"] == "composed-recursive-image";
        let initialized = composed || row["observation"] == "initialized-recursive-image";
        if row["observation"] != "recursive-image" && !initialized {
            continue;
        }
        let id = ordinal(row)?;
        let claim = format!("c_{id}");
        let root = theorem(row, "theorem")?;
        let uses = ds.get(root).ok_or("missing binding declaration")?;
        let field = |k: &str| row[k].as_u64().ok_or_else(|| format!("missing recursive {k}"));
        let (f, i, r) = (field("function")?, field("structural_member")?, field("structural_reference")?);
        let text = |k: &str| {
            row[k]
                .as_str()
                .filter(|s| !s.is_empty())
                .ok_or_else(|| format!("missing recursive {k}"))
        };
        let (symbol, copier) = (text("symbol")?, text("copier")?);
        let ns = format!("NativeMap{id}_{f}");
        let exec = format!("c_{id}_f{f}_map");
        let refinement = format!("c_{id}_f{f}_copy");
        let source = format!("HaleIR.Equations{id}");
        let mut es = rows(a, "entries")?.iter().filter(|e| e["invocation"] == exec);
        let entry = es.next().ok_or("missing recursive invocation")?;
        let evidence = label("native_spine", &serde_json::json!([row, entry]));
        // A worker that carries words: its initial words, how many it
        // forwards and where its control word sits among them.
        let (worker, values, control, keys) = if initialized {
            let worker = field("structural_worker")?;
            let initial = row["initial_words"]
                .as_array()
                .filter(|a| !a.is_empty())
                .ok_or("missing initial words")?
                .iter()
                .map(|x| x.as_i64().map(|v| format!("({}#64)", v as u64)).ok_or("invalid initial word"))
                .collect::<Result<Vec<_>, _>>()?;
            let forwarded = match row.get("forwarded_words") {
                None => 0,
                Some(v) => v.as_u64().filter(|n| (1..30).contains(n)).ok_or("invalid forwarded words")? as usize,
            };
            let control = match row.get("initial_offset") {
                None => forwarded,
                Some(v) => v.as_u64().filter(|k| (*k as usize) < forwarded).ok_or("invalid initializer position")? as usize,
            };
            let mut values = (1..=forwarded).map(|j| format!("x{j}")).collect::<Vec<_>>();
            values.splice(control..control, initial);
            let keys = 10 + usize::from(composed) + usize::from(row.get("forwarded_words").is_some())
                + usize::from(row.get("initial_offset").is_some())
                + usize::from(row.get("capacity").is_some());
            (worker, values, control, keys)
        } else {
            (i, Vec::new(), 0, 8)
        };
        let forwarded = if initialized { values.len() - row["initial_words"].as_array().map_or(0, Vec::len) } else { 0 };
        let vars = (1..=forwarded).map(|j| format!("x{j}")).collect::<Vec<_>>();
        let extra = vars.iter().map(|v| format!(" {v}")).collect::<String>();
        let relation = if initialized { "Processes" } else { "Runs" };
        let induction = if initialized { format!("c_{id}_f{f}_all") } else { exec.clone() };
        if es.next().is_some()
            || root != format!("c_{id}_f{f}_bytes")
            || entry["function"] != f
            || entry["symbol"] != symbol
            || entry["abi"] != "hale-arena"
            || entry["arity"] != 1 + values.len()
            || entry.get("forwarded").is_some() != initialized
            || entry.get("prior").is_some() != composed
            || (initialized && entry["forwarded"] != control)
            || entry["evidence"] != "instruction-semantics"
            || entry["requires"] != REQUIRES
            || entry["refinement"] != refinement
            || entry["worker"]["symbol"] != symbol
            || entry["copier"]["symbol"] != copier
            || row.as_object().is_some_and(|o| o.len() != keys)
            || !ds
                .get(&claim)
                .is_some_and(|d| d.type_uses.contains("HaleIR.ReturnsLike"))
            || !uses.proof_uses.contains(&claim)
            || !uses.proof_uses.contains(&exec)
            || !uses.type_uses.contains(&format!("HaleNative.Spine.{relation}"))
            || !ds
                .get(&format!("{ns}.entry"))
                .is_some_and(|d| d.proof_uses.contains(&format!("{ns}.{evidence}")))
            // The copy enters through the induction: the map itself on a
            // plain map, the invariant over every phase on a worker with words.
            || !ds.get(&induction).is_some_and(|d| d.proof_uses.contains(&refinement))
            || (initialized && !ds.get(&exec).is_some_and(|d| d.proof_uses.contains(&induction)))
        {
            return Err(format!("native recursive image evidence mismatch for {root}"));
        }
        // A law over more than the input names its functions through
        // their uncurried entries, as on Wasm32.
        let law = if forwarded == 0 { "f" } else { "entry" };
        let (reference, width, members) = groups
            .entry(id)
            .or_insert_with(|| (r, forwarded, BTreeMap::new()));
        if *reference != r
            || *width != forwarded
            || members.insert(f, format!("{law}{i}")).is_some()
        {
            return Err(format!("inconsistent recursive group for {claim}"));
        }
        // The claim's sequence bound on a forwarded word, carried onto the
        // linked image as on Wasm32: the row names the claim's own bound,
        // and the root states it beside the image.
        let mut limit = String::new();
        let bound = m["sequence_bounds"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|b| b["ordinal"] == id);
        if let Some(b) = bound.filter(|_| forwarded > 0) {
            let slot = b["argument"]
                .as_u64()
                .filter(|n| (1..=forwarded as u64).contains(n))
                .ok_or("invalid native recursive capacity argument")?;
            let name = theorem(b, "theorem")?;
            if row["capacity"] != name
                || Capacity::theorem_at(id, slot).as_deref() != Some(name)
                || b["interpretation"] != "unsigned"
                || b["unit"] != "nonterminal_constructor"
                || !uses.proof_uses.contains(name)
            {
                return Err(format!("missing native recursive capacity for {root}"));
            }
            limit = format!(" ∧ {source}.span ({source}.f{r} x{extra}) ≤ x{slot}.toNat");
        } else if row.get("capacity").is_some() {
            return Err(format!("unexpected native recursive capacity for {root}"));
        }
        let copy = format!("HaleNative.Spine.Runs {ns}.entry .copy");
        if composed {
            prior(arm, &mut tests, ds, m, row, entry, &ns, &values, control)?;
            x86::check_entry(arm, entry, &ns, &mut tests)?;
            continue;
        }
        let run = if initialized {
            format!("HaleNative.Spine.Processes {ns}.entry {}", lean_list(&values))
        } else {
            format!("HaleNative.Spine.Runs {ns}.entry .worker")
        };
        writeln!(
            tests,
            "
run_cmd Lean.Elab.Command.liftTermElabM do
  checkNativeImage `{ns}.Input.image `{ns}.entry `HaleNative.Spine.Entry.input
  checkNativeImage `{ns}.Output.image `{ns}.entry `HaleNative.Spine.Entry.output
example : {ns}.entry.forwarded = {control} := rfl
example : ∀ x, {copy} ({ns}.Output.image x) ({ns}.Output.image x) := @{refinement}
example : ∀ x{extra}, {run} ({ns}.Input.image x) ({ns}.Output.image ({source}.f{i} x{extra})) := @{exec}
example : ∀ x{extra}, {run} ({ns}.Input.image x) ({ns}.Output.image ({source}.f{r} x{extra})){limit} := @{root}"
        )
        .unwrap();
        x86::check_entry(arm, entry, &ns, &mut tests)?;
        if initialized {
            // The member is the worker entered with these words.
            writeln!(
                tests,
                "example : ∀ x{extra}, {source}.f{i} x{extra} = {source}.f{worker} x {} := fun x{extra} => rfl",
                values.join(" ")
            )
            .unwrap();
        }
    }
    if groups.is_empty() {
        return Ok(String::new());
    }
    let mut out = include_str!("../../../../../../lean/Verification/CheckMap.lean").to_owned();
    out.push_str(include_str!(
        "../../../../../../lean/Verification/CheckNativeSpine.lean"
    ));
    for (id, (reference, width, members)) in groups {
        let law = if width == 0 { "f" } else { "entry" };
        let pairs = members
            .iter()
            .map(|(f, i)| format!("({f}, `HaleIR.Equations{id}.{i})"))
            .collect::<Vec<_>>();
        writeln!(
            out,
            "run_cmd Lean.Elab.Command.liftTermElabM do
  checkMap `c_{id} `HaleIR.Equations{id}.{law}{reference} {}",
            lean_list(&pairs)
        )
        .unwrap();
    }
    out.push_str(&tests);
    Ok(out)
}

/// The prior stage of a composed binding: a framed writer over the
/// member's input, whose result, under the source's header, the reader
/// consumes. Its entry, terminal and copier, the writer's induction from
/// its initial words, the reader's from its own, and the root that states
/// both are checked against the rows; the header between them is the
/// member's own code, which the root does not read.
#[allow(clippy::too_many_arguments)]
fn prior<'a>(
    arm: bool,
    tests: &mut String,
    ds: &BTreeMap<String, Decl>,
    m: &Value,
    row: &'a Value,
    entry: &Value,
    ns: &str,
    values: &[String],
    control: usize,
) -> Result<(), String> {
    let id = ordinal(row)?;
    let root = theorem(row, "theorem")?;
    let bad = || format!("invalid native composed stage for {root}");
    let index = |v: &Value| v.as_u64().ok_or_else(bad);
    let (f, i, r) = (index(&row["function"])?, index(&row["structural_member"])?, index(&row["structural_reference"])?);
    let reader = index(&row["structural_worker"])?;
    let prior = &row["prior"];
    let frame = &prior["frame"];
    let (worker, terminal) = (index(&frame["worker"])?, index(&frame["terminal"])?);
    let projection = rows(m, "structural_projections")?
        .iter()
        .find(|p| p["ordinal"] == id)
        .ok_or("missing recursive projection")?;
    let projected = rows(projection, "functions")?;
    let named = |j: u64, v: &'a Value| -> Result<&'a str, String> {
        v.as_str()
            .filter(|s| !s.is_empty() && projected.iter().any(|x| x["index"] == j && x["name"] == *s))
            .ok_or_else(bad)
    };
    let head = named(worker, &frame["symbol"])?;
    let last = named(terminal, &frame["terminal_symbol"])?;
    let sink = named(reader, &frame["reader_symbol"])?;
    let copier = prior["copier"].as_str().filter(|s| !s.is_empty()).ok_or_else(bad)?;
    let seeds = frame["initial_words"]
        .as_array()
        .filter(|w| !w.is_empty() && w.len() <= 6)
        .ok_or_else(bad)?
        .iter()
        .map(|x| x.as_i64().map(|v| format!("({}#64)", v as u64)).ok_or_else(bad))
        .collect::<Result<Vec<_>, _>>()?;
    // The producer's caller, when the file has it, is a projected
    // function other than the writer and its terminal.
    let caller = match (prior.get("structural_worker"), prior.get("symbol")) {
        (None, None) => None,
        (Some(j), Some(s)) => {
            let j = index(j)?;
            named(j, s)?;
            Some(j)
        }
        _ => return Err(bad()),
    };
    let side = &entry["prior"];
    if prior.as_object().is_some_and(|o| o.len() != 2 + 2 * usize::from(caller.is_some()))
        || frame.as_object().is_some_and(|o| o.len() != 7)
        || frame["entry"] != format!("{ns}.frame")
        || row["symbol"] != sink
        || [worker, terminal, reader].into_iter().collect::<BTreeSet<_>>().len() != 3
        || caller.is_some_and(|j| j == worker || j == terminal)
        || side.as_object().is_some_and(|o| o.len() != 4 + usize::from(side.get("tables").is_some()))
        || side["worker"]["symbol"] != head
        || side["terminal"]["symbol"] != last
        || side["copier"]["symbol"] != copier
        || side["forwarded"] != seeds.len()
    {
        return Err(bad());
    }
    let p = format!("{ns}.Prior");
    let name = format!("c_{id}_f{f}");
    let before = format!("{name}_prior");
    let exec = format!("{name}_map");
    let eq = format!("HaleIR.Equations{id}");
    let uses = |from: &str, to: &str| ds.get(from).is_some_and(|d| d.proof_uses.contains(to));
    let types = |from: &str, to: &str| ds.get(from).is_some_and(|d| d.type_uses.contains(to));
    let evidence = label("native_spine_frame", &serde_json::json!([prior, side]));
    let body = format!("{eq}.f{worker}._f");
    let call = |a: &str, b: &str| uses(a, b) || types(a, b);
    let terminal_call = call(&format!("{eq}.f{worker}"), &format!("{eq}.f{terminal}"))
        || (call(&format!("{eq}.f{worker}"), &body) && call(&body, &format!("{eq}.f{terminal}")));
    if !uses(root, &format!("{before}_start"))
        || !uses(root, &exec)
        || !uses(&format!("{before}_start"), &format!("{before}_all"))
        || !types(root, "HaleNative.Spine.Folds")
        || !types(root, "HaleNative.Spine.Processes")
        || !uses(&format!("{p}.entry"), &format!("{p}.{evidence}"))
        || !terminal_call
    {
        return Err(format!("missing native composed dependency for {root}"));
    }
    let initial = lean_list(&seeds);
    let input = seeds.join(" ");
    let words = lean_list(values);
    let read = values.join(" ");
    writeln!(
        tests,
        "
run_cmd Lean.Elab.Command.liftTermElabM do
  checkNativeImage `{p}.Input.image `{p}.entry `HaleNative.Spine.Entry.input
  checkNativeImage `{p}.Output.image `{p}.entry `HaleNative.Spine.Entry.output
  checkNativeImage `{ns}.Input.image `{ns}.entry `HaleNative.Spine.Entry.input
  checkNativeImage `{ns}.Output.image `{ns}.entry `HaleNative.Spine.Entry.output
example : {p}.Output.image = {ns}.Input.image := rfl
example : {ns}.frame = {p}.entry := rfl
example : {p}.entry.forwarded = {} := rfl
example : {ns}.entry.forwarded = {control} := rfl
example : ∀ x, HaleNative.Spine.Runs {p}.entry .copy ({p}.Output.image x) ({p}.Output.image x) := @{before}_copy
example : ∀ x, HaleNative.Spine.Runs {ns}.entry .copy ({ns}.Output.image x) ({ns}.Output.image x) := @{name}_copy
example : ∀ x, HaleNative.Spine.Folds {p}.entry {p}.terminal {initial} ({p}.Input.image x) ({p}.Output.image ({eq}.f{worker} x {input})) := @{before}_start
example : ∀ x, HaleNative.Spine.Processes {ns}.entry {words} ({ns}.Input.image x) ({ns}.Output.image ({eq}.f{reader} x {read})) := @{exec}
example : ∀ x, {eq}.f{i} x = {eq}.f{reader} ({p}.assembled x) {read} := fun x => rfl
example : ∀ x, HaleNative.Spine.Folds {p}.entry {p}.terminal {initial} ({p}.Input.image x) ({p}.Output.image ({eq}.f{worker} x {input})) ∧ HaleNative.Spine.Processes {ns}.entry {words} ({ns}.Input.image ({p}.assembled x)) ({ns}.Output.image ({eq}.f{r} x)) := @{root}",
        seeds.len(),
    )
    .unwrap();
    x86::check_entry(arm, side, &p, tests)?;
    Ok(())
}

/// The windows and runtime addresses of each native recursive entry,
/// found again in the supplied linked file, as equalities against the
/// imported entry. A file that disagrees with a row is refused here.
pub(super) fn input(artifact: &Value, bytes: &[u8]) -> Result<Option<String>, String> {
    let entries: Vec<&Value> = artifact["entries"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|e| e.get("worker").is_some())
        .collect();
    if entries.is_empty() {
        return Ok(None);
    }
    let target = artifact["target"].as_str().ok_or("missing artifact target")?;
    let spec = hale_types::target::TargetSpec::parse(target)
        .map_err(|_| "invalid native recursive artifact target".to_string())?;
    let arm = match spec.arch {
        hale_types::target::TargetArch::Aarch64 => true,
        hale_types::target::TargetArch::X86_64 => false,
        _ => return Err("native recursive entry on a non-native target".into()),
    };
    let public = |name: &str| native_window::window_size(spec, bytes, name, true, 128).map(|w| w.address);
    let allocs = ALLOCS.iter().map(|n| public(n)).collect::<Result<Vec<_>, _>>()?;
    let mut roles = BTreeMap::new();
    for (role, name) in ROLES {
        roles.insert(role, (name, public(name)?));
    }
    let mut check = String::from("import Main\n");
    for e in entries {
        let invocation = e["invocation"].as_str().ok_or("missing recursive invocation")?;
        let (id, f) = ns_of(invocation)?;
        let ns = format!("NativeMap{id}_{f}");
        // The runtime row has to name these routines at these addresses.
        let expected_runtime = serde_json::json!({
            "alloc": ALLOCS.iter().zip(&allocs).map(|(n, a)| serde_json::json!({"symbol":n,"address":a})).collect::<Vec<_>>(),
            "create": {"symbol":roles["create"].0,"address":roles["create"].1},
            "set": {"symbol":roles["set"].0,"address":roles["set"].1},
            "release": {"symbol":roles["release"].0,"address":roles["release"].1},
        });
        if e["runtime"] != expected_runtime {
            return Err("linked file runtime routines do not match the native recursive entry".into());
        }
        let mut windows = Vec::new();
        for key in ["worker", "copier"] {
            let row = &e[key];
            let symbol = row["symbol"].as_str().ok_or("missing recursive window symbol")?;
            let w = native_window::window_size(spec, bytes, symbol, false, CODE)?;
            if (w.bytes.len() as u64) >= CODE
                || row["address"] != w.address
                || row["offset"] != w.offset
                || row["window"] != w.bytes.len()
            {
                return Err("linked recursive window does not match the manifest".into());
            }
            windows.push((w.address, lean_list(w.bytes)));
        }
        writeln!(
            check,
            "example : {ns}.entry.arm = {arm} := rfl
example : {ns}.entry.worker = {} := rfl
example : {ns}.entry.code = {} := by decide +kernel
example : {ns}.entry.copier = {} := rfl
example : {ns}.entry.copyCode = {} := by decide +kernel
example : {ns}.entry.roles = {{ alloc := {}, create := {}, set := {}, release := {} }} := rfl",
            windows[0].0,
            windows[0].1,
            windows[1].0,
            windows[1].1,
            lean_list(&allocs),
            roles["create"].1,
            roles["set"].1,
            roles["release"].1,
        )
        .unwrap();
        x86::check_input(e, arm, spec, bytes, &ns, &mut check)?;
        if let Some(side) = e.get("prior") {
            // The writer's entry, its terminal and its copier, found again.
            let mut at = BTreeMap::new();
            for key in ["worker", "terminal", "copier"] {
                let row = &side[key];
                let symbol = row["symbol"].as_str().ok_or("missing recursive window symbol")?;
                let w = native_window::window_size(spec, bytes, symbol, false, CODE)?;
                if (w.bytes.len() as u64) >= CODE
                    || row["address"] != w.address
                    || row["offset"] != w.offset
                    || row["window"] != w.bytes.len()
                {
                    return Err("linked recursive window does not match the manifest".into());
                }
                at.insert(key, (w.address, lean_list(w.bytes)));
            }
            writeln!(
                check,
                "example : {ns}.Prior.entry.arm = {arm} := rfl
example : {ns}.Prior.entry.worker = {} := rfl
example : {ns}.Prior.entry.code = {} := by decide +kernel
example : {ns}.Prior.entry.copier = {} := rfl
example : {ns}.Prior.entry.copyCode = {} := by decide +kernel
example : {ns}.Prior.terminal.addr = {} := rfl
example : {ns}.Prior.terminal.code = {} := by decide +kernel
example : {ns}.Prior.entry.roles = {ns}.entry.roles := rfl",
                at["worker"].0,
                at["worker"].1,
                at["copier"].0,
                at["copier"].1,
                at["terminal"].0,
                at["terminal"].1,
            )
            .unwrap();
            x86::check_input(side, arm, spec, bytes, &format!("{ns}.Prior"), &mut check)?;
        }
    }
    Ok(Some(check))
}
