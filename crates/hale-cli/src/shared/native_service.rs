//! Retain the methods a claim about one invocation selects, for the
//! native method reader. A native build inlines a private method into
//! its callers and drops its body, and the linked check reads a method
//! by its own body. The Wasm build keeps its own list.
use hale_model::{proof::MethodSource, ApplicationModel, ClaimIr, ClaimIrTable};
use hale_types::proof::{evaluate, Evidence};
use std::collections::BTreeSet;

/// The method each invocation is of, and each method its step calls
/// through to: the chain the linked check holds to the model's steps.
pub(super) fn retain(roots: &mut Vec<String>, model: &ApplicationModel, table: &ClaimIrTable) {
    let subjects = &model.analyses.proof_bodies.subjects;
    let mut kept = BTreeSet::new();
    for row in &table.rows {
        let ClaimIr::Proof(q) = &row.law else {
            continue;
        };
        let Ok(evidence) = evaluate(table, model, q) else {
            continue;
        };
        for item in evidence {
            let Evidence::Invocation {
                function, method, ..
            } = item
            else {
                continue;
            };
            kept.insert(function);
            let mut step = method;
            while let MethodSource::Call(a) = &step.program {
                if !kept.insert(a.target) {
                    break;
                }
                let Some(Ok(next)) = subjects.get(&a.target) else {
                    break;
                };
                step = next;
            }
        }
    }
    for f in kept {
        let name = &model.entities.functions[f.index()].name;
        if let Some((owner, method)) = name.rsplit_once("::") {
            roots.push(format!("{owner}.{method}"));
        }
    }
    roots.sort();
    roots.dedup();
}
