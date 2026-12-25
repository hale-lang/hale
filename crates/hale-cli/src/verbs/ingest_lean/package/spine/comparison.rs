//! The two workers start from the same constructor image. Reconstruct
//! the full reader and the observer from the projected reference before
//! accepting either their connection or the capacity on the second result.
use super::*;

pub(super) fn check(
    tests: &mut String,
    ds: &BTreeMap<String, Decl>,
    projected: &[Value],
    row: &Value,
    peer: &Value,
    relation: &str,
) -> Result<(), String> {
    let id = ordinal(row)?;
    let index = |v: &Value| v.as_u64().ok_or("invalid reader comparison index");
    let f = index(&row["function"])?;
    let reference = index(&row["structural_reference"])?;
    let adapter = index(&peer["adapter"])?;
    let observer = index(&peer["observer"])?;
    let worker = index(&peer["worker"])?;
    let symbol = peer["symbol"]
        .as_str()
        .filter(|s| !s.is_empty())
        .ok_or("missing compared symbol")?;
    let initial = initial_words(rows(peer, "initial_words")?)?;
    let name = theorem(peer, "theorem")?;
    let root = theorem(row, "theorem")?;
    let label = format!("c_{id}_f{f}_reader");
    let eq = format!("HaleIR.Equations{id}");
    let src = |i| format!("{eq}.f{i}");
    let uses = |a: &str, b: &str| ds.get(a).is_some_and(|d| d.proof_uses.contains(b));
    let map = format!("{label}_map");
    let all = format!("{label}_all");
    if initial.is_empty()
        || initial.len() > 30
        || row["structural_worker"] == worker
        || row["symbol"] == symbol
        || !projected
            .iter()
            .any(|r| r["index"] == worker && r["name"] == symbol)
        || ![adapter, observer]
            .iter()
            .all(|&i| projected.iter().any(|r| r["index"] == i))
        || !uses(&src(reference), &src(adapter))
        || !uses(&src(reference), &src(observer))
        || !uses(&src(adapter), &src(worker))
        || !uses(name, root)
        || !uses(name, &map)
        || !uses(&map, &all)
        || !uses(&all, &format!("{label}_copy"))
    {
        return Err(format!("invalid reader comparison for {root}"));
    }
    let ns = format!("LinkedMap{id}_{f}");
    let entry = format!("{ns}.Reader.entry");
    let head = lean_list(symbol.as_bytes());
    let copier = lean_list(
        row["copier"]
            .as_str()
            .ok_or("missing reader copier")?
            .as_bytes(),
    );
    let args = initial.join(" ");
    let words = lean_list(&initial);
    let full = format!("({eq}.f{adapter} x)");
    let limited = format!("({eq}.f{observer} {full} x1)");
    let first = format!("HaleWasm.Heap.Spine.Processes artifactBytes {entry} {words} ({ns}.Input.image x) ({ns}.Output.image {full})");
    writeln!(tests,"
run_cmd Lean.Elab.Command.liftTermElabM do
  checkImage `{ns}.Input.image `{entry} `HaleWasm.Heap.Spine.Entry.input
  checkImage `{ns}.Output.image `{entry} `HaleWasm.Heap.Spine.Entry.output
example : {entry}.name = {head} := rfl
example : {entry}.copier = {copier} := rfl
example : {entry}.forwarded = 0 := rfl
example : ∀ x, {full} = {eq}.f{worker} x {args} := fun x => rfl
example : ∀ x x1, {eq}.f{reference} x x1 = {limited} := fun x x1 => rfl
example : ∀ x, HaleWasm.Heap.Spine.Runs artifactBytes {entry} .copy ({ns}.Output.image x) ({ns}.Output.image x) := @{label}_copy
example : ∀ x, {first} := @{map}
example : ∀ x x1, {first} ∧
    HaleWasm.Heap.Spine.{relation} ({ns}.Input.image x) ({ns}.Output.image {limited}) ∧
    {eq}.span {limited} ≤ x1.toNat := @{name}").unwrap();
    Ok(())
}
