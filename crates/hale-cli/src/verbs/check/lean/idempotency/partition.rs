//! Bind a checked parent frame and invocation to an independently
//! repeated method. A storage session also needs the operation contract
//! and a checked conversion from the nested retry representation.
use super::{storage::Contract, ty, view};
use hale_model::{
    proof::{Method, MethodSource},
    ApplicationModel, FunctionId,
};
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, BTreeSet},
    fmt::Write,
};

pub(in crate::verbs::check::lean) fn emit(
    out: &mut String,
    model: &ApplicationModel,
    states: &mut [Value],
    stable: &BTreeSet<FunctionId>,
    direct: &BTreeSet<usize>,
) {
    let methods = &model.analyses.proof_bodies.subjects;
    let candidates = methods
        .iter()
        .filter_map(|(fid, method)| {
            let id = fid.index();
            let composed = stable.contains(fid);
            if !composed && !direct.contains(&id) {
                return None;
            }
            let caller = method.as_ref().ok()?;
            let mut leaf = *fid;
            let mut current = caller;
            // The previously checked method projection is acyclic.
            while let MethodSource::Call(a) = &current.program {
                leaf = a.target;
                current = methods.get(&leaf)?.as_ref().ok()?;
            }
            Some((id as u64, (caller, composed, leaf.index(), current)))
        })
        .collect::<BTreeMap<_, _>>();
    let mut included = false;
    for state in states {
        let Some(proof) = state.get_mut("induction") else {
            continue;
        };
        let Some(locus) = proof["locus_id"].as_u64() else {
            continue;
        };
        let Some(hops) = proof.get_mut("transfers").and_then(Value::as_array_mut) else {
            continue;
        };
        for hop in hops {
            let Some(id) = hop["function"].as_u64() else {
                continue;
            };
            let Some(&(method, composed, leaf, operation)) = candidates.get(&id) else {
                continue;
            };
            if !included {
                out.push('\n');
                out.push_str(include_str!(
                    "../../../../../../../lean/Verification/Partition.lean"
                ));
                included = true;
            }
            let entry = Entry {
                id,
                locus,
                method,
                composed,
                leaf,
                operation,
            };
            entry.emit(out, hop);
        }
    }
}

struct Entry<'a> {
    id: u64,
    locus: u64,
    method: &'a Method,
    composed: bool,
    leaf: usize,
    operation: &'a Method,
}

impl Entry<'_> {
    fn emit(&self, out: &mut String, hop: &mut Value) {
        let Self {
            id,
            locus,
            method,
            composed,
            leaf,
            operation,
        } = self;
        let transfer = hop["theorem"].as_str().expect("emitted transfer");
        let state = ty(method.fields.len());
        let args = ty(method.arguments.len());
        let receipt = if method.reply_fields.is_some() {
            ty(1)
        } else {
            "Option (BitVec 64)".to_owned()
        };
        let holes = "_ ".repeat(method.fields.len());
        let step = format!("({transfer} s x).2");
        let (admission, recovery, closure, failure) = if operation.rejections.is_empty() {
            (
                "(fun _ _ => none)".to_owned(),
                format!("(fun s x _ => (Functional.method_{id} s x).2)"),
                format!("{step}.2"),
                "(by intro s x e h; cases h)".to_owned(),
            )
        } else {
            let response = if method.reply_fields.is_some() {
                format!("(frame_recovery_{id} s x e, ())")
            } else {
                format!("some (frame_recovery_{id} s x e)")
            };
            (
                format!("frame_rejection_{id}"),
                format!("(fun s x e => {response})"),
                format!("{step}.2.1"),
                format!("fun s x => {step}.2.2"),
            )
        };
        let errors = operation
            .rejections
            .iter()
            .map(|r| &r.variant)
            .collect::<Vec<_>>();
        let stability = if *composed {
            format!("functional_retry_{id}.1")
        } else {
            format!("Functional.idempotent_{id}")
        };
        writeln!(
            out,
            "
def frame_projection_{id} :
    HaleCore.Retry.Partition.Projection ({state}) ({args}) ({receipt}) :=
  ⟨Functional.invoke_{id}, Functional.method_{id}, frame_reachable_{locus}, frame_bounds_{locus},
   {admission}, {recovery}, {errors:?}⟩

theorem frame_retry_{id} :
    HaleCore.Retry.Partition.Checked frame_projection_{id} ∧
    HaleCore.Retry.Partition.Interleaved frame_projection_{id} := by
  have ok : HaleCore.Retry.Partition.Checked frame_projection_{id} :=
    ⟨fun s x => {step}.1, fun s h => inferred_state_{locus} {holes}h,
     fun s x => {closure}, {failure}, {stability}, lost_retry_{id}⟩
  exact ⟨ok, ok.interleaved⟩"
        )
        .unwrap();
        hop["retry"] = json!({"projection":format!("frame_projection_{id}"),
            "theorem":format!("frame_retry_{id}"), "lost_retry":format!("lost_retry_{id}"),
            "source": if *composed {"composition"} else {"direct"}});
        if !composed {
            return;
        }
        let signature = Contract::new(*leaf, operation).bindings().signature;
        let encode = view::encoder(method);
        let faithful = if method.reply_fields.is_some() {
            "fun _ _ h => Prod.ext (Option.some.inj h) rfl"
        } else {
            "fun _ _ h => h"
        };
        writeln!(
            out,
            "
open HaleCore.Retry.Partition in
theorem frame_session_{id} {signature}
    {{Key World : Type}} [DecidableEq Key]
    (read : Cells (action_{id} run) World Key)
    (traffic : Traffic (action_{id} run) World Key)
    (inner : HaleCore.Retry.Internal World Unit Event)
    (routing : Routes (unpack_{id} ∘ (boundary_{id} b).observe) read traffic inner (action_{id} run)) :
    Session frame_projection_{id} {encode}
      (events_{id} events ∘ pack_{id}) (events_{id} stopped ∘ pack_{id})
      (fun t k => unpack_{id} ((boundary_{id} b).observe (read t k))) traffic inner :=
  HaleCore.Retry.Partition.bind (read := read) (project := unpack_{id} ∘ (boundary_{id} b).observe) frame_retry_{id}.1
    ((reports_{id} b h run events stopped info).reindex
      (view := HaleCore.Retry.Partition.reply frame_projection_{id} {encode})
      retry_view_{id}.repack retry_view_{id}.observation) ({faithful}) routing"
        )
        .unwrap();
        hop["retry"]["session"] = json!({"status":"conditional","operation":leaf,
            "provider":format!("reports_{id}"), "agreement":format!("retry_view_{id}"),
            "theorem":format!("frame_session_{id}"),
            "requires":"the named commit and report contracts, one routed receiver per key, unchanged other receivers and silent internal steps",
            "scope":"finite serialized attempts in one live session, retry classification only for an unchanged request at that key"});
    }
}
