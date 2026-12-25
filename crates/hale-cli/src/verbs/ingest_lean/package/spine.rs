//! Check universal structural bindings against the imported group.
//! A projection, copy theorem or closed command cannot occupy a member slot.
use super::{ordinal, rows, theorem, BTreeMap, Decl, Value};
use crate::verbs::lean_evidence::{label, lean_list};
use std::fmt::Write;

pub(super) fn checks(m: &Value, ds: &BTreeMap<String, Decl>) -> Result<String, String> {
    let a = &m["artifact"];
    let mut groups = BTreeMap::new();
    let mut tests = String::new();
    for row in a["bindings"].as_array().into_iter().flatten() {
        let id = ordinal(row)?;
        let claim = format!("c_{id}");
        let root = theorem(row, "theorem")?;
        let uses = ds.get(root).ok_or("missing binding declaration")?;
        let structural = ds
            .get(&claim)
            .is_some_and(|d| d.type_uses.contains("HaleIR.ReturnsLike"));
        if !structural
            && !uses.type_uses.contains("HaleWasm.Heap.Spine.Runs")
            && row["observation"] != "recursive-image"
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
        let copy = format!("c_{id}_f{f}_copy");
        let source = format!("HaleIR.Equations{id}");
        let mut es = rows(a, "entries")?
            .iter()
            .filter(|e| e["invocation"] == exec);
        let entry = es.next().ok_or("missing recursive invocation")?;
        let evidence = label("spine", &serde_json::json!([row, entry]));
        if !structural
            || row["observation"] != "recursive-image"
            || !a["target"]
                .as_str()
                .is_some_and(|s| s.starts_with("wasm32"))
            || es.next().is_some()
            || entry["function"] != f
            || entry["symbol"] != symbol
            || entry["refinement"] != copy
            || root != format!("c_{id}_f{f}_bytes")
            || !uses.proof_uses.contains(&claim)
            || !uses.proof_uses.contains(&exec)
            || !uses.type_uses.contains("HaleWasm.Heap.Spine.Runs")
            || !ds
                .get(&format!("{ns}.entry"))
                .is_some_and(|d| d.proof_uses.contains(&format!("{ns}.{evidence}")))
            || !ds.get(&exec).is_some_and(|d| d.proof_uses.contains(&copy))
        {
            return Err(format!("recursive image evidence mismatch for {root}"));
        }
        let (reference, members) = groups.entry(id).or_insert_with(|| (r, BTreeMap::new()));
        if *reference != r || members.insert(f, i).is_some() {
            return Err(format!("inconsistent recursive group for {claim}"));
        }
        let input = format!("{ns}.Input.image");
        let output = format!("{ns}.Output.image");
        let run = format!("HaleWasm.Heap.Spine.Runs artifactBytes {ns}.entry");
        writeln!(
            tests,
            "
run_cmd Lean.Elab.Command.liftTermElabM do
  checkImage `{input} `{ns}.entry `HaleWasm.Heap.Spine.Entry.input
  checkImage `{output} `{ns}.entry `HaleWasm.Heap.Spine.Entry.output
example : {ns}.entry.name = {} := rfl
example : {ns}.entry.copier = {} := rfl
example : ∀ x, {run} .copy ({output} x) ({output} x) := @{copy}
example : ∀ x, {run} .worker ({input} x) ({output} ({source}.f{i} x)) := @{exec}
example : ∀ x, {run} .worker ({input} x) ({output} ({source}.f{r} x)) := @{root}",
            lean_list(symbol.as_bytes()),
            lean_list(copier.as_bytes())
        )
        .unwrap();
    }
    if groups.is_empty() {
        return Ok(String::new());
    }
    let mut out = include_str!("../../../../../../lean/Verification/CheckMap.lean").to_owned();
    for (id, (reference, members)) in groups {
        let pairs = members
            .iter()
            .map(|(f, i)| format!("({f}, `HaleIR.Equations{id}.f{i})"))
            .collect::<Vec<_>>();
        writeln!(
            out,
            "run_cmd Lean.Elab.Command.liftTermElabM do
  checkMap `c_{id} `HaleIR.Equations{id}.f{reference} {}",
            lean_list(&pairs)
        )
        .unwrap();
    }
    out.push_str(&tests);
    Ok(out)
}
