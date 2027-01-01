//! Check universal structural bindings against the imported group.
//! A projection, copy theorem or closed command cannot occupy a member slot.
mod comparison;
mod frame;
mod frame_reader;
pub(super) use frame_reader::inventory as frame_inventory;
mod framed;
mod output_buffer;
mod parser;
mod publication;
pub(super) use output_buffer::check_theories as check_output_theories;
mod retained;
mod stream;
mod update;
mod word;
use super::{ordinal, rows, theorem, BTreeMap, Decl, Value};
use crate::verbs::lean_evidence::{label, lean_list};
use std::fmt::Write;

fn initial_words(args: &[Value]) -> Result<Vec<String>, String> {
    args.iter()
        .map(|x| {
            x.as_i64()
                .map(|v| format!("({}#64)", v as u64))
                .ok_or_else(|| "invalid initial word".to_owned())
        })
        .collect()
}

pub(super) fn checks(m: &Value, ds: &BTreeMap<String, Decl>) -> Result<String, String> {
    let a = &m["artifact"];
    let mut groups = BTreeMap::new();
    let mut transfers = BTreeMap::new();
    for t in a["byte_transfers"].as_array().into_iter().flatten() {
        let binding = theorem(t, "binding")?;
        if transfers.insert(binding, t).is_some() {
            return Err(format!("duplicate publication for {binding}"));
        }
    }
    let mut tests = word::checks(m, ds)?;
    tests.push_str(&parser::checks(m, ds)?);
    frame_reader::check(&mut tests, a, ds)?;
    let partial = a["partial_groups"].as_array().into_iter().flatten();
    let members = partial
        .clone()
        .flat_map(|group| group["members"].as_array().into_iter().flatten());
    let complete = a["bindings"].as_array().into_iter().flatten();
    for (row, subset) in complete
        .map(|r| (r, false))
        .chain(members.map(|r| (r, true)))
    {
        let id = ordinal(row)?;
        let claim = format!("c_{id}");
        let root = theorem(row, "theorem")?;
        let uses = ds.get(root).ok_or("missing binding declaration")?;
        let structural = ds
            .get(&claim)
            .is_some_and(|d| d.type_uses.contains("HaleIR.ReturnsLike"));
        let scalar = row["observation"] == "recursive-scalar";
        let streaming = row["observation"] == "stateful-recursive-image";
        let wrapped = row["observation"] == "wrapped-recursive-image";
        let initialized = row["observation"] == "initialized-recursive-image";
        if row.get("returned_bytes").is_some() && (!structural || scalar || streaming) {
            return Err(format!("unexpected returned bytes for {root}"));
        }
        if row.get("map_size").is_some() && (scalar || streaming) {
            return Err(format!("unexpected map size for {root}"));
        }
        if row.get("writer_size").is_some() && (subset || !wrapped) {
            return Err(format!("unexpected writer size for {root}"));
        }
        if row.get("reader_bound").is_some() && (subset || !initialized) {
            return Err(format!("unexpected reader bound for {root}"));
        }
        if row.get("reader_comparison").is_some() && (subset || !initialized) {
            return Err(format!("unexpected reader comparison for {root}"));
        }
        if !structural
            && !subset
            && !streaming
            && !wrapped
            && !uses.type_uses.contains("HaleWasm.Heap.Spine.Wraps")
            && !uses.type_uses.contains("HaleWasm.Heap.Spine.Streams")
            && !uses.type_uses.contains("HaleWasm.Heap.Spine.Starts")
            && !scalar
            && !uses.type_uses.contains("HaleWasm.Heap.Spine.ReadAfter")
            && !uses.type_uses.contains("HaleWasm.Heap.Spine.Runs")
            && !uses.type_uses.contains("HaleWasm.Heap.Spine.Processes")
            && !uses.type_uses.contains("HaleWasm.Heap.Spine.Accumulates")
            && row["observation"] != "accumulating-recursive-image"
            && row["observation"] != "initialized-recursive-image"
            && row["observation"] != "recursive-image"
            && !uses.type_uses.contains("HaleWasm.Heap.Spine.Composed")
            && !uses.type_uses.contains("HaleWasm.Heap.Spine.ProcessBoth")
            && !uses.type_uses.contains("HaleWasm.Heap.Spine.ProcessPair")
            && !uses.type_uses.contains("HaleWasm.Heap.Spine.ProcessAfter")
            && !uses.type_uses.contains("HaleWasm.Heap.Spine.ProcessWrites")
            && !uses
                .type_uses
                .contains("HaleWasm.Heap.Spine.ProcessWrapped")
            && !uses.type_uses.contains("HaleWasm.Heap.Spine.Pipes")
            && row["observation"] != "composed-recursive-image"
        {
            continue;
        }
        let f = row["function"]
            .as_u64()
            .ok_or("missing recursive function")?;
        let i = row["structural_member"]
            .as_u64()
            .ok_or("missing recursive member")?;
        let r = row["structural_reference"]
            .as_u64()
            .ok_or("missing recursive reference")?;
        let symbol = row["symbol"]
            .as_str()
            .filter(|s| !s.is_empty())
            .ok_or("missing recursive symbol")?;
        let copier = row["copier"]
            .as_str()
            .filter(|s| !s.is_empty())
            .ok_or("missing recursive copier")?;
        let ns = format!("LinkedMap{id}_{f}");
        let exec = format!("c_{id}_f{f}_map");
        let refinement = if scalar {
            format!("c_{id}_f{f}_query")
        } else {
            format!("c_{id}_f{f}_copy")
        };
        let source = format!("HaleIR.Equations{id}");
        let mut es = rows(a, "entries")?
            .iter()
            .filter(|e| e["invocation"] == exec);
        let entry = es.next().ok_or("missing recursive invocation")?;
        let evidence = label("spine", &serde_json::json!([row, entry]));
        let accumulating = row["observation"] == "accumulating-recursive-image";
        if streaming != row.get("state").is_some() {
            return Err(format!("missing or unexpected stream state for {root}"));
        }
        if accumulating != row.get("query").is_some() {
            return Err(format!(
                "missing or unexpected accumulator query for {root}"
            ));
        }
        let composed = row["observation"] == "composed-recursive-image";
        let adapter = row.get("structural_adapter");
        let writer = row["prior"].get("helpers").is_some();
        let shared = row["prior"].get("forwarded_words").is_some();
        let split = composed && row["prior"].get("arguments").is_some();
        if split && (shared || adapter.is_some() || writer) {
            return Err(format!("ambiguous argument partition for {root}"));
        }
        let frame = row["prior"].get("frame");
        let inline = frame.is_some_and(|fr| fr.get("reader_symbol").is_some());
        if wrapped != row.get("frame").is_some()
            || (wrapped
                && (row.get("structural_worker").is_some() || row.get("initial_words").is_some()))
        {
            return Err(format!("invalid wrapped writer for {root}"));
        }
        if frame.is_some() && (!composed || writer || shared || adapter.is_none()) {
            return Err(format!("invalid framed composition for {root}"));
        }
        if shared
            && (!composed
                || adapter.is_some()
                || writer
                || row["prior"]["forwarded_words"] != row["forwarded_words"])
        {
            return Err(format!("invalid shared registers for {root}"));
        }
        if (writer && adapter.is_none())
            || (composed || scalar) != row.get("prior").is_some()
            || (adapter.is_some() && !composed)
            || (composed && adapter.is_some() != row.get("initial_words").is_some())
        {
            return Err(format!("invalid prior stage for {root}"));
        }
        let projection = rows(m, "structural_projections")?
            .iter()
            .find(|p| p["ordinal"] == id)
            .ok_or("missing recursive projection")?;
        let projected = rows(projection, "functions")?;
        let forwarded = match row.get("forwarded_words") {
            None => 0,
            Some(n) => n
                .as_u64()
                .filter(|n| {
                    (initialized
                        || accumulating
                        || streaming
                        || shared
                        || split
                        || scalar
                        || adapter.is_some())
                        && (1..30).contains(n)
                })
                .ok_or("invalid forwarded words")? as usize,
        };
        let control = match row.get("initial_offset") {
            None => forwarded,
            Some(v) => v
                .as_u64()
                .filter(|k| (initialized || adapter.is_some()) && *k < forwarded as u64)
                .ok_or("invalid initializer position")? as usize,
        };
        let supplied = streaming && row["state"].get("argument").is_some();
        let arguments = forwarded + usize::from(accumulating || supplied);
        let vars = (1..=arguments).map(|i| format!("x{i}")).collect::<Vec<_>>();
        let extra = vars.iter().map(|v| format!(" {v}")).collect::<String>();
        let law = if forwarded == 0 { "f" } else { "entry" };
        if forwarded > 0 {
            let tuple = vars.join(", ");
            for index in [i, r] {
                writeln!(tests,"example : ∀ x{extra}, {source}.entry{index} (x, {tuple}) = {source}.f{index} x{extra} := fun x{extra} => rfl").unwrap();
            }
        }
        let mut state = String::new();
        let mut children = String::new();
        let (arity, relation, expected, induction) = if scalar {
            let prior = &row["prior"];
            let inner = prior["structural_worker"]
                .as_u64()
                .ok_or("missing scalar producer")?;
            let first = prior["symbol"]
                .as_str()
                .filter(|s| !s.is_empty())
                .ok_or("missing scalar producer symbol")?;
            let worker = row["structural_worker"]
                .as_u64()
                .ok_or("missing scalar query")?;
            let slots = rows(prior, "arguments")?;
            if slots.is_empty()
                || slots.len() > 7
                || forwarded == 0
                || forwarded > 7
                || [inner, worker].contains(&i)
                || inner == worker
                || first == symbol
                || prior.get("helpers").is_some()
                || prior.get("forwarded_words").is_some()
                || row.get("capacity").is_some()
                || row.get("initial_words").is_some()
                || m["sequence_bounds"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .any(|b| b["ordinal"] == id)
            {
                return Err(format!("invalid scalar query arguments for {root}"));
            }
            let args = slots
                .iter()
                .map(|slot| {
                    slot.as_u64()
                        .filter(|n| (1..=forwarded as u64).contains(n))
                        .map(|n| format!("x{n}"))
                        .ok_or("invalid scalar producer argument")
                })
                .collect::<Result<Vec<_>, _>>()?;
            let pass = args.join(" ");
            let subset = lean_list(&args);
            let all = lean_list(&vars);
            let previous = format!("c_{id}_f{f}_prior_map");
            let prior_copy = format!("c_{id}_f{f}_prior_copy");
            let query = &refinement;
            let requires = |a: &str, b: &str| ds.get(a).is_some_and(|d| d.proof_uses.contains(b));
            if !projected
                .iter()
                .any(|x| x["index"] == inner && x["name"] == first)
                || !requires(&exec, &previous)
                || !requires(&previous, &prior_copy)
                || ![inner, worker]
                    .iter()
                    .all(|j| requires(&format!("{source}.f{i}"), &format!("{source}.f{j}")))
                || !ds
                    .get(query)
                    .is_some_and(|d| d.type_uses.contains("HaleWasm.Heap.Spine.ReadsWords"))
            {
                return Err(format!("missing scalar query dependency for {root}"));
            }
            writeln!(tests,"
run_cmd Lean.Elab.Command.liftTermElabM do
  checkImage `{ns}.Prior.Input.image `{ns}.Prior.entry `HaleWasm.Heap.Spine.Entry.input
  checkImage `{ns}.Prior.Output.image `{ns}.Prior.entry `HaleWasm.Heap.Spine.Entry.output
example : {ns}.Prior.entry.name = {} := rfl
example : {ns}.Prior.entry.copier = {} := rfl
example : {ns}.Prior.entry.forwarded = {} := rfl
example : {ns}.entry.name = {} := rfl
example : {ns}.entry.arity = {forwarded} := rfl
example : ∀ x, HaleWasm.Heap.Spine.Runs artifactBytes {ns}.Prior.entry .copy ({ns}.Prior.Output.image x) ({ns}.Prior.Output.image x) := @{prior_copy}
example : ∀ x{extra}, {source}.f{i} x{extra} = {source}.f{worker} ({source}.f{inner} x {pass}){extra} := fun x{extra} => rfl
example : ∀ x{extra}, HaleWasm.Heap.Spine.ReadsWords artifactBytes {ns}.Prior.entry {ns}.entry ({ns}.Prior.Output.image x) {all} ({source}.f{worker} x{extra}) := @{query}",
                lean_list(first.as_bytes()),lean_list(copier.as_bytes()),args.len(),lean_list(symbol.as_bytes())).unwrap();
            let own = (1..=args.len())
                .map(|j| format!("w{j}"))
                .collect::<Vec<_>>();
            let own_args = own.join(" ");
            writeln!(tests,"example : ∀ x {own_args}, HaleWasm.Heap.Spine.Processes artifactBytes {ns}.Prior.entry {} ({ns}.Prior.Input.image x) ({ns}.Prior.Output.image ({source}.f{inner} x {own_args})) := @{previous}",lean_list(&own)).unwrap();
            (
                arguments + 1,
                format!("ReadAfter artifactBytes {ns}.Prior.entry {ns}.entry {subset} {all}"),
                worker,
                exec.clone(),
            )
        } else if streaming {
            let check = stream::check(a, row, projected, ds, &vars)?;
            state = check.state;
            children = check.children;
            tests.push_str(&check.tests);
            (
                check.arity,
                if row["state"].get("start").is_some() {
                    format!("Starts artifactBytes {ns}.frame {ns}.start")
                } else {
                    format!("Streams artifactBytes {ns}.frame")
                },
                check.worker,
                format!("c_{id}_f{f}_all"),
            )
        } else if accumulating {
            let q = &row["query"];
            let index = q["index"].as_u64().ok_or("missing query function")?;
            let name = q["symbol"]
                .as_str()
                .filter(|n| !n.is_empty())
                .ok_or("missing query name")?;
            let key = q["argument"]
                .as_u64()
                .filter(|n| (2..=arguments as u64).contains(n))
                .ok_or("invalid query argument")?;
            let lookup = theorem(q, "theorem")?;
            if lookup != format!("c_{id}_f{f}_query")
                || index == i
                || symbol == name
                || row.get("structural_worker").is_some()
                || row.get("initial_words").is_some()
                || !projected
                    .iter()
                    .any(|x| x["index"] == index && x["name"] == name)
                || !ds.get(&exec).is_some_and(|d| d.proof_uses.contains(lookup))
                || !ds
                    .get(lookup)
                    .is_some_and(|d| d.type_uses.contains("HaleWasm.Heap.Spine.Reads"))
            {
                return Err(format!("invalid accumulator query for {root}"));
            }
            writeln!(tests,"
run_cmd Lean.Elab.Command.liftTermElabM do
  checkImage `{ns}.State.image `{ns}.query `HaleWasm.Heap.Spine.Query.layout
example : {ns}.entry.forwarded = {control} := rfl
example : {ns}.query.name = {} := rfl
example : {ns}.query.key = {} := rfl
example : ∀ h k, HaleWasm.Heap.Spine.Reads artifactBytes {ns}.entry {ns}.query ({ns}.State.image h) k ({source}.f{index} h k) := @{lookup}", lean_list(name.as_bytes()), key-2).unwrap();
            state = format!(" ({ns}.State.image x1) {}", lean_list(&vars[1..]));
            (
                arguments + 1,
                format!("Accumulates artifactBytes {ns}.entry {ns}.query"),
                i,
                exec.clone(),
            )
        } else if initialized {
            let worker = row["structural_worker"]
                .as_u64()
                .ok_or("missing recursive worker")?;
            let args = rows(row, "initial_words")?;
            if args.is_empty() || args.len() + forwarded > 30 || worker == i {
                return Err(format!("invalid initializer for {root}"));
            }
            let mut values = vars.clone();
            values.splice(control..control, initial_words(args)?);
            writeln!(
                tests,
                "example : ∀ x{extra}, {source}.f{i} x{extra} = {source}.f{worker} x {} := fun x{extra} => rfl",
                values.join(" ")
            )
            .unwrap();
            if forwarded > 0 || ds.contains_key("HaleWasm.Heap.Spine.Entry.forwarded") {
                writeln!(tests, "example : {ns}.entry.forwarded = {control} := rfl").unwrap();
            }
            let induction = format!("c_{id}_f{f}_all");
            if !ds
                .get(&exec)
                .is_some_and(|d| d.proof_uses.contains(&induction))
                || !ds
                    .get(&format!("{source}.f{i}"))
                    .is_some_and(|d| d.proof_uses.contains(&format!("{source}.f{worker}")))
            {
                return Err(format!("missing worker dependency for {root}"));
            }
            (
                values.len() + 1,
                format!("Processes artifactBytes {ns}.entry {}", lean_list(&values)),
                worker,
                induction,
            )
        } else if wrapped || frame.is_some() {
            framed::checks(&mut tests, ds, row, projected, &vars, control)?
        } else if composed {
            let prior = &row["prior"];
            let inner = prior["structural_worker"]
                .as_u64()
                .ok_or("missing first stage")?;
            let worker = row["structural_worker"]
                .as_u64()
                .ok_or("missing last stage")?;
            let first = prior["symbol"]
                .as_str()
                .filter(|s| !s.is_empty())
                .ok_or("missing first symbol")?;
            let helper = prior["copier"]
                .as_str()
                .filter(|s| !s.is_empty())
                .ok_or("missing first copier")?;
            let prefix = format!("c_{id}_f{f}_prior");
            let last = format!("c_{id}_f{f}_last_map");
            let requires =
                |root: &str, dep: &str| ds.get(root).is_some_and(|d| d.proof_uses.contains(dep));
            let pair = format!("artifactBytes {ns}.Prior.entry {ns}.entry");
            let prior_count = if split {
                let slots = rows(prior, "arguments")?;
                if slots.is_empty()
                    || slots.len() >= forwarded
                    || slots.iter().enumerate().any(|(i, v)| v.as_u64() != Some((i + 1) as u64))
                {
                    return Err(format!("invalid register partition for {root}"));
                }
                slots.len()
            } else if shared {
                forwarded
            } else {
                0
            };
            let prior_args = vars[..prior_count].iter().map(|x| format!(" {x}")).collect::<String>();
            let start = if split { prior_count } else { 0 };
            let last_args = vars[start..].iter().map(|x| format!(" {x}")).collect::<String>();
            let final_count = control - start;
            let stage_input = if shared {
                format!("({source}.f{inner} x{extra})")
            } else {
                "x".into()
            };
            let (producer, process) = if split {
                let left = lean_list(&vars[..prior_count]);
                (format!("Processes artifactBytes {ns}.Prior.entry {left}"), format!("ProcessPair {pair} {left}"))
            } else if shared {
                if forwarded == 0 || forwarded > 7 {
                    return Err(format!("invalid shared arity for {root}"));
                }
                (
                    format!(
                        "Processes artifactBytes {ns}.Prior.entry {}",
                        lean_list(&vars)
                    ),
                    format!("ProcessBoth {pair}"),
                )
            } else if writer {
                // Recover every helper from the projected source and the
                // actual induction, including helpers used only transitively.
                let helpers = rows(prior, "helpers")?;
                let mut names = Vec::new();
                let mut indices = std::collections::BTreeSet::new();
                if helpers.is_empty() || helpers.len() > projected.len() {
                    return Err(format!("invalid writer helpers for {root}"));
                }
                let mut parents = vec![format!("{prefix}_map")];
                for (idx, h) in helpers.iter().enumerate().rev() {
                    let target = h["index"].as_u64().ok_or("missing helper index")?;
                    let name = h["symbol"]
                        .as_str()
                        .filter(|x| !x.is_empty())
                        .ok_or("missing helper name")?;
                    let build = format!("{ns}.Prior.build{idx}");
                    if !indices.insert(target)
                        || !projected
                            .iter()
                            .any(|x| x["index"] == target && x["name"] == name)
                        || !parents.iter().any(|p| requires(p, &build))
                        || !ds
                            .get(&build)
                            .is_some_and(|d| d.type_uses.contains("HaleWasm.Heap.Spine.BuildsWith"))
                    {
                        return Err(format!("invalid writer helper for {root}"));
                    }
                    writeln!(tests,"example : ∀ w x, {ns}.Prior.valid{idx} w = true → HaleWasm.Heap.Spine.BuildsWith artifactBytes {ns}.Prior.entry {ns}.Prior.names {idx} w ({ns}.Prior.Output.image x) ({ns}.Prior.Output.image ({source}.f{target} w x)) := @{build}").unwrap();
                    names.push(lean_list(name.as_bytes()));
                    parents.push(build);
                }
                names.reverse();
                writeln!(
                    tests,
                    "example : {ns}.Prior.names = {} := rfl",
                    lean_list(&names)
                )
                .unwrap();
                (
                    format!("Writes artifactBytes {ns}.Prior.entry {ns}.Prior.names"),
                    format!(
                        "ProcessWrites artifactBytes {ns}.Prior.entry {ns}.Prior.names {ns}.entry"
                    ),
                )
            } else {
                (
                    format!("Runs artifactBytes {ns}.Prior.entry .worker"),
                    format!("ProcessAfter {pair}"),
                )
            };
            let (outer, arity, relation, stage, induction) = if let Some(adapter) = adapter {
                let j = adapter.as_u64().ok_or("invalid recursive adapter")?;
                let args = rows(row, "initial_words")?;
                let all = format!("c_{id}_f{f}_last_all");
                if args.is_empty()
                    || args.len() + forwarded > 30
                    || j == worker
                    || i == worker
                    || !projected.iter().any(|x| x["index"] == j)
                    || !requires(&last, &all)
                    || !requires(&format!("{source}.f{j}"), &format!("{source}.f{worker}"))
                {
                    return Err(format!("missing composed initializer for {root}"));
                }
                let mut values = vars.clone();
                values.splice(control..control, initial_words(args)?);
                writeln!(
                    tests,
                    "example : ∀ x{extra}, {source}.f{j} x{extra} = {source}.f{worker} x {} := fun x{extra} => rfl",
                    values.join(" ")
                )
                .unwrap();
                let words = lean_list(&values);
                (
                    j,
                    1 + values.len(),
                    format!("{process} {words}"),
                    format!("Processes artifactBytes {ns}.entry {words}"),
                    all,
                )
            } else if split {
                let right = lean_list(&vars[start..]);
                (
                    worker,
                    1 + final_count,
                    format!("{process} {right}"),
                    format!("Processes artifactBytes {ns}.entry {right}"),
                    last.clone(),
                )
            } else if shared {
                let all = format!("c_{id}_f{f}_last_all");
                if !requires(&last, &all) {
                    return Err(format!("missing shared induction for {root}"));
                }
                let words = lean_list(&vars);
                (
                    worker,
                    1 + forwarded,
                    format!("{process} {words}"),
                    format!("Processes artifactBytes {ns}.entry {words}"),
                    all,
                )
            } else {
                (
                    worker,
                    1,
                    format!("Composed {pair}"),
                    format!("Runs artifactBytes {ns}.entry .worker"),
                    last.clone(),
                )
            };
            if i == inner
                || i == outer
                || !projected
                    .iter()
                    .any(|x| x["index"] == inner && x["name"] == first)
                || !requires(&exec, &format!("{prefix}_map"))
                || !requires(&exec, &last)
                || !requires(&format!("{prefix}_map"), &format!("{prefix}_copy"))
                || ![inner, outer]
                    .iter()
                    .all(|j| requires(&format!("{source}.f{i}"), &format!("{source}.f{j}")))
            {
                return Err(format!("missing composed stage for {root}"));
            }
            writeln!(tests,"
run_cmd Lean.Elab.Command.liftTermElabM do
  checkImage `{ns}.Prior.Input.image `{ns}.Prior.entry `HaleWasm.Heap.Spine.Entry.input
  checkImage `{ns}.Prior.Output.image `{ns}.Prior.entry `HaleWasm.Heap.Spine.Entry.output
example : {ns}.Prior.entry.name = {} := rfl
example : {ns}.Prior.entry.copier = {} := rfl
example : {ns}.Prior.entry.forwarded = {prior_count} := rfl
example : {ns}.entry.forwarded = {final_count} := rfl
example : {ns}.Prior.Output.image = {ns}.Input.image := rfl
example : ∀ x{extra}, {source}.f{i} x{extra} = {source}.f{outer} ({source}.f{inner} x{prior_args}){last_args} := fun x{extra} => rfl
example : ∀ x, HaleWasm.Heap.Spine.Runs artifactBytes {ns}.Prior.entry .copy ({ns}.Prior.Output.image x) ({ns}.Prior.Output.image x) := @{prefix}_copy
example : ∀ x{prior_args}, HaleWasm.Heap.Spine.{producer} ({ns}.Prior.Input.image x) ({ns}.Prior.Output.image ({source}.f{inner} x{prior_args})) := @{prefix}_map
example : ∀ x{last_args}, HaleWasm.Heap.Spine.{stage} ({ns}.Input.image {stage_input}) ({ns}.Output.image ({source}.f{outer} {stage_input}{last_args})) := @{last}",lean_list(first.as_bytes()),lean_list(helper.as_bytes())).unwrap();
            (arity, relation, worker, induction)
        } else {
            if row["observation"] != "recursive-image"
                || row.get("structural_worker").is_some()
                || row.get("initial_words").is_some()
            {
                return Err(format!("invalid recursive observation for {root}"));
            }
            (
                1,
                format!("Runs artifactBytes {ns}.entry .worker"),
                i,
                exec.clone(),
            )
        };
        let linked_type = if scalar {
            "HaleWasm.Heap.Spine.ReadAfter"
        } else if streaming && row["state"].get("start").is_some() {
            "HaleWasm.Heap.Spine.Starts"
        } else if streaming {
            "HaleWasm.Heap.Spine.Streams"
        } else if accumulating {
            "HaleWasm.Heap.Spine.Accumulates"
        } else if split {
            "HaleWasm.Heap.Spine.ProcessPair"
        } else if shared {
            "HaleWasm.Heap.Spine.ProcessBoth"
        } else if inline {
            "HaleWasm.Heap.Spine.Pipes"
        } else if wrapped {
            "HaleWasm.Heap.Spine.Wraps"
        } else if frame.is_some() {
            "HaleWasm.Heap.Spine.ProcessWrapped"
        } else if writer {
            "HaleWasm.Heap.Spine.ProcessWrites"
        } else if adapter.is_some() {
            "HaleWasm.Heap.Spine.ProcessAfter"
        } else if composed {
            "HaleWasm.Heap.Spine.Composed"
        } else if initialized {
            "HaleWasm.Heap.Spine.Processes"
        } else {
            "HaleWasm.Heap.Spine.Runs"
        };
        let suffix = if subset { "member_bytes" } else { "bytes" };
        if !structural
            || !projected
                .iter()
                .any(|x| x["index"] == expected && x["name"] == symbol)
            || entry["arity"] != arity
            || !a["target"]
                .as_str()
                .is_some_and(|s| s.starts_with("wasm32"))
            || es.next().is_some()
            || entry["function"] != f
            || entry["symbol"] != symbol
            || entry["refinement"] != refinement
            || root != format!("c_{id}_f{f}_{suffix}")
            || !uses.proof_uses.contains(&claim)
            || !uses.proof_uses.contains(&exec)
            || !uses.type_uses.contains(linked_type)
            || !ds
                .get(&format!("{ns}.entry"))
                .is_some_and(|d| d.proof_uses.contains(&format!("{ns}.{evidence}")))
            || !ds
                .get(&induction)
                .is_some_and(|d| d.proof_uses.contains(&refinement))
        {
            return Err(format!("recursive image evidence mismatch for {root}"));
        }
        let (reference, width, members) = groups
            .entry(id)
            .or_insert_with(|| (r, forwarded, BTreeMap::new()));
        if *reference != r
            || *width != forwarded
            || members.insert(f, format!("{law}{i}")).is_some()
        {
            return Err(format!("inconsistent recursive group for {claim}"));
        }
        if scalar {
            for (idx, proof) in [(i, exec.as_str()), (r, root)] {
                writeln!(tests,"example : ∀ x{extra}, HaleWasm.Heap.Spine.{relation} ({ns}.Prior.Input.image x) ({source}.f{idx} x{extra}) := @{proof}").unwrap();
            }
            continue;
        }
        let mut limit = String::new();
        let bound = m["sequence_bounds"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|b| b["ordinal"] == id);
        if let Some(b) = bound.filter(|_| forwarded > 0) {
            let slot = b["argument"]
                .as_u64()
                .filter(|n| {
                    (1 + u64::from(accumulating)..=arguments as u64).contains(n)
                        && !(supplied && *n == 2)
                })
                .ok_or("invalid recursive capacity argument")?;
            let name = theorem(b, "theorem")?;
            if row["capacity"] != name
                || hale_lean::capacity::theorem_at(id, slot).as_deref() != Some(name)
                || b["interpretation"] != "unsigned"
                || b["unit"] != "nonterminal_constructor"
                || !uses.proof_uses.contains(name)
            {
                return Err(format!("missing recursive capacity for {root}"));
            }
            limit = format!(" ∧ {source}.span ({source}.f{r} x{extra}) ≤ x{slot}.toNat");
        } else if row.get("capacity").is_some() {
            return Err(format!("unexpected recursive capacity for {root}"));
        }
        if row.get("writer_size").is_some() || row.get("reader_bound").is_some() {
            let w = super::byte_output::size(projection, id)?
                .ok_or_else(|| format!("missing sequence size for {root}"))?;
            if w.member != i
                || w.reference != r
                || row[w.key()] != w.theorem
                || !limit.is_empty()
                || !uses.proof_uses.contains(w.theorem)
            {
                return Err(format!("{} mismatch for {root}", w.key()));
            }
            limit = format!(" ∧ {}", w.result(&source));
        }
        if row.get("map_size").is_some() {
            let map = super::byte_output::map_size(&projection["map_size"], id)?;
            if !map.members.contains(&i) || map.reference != r
                || map.arguments != arguments as u64 + 1 || !limit.is_empty()
                || row["map_size"] != map.theorem || !uses.proof_uses.contains(map.theorem)
            {
                return Err(format!("map size mismatch for {root}"));
            }
            limit = format!(" ∧ {}", map.result(&source, "x", &format!("x{extra}")));
        }
        if let Some(observation) = row.get("returned_bytes") {
            // This is a property of the returned constructor image,
            // independent of any physical destination or caller budget.
            let fit = super::byte_output::word_fit(&projection["word_fit"], id)?;
            let tag = observation["tag"].as_u64().ok_or("missing byte cell tag")?;
            let tail = observation["tail"]
                .as_u64()
                .filter(|v| *v <= 1)
                .ok_or("missing byte cell tail")?;
            if bound.is_some()
                || !fit.members.contains(&i)
                || fit.reference != r
                || fit.arguments != arguments as u64 + 1
                || *observation != serde_json::json!({"word_fit":fit.theorem,"tag":tag,"tail":tail})
                || !uses.proof_uses.contains(fit.theorem)
                || !uses
                    .proof_uses
                    .contains("HaleIR.Structural.Output.imageFromBytes")
            {
                return Err(format!("returned byte proof mismatch for {root}"));
            }
            let image = format!("{ns}.Output.image");
            let fields = if tail == 1 {
                ".word w, .ref t"
            } else {
                ".ref t, .word w"
            };
            let cell = format!("(fun w t => HaleWasm.Heap.Image.node {tag} [{fields}])");
            let result = format!("({source}.f{r} x{extra})");
            writeln!(
                tests,
                "
example : {source}.stream.words = {source}.words := rfl
example : {source}.stream.terminal = {source}.terminal := rfl
example : ∀ w t, {image} ({source}.stream.cons w t) = {cell} w ({image} t) := fun _ _ => rfl"
            )
            .unwrap();
            limit = format!(
                " ∧ (({source}.words {result}).map (fun w => BitVec.ofNat 8 w.toNat)).foldr
              (fun b t => {cell} (BitVec.ofNat 64 b.toNat) t)
              ({image} ({source}.terminal {result})) = {image} {result}{limit}"
            );
        }
        if let Some(peer) = row.get("reader_comparison") {
            if forwarded != 1 || limit.is_empty() {
                return Err(format!("unexpected reader comparison for {root}"));
            }
            comparison::check(&mut tests, ds, projected, row, peer, &relation)?;
        }
        let input = format!("{ns}.Input.image");
        let subject = if composed {
            format!("{ns}.Prior.Input.image")
        } else {
            input.clone()
        };
        let output = format!("{ns}.Output.image");
        if let Some(transfer) = transfers.remove(root) {
            if subset || forwarded == 0 || limit.is_empty() {
                return Err(format!("unexpected publication for {root}"));
            }
            publication::check(
                &mut tests, ds, m, projected, bound.ok_or("missing publication bound")?, transfer,
                row, &extra, &format!("HaleWasm.Heap.Spine.{relation} ({subject} x){state} ({output} ({source}.f{r} x{extra}))")
            )?;
        }
        let entry_name = if wrapped {
            format!("{ns}.wrapper")
        } else if inline {
            format!("{ns}.Prior.wrapper")
        } else {
            format!("{ns}.entry.name")
        };
        let run = format!("HaleWasm.Heap.Spine.Runs artifactBytes {ns}.entry");
        writeln!(
            tests,
            "
run_cmd Lean.Elab.Command.liftTermElabM do
  checkImage `{input} `{ns}.entry `HaleWasm.Heap.Spine.Entry.input{children}
  checkImage `{output} `{ns}.entry `HaleWasm.Heap.Spine.Entry.output
example : {entry_name} = {} := rfl
example : {ns}.entry.copier = {} := rfl
example : ∀ x, {run} .copy ({output} x) ({output} x) := @{refinement}
example : ∀ x{extra}, HaleWasm.Heap.Spine.{relation} ({subject} x){state} ({output} ({source}.f{i} x{extra})) := @{exec}
example : ∀ x{extra}, HaleWasm.Heap.Spine.{relation} ({subject} x){state} ({output} ({source}.f{r} x{extra})){limit} := @{root}",
            lean_list(symbol.as_bytes()),
            lean_list(copier.as_bytes())
        )
        .unwrap();
    }
    // Check the partition against the *entire* original law below. The
    // unchecked identities cannot complete a binding or fill a proof slot.
    for group in partial {
        let id = ordinal(group)?;
        let (_, width, members) = groups.get_mut(&id).ok_or("missing partial group")?;
        let law = if *width == 0 { "f" } else { "entry" };
        for missing in rows(group, "unbound")? {
            let f = missing["function"]
                .as_u64()
                .ok_or("missing unbound function")?;
            let i = missing["structural_member"]
                .as_u64()
                .ok_or("missing unbound member")?;
            if missing != &serde_json::json!({"function":f,"structural_member":i})
                || members.insert(f, format!("{law}{i}")).is_some()
            {
                return Err(format!("invalid unbound member for c_{id}"));
            }
        }
    }
    if !transfers.is_empty() {
        return Err("publication needs a complete recursive binding".into());
    }
    let updates = update::checks(m, ds)?;
    if groups.is_empty() && updates.is_empty() {
        return Ok(tests);
    }
    let mut out = include_str!("../../../../../../lean/Verification/CheckMap.lean").to_owned();
    out.push_str(&updates);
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
