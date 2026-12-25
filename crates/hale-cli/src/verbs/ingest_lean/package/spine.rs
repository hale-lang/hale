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
            && !uses.type_uses.contains("HaleWasm.Heap.Spine.Processes")
            && row["observation"] != "initialized-recursive-image"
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
        let initialized = row["observation"] == "initialized-recursive-image";
        let forwarded = match row.get("forwarded_words") {
            None => 0,
            Some(n) => n
                .as_u64()
                .filter(|n| initialized && (1..30).contains(n))
                .ok_or("invalid forwarded words")? as usize,
        };
        let vars = (1..=forwarded).map(|i| format!("x{i}")).collect::<Vec<_>>();
        let extra = vars.iter().map(|v| format!(" {v}")).collect::<String>();
        let law = if forwarded == 0 { "f" } else { "entry" };
        let (arity, relation, expected, induction) = if initialized {
            let worker = row["structural_worker"]
                .as_u64()
                .ok_or("missing recursive worker")?;
            let args = rows(row, "initial_words")?;
            if args.is_empty() || args.len() + forwarded > 30 || worker == i {
                return Err(format!("invalid initializer for {root}"));
            }
            let literals = args
                .iter()
                .map(|x| {
                    x.as_i64()
                        .map(|v| format!("({}#64)", v as u64))
                        .ok_or("invalid initial word")
                })
                .collect::<Result<Vec<_>, _>>()?;
            writeln!(
                tests,
                "example : ∀ x{extra}, {source}.f{i} x{extra} = {source}.f{worker} x{extra} {} := fun x{extra} => rfl",
                literals.join(" ")
            )
            .unwrap();
            let mut values = vars.clone();
            values.extend(literals);
            if forwarded > 0 {
                let tuple = vars.join(", ");
                for index in [i, r] {
                    writeln!(tests,"example : ∀ x{extra}, {source}.entry{index} (x, {tuple}) = {source}.f{index} x{extra} := fun x{extra} => rfl").unwrap();
                }
            }
            if forwarded > 0 || ds.contains_key("HaleWasm.Heap.Spine.Entry.forwarded") {
                writeln!(tests, "example : {ns}.entry.forwarded = {forwarded} := rfl").unwrap();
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
        let linked_type = if initialized {
            "HaleWasm.Heap.Spine.Processes"
        } else {
            "HaleWasm.Heap.Spine.Runs"
        };
        let projection = rows(m, "structural_projections")?
            .iter()
            .find(|p| p["ordinal"] == id)
            .ok_or("missing recursive projection")?;
        if !structural
            || !rows(projection, "functions")?
                .iter()
                .any(|x| x["index"] == expected && x["name"] == symbol)
            || entry["arity"] != arity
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
            || !uses.type_uses.contains(linked_type)
            || !ds
                .get(&format!("{ns}.entry"))
                .is_some_and(|d| d.proof_uses.contains(&format!("{ns}.{evidence}")))
            || !ds
                .get(&induction)
                .is_some_and(|d| d.proof_uses.contains(&copy))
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
                .ok_or("invalid recursive capacity argument")?;
            let name = theorem(b, "theorem")?;
            if row["capacity"] != name
                || name != format!("c_{id}_capacity")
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
example : ∀ x{extra}, HaleWasm.Heap.Spine.{relation} ({input} x) ({output} ({source}.f{i} x{extra})) := @{exec}
example : ∀ x{extra}, HaleWasm.Heap.Spine.{relation} ({input} x) ({output} ({source}.f{r} x{extra})){limit} := @{root}",
            lean_list(symbol.as_bytes()),
            lean_list(copier.as_bytes())
        )
        .unwrap();
    }
    if groups.is_empty() {
        return Ok(String::new());
    }
    let mut out = include_str!("../../../../../../lean/Verification/CheckMap.lean").to_owned();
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
