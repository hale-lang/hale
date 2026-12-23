//! Keep the same private definitions that the Wasm quantity reader
//! selects. No JS export or replacement call is introduced.
use hale_model::{
    proof::{Goal, Predicate},
    ApplicationModel, ClaimIr, ClaimIrTable, EntityRef, FunctionId, FunctionKind,
};

pub(crate) fn members(model: &ApplicationModel, goal: &Goal) -> Option<Vec<FunctionId>> {
    if !matches!(
        goal.predicate,
        Predicate::Refines(_) | Predicate::Contract(_)
    ) {
        return None;
    }
    let facts = &model.analyses.proof_bodies;
    let group = goal.groups.first()?.group?;
    let ids = model
        .relations
        .group_members
        .iter()
        .filter(|m| m.group == group)
        .map(|m| {
            let EntityRef::Function(id) = m.member else {
                return None;
            };
            let f = &model.entities.functions[id.index()];
            facts.measured.get(&id)?.checked(&facts.meanings, id)?;
            (f.kind == FunctionKind::Free
                && f.name != "main"
                && facts.functions.get(&f.name)?.inputs.len() <= 32)
                .then_some(id)
        })
        .collect::<Option<Vec<_>>>()?;
    (!ids.is_empty()).then_some(ids)
}

pub(super) fn retain(roots: &mut Vec<String>, model: &ApplicationModel, table: &ClaimIrTable) {
    for row in &table.rows {
        let ClaimIr::Proof(goal) = &row.law else {
            continue;
        };
        let Some(ids) = members(model, goal) else {
            continue;
        };
        for id in ids {
            let name = &model.entities.functions[id.index()].name;
            if !model.analyses.proof_bodies.functions[name].export {
                roots.push(name.clone());
            }
        }
    }
    roots.sort();
    roots.dedup();
}
