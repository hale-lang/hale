//! Validate a helper in the source projection that owns its call.
//! No helper, even one with a complete execution proof, binds its caller.
use super::*;
use std::collections::BTreeSet;

pub(super) fn checks(m: &Value, ds: &BTreeMap<String, Decl>) -> Result<String, String> {
    let a = &m["artifact"];
    let mut out = String::new();
    let mut seen = BTreeSet::new();
    for e in a["word_helpers"].as_array().into_iter().flatten() {
        let id = ordinal(e)?;
        let index = |k: &str| {
            e[k].as_u64()
                .ok_or_else(|| format!("missing structural helper {k}"))
        };
        let member = index("structural_member")?;
        let worker = index("structural_worker")?;
        let i = index("structural_helper")?;
        let arity = index("arity")?;
        let symbol = e["symbol"]
            .as_str()
            .filter(|s| !s.is_empty())
            .ok_or("missing helper symbol")?;
        let name = theorem(e, "word_execution")?;
        let key = label("words", e);
        let ns = format!("HaleIR.Equations{id}");
        let src = rows(m, "structural_projections")?
            .iter()
            .find(|p| p["ordinal"] == id)
            .ok_or("missing word helper projection")?;
        let deps = |root: &str, dep: &str| ds.get(root).is_some_and(|d| d.proof_uses.contains(dep));
        let Some(proof) = ds.get(name) else {
            return Err(format!("missing word helper {name}"));
        };
        if !seen.insert(name)
            || e["profile"] != "structural-word"
            || e["abi"] != "hale-arena"
            || !(1..=31).contains(&arity)
            || !a["target"]
                .as_str()
                .is_some_and(|s| s.starts_with("wasm32"))
            || name != format!("structural_words_{id}_{member}_{i}")
            || !rows(src, "functions")?
                .iter()
                .any(|f| f["index"] == i && f["name"] == symbol)
            || !deps(
                theorem(src, "theorem")?,
                &format!("{ns}.invariant_{member}"),
            )
            || !deps(
                &format!("{ns}.calls_{member}_{worker}"),
                &format!("{ns}.calls_{member}_{i}"),
            )
            || !deps(name, &format!("{ns}.run_{i}"))
            || !deps(name, &format!("{name}_equation"))
            || !proof.type_uses.contains(&key)
            || !proof.type_uses.contains("HaleWasm.Heap.Spine.readWords")
            || !proof.type_uses.contains(&format!("{ns}.Request.r{i}"))
        {
            return Err(format!("structural word helper mismatch for {name}"));
        }
        let args = (0..arity).map(|j| format!("x{j}")).collect::<Vec<_>>();
        let ws = lean_list(&args);
        let vars = args.join(" ");
        writeln!(out,"
example : {key} = {} := rfl
example : ∀ {vars} value : BitVec 64,
    HaleWasm.Heap.Spine.act {ws} ((HaleWasm.Heap.Spine.readWords artifactBytes {key} {arity}).getD .reject) =
      some (.stop ⟨0, [some value]⟩) ↔ HaleIR.Structural.Runs {ns}.source (.call (.r{i} {vars})) value := @{name}",
            lean_list(symbol.as_bytes())).unwrap();
    }
    Ok(out)
}
