//! Retain the resolved invocation targets for the Wasm method reader.
//! An unused method in a group is not an artifact obligation.
use hale_model::{ApplicationModel, ClaimIr, ClaimIrTable, FunctionId};
use hale_types::proof::{evaluate, Evidence};
use std::collections::BTreeSet;

pub(crate) fn invocations(model: &ApplicationModel, table: &ClaimIrTable) -> BTreeSet<FunctionId> {
    let mut roots = BTreeSet::new();
    for row in &table.rows {
        let ClaimIr::Proof(q) = &row.law else {
            continue;
        };
        let Ok(evidence) = evaluate(table, model, q) else {
            continue;
        };
        for item in evidence {
            if let Evidence::Invocation {
                function, method, ..
            } = item
            {
                if method.arguments.len() == 1
                    && method.reply_fields.as_ref().is_some_and(|r| r.len() == 1)
                    && method.arguments[0].contains('.')
                {
                    roots.insert(function);
                }
            }
        }
    }
    roots
}

pub(super) fn retain(roots: &mut Vec<String>, model: &ApplicationModel, table: &ClaimIrTable) {
    for f in invocations(model, table) {
        let name = &model.entities.functions[f.index()].name;
        if let Some((owner, method)) = name.rsplit_once("::") {
            roots.push(format!("{owner}.{method}"));
        }
    }
    roots.sort();
    roots.dedup();
}
