//! Retain the resolved invocation targets for the Wasm method reader.
//! An unused method in a group is not an artifact obligation.
use hale_model::{proof::MethodSource, ApplicationModel, ClaimIr, ClaimIrTable, FunctionId};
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
                if method.arguments.len() != 1 || method.reply.len() != 1 {
                    continue;
                }
                let word = method.reply_fields.is_none() && !method.arguments[0].contains('.');
                let record = method.reply_fields.as_ref().is_some_and(|r| r.len() == 1)
                    && method.arguments[0].contains('.');
                if record || word {
                    roots.insert(function);
                    // Check the independently callable scalar callee even if
                    // the linked adapter has inlined its entire body.
                    let mut step = method;
                    let mut seen = BTreeSet::new();
                    while let MethodSource::Call(a) = &step.program {
                        if !seen.insert(a.target) {
                            break;
                        }
                        let Some(Ok(next)) = model.analyses.proof_bodies.subjects.get(&a.target)
                        else {
                            break;
                        };
                        if next.arguments.len() == 1
                            && !next.arguments[0].contains('.')
                            && next.reply.len() == 1
                            && next.reply_fields.is_none()
                            && next.rejections.is_empty()
                            && next.bounded.is_empty()
                            && matches!(next.program, MethodSource::Frame(_))
                        {
                            roots.insert(a.target);
                        }
                        step = next;
                    }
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
