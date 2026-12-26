//! Reconstruct the entry, seed, terminal and reader identities from the
//! projected functions and check the two inductions at the actual call.
//! An inline prefix has no independently invocable producer.
use super::*;

pub(super) fn checks(
    tests: &mut String,
    ds: &BTreeMap<String, Decl>,
    row: &Value,
    projected: &[Value],
    vars: &[String],
    control: usize,
) -> Result<(usize, String, u64, String), String> {
    let id = ordinal(row)?;
    let index = |v: &Value| {
        v.as_u64()
            .ok_or_else(|| "invalid framed function".to_owned())
    };
    let f = index(&row["function"])?;
    let i = index(&row["structural_member"])?;
    let direct = row.get("frame").is_some();
    let (prior, wrapper) = if direct {
        (row, i)
    } else {
        (&row["prior"], index(&row["prior"]["structural_worker"])?)
    };
    let frame = &prior["frame"];
    let worker = index(&frame["worker"])?;
    let terminal = index(&frame["terminal"])?;
    let name = |j: u64, v: &Value| -> Result<String, String> {
        v.as_str()
            .filter(|s| {
                !s.is_empty() && projected.iter().any(|x| x["index"] == j && x["name"] == *s)
            })
            .map(|s| lean_list(s.as_bytes()))
            .ok_or_else(|| format!("invalid writer or reader symbol for c_{id}"))
    };
    let first = name(wrapper, &prior["symbol"])?;
    let head = name(worker, &frame["symbol"])?;
    let last = name(terminal, &frame["terminal_symbol"])?;
    let copier = prior["copier"]
        .as_str()
        .filter(|s| !s.is_empty())
        .ok_or("missing prefix copier")?;
    let seeds = initial_words(rows(frame, "initial_words")?)?;
    let inline = frame.get("reader_symbol").is_some();
    if seeds.is_empty()
        || seeds.len() > 16
        || (direct && inline)
        || worker == terminal
        || wrapper == worker
        || wrapper == terminal
    {
        return Err(format!("invalid writer initialization for c_{id}"));
    }
    let nw = seeds.len();
    let initial = lean_list(&seeds);
    let input = seeds.join(" ");
    let ns = format!("LinkedMap{id}_{f}");
    let p = if direct {
        ns.clone()
    } else {
        format!("{ns}.Prior")
    };
    let label = format!("c_{id}_f{f}");
    let prefix = if direct {
        label.clone()
    } else {
        format!("{label}_prior")
    };
    let eq = format!("HaleIR.Equations{id}");
    let map = format!("{label}_map");
    let all = format!("{label}_last_all");
    let src = |j: u64| format!("{eq}.f{j}");
    let uses = |from: &str, to: &str| ds.get(from).is_some_and(|d| d.proof_uses.contains(to));
    let prior_map = format!("{prefix}_map");
    let start = format!("{prefix}_start");
    let via = if inline { &map } else { &prior_map };
    // Lean may factor a structurally recursive definition through its
    // own course-of-values step. Require both direct edges in that case.
    let body = format!("{}._f", src(worker));
    let terminal_call = uses(&src(worker), &src(terminal))
        || (uses(&src(worker), &body) && uses(&body, &src(terminal)));
    if !uses(&src(wrapper), &src(worker))
        || !terminal_call
        || !uses(via, &start)
        || !uses(&start, &format!("{prefix}_all"))
        || !uses(&prior_map, &format!("{prefix}_copy"))
        || !uses(
            via,
            &if inline {
                format!("{ns}.pipeAction")
            } else {
                format!("{p}.wrapperAction")
            },
        )
    {
        return Err(format!("missing framed writer dependency for {map}"));
    }
    writeln!(tests,"
example : {p}.entry.name = {head} := rfl
example : {p}.entry.forwarded = {nw} := rfl
example : {p}.wrapper = {first} := rfl
example : {p}.terminal = {last} := rfl
example : ∀ x, HaleWasm.Heap.Spine.Folds artifactBytes {p}.entry {p}.terminal {initial} ({p}.Input.image x) ({p}.Output.image ({eq}.f{worker} x {input})) := @{start}").unwrap();
    if !inline {
        writeln!(tests,"
example : ∀ x, HaleWasm.Heap.Spine.Wraps artifactBytes {p}.entry {p}.terminal {p}.wrapper ({p}.Input.image x) ({p}.Output.image ({eq}.f{wrapper} x)) := @{prior_map}
example : ∃ ops, (HaleWasm.Heap.Spine.readWrapped artifactBytes {p}.entry {p}.terminal {p}.wrapper).eval [] = some (.recur {initial} ops) := ⟨_, {p}.wrapperAction⟩").unwrap();
    }
    if direct {
        return Ok((
            1,
            format!("Wraps artifactBytes {p}.entry {p}.terminal {p}.wrapper"),
            i,
            map,
        ));
    }
    let adapter = index(&row["structural_adapter"])?;
    let reader = index(&row["structural_worker"])?;
    let mut args = vars.to_vec();
    let values = initial_words(rows(row, "initial_words")?)?;
    if values.is_empty()
        || args.len() + values.len() > 30
        || inline != (i == wrapper)
        || (inline && !vars.is_empty())
        || [worker, terminal, reader, adapter, wrapper]
            .into_iter()
            .collect::<std::collections::BTreeSet<_>>()
            .len()
            != 5
        || !projected.iter().any(|x| x["index"] == adapter)
    {
        return Err(format!(
            "invalid prefix or reader initialization for c_{id}"
        ));
    }
    args.splice(control..control, values);
    let nr = args.len();
    let words = lean_list(&args);
    let read = args.join(" ");
    let extra = vars.iter().map(|s| format!(" {s}")).collect::<String>();
    if !uses(&src(i), &src(adapter))
        || !uses(&src(adapter), &src(reader))
        || !uses(&map, &prior_map)
        || !uses(&map, &format!("{label}_last_map"))
        || !uses(&format!("{label}_last_map"), &all)
        || (!inline && !uses(&src(i), &src(wrapper)))
    {
        return Err(format!("missing framed reader dependency for {map}"));
    }
    let helper = lean_list(copier.as_bytes());
    writeln!(tests,"
run_cmd Lean.Elab.Command.liftTermElabM do
  checkImage `{p}.Input.image `{p}.entry `HaleWasm.Heap.Spine.Entry.input
  checkImage `{p}.Output.image `{p}.entry `HaleWasm.Heap.Spine.Entry.output
example : {p}.entry.copier = {helper} := rfl
example : {p}.Output.image = {ns}.Input.image := rfl
example : {ns}.entry.forwarded = {control} := rfl
example : ∀ x, HaleWasm.Heap.Spine.Runs artifactBytes {p}.entry .copy ({p}.Output.image x) ({p}.Output.image x) := @{prefix}_copy
example : ∀ x{extra}, {eq}.f{adapter} x{extra} = {eq}.f{reader} x {read} := fun x{extra} => rfl
example : ∀ x{extra}, HaleWasm.Heap.Spine.Processes artifactBytes {ns}.entry {words} ({ns}.Input.image x) ({ns}.Output.image ({eq}.f{adapter} x{extra})) := @{label}_last_map").unwrap();
    if inline {
        let sink = name(reader, &frame["reader_symbol"])?;
        writeln!(tests,"
example : {ns}.entry.name = {sink} := rfl
example : ∀ x, {eq}.f{i} x = {eq}.f{adapter} ({p}.assembled x) := fun x => rfl
example : ∀ x, HaleWasm.Heap.Spine.Builds artifactBytes {p}.entry [] {p}.operations ({p}.Output.image ({eq}.f{worker} x {input})) ({p}.Output.image ({p}.assembled x)) := @{prior_map}
example : HaleWasm.Heap.Spine.readPiped artifactBytes {p}.entry {p}.terminal {ns}.entry {nr} {p}.wrapper = some ({initial}, {p}.operations, {words}, [.copy, .copy]) := {ns}.pipeAction").unwrap();
        Ok((
            1,
            format!("Pipes artifactBytes {p}.entry {p}.terminal {ns}.entry {nr} {p}.wrapper"),
            i,
            all,
        ))
    } else {
        writeln!(tests,"
example : ∀ x{extra}, {eq}.f{i} x{extra} = {eq}.f{adapter} ({eq}.f{wrapper} x){extra} := fun x{extra} => rfl").unwrap();
        Ok((nr+1,format!("ProcessWrapped artifactBytes {p}.entry {p}.terminal {p}.wrapper {ns}.entry {words}"),reader,all))
    }
}
