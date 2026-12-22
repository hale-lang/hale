//! Discovery of structural refinement lemmas for ordinary recursive data.
mod project;
pub(super) use project::project;

mod reduce;
use super::{Evidence, Refusal};
use hale_model::{
    proof::structural::{Equations, Op, Program, Sort, Value},
    ApplicationModel, EntityRef, FunctionId, GroupId,
};
use std::collections::BTreeSet;

use hale_model::proof::Term;

#[derive(Debug, PartialEq, Eq)]
pub struct BitLaw {
    pub inputs: usize,
    pub left: Term,
    pub right: Term,
    /// A universally inverted output bit, or None for word equality.
    pub different_at: Option<u8>,
}

/// The arguments abstracted by the proof and their original specializations.
#[derive(Debug)]
pub struct Lemma {
    pub params: Vec<(Sort, Value)>,
    pub left: Value,
    pub right: Value,
    pub bits: Vec<BitLaw>,
}

#[derive(Debug)]
pub struct Proof<'a> {
    pub program: &'a Program,
    pub family: usize,
    pub group: GroupId,
    pub spec: (FunctionId, usize),
    pub entries: Vec<(FunctionId, usize, Lemma)>,
    pub order: Vec<usize>,
}

fn callees(v: &Value, out: &mut BTreeSet<usize>) {
    use Value::*;
    if let Apply(f, _) = v {
        out.insert(*f);
    }
    match v {
        Apply(_, xs) | Construct(_, _, xs) => xs.iter().for_each(|x| callees(x, out)),
        IfEqual(test, yes, no) => {
            test.iter().for_each(|x| callees(x, out));
            callees(yes, out);
            callees(no, out);
        }
        Binary(_, a, b) => {
            callees(a, out);
            callees(b, out);
        }
        _ => (),
    }
}

// Reject mutual recursion, incomplete arms and unsupported callees
// before attempting a single reduction. Constructors bound self calls.
fn visit(
    ir: &Program,
    f: usize,
    order: &mut Vec<usize>,
    active: &mut BTreeSet<usize>,
) -> Result<(), Refusal> {
    use Refusal::Missing;
    if order.contains(&f) {
        return Ok(());
    }
    if active.len() + order.len() >= 64 || !active.insert(f) {
        return Err(Missing(
            "cyclic or oversized structural dependency graph".into(),
        ));
    }
    let decl = &ir.functions[f];
    let mut needs = BTreeSet::new();
    match decl
        .equations
        .as_ref()
        .map_err(|why| Missing(format!("`{}`: {why}", decl.name)))?
    {
        Equations::Return(v) => callees(v, &mut needs),
        Equations::Cases(rows) => rows.iter().for_each(|v| callees(v, &mut needs)),
    }
    for dep in needs {
        if dep != f {
            visit(ir, dep, order, active)?;
        }
    }
    active.remove(&f);
    order.push(f);
    Ok(())
}

pub(super) fn try_refinement<'a>(
    model: &'a ApplicationModel,
    group: GroupId,
    reference: FunctionId,
    members: &[EntityRef],
) -> Option<Result<Evidence<'a>, Refusal>> {
    let ir = &model.analyses.proof_bodies.structural;
    let key = |id: FunctionId| {
        ir.symbols
            .get(&model.entities.functions[id.index()].name)
            .copied()
    };
    let spec = key(reference)?;
    let decl = &ir.functions[spec];
    let [Sort::Data(family)] = &decl.inputs[..] else {
        return None;
    };
    let mut proof = Proof {
        program: ir,
        family: *family,
        group,
        spec: (reference, spec),
        entries: vec![],
        order: vec![],
    };
    Some((|| {
        use Refusal::{Invalid, Missing};
        let mut active = BTreeSet::new();
        visit(ir, spec, &mut proof.order, &mut active)?;
        let mut ids = BTreeSet::new();
        for &member in members {
            super::free(model, member)?;
            let EntityRef::Function(id) = member else {
                return Err(Missing("expected a function".into()));
            };
            ids.insert(id);
        }
        for id in ids {
            let f = key(id).ok_or_else(|| Missing("unresolved inductive implementation".into()))?;
            let imp = &ir.functions[f];
            if imp.inputs != decl.inputs || imp.result != decl.result {
                return Err(Invalid(format!(
                    "different inductive signatures for `{}` and `{}`",
                    imp.name, decl.name
                )));
            }
            visit(ir, f, &mut proof.order, &mut active)?;
            let lemma = reduce::discover(ir, *family, f, spec, &proof.order).map_err(|why| {
                match reduce::witness(ir, *family, f, spec) {
                    Some(example) => Refusal::Violated(example),
                    None => Missing(format!("`{}`: {why}", imp.name)),
                }
            })?;
            proof.entries.push((id, f, lemma));
        }
        Ok(Evidence::Structural(Box::new(proof)))
    })())
}
