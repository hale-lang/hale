//! Only the generated model adapter can receive conditional byte-output
//! credit. Check the actual proof arguments before any dependency folding.
use super::{ordinal, theorem, Decl};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};

pub(super) fn validate<'a>(row: &'a Value, capacity: &str, id: u64) -> Result<&'a str, String> {
    if *row
        != json!({
            "theorem": format!("{capacity}_buffer"), "capacity": capacity,
            "scope": "model", "conditional": true,
            "requires": ["address_and_room_fit", "each_word_fits_one_byte"],
            "backend_requires": ["input_mapping", "owned_writable_span",
                "disjoint_live_inputs", "matching_stores_count_and_terminal"]
        })
    {
        return Err(format!("invalid conditional byte output for claim {id}"));
    }
    theorem(row, "theorem")
}

const ADAPTER: &str = "HaleIR.Structural.Output.provides";

fn slot(adapter: &Decl, name: &str) -> Result<usize, String> {
    adapter
        .hypotheses
        .iter()
        .flatten()
        .find(|h| h.name == name)
        .map(|h| h.index)
        .ok_or_else(|| format!("missing byte output premise {name}"))
}

fn indices<'a>(names: impl Iterator<Item = &'a String>, prefix: &str) -> BTreeSet<u64> {
    names
        .filter_map(|n| n.strip_prefix(prefix)?.parse().ok())
        .collect()
}

pub(super) fn dependencies(m: &Value, declarations: &BTreeMap<String, Decl>) -> Result<(), String> {
    let get = |name: &str| {
        declarations
            .get(name)
            .filter(|d| d.theorem() && d.module == "Proofs" && d.body_present == Some(true))
            .ok_or_else(|| format!("missing byte output dependency {name}"))
    };
    for bound in m["sequence_bounds"].as_array().into_iter().flatten() {
        let Some(output) = bound.get("byte_output") else {
            continue;
        };
        let id = ordinal(bound)?;
        let parent = theorem(bound, "theorem")?;
        let name = theorem(output, "theorem")?;
        let capacity = get(parent)?;
        let proof = get(name)?;
        let adapter = get(ADAPTER)?;
        let run = slot(adapter, "run")?;
        let size = slot(adapter, "bound")?;
        let ns = format!("HaleIR.Equations{id}");
        let requests = indices(proof.type_uses.iter(), &format!("{ns}.Request.r"));
        let entries = indices(capacity.type_uses.iter(), &format!("{ns}.entry"));
        let functions = m["structural_projections"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|p| p["ordinal"] == id)
            .and_then(|p| p["functions"].as_array())
            .ok_or_else(|| format!("missing byte output projection for {name}"))?;
        let projected = functions
            .iter()
            .filter_map(|f| f["index"].as_u64())
            .collect::<BTreeSet<_>>();
        let runs = indices(
            proof
                .bindings
                .iter()
                .filter(|b| b.consumer == ADAPTER && b.index == run)
                .map(|b| &b.provider),
            &format!("{ns}.run_"),
        );
        let direct = proof
            .proof_uses
            .iter()
            .filter(|n| n.starts_with("c_") && n.contains("_capacity"));
        // The capacity theorem is a right-associated conjunction of bounds.
        // Its projections must supply the bound argument of the adapter.
        let mut supplies = proof
            .bindings
            .iter()
            .filter(|b| b.consumer == ADAPTER && b.index == size)
            .peekable();
        if !direct.eq([parent])
            || supplies.peek().is_none()
            || !supplies.all(|b| {
                b.provider == parent
                    || (matches!(b.provider.as_str(), "And.left" | "And.right")
                        && proof
                            .bindings
                            .iter()
                            .any(|p| p.consumer == b.provider && p.provider == parent))
            })
            || !proof
                .type_uses
                .contains("HaleIR.Structural.Output.Provides")
            || !proof.type_uses.contains(&format!("{ns}.source"))
            || !proof.type_uses.contains(&format!("{ns}.stream"))
            || requests.is_empty()
            || !requests.is_subset(&projected)
            || requests != entries
            || requests != runs
        {
            return Err(format!("byte output dependency mismatch for {name}"));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::super::inventory;
    use serde_json::json;

    #[test]
    fn byte_output_requires_one_structural_bound_and_all_conditions() {
        let bound = json!({
            "ordinal": 7, "theorem": "c_7_capacity_arg2", "argument": 2,
            "unit": "nonterminal_constructor", "interpretation": "unsigned",
            "byte_output": {
                "theorem": "c_7_capacity_arg2_buffer", "capacity": "c_7_capacity_arg2",
                "scope": "model", "conditional": true,
                "requires": ["address_and_room_fit", "each_word_fits_one_byte"],
                "backend_requires": ["input_mapping", "owned_writable_span",
                    "disjoint_live_inputs", "matching_stores_count_and_terminal"]
            }
        });
        let m = json!({
            "theorems": [{"ordinal": 7, "theorem": "c_7"}], "not_emitted": [],
            "structural_projections": [{"ordinal": 7, "theorem": "c_7_projection",
                "functions": [{"index": 2, "name": "limit"}]}],
            "sequence_bounds": [bound]
        });
        let (roots, summary) = inventory(&m).unwrap();
        assert!(roots.contains("c_7_capacity_arg2_buffer"));
        assert_eq!(summary["claim_rows"][0]["sequence_bound"], bound);
        assert_eq!(summary["linked_claims"], 0);
        for (key, value) in [
            ("theorem", json!("c_7_capacity_buffer")),
            ("capacity", json!("c_6_capacity_arg2")),
            ("scope", json!("linked")),
            ("conditional", json!(false)),
            ("requires", json!(["address_and_room_fit"])),
            ("backend_requires", json!([])),
            ("unconditional", json!(true)),
        ] {
            let mut bad = m.clone();
            bad["sequence_bounds"][0]["byte_output"][key] = value;
            assert!(inventory(&bad).is_err(), "{key}");
        }
        let mut missing = m.clone();
        missing["structural_projections"] = json!([]);
        assert!(inventory(&missing).is_err());

        let mut relabelled = m.clone();
        relabelled["sequence_bounds"][0]
            .as_object_mut()
            .unwrap()
            .remove("byte_output");
        relabelled["files"] = json!({"Artifact.lean":"digest"});
        relabelled["artifact"] = json!({
            "entries": [], "bindings": [{"ordinal": 7, "theorem": "c_7_capacity_arg2_buffer"}]
        });
        assert!(inventory(&relabelled)
            .unwrap_err()
            .contains("not an artifact binding"));

        // A second valid-looking argument for the same claim cannot
        // silently overwrite the caller contract in claim_rows.
        let mut duplicate = m;
        duplicate["sequence_bounds"]
            .as_array_mut()
            .unwrap()
            .push(json!({
                "ordinal": 7, "theorem": "c_7_capacity", "argument": 1,
                "unit": "nonterminal_constructor", "interpretation": "unsigned"
            }));
        assert!(inventory(&duplicate).is_err());
    }
}
