//! Discovered state facts do not close any claim. Inventory a separate
//! proof root only for an emitted induction over the extracted table.
use super::{rows, theorem, BTreeMap, BTreeSet, Decl, Value};

pub(super) mod batches;
mod partition;
mod transfers;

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
        prefixes(m, state, proof, roots)?;
        transfers::inventory(m, proof, roots)?;
        partition::inventory(m, proof, roots)?;
    }
    Ok(())
}

fn prefixes<'a>(
    m: &'a Value,
    state: &Value,
    proof: &'a Value,
    roots: &mut BTreeSet<&'a str>,
) -> Result<(), String> {
    if proof.get("prefixes").is_none() {
        return Ok(());
    }
    let methods = rows(m, "method_projections")?;
    let find = |id: &Value| {
        methods
            .iter()
            .find(|m| m["function"] == *id)
            .ok_or("missing projected method")
    };
    let count = state["writes"]
        .as_u64()
        .ok_or("missing state write count")?;
    for link in rows(proof, "prefixes")? {
        let method = find(&link["function"])?;
        let target = find(&link["callee"])?;
        let id = method["function"].as_u64().ok_or("invalid caller")?;
        let child = link["child"].as_str().ok_or("missing owned child")?;
        let start = link["offset"]
            .as_u64()
            .and_then(|n| usize::try_from(n).ok())
            .ok_or("missing child offset")?;
        let fields = rows(proof, "fields")?;
        let checked = theorem(link, "correspondence")?;
        let prefix = theorem(link, "prefix")?;
        let result = theorem(link, "theorem")?;
        let mut last = None;
        for index in rows(link, "write_rows")?.iter().filter(|p| !p.is_null()) {
            let row = index.as_u64().ok_or("invalid transition index")?;
            if row >= count || last.is_some_and(|n| row != n + 1) {
                return Err("invalid frame transition order".into());
            }
            last = Some(row);
        }
        list_prefix(method, target, link, child, start)?;
        if method["callee"] != link["callee"]
            || method["child"] != child
            || method["offset"] != link["offset"]
            || method["fields"] != proof["fields"]
            || !target["callee"].is_null()
            || !rows(target, "fields")?
                .iter()
                .enumerate()
                .all(|(i, field)| {
                    start
                        .checked_add(i)
                        .and_then(|j| fields.get(j))
                        .is_some_and(|v| {
                            field
                                .as_str()
                                .is_some_and(|name| v == &format!("{child}.{name}"))
                        })
                })
            || last.is_none()
            || checked != format!("frame_checked_{id}")
            || !roots.insert(checked)
            || prefix != format!("frame_prefix_{id}")
            || !roots.insert(prefix)
            || result != format!("frame_result_{id}")
            || !roots.insert(result)
        {
            return Err(format!("invalid prefix correspondence for {id}"));
        }
    }
    Ok(())
}

/// A list operation contributes one transition, at its final installation.
/// Verify the same ranges in both inventories, with no partial table row.
fn list_prefix(
    method: &Value,
    target: &Value,
    link: &Value,
    child: &str,
    offset: usize,
) -> Result<(), String> {
    if target["lists"].is_null() {
        return if link.get("list_writes").is_none() && target.get("list_writes").is_none() {
            Ok(())
        } else {
            Err("list ranges on a scalar frame".into())
        };
    }
    let writes = rows(link, "write_rows")?;
    let lists = rows(target, "lists")?;
    let fields = rows(target, "fields")?;
    let parent = rows(method, "lists")?;
    if target["instruction_count"].as_u64() != Some(writes.len() as u64)
        || target["list_writes"] != link["list_writes"]
        || lists.is_empty()
    {
        return Err("inconsistent list instruction ranges".into());
    }
    let index = |n: &Value| {
        n.as_u64()
            .and_then(|n| usize::try_from(n).ok())
            .ok_or("invalid list slot")
    };
    let mut sizes = BTreeSet::new();
    for list in lists {
        let path = list["path"].as_str().ok_or("missing list path")?;
        let base = index(&list["count_slot"])?;
        let cap = index(&list["capacity"])?;
        let at = offset.checked_add(base).ok_or("invalid list offset")?;
        if !(1..=16).contains(&cap)
            || list["inactive"] != 0
            || !base
                .checked_add(cap)
                .is_some_and(|last| last < fields.len())
            || fields[base] != format!("{path}.count()")
            || !(0..cap).all(|i| fields[base + i + 1] == format!("{path}[{i}]"))
            || !parent.iter().any(|p| {
                p["path"] == format!("{child}.{path}")
                    && p["count_slot"] == at
                    && p["capacity"] == cap
                    && p["inactive"] == 0
            })
        {
            return Err("invalid frame list layout".into());
        }
        sizes.extend([2 * cap, 2 * (cap + 1)]);
    }
    let mut next = 0;
    for range in rows(link, "list_writes")? {
        let [a, b] = range.as_array().ok_or("invalid list range")?.as_slice() else {
            return Err("expected a pair of instruction offsets".into());
        };
        let (a, b) = (index(a)?, index(b)?);
        if a < next
            || b <= a
            || b > writes.len()
            || !sizes.contains(&(b - a))
            || !writes[a..b - 1].iter().all(Value::is_null)
            || writes[b - 1].is_null()
        {
            return Err("invalid list commit boundary".into());
        }
        next = b;
    }
    Ok(())
}

/// Check the immediate links even when imports will be folded.
pub(super) fn dependencies(m: &Value, declarations: &BTreeMap<String, Decl>) -> Result<(), String> {
    for state in m["saturation"]["states"].as_array().into_iter().flatten() {
        let proof = &state["induction"];
        transfers::dependencies(proof, declarations)?;
        partition::dependencies(proof, declarations)?;
        for link in proof["prefixes"].as_array().into_iter().flatten() {
            let name = theorem(link, "theorem")?;
            let uses = &declarations
                .get(name)
                .ok_or_else(|| format!("missing theorem {name}"))?
                .proof_uses;
            let prefix = theorem(link, "prefix")?;
            let terms = declarations
                .get(prefix)
                .ok_or_else(|| format!("missing theorem {prefix}"))?;
            if !terms.proof_uses.contains(theorem(link, "correspondence")?)
                || !uses.contains(prefix)
                || !uses.contains(theorem(proof, "theorem")?)
                || !uses.contains(&format!("method_behavior_{}", link["function"]))
            {
                return Err(format!("missing prefix transfer dependency for {name}"));
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn prefix_rows_need_the_immediate_compatible_method_and_child() {
        let m = json!({
            "method_projections":[
                {"function":1,"callee":2,"fields":["tax","store.size"],"child":"store","offset":1},
                {"function":2,"fields":["size"]}
            ],
            "saturation":{"states":[{
                "locus":"Holder","writes":4,"initial_vectors":1,"fixed_point":true,
                "inferred":["(0 <= store.size)"],"removed_per_round":[0],"candidates":1,
                "induction":{"locus_id":4,"fields":["tax","store.size"],"theorem":"inferred_state_4",
                    "status":"emitted","boundary":"extracted_transition_table","prefixes":[{
                       "function":1,"callee":2,"child":"store","offset":1,"write_rows":[null,2,3],
                       "correspondence":"frame_checked_1","prefix":"frame_prefix_1","theorem":"frame_result_1"
                    }]}
            }]}
        });
        let mut roots = BTreeSet::new();
        inventory(&m, &mut roots).unwrap();
        assert_eq!(roots.len(), 4);
        for (field, v) in [
            ("function", json!(2)),
            ("callee", json!(1)),
            ("offset", json!(0)),
            ("child", json!("other")),
            ("write_rows", json!([null, 3, 2])),
            ("write_rows", json!([3, 4])),
            ("correspondence", json!("frame_checked_2")),
            ("prefix", json!("c_0")),
            ("theorem", json!("inferred_state_4")),
        ] {
            let mut bad = m.clone();
            bad["saturation"]["states"][0]["induction"]["prefixes"][0][field] = v;
            assert!(inventory(&bad, &mut BTreeSet::new()).is_err(), "{field}");
        }
    }

    #[test]
    fn list_transfers_require_the_installed_slots_and_last_instruction() {
        let target = json!({
            "fields": ["before", "items.count()", "items[0]", "items[1]"],
            "lists": [{"path":"items","count_slot":1,"capacity":2,"inactive":0}],
            "instruction_count":7, "list_writes":[[1,7]]
        });
        let parent =
            json!({"lists":[{"path":"cache.items","count_slot":3,"capacity":2,"inactive":0}]});
        let link = json!({"list_writes":[[1,7]],"write_rows":[0,null,null,null,null,null,1]});
        list_prefix(&parent, &target, &link, "cache", 2).unwrap();
        assert!(list_prefix(&parent, &target, &link, "cache", 1).is_err());
        for (key, value) in [
            ("write_rows", json!([0, null, null, null, null, 1, null])),
            (
                "write_rows",
                json!([0, null, null, null, null, null, 1, null]),
            ),
            ("list_writes", json!([[2, 7]])),
        ] {
            let mut bad = link.clone();
            bad[key] = value;
            assert!(list_prefix(&parent, &target, &bad, "cache", 2).is_err());
        }
        for ranges in [
            json!([[1, 6]]),
            json!([[1, 7], [1, 7]]),
            json!([[1, u64::MAX]]),
        ] {
            let mut bad_link = link.clone();
            let mut bad_target = target.clone();
            bad_link["list_writes"] = ranges.clone();
            bad_target["list_writes"] = ranges;
            assert!(list_prefix(&parent, &bad_target, &bad_link, "cache", 2).is_err());
        }
    }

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
