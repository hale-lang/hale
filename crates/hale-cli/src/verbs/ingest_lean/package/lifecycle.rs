//! Lifecycle evidence is rooted in the selected method's execution
//! proofs. It cannot close a claim or provide a linked implementation.
use super::{rows, theorem, BTreeMap, BTreeSet, Decl, Value};

fn index(row: &Value, key: &str) -> Result<u64, String> {
    row[key]
        .as_u64()
        .ok_or_else(|| format!("invalid lifecycle {key}"))
}

fn path_head<'a>(row: &'a Value, key: &str) -> Result<&'a str, String> {
    let path = rows(row, key)?;
    if path.is_empty()
        || !path
            .iter()
            .all(|p| p.as_str().is_some_and(|s| !s.is_empty()))
    {
        return Err(format!("invalid lifecycle {key}"));
    }
    Ok(path[0].as_str().unwrap())
}

// The method inventory has already checked uniqueness, proof status and
// names. Require both roots on the same method and the same evidence row.
fn supported(method: &Value) -> Option<u64> {
    let id = method["function"].as_u64()?;
    let (view, key) = match method.get("retry") {
        Some(retry) => (retry, "invocations"),
        None => (method.get("direct_repetition")?, "theorem"),
    };
    (view[key] == format!("invocations_{id}") && view["lost_retry"] == format!("lost_retry_{id}"))
        .then_some(id)
}

pub(super) fn inventory<'a>(m: &'a Value, roots: &mut BTreeSet<&'a str>) -> Result<(), String> {
    if m.get("lifecycle_pairs").is_none() {
        return Ok(());
    }
    let pairs = rows(m, "lifecycle_pairs")?;
    if pairs.is_empty() || m["derivation"]["theorem"] != "derivation_checked" {
        return Err("lifecycle pairs need a nonempty inventory and checked derivation".into());
    }
    let methods: BTreeSet<_> = rows(m, "method_projections")?
        .iter()
        .filter_map(supported)
        .collect();
    let mut positions = BTreeSet::new();
    for pair in pairs {
        index(pair, "owner")?;
        index(pair, "ordinal")?;
        let hook = index(pair, "hook")?;
        let position = index(pair, "position")?;
        let function = index(pair, "function")?;
        let name = theorem(pair, "theorem")?;
        if !positions.insert((hook, position))
            || !methods.contains(&function)
            || name != format!("lifecycle_{hook}_{position}_{function}")
            || !roots.insert(name)
        {
            return Err(format!(
                "invalid lifecycle binding at hook {hook}, position {position}"
            ));
        }
        if index(pair, "first_site")? >= index(pair, "second_site")? || !pair["request"].is_i64() {
            return Err(format!("invalid lifecycle calls for {name}"));
        }
        let mut slots = BTreeSet::from([index(pair, "slot")?]);
        for key in ["first_reply", "second_reply"] {
            if pair.get(key) != Some(&Value::Null) {
                let reply = index(pair, key)?;
                if reply > u64::from(u32::MAX) || !slots.insert(reply) {
                    return Err(format!("invalid lifecycle {key} for {name}"));
                }
            }
        }
        let receiver = path_head(pair, "receiver")?;
        let increment = pair.get("increment").ok_or("missing lifecycle increment")?;
        if !increment.is_null()
            && (!increment["by"].is_i64() || path_head(increment, "path")? == receiver)
        {
            return Err(format!("invalid lifecycle increment for {name}"));
        }
    }
    Ok(())
}

// Only numbers and fixed syntax go into the checker. A path is data,
// including when a manifest component happens to contain Lean syntax.
fn path(v: &Value, key: &str) -> Result<String, String> {
    let mut components = Vec::new();
    for item in rows(v, key)? {
        let value = item.as_str().ok_or("invalid path component")?;
        let codes = value.chars().map(u32::from).collect::<Vec<_>>();
        components.push(format!("String.ofList ({codes:?}.map Char.ofNat)"));
    }
    Ok(format!("[{}]", components.join(", ")))
}

fn word(v: &Value) -> Result<u64, String> {
    Ok(v.as_i64().ok_or("expected a signed request or increment")? as u64)
}

fn reply(v: &Value) -> Result<String, String> {
    if v.is_null() {
        Ok(".discard".into())
    } else {
        Ok(format!(".bind {}", v.as_u64().ok_or("invalid reply slot")?))
    }
}

// Called after inventory. The name and proof dependencies alone cannot
// distinguish two uses of the same endpoint. Check the full proposition
// against the imported declaration and read every reported field back
// from that same trace and segment. Checked.selected ties the second
// receiver and captured request to the first.
pub(super) fn statements(m: &Value, text: &mut String) -> Result<(), String> {
    use std::fmt::Write;
    for pair in m["lifecycle_pairs"].as_array().into_iter().flatten() {
        let owner = index(pair, "owner")?;
        let hook = index(pair, "hook")?;
        let function = index(pair, "function")?;
        let position = index(pair, "position")?;
        let ordinal = index(pair, "ordinal")?;
        let slot = index(pair, "slot")?;
        let request = word(&pair["request"])?;
        let receiver = path(pair, "receiver")?;
        let first = index(pair, "first_site")?;
        let second = index(pair, "second_site")?;
        let a = reply(&pair["first_reply"])?;
        let b = reply(&pair["second_reply"])?;
        let increment = &pair["increment"];
        let change = if increment.is_null() {
            "none".into()
        } else {
            format!(
                "some ⟨{}, ({} : BitVec 64)⟩",
                path(increment, "path")?,
                word(&increment["by"])?
            )
        };
        let root = format!("lifecycle_{hook}_{position}_{function}");
        writeln!(
            text,
            "
example : HaleCore.Retry.Lifecycle.Checked Functional.invoke_{function} Functional.method_{function}
    lower full lifecycleTrace_{hook} {root}_segment {function} (({request} : BitVec 64), ()) :=
  @{root}
example :
    let t := lifecycleTrace_{hook}
    let p := {root}_segment
    t.owner = {owner} ∧ t.hook = {hook} ∧ p.position = {position} ∧
    p.ordinal = {ordinal} ∧ p.slot = {slot} ∧
    p.first.site = {first} ∧ p.second.site = {second} ∧
    p.first.receiver = {receiver} ∧ p.first.reply = {a} ∧ p.second.reply = {b} ∧
    p.change = {change} := by decide +kernel"
        )
        .unwrap();
    }
    Ok(())
}

pub(super) fn dependencies(m: &Value, declarations: &BTreeMap<String, Decl>) -> Result<(), String> {
    for pair in m["lifecycle_pairs"].as_array().into_iter().flatten() {
        let name = theorem(pair, "theorem")?;
        let function = index(pair, "function")?;
        let proof = declarations
            .get(name)
            .ok_or_else(|| format!("missing theorem `{name}`"))?;
        for prefix in ["method_behavior", "invocations", "lost_retry"] {
            let required = format!("{prefix}_{function}");
            if !proof.proof_uses.contains(&required) {
                return Err(format!(
                    "missing direct lifecycle dependency {name} -> {required}"
                ));
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::super::{check_callees, declarations, inventory};
    use serde_json::{json, Value};

    fn manifest() -> Value {
        json!({
            "theorems": [], "not_emitted": [{"ordinal":12,"verdict":"uncertified"}],
            "derivation":{"theorem":"derivation_checked", "runs":[]},
            "files":{"Derivation.lean":"sha"},
            "idempotency":[
                {"function":8,"status":"proved","theorem":"idempotent_8"},
                {"function":9,"status":"unresolved","source":"composition","callee":8}
            ],
            "method_projections":[
                {"function":8,"theorem":"method_behavior_8","retry":{
                    "agreement":"retry_view_8","theorem":"functional_retry_8",
                    "pack":"pack_8","unpack":"unpack_8",
                    "invocations":"invocations_8","lost_retry":"lost_retry_8"
                }},
                {"function":9,"theorem":"method_behavior_9","callee":8,"edge_source":"full",
                 "direct_repetition":{"status":"proved","theorem":"invocations_9","lost_retry":"lost_retry_9"}}
            ],
            "lifecycle_pairs":[
                {"owner":1,"hook":15,"position":0,"ordinal":12,"function":8,
                 "first_site":2,"second_site":4,"slot":0,"request":-11,"receiver":["child","store"],
                 "first_reply":null,"second_reply":null,"increment":null,"theorem":"lifecycle_15_0_8"},
                {"owner":1,"hook":15,"position":1,"ordinal":13,"function":9,
                 "first_site":5,"second_site":9,"slot":1,"request":0,"receiver":["store"],
                 "first_reply":0,"second_reply":2,"increment":{"path":["sibling","count"],"by":-1},
                 "theorem":"lifecycle_15_1_9"}
            ]
        })
    }

    #[test]
    fn both_proof_routes_are_roots_without_claim_credit() {
        let m = manifest();
        let (roots, report) = inventory(&m).unwrap();
        assert!(roots.contains("lifecycle_15_0_8") && roots.contains("lifecycle_15_1_9"));
        assert_eq!(report["lifecycle_pairs"], m["lifecycle_pairs"]);
        assert_eq!(report["claims"], 1);
        assert_eq!(report["open_ordinals"], json!([12]));
        assert_eq!(report["model_theorems"], 0);
        assert_eq!(report["linked_claims"], 0);
        let mut old = m.clone();
        old.as_object_mut().unwrap().remove("lifecycle_pairs");
        let (prior, legacy) = inventory(&old).unwrap();
        assert_eq!(prior.len() + 2, roots.len());
        assert!(legacy.get("lifecycle_pairs").is_none());
    }

    #[test]
    fn wasm_segments_keep_the_source_occurrence_and_add_no_claim_credit() {
        let mut m = manifest();
        m["files"]["Artifact.lean"] = json!("sha");
        let segment = json!({"source":"lifecycle_15_1_9","theorem":"wasm_lifecycle_15_1_9",
            "hook":15,"position":1,"ordinal":13,"sites":[5,9]});
        m["artifact"] = json!({"bindings":[],"entries":[{"function":9,"dispatch":"service_9_dispatch",
            "caller_segments":[segment]}]});
        let (roots, report) = inventory(&m).unwrap();
        assert!(roots.contains("wasm_lifecycle_15_1_9"));
        assert_eq!(report["linked_claims"], 0);
        for key in ["source", "theorem", "hook", "position", "ordinal", "sites"] {
            let mut bad = m.clone();
            bad["artifact"]["entries"][0]["caller_segments"][0][key] = json!(0);
            assert!(inventory(&bad).is_err(), "{key}");
        }
        m["artifact"]["entries"][0]["caller_segments"] = json!([segment, segment]);
        assert!(inventory(&m).is_err());
    }

    #[test]
    fn reject_missing_or_reassigned_evidence() {
        for (pointer, invalid) in [
            ("/lifecycle_pairs", json!([])),
            ("/lifecycle_pairs", Value::Null),
            ("/derivation", Value::Null),
            ("/lifecycle_pairs/0/theorem", json!("lifecycle_15_0_9")),
            ("/lifecycle_pairs/1/request", json!(u64::MAX)),
            ("/lifecycle_pairs/1/owner", json!(-1)),
            ("/lifecycle_pairs/1/first_site", json!(9)),
            ("/lifecycle_pairs/1/second_site", json!(3)),
            ("/lifecycle_pairs/1/first_reply", json!(1)),
            ("/lifecycle_pairs/1/second_reply", json!(0)),
            ("/lifecycle_pairs/1/first_reply", json!(1_u64 << 32)),
            ("/lifecycle_pairs/1/second_reply", json!(-1)),
            ("/lifecycle_pairs/1/receiver", json!([])),
            ("/lifecycle_pairs/1/receiver", json!(["store", ""])),
            (
                "/lifecycle_pairs/1/increment/path",
                json!(["store", "count"]),
            ),
            (
                "/lifecycle_pairs/1/increment/path",
                json!(["sibling", null]),
            ),
            ("/lifecycle_pairs/1/increment/path", json!([])),
            ("/lifecycle_pairs/1/increment/by", json!(0.5)),
        ] {
            let mut bad = manifest();
            *bad.pointer_mut(pointer).unwrap() = invalid;
            assert!(inventory(&bad).is_err(), "{pointer}");
        }
        for field in manifest()["lifecycle_pairs"][0].as_object().unwrap().keys() {
            let mut bad = manifest();
            bad["lifecycle_pairs"][0]
                .as_object_mut()
                .unwrap()
                .remove(field);
            assert!(inventory(&bad).is_err(), "{field}");
        }
        for (i, key, root) in [
            (0, "retry", "lost_retry"),
            (0, "retry", "invocations"),
            (1, "direct_repetition", "lost_retry"),
        ] {
            let mut bad = manifest();
            bad["method_projections"][i][key]
                .as_object_mut()
                .unwrap()
                .remove(root);
            assert!(inventory(&bad).is_err(), "{key} {root}");
        }
        let mut collision = manifest();
        collision["lifecycle_pairs"][1]["position"] = json!(0);
        collision["lifecycle_pairs"][1]["theorem"] = json!("lifecycle_15_0_9");
        assert!(inventory(&collision).is_err());
    }

    #[test]
    fn require_all_immediate_proof_dependencies() {
        let mut m = manifest();
        m["lifecycle_pairs"].as_array_mut().unwrap().pop();
        m["method_projections"].as_array_mut().unwrap().pop();
        m["idempotency"].as_array_mut().unwrap().pop();
        let decl = |name: &str, uses: &[&str]| {
            json!({
                "name":name,"module":"Proofs","kind":"theorem","signature":"P",
                "sorry":false,"unsafe":false,"native_decide":false,
                "type_uses":["invocations_8","lost_retry_8"],"proof_uses":uses
            })
            .to_string()
        };
        let rows = [
            decl("method_behavior_8", &[]),
            decl("idempotent_8", &[]),
            decl("retry_view_8", &[]),
            decl(
                "functional_retry_8",
                &["retry_view_8", "idempotent_8", "method_behavior_8"],
            ),
            decl(
                "invocations_8",
                &["functional_retry_8", "method_behavior_8"],
            ),
            decl(
                "lost_retry_8",
                &["functional_retry_8", "method_behavior_8", "invocations_8"],
            ),
        ]
        .join("\n");
        for (deps, ok) in [
            (
                vec!["lost_retry_8", "invocations_8", "method_behavior_8"],
                true,
            ),
            (vec!["lost_retry_8", "invocations_8"], false),
            (vec!["lost_retry_8", "method_behavior_8"], false),
            (
                vec!["invocations_8", "lost_retry_9", "method_behavior_8"],
                false,
            ),
        ] {
            let complete = format!("{rows}\n{}", decl("lifecycle_15_0_8", &deps));
            let ds = declarations(&complete).unwrap();
            assert_eq!(check_callees(&m, &ds).is_ok(), ok, "{deps:?}");
        }
    }
}
