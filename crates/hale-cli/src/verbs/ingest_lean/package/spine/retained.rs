//! Check a retained prefix pass independently of the source caller.
//! The universal map must take the very image the first worker returned.
use super::*;

pub(super) fn check(
    tests: &mut String,
    ds: &BTreeMap<String, Decl>,
    projected: &[Value],
    row: &Value,
    caller: &str,
    delivery: &str,
    stage: &Value,
) -> Result<String, String> {
    let id = ordinal(row)?;
    let f = row["function"].as_u64().ok_or("missing reader entry")?;
    let root = theorem(stage, "theorem")?;
    let i = stage["worker"].as_u64().ok_or("missing retained worker")?;
    let symbol = stage["symbol"].as_str().ok_or("missing retained symbol")?;
    let count = stage["forwarded_words"]
        .as_u64()
        .filter(|n| (1..30).contains(n))
        .ok_or("invalid retained register count")?;
    let ns = format!("LinkedMap{id}_{f}");
    let entry = format!("{ns}.After{i}");
    let worker = format!("c_{id}_f{f}_after_{i}");
    let induction = format!("{worker}_map");
    let copy = format!("{worker}_copy");
    let mut contract = stage.clone();
    contract
        .as_object_mut()
        .ok_or("invalid retained pass")?
        .remove("theorem");
    let key = label("retained", &contract);
    let requires = |a: &str, b: &str| ds.get(a).is_some_and(|d| d.proof_uses.contains(b));
    if !projected
        .iter()
        .any(|e| e["index"] == i && e["name"] == symbol)
        || ![caller, delivery, &induction]
            .iter()
            .all(|d| requires(root, d))
        || !requires(&induction, &copy)
        || !requires(&format!("{entry}.entry"), &format!("{entry}.{key}"))
    {
        return Err(format!("invalid retained dependency for {root}"));
    }
    let args = (1..=count).map(|n| format!("x{n}")).collect::<Vec<_>>();
    let vars = args.join(" ");
    let regs = lean_list(&args);
    let source = format!("HaleIR.Equations{id}.f{i}");
    writeln!(tests,"
run_cmd Lean.Elab.Command.liftTermElabM do
  checkImage `{ns}.Output.image `{entry}.entry `HaleWasm.Heap.Spine.Entry.input
  checkImage `{ns}.Output.image `{entry}.entry `HaleWasm.Heap.Spine.Entry.output
example : {entry}.entry.name = {} := rfl
example : {entry}.entry.copier = {ns}.entry.copier := rfl
example : {entry}.entry.forwarded = {count} := rfl
example : ∀ x, HaleWasm.Heap.Spine.Runs artifactBytes {entry}.entry .copy ({ns}.Output.image x) ({ns}.Output.image x) := @{copy}
example : ∀ x {vars}, HaleWasm.Heap.Spine.Processes artifactBytes {entry}.entry {regs} ({ns}.Output.image x) ({ns}.Output.image ({source} x {vars})) := @{induction}",lean_list(symbol.as_bytes())).unwrap();
    Ok(format!(
        "(some (`{root}, `{source}, `HaleIR.Equations{id}.Request.r{i}, `{induction}))"
    ))
}
