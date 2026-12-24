//! Inventory saturation separately from authored claims. A selected method
//! includes its canonical receiver even if no locus invariant was requested.
use super::replay;
use hale_model::{proof::Word, ApplicationModel, EntityRef, GroupId};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};

pub(super) fn emit(
    model: &ApplicationModel,
    groups: &BTreeSet<GroupId>,
    lower: Option<&[(usize, usize)]>,
) -> (Vec<Value>, String) {
    let selected: BTreeMap<_, _> = model
        .relations
        .group_members
        .iter()
        .filter_map(|m| {
            if !groups.contains(&m.group) {
                return None;
            }
            let locus = match m.member {
                EntityRef::LocusDecl(id) => id,
                EntityRef::Function(id) => model.entities.functions[id.index()].owner?,
                _ => return None,
            };
            Some((&model.entities.loci[locus.index()].name, locus.index()))
        })
        .collect();

    let mut proofs = String::new();
    let mut included = false;
    let mut states = vec![];
    for (name, state) in &model.analyses.proof_bodies.states {
        let Ok(s) = state else { continue };
        let fixed = &s.saturation;
        let facts: Vec<_> = fixed
            .basis
            .iter()
            .map(|p| {
                p.bind(&mut |i| Ok::<_, ()>(Word::Arg(s.fields[*i].clone())))
                    .unwrap()
                    .to_string()
            })
            .collect();
        let complete = fixed.removed_per_round.last() == Some(&0);
        let mut row = json!({"locus":name, "initial_vectors":s.initial.len(),
            "writes":s.writes.len(), "commits":s.updates.len(), "candidates":fixed.candidates,
            "removed_per_round":fixed.removed_per_round, "limited":fixed.limited,
            "fixed_point":complete, "inferred":facts});
        // A candidate limit can still yield a closed subset. An interrupted
        // elimination pass cannot. Give neither an ordinal nor proof credit.
        if let Some(id) = selected
            .get(name)
            .filter(|_| s.composed && complete && !facts.is_empty())
        {
            let root = format!("inferred_state_{id}");
            let (statement, proof) = replay::inferred(s);
            proofs.push_str(&format!("theorem {root} : {statement} := {proof}\n"));
            row["induction"] = json!({
                "locus_id":id, "fields":s.fields, "theorem":root,
                "status":"emitted", "boundary":"extracted_transition_table"
            });
            super::idempotency::prefix::emit(
                &mut proofs,
                model,
                *id,
                s,
                &mut row["induction"],
                &mut included,
                lower,
            );
        }
        states.push(row);
    }
    (states, proofs)
}
