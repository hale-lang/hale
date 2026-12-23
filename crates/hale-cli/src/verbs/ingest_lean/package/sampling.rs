//! Compare the generated sampling inventory with the compiled theorem
//! graph before import folding. The manifest alone cannot supply evidence.
mod comparison;
pub(super) use comparison::confirm;

use super::{theorem, BTreeMap, Decl, Value};
use crate::verbs::lean_evidence::label;

type Dump = BTreeMap<String, Decl>;

fn proof<'a>(dump: &'a Dump, name: &str) -> Result<&'a Decl, String> {
    dump.get(name)
        .filter(|d| d.module == "Proofs" && d.theorem() && d.body_present == Some(true))
        .ok_or_else(|| format!("missing sampling proof `{name}`"))
}

fn definition(dump: &Dump, name: &str) -> bool {
    dump.get(name)
        .is_some_and(|d| d.module == "Proofs" && d.kind == "def" && d.body_present == Some(true))
}

pub(super) fn check(manifest: &Value, dump: &Dump) -> Result<(), String> {
    let Some(rows) = manifest["sampling"].as_array() else {
        return Ok(());
    };
    for row in rows {
        let name = theorem(row, "theorem")?;
        let expected = label("sampling", row);
        let root = proof(dump, name)?;
        if !root.proof_uses.iter().eq([&expected]) {
            return Err(format!(
                "sampling evidence mismatch for {name}, regenerate the package with --lean-derive"
            ));
        }
        let mut contracts = row.clone();
        crate::verbs::lean_evidence::sampling::describe(&mut contracts);
        if &contracts != row {
            return Err(format!("sampling contract mismatch for {name}"));
        }
        let checked = proof(dump, &expected)?;
        let claim = format!("c_{}", row["ordinal"]);
        proof(dump, &claim)?;
        // The refinement can be a projection of a conjunction. Inspect
        // direct constants here, even when the argument head is And.right.
        if !checked.type_uses.contains("HaleIR.Sampling.Image")
            || !checked.proof_uses.contains("HaleIR.Sampling.checked")
            || !checked.proof_uses.contains(&claim)
        {
            return Err(format!("missing sampling refinement for {name}"));
        }
        let cap = &row["capacity"];
        if let Some(t) = cap["theorem"].as_str() {
            let bound = proof(dump, t)?;
            let range = format!("c_{}", cap["range_ordinal"]);
            proof(dump, &range)?;
            if !bound.proof_uses.contains("HaleIR.Sampling.bounded")
                || !bound.proof_uses.contains(&claim)
                || !bound.proof_uses.contains(&range)
            {
                return Err(format!("missing sampling range for {t}"));
            }
        }
        let Some(out) = row.get("output") else {
            continue;
        };
        let sweep = theorem(out, "command")?;
        let camera = format!("camera_{}_{}", row["ordinal"], row["slot"]);
        // Match actual theorem applications. Bindings are ordered by
        // consumer and argument index. Local tactic proofs have dotted
        // names and cannot stand in for a named parent theorem.
        let application =
            |part: &Value, consumer: &str, parents: &[&Value], extra: Option<&str>| {
                let Some(t) = part["theorem"].as_str() else {
                    return Ok(());
                };
                let current = proof(dump, t)?;
                let consumer = format!("HaleIR.Sampling.{consumer}");
                let supplied = current
                    .bindings
                    .iter()
                    .filter(|b| b.consumer == consumer && !b.provider.contains('.'))
                    .map(|b| Some(b.provider.as_str()));
                if !supplied.eq(parents.iter().map(|p| p["theorem"].as_str()))
                    || [Some(sweep), extra]
                        .into_iter()
                        .flatten()
                        .any(|d| !current.type_uses.contains(d) || !definition(dump, d))
                {
                    return Err(format!("sampling dependency mismatch for {t}"));
                }
                Ok(())
            };
        let trace = &out["trace"];
        let frames = &out["frames"];
        let source = &out["source"];
        let visible = &out["visibility"];
        let depth = &visible["depth"];
        let scene = &visible["scene"];
        let host = &scene["host"];
        application(out, "Sweep.certified", &[row, cap], None)?;
        application(trace, "Host.certified", &[out], None)?;
        application(frames, "Recording.certified", &[out, trace], None)?;
        application(
            source,
            "Command.project",
            &[trace],
            source["entry"].as_str(),
        )?;
        application(&out["variance"], "Rendered.squared", &[out], None)?;
        application(visible, "Visibility.certify", &[out], None)?;
        application(depth, "Visibility.Depth.certified", &[visible], None)?;
        application(
            scene,
            "Visibility.Orthographic.certify",
            &[out, visible, depth],
            Some(&camera),
        )?;
        application(host, "Marginal.certified", &[scene, out], Some(&camera))?;
        application(
            &scene["recording"],
            "Recording.image",
            &[frames, scene, host],
            Some(&camera),
        )?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{check, label, Dump};
    use serde_json::json;

    #[test]
    fn relabeling_does_not_remove_host_or_convergence_premises() {
        let name = "c_0_sampling_0";
        let mut original = json!({"theorem":name,"output":{
            "trace":{}, "visibility":{"status":"checked","scene":{
                "status":"checked","recording":{}
            }}
        }});
        crate::verbs::lean_evidence::sampling::describe(&mut original);
        for path in [
            "/backend/convergence_requires",
            "/output/trace/requires",
            "/output/visibility/scene/recording/requires",
        ] {
            let mut changed = original.clone();
            *changed.pointer_mut(path).unwrap() = json!([]);
            let root = json!({"name":name,"module":"Proofs","kind":"theorem","signature":"P",
                "body_present":true,"sorry":false,"unsafe":false,"native_decide":false,
                "type_uses":[],"proof_uses":[label("sampling",&changed)]});
            let dump: Dump = serde_json::from_value(json!({(name):root})).unwrap();
            let err = check(&json!({"sampling":[changed]}), &dump).unwrap_err();
            assert!(err.contains("sampling contract mismatch"), "{path} {err}");
        }
    }
}
