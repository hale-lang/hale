//! Emit multi-stage sequential buffer pipeline theorems (`HaleIR.Buffer.Pipeline`),
//! including unconditional Stage-2 output saturation bounds on arbitrary intermediate
//! heaps and Stage-1 external accelerator composition (`composeAcceleratedStage1`).
use super::super::{
    condition, interval,
    refinement::{term_has_if, word},
};
use super::{index, mapped, reports, source, ApplicationModel, Buffer, Evidence, FunctionKind};
use hale_model::proof::{
    Assignment, BufferPipeline, Condition, PipelineReadSource, PipelineStage1, Term,
};
use serde_json::{json, Value};
use std::{collections::BTreeMap, fmt::Write};

const PIPELINE: &str =
    include_str!("../../../../../../../../lean/Verification/BufferPipeline.lean");

fn all_list(proofs: Vec<String>) -> String {
    proofs
        .into_iter()
        .rev()
        .fold("(List.forall_mem_nil _)".to_owned(), |tail, p| {
            format!("(List.forall_mem_cons.mpr ⟨{p}, {tail}⟩)")
        })
}

pub(super) fn include_pipeline_prelude(buffer_definitions: &mut String) {
    mapped::include_mapped_prelude(buffer_definitions);
    if !buffer_definitions.contains(PIPELINE) {
        buffer_definitions.push_str(PIPELINE);
    }
}

pub(super) fn stage_functions(
    m: &ApplicationModel,
    pipe: &BufferPipeline,
) -> Option<(usize, usize)> {
    let s1_name = match &pipe.stage1 {
        PipelineStage1::Direct(s) => s.as_str(),
        PipelineStage1::Accelerated { fallback, .. } => fallback.as_str(),
    };
    Some((
        source::function(m, s1_name)?,
        source::function(m, &pipe.stage2)?,
    ))
}

pub(super) fn emit_all(
    buffer_definitions: &mut String,
    structural_definitions: &mut String,
    sources: &BTreeMap<usize, &Buffer>,
    m: &ApplicationModel,
    sites: Option<&[(usize, usize)]>,
) -> Vec<Value> {
    let mut rows = Vec::new();
    for (id, f) in m.entities.functions.iter().enumerate() {
        if f.kind != FunctionKind::Free {
            continue;
        }
        let Some(pipe) = m.analyses.proof_bodies.pipelines.get(&f.name) else {
            continue;
        };
        let Some((s1_id, s2_id)) = stage_functions(m, pipe) else {
            continue;
        };
        let (Some(&b1), Some(&b2)) = (sources.get(&s1_id), sources.get(&s2_id)) else {
            continue;
        };
        if !super::multiple(b1) || !super::multiple(b2) {
            continue;
        }
        // Only emit pipelines when either the pipeline function itself is selected
        // or (for accelerated Stage-1 pipelines) both stage buffers are selected and
        // when `sites` is present the pipeline's call edges are checked.
        let pipe_in_group = m.relations.group_members.iter().any(|r| {
            r.member == hale_model::EntityRef::Function(hale_model::FunctionId(id as u32))
        });
        let is_accel = matches!(pipe.stage1, PipelineStage1::Accelerated { .. });
        if !pipe_in_group && !is_accel {
            continue;
        }

        include_pipeline_prelude(buffer_definitions);

        let widths_str = pipe
            .widths
            .iter()
            .map(|w| index(*w))
            .collect::<Vec<_>>()
            .join(", ");
        let reads_str = pipe
            .reads
            .iter()
            .map(|(p, j)| format!("({p}, {})", index(*j)))
            .collect::<Vec<_>>()
            .join(", ");
        let loads_str = pipe
            .loads
            .iter()
            .map(|(p, i, slot)| format!("⟨{p}, {}, {slot}⟩", word(i)))
            .collect::<Vec<_>>()
            .join(", ");
        let ports1_str = pipe
            .ports1
            .iter()
            .map(usize::to_string)
            .collect::<Vec<_>>()
            .join(", ");
        let ports2_str = pipe
            .ports2
            .iter()
            .map(usize::to_string)
            .collect::<Vec<_>>()
            .join(", ");
        let map1_str = pipe
            .map1
            .iter()
            .map(|&dst| format!("⟨{dst}, by decide⟩"))
            .collect::<Vec<_>>()
            .join(", ");
        let src2_str = pipe
            .src2
            .iter()
            .map(|s| match s {
                PipelineReadSource::Outer(dst) => format!("(.outer ⟨{dst}, by decide⟩)"),
                PipelineReadSource::Stage1(st) => format!("(.stage1 ⟨{st}, by decide⟩)"),
            })
            .collect::<Vec<_>>()
            .join(", ");

        writeln!(
            buffer_definitions,
            "
def pipe_shape_{id} : HaleIR.Buffer.Shape := ⟨[{widths_str}], [{reads_str}], [{loads_str}]⟩
def pipe_map1_{id} : List (Fin pipe_shape_{id}.reads.length) := [{map1_str}]
def pipe_src2_{id} : List (HaleIR.Buffer.Pipeline.Stage2Source pipe_shape_{id}.reads.length assign_{s1_id}.stores.length) := [{src2_str}]"
        )
        .unwrap();

        // 1. End-to-end error comparisons against full-precision two-stage references.
        let synthetic_assign = Assignment {
            port: pipe.out_port,
            stores: pipe.composed_stores.clone(),
            result: pipe.result.clone(),
        };
        let n_outer = pipe.reads.len();
        let observations = hale_types::proof::interval::written(&synthetic_assign, n_outer);
        let deltas = interval::named_written(
            buffer_definitions,
            format!("signed_pipe_{id}"),
            n_outer,
            &observations,
        );
        let actual_outer = (0..n_outer)
            .map(|j| format!(" (ρ0 ⟨{j}, by decide⟩)"))
            .collect::<String>();
        let mut e2e_entries = Vec::new();
        let mut e2e_proofs = Vec::new();
        let mut e2e_json = Vec::new();
        for (slot, cell) in pipe.composed_stores.iter().enumerate() {
            let Some((term, _)) = &observations[slot] else {
                continue;
            };
            let Term::Sub(left, right) = term else {
                unreachable!()
            };
            let d = deltas
                .iter()
                .find(|d| d.term == term)
                .expect("emitted pipeline delta");
            let (ref_word, name, lo, hi) = (word(left), &d.name, d.lo, d.hi);
            let idx_val = cell.index.eval(&|_| unreachable!("closed index"));
            e2e_entries.push(format!("⟨⟨{slot}, by decide⟩, {ref_word}, ({lo}), ({hi})⟩"));
            let app = if actual_outer.is_empty() {
                format!("{name}.2.2")
            } else {
                format!("({name}{actual_outer}).2.2")
            };
            if term_has_if(left) || term_has_if(right) {
                e2e_proofs.push(format!(
                    "(fun ρ0 => by refine HaleIR.diff_evalProp ?_; exact {app})"
                ));
            } else {
                e2e_proofs.push(format!("(fun ρ0 => {app})"));
            }
            e2e_json.push(json!({"slot": slot, "index": idx_val, "error": [lo, hi]}));
        }

        // 2. Unconditional Stage-2 output saturation / range bounds on ANY intermediate heap.
        let u2 = b2.assignment.as_ref().unwrap();
        let n_s2 = b2.reads.len();
        let actual_s2 = (0..n_s2)
            .map(|j| format!(" (ρ2 ⟨{j}, by decide⟩)"))
            .collect::<String>();
        let mut range_entries = Vec::new();
        let mut range_proofs = Vec::new();
        let mut range_json = Vec::new();
        for (slot, cell2) in u2.stores.iter().enumerate() {
            let Some(rb) = hale_types::proof::interval::term_bound(&cell2.value) else {
                continue;
            };
            let thm_name = format!("range_pipe_{id}_{slot}");
            interval::emit_value_bound(buffer_definitions, &thm_name, n_s2, &cell2.value, &rb);
            let (lo, hi) = (rb.lo, rb.hi);
            let idx_val = cell2.index.eval(&|_| unreachable!("closed index"));
            range_entries.push(format!("⟨⟨{slot}, by decide⟩, ({lo}), ({hi})⟩"));
            let app = if actual_s2.is_empty() {
                thm_name
            } else {
                format!("({thm_name}{actual_s2})")
            };
            if term_has_if(&cell2.value) {
                range_proofs.push(format!(
                    "(fun ρ2 => by refine HaleIR.range_evalProp ?_; exact {app})"
                ));
            } else {
                range_proofs.push(format!("(fun ρ2 => {app})"));
            }
            range_json.push(json!({"slot": slot, "index": idx_val, "range": [lo, hi]}));
        }

        let herr = all_list(e2e_proofs);
        let hrange = all_list(range_proofs);
        let mid_port = pipe.mid_port;
        let out_port = pipe.out_port;
        writeln!(
            buffer_definitions,
            "
def pipe_end_to_end_{id} : List (HaleIR.Buffer.Pipeline.EndToEnd pipe_shape_{id} assign_{s2_id}) := [{}]
def pipe_ranges_{id} : List (HaleIR.Buffer.Pipeline.OutputRange assign_{s2_id}) := [{}]
set_option maxHeartbeats 4000000 in
theorem pipeline_{id} :
    HaleIR.Buffer.Pipeline.Composed [{widths_str}]
      assign_{s1_id} expanded_{s1_id} [{ports1_str}]
      assign_{s2_id} expanded_{s2_id} [{ports2_str}]
      {mid_port} {out_port} pipe_map1_{id} pipe_src2_{id}
      pipe_end_to_end_{id} pipe_ranges_{id} :=
  HaleIR.Buffer.Pipeline.compose (by decide +kernel) rfl bytes_{s1_id} bytes_{s2_id} {herr} {hrange}",
            e2e_entries.join(", "),
            range_entries.join(", ")
        )
        .unwrap();

        // 3. Optional Stage-1 external accelerator composition (`composeAcceleratedStage1`).
        let mut accel_json = None;
        if let (
            PipelineStage1::Accelerated {
                wrapper,
                external,
                success,
                ..
            },
            Some(sites),
        ) = (&pipe.stage1, sites)
        {
            if let (Some(w_id), Some(ext_id)) =
                (source::function(m, wrapper), source::function(m, external))
            {
                let disp_thm = format!("dispatch_{w_id}_{ext_id}_{s1_id}");
                if sites.binary_search(&(id, w_id)).is_ok()
                    && sites.binary_search(&(id, s2_id)).is_ok()
                    && structural_definitions.contains(&format!("theorem {disp_thm} :"))
                {
                    mapped::include_accel_prelude(structural_definitions);
                    let accel_thm = format!("pipeline_accel_{id}");
                    writeln!(
                        structural_definitions,
                        "
set_option maxHeartbeats 4000000 in
theorem {accel_thm} : HaleIR.Buffer.Pipeline.AcceleratedComposed pipeline_{id} {disp_thm} :=
  HaleIR.Buffer.Pipeline.composeAcceleratedStage1 pipeline_{id} {disp_thm}"
                    )
                    .unwrap();
                    accel_json = Some(json!({
                        "theorem": accel_thm,
                        "wrapper": w_id,
                        "external": ext_id,
                        "fallback": s1_id,
                        "dispatch": disp_thm,
                        "success_status": *success,
                        "status": "conditional",
                        "independent_stage2_saturation_on_untrusted_device": "proved_under_frame",
                        "recovery_on_device_failure": "proved_under_frame_and_mapped_placement",
                        "requires": [
                            reports::FITS,
                            "mid_port_ne_out_port",
                            "stage2_non_mid_ports_disjoint_from_mid_port",
                            "stage1_mapped_placement",
                            "stage1_device_writes_only_mid_words"
                        ]
                    }));
                }
            }
        }

        let eligible_mapped = mapped::eligible_ports(&pipe.widths, &[mid_port, out_port]);
        rows.push(reports::pipeline_report(
            id,
            s1_id,
            s2_id,
            &pipe.ports1,
            &pipe.ports2,
            mid_port,
            out_port,
            &pipe.widths,
            &pipe.reads,
            &e2e_json,
            &range_json,
            &eligible_mapped,
            accel_json,
        ));
    }
    rows
}

pub(in crate::verbs::check::lean) fn statement(
    out: &mut String,
    ordinal: u32,
    member: usize,
    id: usize,
    pipe: &BufferPipeline,
    post: &Condition<usize>,
    scalar: &Evidence<'_>,
    m: &ApplicationModel,
) -> (String, String) {
    let (goal, proof, _) = super::super::statements(
        std::slice::from_ref(scalar),
        ordinal,
        member,
        out,
        None,
        None,
        Some(m),
    );
    let (s1_id, s2_id) = stage_functions(m, pipe).expect("checked pipeline stages");
    let widths_str = pipe
        .widths
        .iter()
        .map(|w| index(*w))
        .collect::<Vec<_>>()
        .join(", ");
    let ports1_str = pipe
        .ports1
        .iter()
        .map(usize::to_string)
        .collect::<Vec<_>>()
        .join(", ");
    let ports2_str = pipe
        .ports2
        .iter()
        .map(usize::to_string)
        .collect::<Vec<_>>()
        .join(", ");
    let result_expr = word(&pipe.result);
    let expanded_expr = word(&pipe.expanded);
    let pred = condition(post, None);
    let n_outer = pipe.reads.len();
    let args = (0..n_outer)
        .map(|i| format!(" (ρ0 ⟨{i}, by decide⟩)"))
        .collect::<String>();

    let res_def = format!("pipe_result_{ordinal}_{member}");
    let exp_def = format!("pipe_expanded_{ordinal}_{member}");
    writeln!(
        out,
        "
def {res_def} : HaleIR.Expr (pipe_shape_{id}.reads.length + assign_{s2_id}.stores.length) .word := {result_expr}
def {exp_def} : HaleIR.Expr pipe_shape_{id}.reads.length .word := {expanded_expr}"
    )
    .unwrap();

    let body_proof = if !term_has_if(&pipe.expanded) {
        format!("by intro ρ0; have h : {goal} := ({proof}); exact h{args}")
    } else {
        format!(
            "by intro ρ0; have h : {goal} := ({proof}); rw [HaleIR.eval_eq_evalProp]; exact h{args}"
        )
    };

    let mid_port = pipe.mid_port;
    let out_port = pipe.out_port;
    let ensures_stmt = format!(
        "(HaleIR.Buffer.Pipeline.Ensures [{widths_str}] assign_{s1_id} expanded_{s1_id} [{ports1_str}] assign_{s2_id} expanded_{s2_id} [{ports2_str}] {mid_port} {out_port} pipe_map1_{id} pipe_src2_{id} {res_def} {exp_def} pipe_end_to_end_{id} pipe_ranges_{id} (fun x0 => {pred}))"
    );
    let helper = format!("pipe_ensures_{ordinal}_{member}");
    writeln!(
        out,
        "
set_option maxHeartbeats 4000000 in
theorem {helper} : {ensures_stmt} :=
  HaleIR.Buffer.Pipeline.ensures pipeline_{id} (by decide +kernel) (fun _ => rfl) ({body_proof})"
    )
    .unwrap();
    (ensures_stmt, helper)
}
