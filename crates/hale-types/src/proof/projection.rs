//! Closure of independently projectable entries. A missing callee
//! affects just its users, never a sibling in the refinement group.
use super::*;
use hale_model::{proof::Routine, FunctionId};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug)]
pub struct Entry<'a> {
    pub id: FunctionId,
    pub body: &'a Body,
    pub routine: &'a Routine,
}

#[derive(Debug, Default)]
pub struct Projection<'a> {
    pub order: Vec<Entry<'a>>,
    pub ids: BTreeMap<&'a str, FunctionId>,
}

fn calls<'a>(node: &'a Routine, out: &mut BTreeSet<&'a str>) {
    match node {
        Routine::Result(_) => (),
        Routine::Save(_, next) => calls(next, out),
        Routine::Call(name, _, next) => {
            out.insert(name);
            calls(next, out);
        }
        Routine::Branch(_, yes, no) => {
            calls(yes, out);
            calls(no, out);
        }
    }
}

impl<'a> Projection<'a> {
    fn visit(&mut self, model: &'a ApplicationModel, id: FunctionId, depth: usize) -> Option<()> {
        let entity = &model.entities.functions[id.index()];
        if entity.kind != FunctionKind::Free || depth > 24 || self.order.len() >= 64 {
            return None;
        }
        let name = entity.name.as_str();
        if let Some(old) = self.ids.get(name) {
            return (*old == id).then_some(());
        }
        // The root, like every transitive dependency, must uniquely
        // name a free declaration in the canonical function table.
        if model
            .entities
            .functions
            .iter()
            .enumerate()
            .any(|(i, f)| i != id.index() && f.kind == FunctionKind::Free && f.name == name)
        {
            return None;
        }
        let facts = &model.analyses.proof_bodies;
        let code = facts.routines.get(name)?;
        let body = facts.functions.get(name)?;
        if body.term.as_ref().ok()?.nodes() > 512 {
            return None;
        }
        let mut deps = BTreeSet::new();
        calls(code, &mut deps);
        for target in deps {
            let mut matches = model
                .entities
                .functions
                .iter()
                .enumerate()
                .filter(|(_, f)| f.kind == FunctionKind::Free && f.name == target);
            let (i, _) = matches.next()?;
            if matches.next().is_some() {
                return None;
            }
            self.visit(model, FunctionId(i as u32), depth + 1)?;
        }
        self.ids.insert(name, id);
        self.order.push(Entry {
            id,
            body,
            routine: code,
        });
        Some(())
    }
}

pub(super) fn collect<'a>(
    model: &'a ApplicationModel,
    roots: impl Iterator<Item = FunctionId>,
) -> Option<Projection<'a>> {
    let mut out = Projection::default();
    for id in roots {
        if out.order.len() >= 64 {
            break;
        }
        // Roll back a partial dependency closure for this root.
        let start = out.order.len();
        if out.visit(model, id, 0).is_none() {
            for e in out.order.drain(start..) {
                out.ids
                    .remove(model.entities.functions[e.id.index()].name.as_str());
            }
        }
    }
    (!out.order.is_empty()).then_some(out)
}
