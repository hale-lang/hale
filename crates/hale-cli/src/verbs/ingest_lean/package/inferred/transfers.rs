//! A transfer consumes the nearest frame result or previously audited
//! same-receiver hop. Just reaching some frame result transitively would
//! permit skipping the actual argument adapter or its failure handler.
use super::{rows, theorem, BTreeMap, BTreeSet, Decl, Value};

pub(super) fn inventory<'a>(
    m: &'a Value,
    proof: &'a Value,
    roots: &mut BTreeSet<&'a str>,
) -> Result<(), String> {
    if proof.get("transfers").is_none() {
        return Ok(());
    }
    let methods = rows(m, "method_projections")?;
    let find = |id: u64| {
        methods
            .iter()
            .find(|row| row["function"] == id)
            .ok_or("missing transfer method")
    };
    let mut checked = BTreeMap::<u64, &Value>::new();
    for hop in rows(proof, "transfers")? {
        let id = hop["function"].as_u64().ok_or("invalid transfer caller")?;
        let site = hop["site"]
            .as_u64()
            .and_then(|n| u32::try_from(n).ok())
            .ok_or("invalid transfer site")?;
        let to = hop["callee"].as_u64().ok_or("invalid transfer target")?;
        let method = find(id)?;
        let target = find(to)?;
        let root = theorem(hop, "theorem")?;
        let (prior, errors) = if method["child"].is_null() {
            let next = checked.get(&to).ok_or("missing immediate transfer")?;
            if method["fields"] != target["fields"]
                || method["lists"] != target["lists"]
                || method["offset"] != 0
                || method.get("rejection_handler").is_some()
            {
                return Err("changed receiver in a same-receiver transfer".into());
            }
            (theorem(next, "theorem")?, &next["rejections"])
        } else {
            let link = rows(proof, "prefixes")?
                .iter()
                .find(|row| row["function"] == id && row["callee"] == to)
                .ok_or("missing immediate frame")?;
            if target.get("rejections").is_some() {
                if method["rejection_handler"] != format!("adapt_{id}") {
                    return Err("missing frame rejection handler".into());
                }
            } else if method.get("rejection_handler").is_some() {
                return Err("unexpected frame rejection handler".into());
            }
            (theorem(link, "theorem")?, &target["rejections"])
        };
        let failed = if errors.is_null() {
            ["rejections", "admission", "recovery"]
                .iter()
                .any(|key| hop.get(*key).is_some())
        } else {
            let variants = rows(hop, "rejections")?;
            variants.is_empty()
                || !variants
                    .iter()
                    .all(|v| v.as_str().is_some_and(|s| !s.is_empty()))
                || hop["rejections"] != *errors
                || hop["admission"] != format!("frame_rejection_{id}")
                || hop["recovery"] != format!("frame_recovery_{id}")
        };
        if failed
            || method["site"] != site
            || method["callee"] != to
            || method["fields"] != proof["fields"]
            || hop["prior"] != prior
            || !roots.contains(prior)
            || root != format!("frame_transfer_{id}_{site}_{to}")
            || !roots.insert(root)
            || checked.insert(id, hop).is_some()
        {
            return Err(format!("invalid call-site transfer at {id}/{site}/{to}"));
        }
    }
    Ok(())
}

pub(super) fn dependencies(
    proof: &Value,
    declarations: &BTreeMap<String, Decl>,
) -> Result<(), String> {
    for hop in proof["transfers"].as_array().into_iter().flatten() {
        let name = theorem(hop, "theorem")?;
        let uses = &declarations
            .get(name)
            .ok_or_else(|| format!("missing theorem {name}"))?
            .proof_uses;
        let prior = theorem(hop, "prior")?;
        let behavior = format!("method_behavior_{}", hop["function"]);
        if !uses.contains(&behavior) || !uses.contains(prior) {
            return Err(format!("missing immediate transfer dependency for {name}"));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn keep_exact_sites_immediate_handoffs_and_ordered_guards() {
        let errors = json!(["Fault::Occupied", "Fault::Invalid"]);
        let m = json!({"method_projections":[
            {"function":6,"fields":["count"], "rejections":errors},
            {"function":3,"site":1,"callee":6,"fields":["store.count"],"child":"store","offset":0,
             "rejection_handler":"adapt_3"},
            {"function":1,"site":0,"callee":3,"fields":["store.count"],"child":null,"offset":0}
        ]});
        let proof = json!({"fields":["store.count"],
        "prefixes":[{"function":3,"callee":6,"theorem":"frame_result_3"}],
        "transfers":[
            {"function":3,"site":1,"callee":6,"theorem":"frame_transfer_3_1_6","prior":"frame_result_3",
             "rejections":errors,"admission":"frame_rejection_3","recovery":"frame_recovery_3"},
            {"function":1,"site":0,"callee":3,"theorem":"frame_transfer_1_0_3","prior":"frame_transfer_3_1_6",
             "rejections":errors,"admission":"frame_rejection_1","recovery":"frame_recovery_1"}
        ]});
        let check = |m: &Value, p: &Value| inventory(m, p, &mut BTreeSet::from(["frame_result_3"]));
        check(&m, &proof).unwrap();
        for (i, k, v) in [
            (0, "site", json!(0)),
            (0, "callee", json!(1)),
            (1, "prior", json!("frame_result_3")),
            (1, "theorem", json!("frame_transfer_1_0_6")),
            (0, "admission", json!("frame_rejection_1")),
            (1, "recovery", json!("frame_recovery_3")),
            (
                0,
                "rejections",
                json!(["Fault::Invalid", "Fault::Occupied"]),
            ),
            (1, "rejections", json!(["Fault::Occupied"])),
        ] {
            let mut bad = proof.clone();
            bad["transfers"][i][k] = v;
            assert!(check(&m, &bad).is_err(), "{i} {k}");
        }
        let mut forged = m.clone();
        forged["method_projections"][1]["site"] = json!(0);
        assert!(check(&forged, &proof).is_err());
        let mut skipped = proof.clone();
        skipped["transfers"].as_array_mut().unwrap().remove(0);
        assert!(check(&m, &skipped).is_err());
    }
}
