//! Recover the worker entry, initialization and every helper from the
//! imported member's own projection. A proof about a helper in a different
//! projection cannot be substituted, even when the symbol is the same.
use super::*;

pub(super) struct Checked {
    pub worker: u64,
    pub arity: usize,
    pub state: String,
    pub children: String,
    pub tests: String,
}

pub(super) fn check(
    artifact: &Value,
    row: &Value,
    functions: &[Value],
    ds: &BTreeMap<String, Decl>,
    vars: &[String],
) -> Result<Checked, String> {
    let index = |e: &Value, key: &str| {
        e[key]
            .as_u64()
            .ok_or_else(|| format!("missing stream {key}"))
    };
    let id = ordinal(row)?;
    let f = index(row, "function")?;
    let i = index(row, "structural_member")?;
    let worker = index(row, "structural_worker")?;
    let s = &row["state"];
    let query = index(s, "query")?;
    let count = index(s, "arity")?;
    let family = index(s, "family")?;
    let name = s["symbol"]
        .as_str()
        .filter(|n| !n.is_empty())
        .ok_or("missing stream query symbol")?;
    let ns = format!("LinkedMap{id}_{f}");
    let src = format!("HaleIR.Equations{id}");
    let prefix = format!("c_{id}_f{f}");
    let initial = initial_words(rows(row, "initial_words")?)?;
    let mut regs = vars.to_vec();
    let start = s.get("start");
    if start.is_some() && (s.get("argument").is_none() || s.get("inline").is_none()) {
        return Err(format!("invalid prepared stream for {prefix}"));
    }
    let seed = if let Some(slot) = s.get("argument") {
        if slot != 2
            || (worker != i) != start.is_some()
            || vars.len() < 2
            || !initial.is_empty()
            || s.get("empty").is_some()
        {
            return Err(format!("invalid supplied history for {prefix}"));
        }
        regs.remove(1)
    } else {
        if worker == i {
            return Err(format!("missing supplied history for {prefix}"));
        }
        regs.extend(initial);
        format!("{src}.D{family}.c{}", index(s, "empty")?)
    };
    let width = regs.len();
    if vars.is_empty()
        || !(1..=29).contains(&width)
        || !(1..=30).contains(&count)
        || [worker, i].contains(&query)
        || !functions
            .iter()
            .any(|x| x["index"] == query && x["name"] == name)
    {
        return Err(format!("invalid stream arguments for {prefix}"));
    }
    let component = |kind: &str, table: &str, key: &str| {
        let root = theorem(s, kind)?;
        rows(artifact, table)?
            .iter()
            .find(|e| {
                e[key] == root
                    && e["ordinal"] == id
                    && e["structural_member"] == i
                    && e["structural_worker"] == worker
            })
            .ok_or_else(|| format!("missing stream {kind} for {prefix}"))
    };
    let mut tests = String::new();
    let (prior, update_key, dependency, word_key, word_count) =
        if let Some(inline) = s.get("inline") {
            let helper = index(inline, "helper")?;
            let prior = format!("LinkedUpdate{id}_{i}_{helper}");
            let copier = inline["copier"]
                .as_str()
                .filter(|v| !v.is_empty())
                .ok_or("missing inline copier")?;
            let dep = theorem(inline, "theorem")?;
            if (worker != i) != start.is_some()
                || s.get("update").is_some()
                || s.get("word").is_some()
                || dep != format!("{prefix}_history_copy")
                || !functions.iter().any(|x| x["index"] == helper)
                || !ds
                    .get(&format!("{src}.run_{worker}"))
                    .is_some_and(|d| d.proof_uses.contains(&format!("{src}.run_{helper}")))
            {
                return Err(format!("invalid inline history for {prefix}"));
            }
            if start.is_none() {
                writeln!(
                    tests,
                    "
example : {prior}.entry.name = {ns}.entry.name := rfl
example : {prior}.entry.forwarded = 0 := rfl"
                )
                .unwrap();
            }
            writeln!(
                tests,
                "
run_cmd Lean.Elab.Command.liftTermElabM do
  checkImage `{prior}.Input.image `{prior}.entry `HaleWasm.Heap.Spine.Entry.input
  checkImage `{prior}.Output.image `{prior}.entry `HaleWasm.Heap.Spine.Entry.output
example : {prior}.entry.copier = {} := rfl
example : ∀ y, HaleWasm.Heap.Spine.Runs artifactBytes {prior}.entry .copy
    ({prior}.Output.image y) ({prior}.Output.image y) := @{dep}",
                lean_list(copier.as_bytes())
            )
            .unwrap();
            (prior, "[]".to_string(), dep, "[]".to_string(), 0)
        } else {
            let update = component("update", "state_updates", "update_execution")?;
            let update_id = index(update, "structural_helper")?;
            let prior = format!("LinkedUpdate{id}_{i}_{update_id}");
            let key = format!("{prior}.{}", label("update", update));
            let (word_key, word_count) = match index(update, "arity")? {
                2 if s.get("word").is_none() => ("[]".to_string(), 0),
                3 if worker != i => {
                    let word = component("word", "word_helpers", "word_execution")?;
                    (label("words", word), index(word, "arity")?)
                }
                _ => return Err(format!("invalid stream helper for {prefix}")),
            };
            (prior, key, theorem(s, "update")?, word_key, word_count)
        };
    let induction = format!("{prefix}_all");
    let requires = |a: &str, b: &str| ds.get(a).is_some_and(|d| d.proof_uses.contains(b));
    let calls = |dep: &str| {
        ds.get(&induction).is_some_and(|d| {
            d.proof_uses
                .iter()
                .any(|branch| branch.starts_with(&format!("{ns}.branch")) && requires(branch, dep))
        })
    };
    // A word helper can be inlined. Its arithmetic is then checked by
    // evalStream directly. Only an actual call can use Calls.word.
    if !requires(&format!("{prefix}_map"), &induction)
        || (i != worker && !requires(&format!("{src}.f{i}"), &format!("{src}.f{worker}")))
        || !calls(&format!("{prefix}_query"))
        || !calls(dependency)
    {
        return Err(format!("missing stream dependencies for {prefix}"));
    }
    let children = rows(s, "nested")?
        .iter()
        .map(|x| {
            x.as_u64()
                .map(|j| format!("`{ns}.Family{j}.image"))
                .ok_or("invalid stream child family")
        })
        .collect::<Result<Vec<_>, _>>()?;
    let args = vars.join(" ");
    let qs = (1..=count).map(|j| format!("q{j}")).collect::<Vec<_>>();
    let ws = (1..=width).map(|j| format!("w{j}")).collect::<Vec<_>>();
    let state = format!(" ({prior}.Output.image {seed}) {}", lean_list(&regs));
    let worker_seed = if let Some(start) = start {
        let prepare = index(start, "prepare")?;
        let trim = index(start, "trim")?;
        let empty = index(start, "empty")?;
        let control = index(start, "control")?;
        let helper = index(&s["inline"], "helper")?;
        let symbol = |key: &str, idx: u64| {
            start[key]
                .as_str()
                .filter(|v| {
                    !v.is_empty()
                        && functions
                            .iter()
                            .any(|x| x["index"] == idx && x["name"] == *v)
                })
                .map(|v| lean_list(v.as_bytes()))
                .ok_or_else(|| format!("invalid stream {key} for {prefix}"))
        };
        let caller = symbol("name", i)?;
        let first = symbol("prepare_symbol", prepare)?;
        let last = symbol("trim_symbol", trim)?;
        let map = format!("{prefix}_map");
        let prepared = format!("{prefix}_prepare_map");
        let trimmed = format!("{prefix}_trim_all");
        if !(3..=vars.len() as u64).contains(&control)
            || !requires(&format!("{src}.run_{i}"), &format!("{src}.run_{prepare}"))
            || !requires(&format!("{src}.run_{helper}"), &format!("{src}.run_{trim}"))
            || !requires(&map, &prepared)
            || !requires(&map, &format!("{prefix}_copy"))
            || !requires(&prepared, &format!("{prefix}_prepare_copy"))
            || !requires(&trimmed, dependency)
            || !calls(&trimmed)
        {
            return Err(format!("missing prepared stream dependencies for {prefix}"));
        }
        writeln!(
            tests,
            "
example : {ns}.start = ⟨{caller}, {prior}.Prior.entry, {control}⟩ := rfl
example : {prior}.Prior.entry = ⟨{first}, {prior}.entry.copier, {prior}.entry.input,
    {prior}.entry.output, 1⟩ := rfl
example : {prior}.entry.name = {last} := rfl
example : {prior}.entry.forwarded = 1 := rfl
example : ∀ h, HaleWasm.Heap.Spine.Runs artifactBytes {prior}.Prior.entry .copy
    ({prior}.Output.image h) ({prior}.Output.image h) := @{prefix}_prepare_copy
example : ∀ h w, HaleWasm.Heap.Spine.Processes artifactBytes {prior}.Prior.entry [w]
    ({prior}.Input.image h) ({prior}.Output.image ({src}.f{prepare} h w)) := @{prepared}
example : ∀ h w, (w = 0#64 → h = {src}.D{family}.c{empty}) →
    HaleWasm.Heap.Spine.Processes artifactBytes {prior}.entry [w]
    ({prior}.Input.image h) ({prior}.Output.image ({src}.f{trim} h w)) := @{trimmed}"
        )
        .unwrap();
        format!("({src}.f{prepare} {seed} x{control})")
    } else {
        seed
    };
    write!(tests,
        "
example : {ns}.entry.forwarded = {width} := rfl
example : {ns}.Reader.entry.name = {} := rfl
example : {ns}.Reader.entry.arity = {count} := rfl
example : {ns}.frame = ⟨{ns}.entry, {prior}.entry, {ns}.Reader.entry,
    {update_key}, ⟨{word_key}, {word_count}⟩⟩ := rfl
example : ∀ x {args}, {src}.f{i} x {args} =
    {src}.f{worker} x x1 {worker_seed} {} := fun x {args} => rfl
example : ∀ (h : {src}.D{family}) {}, HaleWasm.Heap.Spine.ReadsWords artifactBytes {prior}.entry {ns}.Reader.entry
    ({prior}.Output.image h) {} ({src}.f{query} h {}) := @{prefix}_query
example : ∀ x w1 h {}, HaleWasm.Heap.Spine.Streams artifactBytes {ns}.frame
    ({ns}.Input.image x) ({prior}.Output.image h) {}
    ({ns}.Output.image ({src}.f{worker} x w1 h {})) := @{induction}",
        lean_list(name.as_bytes()),
        regs[1..].join(" "),
        qs.join(" "),
        lean_list(&qs),
        qs.join(" "),
        ws[1..].join(" "),
        lean_list(&ws),
        ws[1..].join(" ")
    ).unwrap();
    Ok(Checked {
        worker,
        arity: width + 2,
        state,
        children: format!(" {}", lean_list(&children)),
        tests,
    })
}
