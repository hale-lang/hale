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
    let empty = index(s, "empty")?;
    let name = s["symbol"]
        .as_str()
        .filter(|n| !n.is_empty())
        .ok_or("missing stream query symbol")?;
    let ns = format!("LinkedMap{id}_{f}");
    let src = format!("HaleIR.Equations{id}");
    let prefix = format!("c_{id}_f{f}");
    let initial = initial_words(rows(row, "initial_words")?)?;
    let mut regs = vars.to_vec();
    regs.extend(initial);
    let width = regs.len();
    if vars.is_empty()
        || !(1..=29).contains(&width)
        || !(1..=30).contains(&count)
        || [worker, i].contains(&query)
        || worker == i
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
    let update = component("update", "state_updates", "update_execution")?;
    let update_id = index(update, "structural_helper")?;
    let prior = format!("LinkedUpdate{id}_{i}_{update_id}");
    let update_key = label("update", update);
    let (word_key, word_count) = match index(update, "arity")? {
        2 if s.get("word").is_none() => ("[]".to_string(), 0),
        3 => {
            let word = component("word", "word_helpers", "word_execution")?;
            (label("words", word), index(word, "arity")?)
        }
        _ => return Err(format!("invalid stream helper for {prefix}")),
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
        || !requires(&format!("{src}.f{i}"), &format!("{src}.f{worker}"))
        || !calls(&format!("{prefix}_query"))
        || !calls(theorem(s, "update")?)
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
    let seed = format!("{src}.D{family}.c{empty}");
    let qs = (1..=count).map(|j| format!("q{j}")).collect::<Vec<_>>();
    let ws = (1..=width).map(|j| format!("w{j}")).collect::<Vec<_>>();
    let state = format!(" ({prior}.Output.image {seed}) {}", lean_list(&regs));
    let tests = format!(
        "
example : {ns}.entry.forwarded = {width} := rfl
example : {ns}.Reader.entry.name = {} := rfl
example : {ns}.Reader.entry.arity = {count} := rfl
example : {ns}.frame = ⟨{ns}.entry, {prior}.entry, {ns}.Reader.entry,
    {prior}.{update_key}, ⟨{word_key}, {word_count}⟩⟩ := rfl
example : ∀ x {args}, {src}.f{i} x {args} =
    {src}.f{worker} x x1 {seed} {} := fun x {args} => rfl
example : ∀ h {}, HaleWasm.Heap.Spine.ReadsWords artifactBytes {prior}.entry {ns}.Reader.entry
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
    );
    Ok(Checked {
        worker,
        arity: width + 2,
        state,
        children: format!(" {}", lean_list(&children)),
        tests,
    })
}
