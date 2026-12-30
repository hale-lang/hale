//! A block result belongs to one outer worker. Check the two traversals
//! against the model functions and linked target positions independently
//! of the emitter's candidate shape.
use super::*;

pub(super) fn check(
    row: &Value,
    frame: &str,
    ds: &BTreeMap<String, Decl>,
    tests: &mut String,
) -> Result<(), String> {
    let base = theorem(row, "parser_execution")?;
    let fail = || format!("invalid block continuation for {base}");
    let detail = &row["blocks"];
    let name = format!("{base}_blocks");
    let n = ordinal(row)?;
    let i = row["function"].as_u64().ok_or_else(fail)?;
    let k = row["input"].as_u64().ok_or_else(fail)?;
    let j = row["output"].as_u64().ok_or_else(fail)?;
    let unit = detail["unit"].as_u64().ok_or_else(fail)?;
    let suffix = detail["suffix"].as_u64().ok_or_else(fail)?;
    let join = detail["join"].as_u64().ok_or_else(fail)?;
    let mode = detail["mode"].as_i64().ok_or_else(fail)?;
    let targets = rows(row, "targets")?;
    let id = |f: u64| {
        targets
            .iter()
            .position(|t| t["function"] == f)
            .ok_or_else(fail)
    };
    let (u, s, g) = (id(unit)?, id(suffix)?, id(join)?);
    let reader = row["reader"].get("tokens").unwrap_or(&row["reader"]);
    let block = &reader["unit"];
    if detail
        != &json!({"parser_execution":name,"scope":"worker","unit":unit,"suffix":suffix,"join":join,"mode":mode})
        || [0, u, s, g].into_iter().collect::<BTreeSet<_>>().len() != 4
        || row["reader"]["unit"]["target"] != u
    {
        return Err(fail());
    }
    let ns = format!("Parser{n}_{i}");
    let proof = ds.get(&name).ok_or_else(fail)?;
    for dep in [
        base,
        theorem(block, "parser_execution")?,
        theorem(&block["final"], "parser_execution")?,
        &format!("{ns}.suffixExec"),
        &format!("{ns}.joinExec"),
        "HaleWasm.Heap.Spine.ParserResult.executeOutput",
    ] {
        if !proof.proof_uses.contains(dep) {
            return Err(fail());
        }
    }
    for path in rows(row, "prefixes")? {
        if path.get("fold").is_none()
            && !proof
                .proof_uses
                .contains(theorem(path, "parser_execution")?)
        {
            return Err(fail());
        }
    }
    let eq = format!("HaleIR.Equations{n}");
    let src = format!("{frame}.Pair.Output.image");
    let dst = format!("{frame}.Input.image");
    let mode = mode as u64;
    writeln!(tests,"
example : ∀ (xs : {eq}.D{k}), (∀ fuel, {ns}.Domain fuel xs) → {ns}.Blocks xs := @{ns}.Blocks.base
example : ∀ (plan : {eq}.D{j}),
    HaleWasm.Heap.Spine.ParserResult.Executes artifactBytes {ns}.group {s} [{dst} plan] []
      ({src} ({eq}.f{suffix} plan)) := @{ns}.suffixExec
example : ∀ (plan next : {eq}.D{j}),
    HaleWasm.Heap.Spine.ParserResult.Executes artifactBytes {ns}.group {g} [{dst} plan, {dst} next] [{mode}#64]
      ({dst} ({eq}.f{join} plan next {mode}#64)) := @{ns}.joinExec
example : ∀ (fuel tape : {eq}.D{k}), {ns}.Blocks tape →
    HaleWasm.Heap.Spine.ParserResult.Runs artifactBytes {ns}.group ({src} fuel) ({src} tape)
      ({dst} ({eq}.f{i} fuel tape)) := @{name}").unwrap();
    Ok(())
}
