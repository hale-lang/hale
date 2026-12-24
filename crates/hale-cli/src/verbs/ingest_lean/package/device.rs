//! Device dispatch is optional conditional evidence for a written-component
//! transfer. Both its source trajectory and its typed calls must be checked.
use super::{rows, theorem, BTreeMap, BTreeSet, Decl, Value};
use crate::verbs::device::Dispatch;

fn index(row: &Value, key: &str) -> Result<usize, String> {
    row[key]
        .as_u64()
        .and_then(|i| usize::try_from(i).ok())
        .ok_or_else(|| format!("invalid dispatch {key}"))
}

pub(super) fn inventory<'a>(m: &'a Value, roots: &mut BTreeSet<&'a str>) -> Result<(), String> {
    let mut seen = BTreeSet::new();
    for t in m["external_transfers"].as_array().into_iter().flatten() {
        if t.get("dispatches").is_none() {
            continue;
        }
        let routes = rows(t, "dispatches")?;
        let fallback = index(t, "function")?;
        if routes.is_empty()
            || t["origin"] != "buffer"
            || m["derivation"]["theorem"] != "derivation_checked"
            || !m["files"]["Lower.lean"].is_string()
            || !roots.contains(theorem(&t["trajectory"], "theorem")?)
        {
            return Err("missing checked rows or trajectory for device dispatch".into());
        }
        let b = rows(m, "buffers")?
            .iter()
            .find(|b| b["function"] == fallback)
            .ok_or("missing buffer for dispatch")?;
        let execution = &b["execution"];
        let calls = execution.get("calls").unwrap_or(execution);
        let dependency = theorem(calls, "theorem")?;
        if calls["status"] != "proved" || !roots.contains(dependency) || !b["reads"].is_array() {
            return Err("missing bound calls for dispatch".into());
        }
        for row in routes {
            let owner = index(row, "owner")?;
            let external = index(row, "external")?;
            let handle = rows(b, "widths")?.len();
            let success = row["success_status"]
                .as_i64()
                .ok_or("invalid success status")?;
            let expected = Dispatch {
                owner,
                external,
                fallback,
                handle,
                success,
            }
            .record(&b["reads"], dependency);
            if owner == external
                || owner == fallback
                || external == fallback
                || !seen.insert(owner)
                || row != &expected
                || !roots.insert(theorem(row, "theorem")?)
            {
                return Err(format!("invalid dispatch record for function {owner}"));
            }
        }
    }
    Ok(())
}

pub(super) fn check_callees(
    m: &Value,
    declarations: &BTreeMap<String, Decl>,
) -> Result<(), String> {
    for row in m["external_transfers"]
        .as_array()
        .into_iter()
        .flatten()
        .flat_map(|t| t["dispatches"].as_array().into_iter().flatten())
    {
        let name = theorem(row, "theorem")?;
        let proof = declarations
            .get(name)
            .ok_or_else(|| format!("missing theorem {name}"))?;
        let direct: BTreeSet<_> = proof
            .proof_uses
            .iter()
            .filter(|dep| {
                ["trajectory_", "buffer_calls_", "execution_"]
                    .iter()
                    .any(|prefix| {
                        dep.strip_prefix(prefix)
                            .is_some_and(|id| id.parse::<usize>().is_ok())
                    })
            })
            .map(String::as_str)
            .collect();
        if direct != BTreeSet::from([theorem(row, "trajectory")?, theorem(row, "calls")?]) {
            return Err(format!("direct dispatch dependencies disagree for {name}"));
        }
    }
    Ok(())
}

// The common buffer comparison has already checked the exact read
// footprint and port count. Use that same imported shape here.
pub(super) fn comparison(transfer: &Value) -> Result<String, String> {
    use std::fmt::Write;
    if transfer.get("dispatches").is_none() {
        return Ok(String::new());
    }
    let fallback = index(transfer, "function")?;
    let complete = transfer["complete"]
        .as_bool()
        .ok_or("missing completeness")?;
    let mut lean = String::new();
    for row in rows(transfer, "dispatches")? {
        let owner = index(row, "owner")?;
        let external = index(row, "external")?;
        let success = row["success_status"].as_i64().ok_or("invalid status")? as u64;
        writeln!(
            lean,
            "example : HaleIR.Buffer.Scatter.Dispatched lower full
    ⟨{owner}, {external}, {fallback}, shape_{fallback}.widths.length, shape_{fallback}.reads, {success}#64⟩
    source_{fallback} assign_{fallback} expanded_{fallback} observations_{fallback} {complete} :=
  dispatch_{owner}_{external}_{fallback}"
        )
        .unwrap();
    }
    Ok(lean)
}
