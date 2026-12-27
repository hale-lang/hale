//! Import only the exact source request and state image checked by the
//! helper. The enclosing stream law keeps its separate inventory slot.
use super::*;
use std::collections::BTreeSet;

pub(super) fn checks(m: &Value, ds: &BTreeMap<String, Decl>) -> Result<String, String> {
    let a = &m["artifact"];
    let mut out = String::new();
    let mut seen = BTreeSet::new();
    for e in a["state_updates"].as_array().into_iter().flatten() {
        let id = ordinal(e)?;
        let index = |k: &str| {
            e[k].as_u64()
                .ok_or_else(|| format!("missing state update {k}"))
        };
        let field = |k: &str| {
            e[k].as_str()
                .filter(|s| !s.is_empty())
                .ok_or_else(|| format!("missing state update {k}"))
        };
        let member = index("structural_member")?;
        let worker = index("structural_worker")?;
        let i = index("structural_helper")?;
        let symbol = field("symbol")?;
        let copier = field("copier")?;
        let name = theorem(e, "update_execution")?;
        let ns = format!("LinkedUpdate{id}_{member}_{i}");
        let key = format!("{ns}.{}", label("update", e));
        let src = rows(m, "structural_projections")?
            .iter()
            .find(|p| p["ordinal"] == id)
            .ok_or("missing state update projection")?;
        let eq = format!("HaleIR.Equations{id}");
        let functions = rows(src, "functions")?;
        let declared = |j, s: &str| functions.iter().any(|f| f["index"] == j && f["name"] == s);
        let uses = |root: &str, dep: &str| ds.get(root).is_some_and(|d| d.proof_uses.contains(dep));
        let proof = ds
            .get(name)
            .ok_or_else(|| format!("missing update proof {name}"))?;
        // A direct update copies the old history as-is. It has no
        // recursive pass to cite and is only emitted with its caller.
        let (entry_name, forwarded, suffix, control, linked) = match index("arity")? {
            2 => {
                let linked = e.get("pass").is_none()
                    && e.get("pass_symbol").is_none()
                    && (member == worker
                        || uses(&format!("{eq}.f{member}"), &format!("{eq}.f{worker}")))
                    && uses(&format!("{eq}.run_{worker}"), &format!("{eq}.run_{i}"))
                    && rows(a, "bindings")?.iter().any(|b| {
                        b["ordinal"] == id
                            && b["structural_member"] == member
                            && b["structural_worker"] == worker
                            && b["observation"] == "stateful-recursive-image"
                            && (member != worker || b["state"]["argument"] == 2)
                            && b["state"]["update"] == name
                    });
                (symbol, 0, "", "", linked)
            }
            3 => {
                let pass = index("pass")?;
                let pass_name = field("pass_symbol")?;
                let linked = declared(pass, pass_name)
                    && uses(
                        theorem(src, "theorem")?,
                        &format!("{eq}.invariant_{member}"),
                    )
                    && uses(
                        &format!("{eq}.calls_{member}_{worker}"),
                        &format!("{eq}.calls_{member}_{i}"),
                    )
                    && uses(&format!("{eq}.run_{i}"), &format!("{eq}.run_{pass}"))
                    && uses(name, &format!("{name}_all"))
                    && ds
                        .get(&format!("{name}_all"))
                        .is_some_and(|d| d.type_uses.contains(&format!("{eq}.f{pass}")));
                (pass_name, 1, " w", ",w", linked)
            }
            _ => return Err(format!("structural state update mismatch for {name}")),
        };
        if !seen.insert(name)
            || e["profile"] != "structural-update"
            || e["abi"] != "hale-arena"
            || !linked
            || !a["target"]
                .as_str()
                .is_some_and(|s| s.starts_with("wasm32"))
            || name != format!("structural_update_{id}_{member}_{i}")
            || !declared(i, symbol)
            || !uses(name, &format!("{eq}.run_{i}"))
            || !uses(name, &format!("{ns}.action"))
            || !uses(name, &format!("{name}_copy"))
            || !proof.type_uses.contains(&key)
            || !proof.type_uses.contains(&format!("{eq}.Request.r{i}"))
            || !proof.type_uses.contains("HaleWasm.Heap.Spine.Updates")
        {
            return Err(format!("structural state update mismatch for {name}"));
        }
        writeln!(
            out,
            "
run_cmd Lean.Elab.Command.liftTermElabM do
  checkImage `{ns}.Input.image `{ns}.entry `HaleWasm.Heap.Spine.Entry.input
  checkImage `{ns}.Output.image `{ns}.entry `HaleWasm.Heap.Spine.Entry.output
example : {key} = {} := rfl
example : {ns}.entry.name = {} := rfl
example : {ns}.entry.copier = {} := rfl
example : {ns}.entry.forwarded = {forwarded} := rfl
example : ∀ y, HaleWasm.Heap.Spine.Runs artifactBytes {ns}.entry .copy
    ({ns}.Output.image y) ({ns}.Output.image y) := @{name}_copy
example : ∀ x h{suffix}, HaleIR.Structural.Runs {eq}.source (.call (.r{i} x h{suffix})) ({eq}.f{i} x h{suffix}) ∧
    HaleWasm.Heap.Spine.Updates artifactBytes {key} {ns}.entry [x{control}]
      ({ns}.Input.image h) ({ns}.Output.image ({eq}.f{i} x h{suffix})) := @{name}",
            lean_list(symbol.as_bytes()),
            lean_list(entry_name.as_bytes()),
            lean_list(copier.as_bytes())
        )
        .unwrap();
    }
    Ok(out)
}
