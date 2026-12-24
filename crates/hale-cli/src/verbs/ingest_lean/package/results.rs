//! A result theorem has to connect the model postcondition to the
//! selected entry. Neither an ABI proof nor an entry refinement does so.
use super::{ordinal, rows, theorem, BTreeMap, BTreeSet, Value};
use std::fmt::Write;

const CHECK: &str = include_str!("../../../../../../lean/Verification/CheckResults.lean");

pub(super) fn statements(m: &Value) -> Result<String, String> {
    let a = &m["artifact"];
    if a.is_null() || rows(a, "bindings")?.is_empty() {
        return Ok(String::new());
    }
    let values: BTreeSet<_> = m["obligations"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|o| matches!(o["law"]["predicate"].as_str(), Some("ensures" | "theorem")))
        .filter_map(|o| o["ordinal"].as_u64())
        .collect();
    let mut groups = BTreeMap::<_, Vec<String>>::new();
    for binding in rows(a, "bindings")? {
        let id = ordinal(binding)?;
        let members = groups.entry(id).or_default();
        // Keep every proposed slot, even one whose entry was deleted.
        // Lean independently finds the compiled result declarations.
        let word = binding["function"].as_u64().and_then(|f| {
            let mut entries = a["entries"]
                .as_array()?
                .iter()
                .filter(|e| e["function"] == f);
            let e = entries.next()?;
            if e["invocation"] != format!("invoke_{f}") {
                return None;
            }
            if entries.next().is_some()
                || !e["symbol"].is_string()
                || e["symbol"] != binding["symbol"]
            {
                return None;
            }
            Some((f, e["arity"].as_u64()?))
        });
        members.push(match word {
            Some((f, arity)) => {
                let root = theorem(binding, "theorem")?;
                format!("some (Lean.Name.mkSimple \"{root}\", {f}, {arity})")
            }
            None => "none".into(),
        });
    }
    let mut lean = format!("{CHECK}\nrun_meta HaleResultAudit.check [\n");
    for (id, members) in groups {
        // A missing entry cannot turn off the obligation it must discharge.
        let required = values.contains(&id);
        writeln!(lean, "  ({id}, {required}, [{}]),", members.join(", ")).unwrap();
    }
    lean.push_str("]\n");
    Ok(lean)
}
