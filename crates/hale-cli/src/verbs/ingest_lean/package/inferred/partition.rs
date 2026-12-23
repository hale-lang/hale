//! The source retry proof requires both a frame transfer and repetition.
//! Storage claims additionally follow the actual operation through its
//! checked state conversion and report theorem.
use super::{rows, theorem, BTreeMap, BTreeSet, Decl, Value};

pub(super) fn inventory<'a>(
    m: &'a Value,
    proof: &'a Value,
    roots: &mut BTreeSet<&'a str>,
) -> Result<(), String> {
    let mut operations = BTreeMap::new();
    for hop in proof["transfers"].as_array().into_iter().flatten() {
        let id = hop["function"].as_u64().ok_or("missing transfer caller")?;
        let target = hop["callee"].as_u64().ok_or("missing transfer callee")?;
        let method = rows(m, "method_projections")?
            .iter()
            .find(|r| r["function"] == id)
            .ok_or("missing projected operation")?;
        let leaf = if method["child"].is_null() {
            *operations
                .get(&target)
                .ok_or("missing transferred operation")?
        } else {
            target
        };
        operations.insert(id, leaf);
        let Some(retry) = hop.get("retry") else {
            continue;
        };
        let root = theorem(retry, "theorem")?;
        let (origin, source) = if let Some(view) = method.get("retry") {
            let session = retry.get("session").ok_or("missing routed session")?;
            let name = theorem(session, "theorem")?;
            let reports = theorem(session, "provider")?;
            let agree = theorem(session, "agreement")?;
            if session["status"] != "conditional"
                || session["operation"] != leaf
                || name != format!("frame_session_{id}")
                || !roots.insert(name)
                || agree != format!("retry_view_{id}")
                || !roots.contains(agree)
                || reports != format!("reports_{id}")
                || !roots.contains(reports)
                || view["agreement"] != agree
                || view["history"]["provider"] != reports
            {
                return Err(format!("invalid storage session at {id}"));
            }
            ("composition", view)
        } else {
            let direct = &method["direct_repetition"];
            if direct["status"] != "proved" || retry.get("session").is_some() {
                return Err(format!("invalid direct frame retry at {id}"));
            }
            ("direct", direct)
        };
        let lost = theorem(retry, "lost_retry")?;
        if retry["source"] != origin
            || retry["projection"] != format!("frame_projection_{id}")
            || source["lost_retry"] != lost
            || lost != format!("lost_retry_{id}")
            || !roots.contains(lost)
            || root != format!("frame_retry_{id}")
            || !roots.insert(root)
        {
            return Err(format!("invalid retry transfer at {id}"));
        }
    }
    Ok(())
}

pub(super) fn dependencies(
    proof: &Value,
    declarations: &BTreeMap<String, Decl>,
) -> Result<(), String> {
    let require = |name: &str, needed: &[&str]| {
        let uses = &declarations
            .get(name)
            .ok_or_else(|| format!("missing theorem {name}"))?
            .proof_uses;
        for dependency in needed {
            if !uses.contains(*dependency) {
                return Err(format!(
                    "missing frame retry dependency {name} -> {dependency}"
                ));
            }
        }
        Ok(())
    };
    for hop in proof["transfers"].as_array().into_iter().flatten() {
        let Some(retry) = hop.get("retry") else {
            continue;
        };
        let root = theorem(retry, "theorem")?;
        let id = &hop["function"];
        let stable = if let Some(session) = retry.get("session") {
            require(
                theorem(session, "theorem")?,
                &[
                    root,
                    theorem(session, "provider")?,
                    theorem(session, "agreement")?,
                ],
            )?;
            format!("functional_retry_{id}")
        } else {
            format!("Functional.idempotent_{id}")
        };
        require(
            root,
            &[
                theorem(proof, "theorem")?,
                theorem(hop, "theorem")?,
                theorem(retry, "lost_retry")?,
                &stable,
            ],
        )?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn one_session_cannot_borrow_a_different_operation_or_failure_contract() {
        let m = json!({"method_projections":[
            {"function":5,"child":"store",
             "retry":{"agreement":"retry_view_5","lost_retry":"lost_retry_5","history":{"provider":"reports_5"}}},
            {"function":1,"direct_repetition":{"status":"proved","lost_retry":"lost_retry_1"}}
        ]});
        let proof = json!({"transfers":[
            {"function":5,"callee":6,
             "retry":{"projection":"frame_projection_5","source":"composition","theorem":"frame_retry_5",
                     "lost_retry":"lost_retry_5",
                     "session":{"status":"conditional","operation":6,"provider":"reports_5",
                         "agreement":"retry_view_5","theorem":"frame_session_5"}}},
            {"function":1,"callee":5,
             "retry":{"projection":"frame_projection_1","source":"direct","theorem":"frame_retry_1",
                     "lost_retry":"lost_retry_1"}}
        ]});
        let check = |p: &Value| {
            inventory(
                &m,
                p,
                &mut BTreeSet::from(["reports_5", "lost_retry_5", "lost_retry_1", "retry_view_5"]),
            )
        };
        check(&proof).unwrap();
        for (field, value) in [
            ("operation", json!(5)),
            ("provider", json!("reports_6")),
            ("status", json!("proved")),
            ("agreement", json!("retry_view_6")),
            ("theorem", json!("frame_session_6")),
        ] {
            let mut bad = proof.clone();
            bad["transfers"][0]["retry"]["session"][field] = value;
            assert!(check(&bad).is_err(), "{field}");
        }
        let mut extra = proof.clone();
        extra["transfers"][1]["retry"]["session"] =
            proof["transfers"][0]["retry"]["session"].clone();
        assert!(check(&extra).is_err());
        let mut wrong = proof.clone();
        wrong["transfers"][0]["retry"]["lost_retry"] = json!("lost_retry_1");
        assert!(check(&wrong).is_err());
    }
}
