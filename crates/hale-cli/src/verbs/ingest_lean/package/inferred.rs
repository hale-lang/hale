//! Discovered state facts do not close any claim. Inventory a separate
//! proof root only for an emitted induction over the extracted table.
use super::{rows, theorem, BTreeSet, Value};

pub(super) fn inventory<'a>(m: &'a Value, roots: &mut BTreeSet<&'a str>) -> Result<(), String> {
    let Some(summary) = m.get("saturation") else {
        return Ok(());
    };
    let mut seen = BTreeSet::new();
    for state in rows(summary, "states")? {
        let Some(proof) = state.get("induction") else {
            continue;
        };
        let id = proof["locus_id"]
            .as_u64()
            .ok_or("missing induction locus")?;
        let locus = state["locus"]
            .as_str()
            .ok_or("missing induction receiver")?;
        let root = theorem(proof, "theorem")?;
        let fields = rows(proof, "fields")?;
        let facts = rows(state, "inferred")?;
        let removed = rows(state, "removed_per_round")?;
        let survivors = removed.iter().try_fold(
            state["candidates"].as_u64().ok_or("invalid candidates")?,
            |count, n| count.checked_sub(n.as_u64()?),
        );
        if proof["status"] != "emitted"
            || proof["boundary"] != "extracted_transition_table"
            || state["fixed_point"] != true
            || removed.last().and_then(Value::as_u64) != Some(0)
            || facts.is_empty()
            || survivors != Some(facts.len() as u64)
            || !state["initial_vectors"].as_u64().is_some_and(|n| n > 0)
            || fields.is_empty()
            || !fields
                .iter()
                .chain(facts)
                .all(|x| x.as_str().is_some_and(|s| !s.is_empty()))
            || !seen.insert(locus)
            || root != format!("inferred_state_{id}")
            || !roots.insert(root)
        {
            return Err(format!("invalid inferred state induction for {locus}"));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn require_an_emitted_nonempty_converged_basis_on_its_own_receiver() {
        let mut m = json!({"saturation":{"states":[{
            "locus":"Cell", "initial_vectors":1, "fixed_point":true, "inferred":["(lo <= hi)"],
            "removed_per_round":[2,0], "candidates":3
        }]}});
        let mut roots = BTreeSet::new();
        inventory(&m, &mut roots).unwrap();
        assert!(roots.is_empty());
        m["saturation"]["states"][0]["induction"] = json!({
            "locus_id":7,"fields":["lo","hi"],"theorem":"inferred_state_7",
            "status":"emitted","boundary":"extracted_transition_table"
        });
        let mut roots = BTreeSet::new();
        inventory(&m, &mut roots).unwrap();
        assert_eq!(roots, BTreeSet::from(["inferred_state_7"]));
        for (path, value) in [
            ("/fixed_point", json!(false)),
            ("/inferred", json!([])),
            ("/candidates", json!(4)),
            ("/removed_per_round", json!([2])),
            ("/initial_vectors", json!(0)),
            ("/induction/locus_id", json!(8)),
            ("/induction/fields", json!([])),
            ("/induction/theorem", json!("c_0")),
            ("/induction/status", json!("proved")),
            ("/induction/boundary", json!("linked")),
        ] {
            let mut bad = m.clone();
            *bad["saturation"]["states"][0].pointer_mut(path).unwrap() = value;
            assert!(inventory(&bad, &mut BTreeSet::new()).is_err(), "{path}");
        }
    }
}
