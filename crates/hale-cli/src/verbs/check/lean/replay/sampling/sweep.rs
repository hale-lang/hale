//! Bind a certified fold to its enclosing finite command. All geometry
//! and call arguments are data. The Lean proof works for every sweep.
mod command;
mod crew;
mod orthographic;
mod variance;
mod visibility;
use super::{word, Law};
use hale_model::{ApplicationModel, FunctionKind};

pub(in crate::verbs::check::lean) fn attach(model: &ApplicationModel, law: &mut Law<'_>) -> bool {
    let Some(d) = model.analyses.proof_bodies.sampled_output.as_ref() else {
        return false;
    };
    let Some(limit) = law.row["capacity"]["max_chunk"].as_u64() else {
        return false;
    };
    if d.slot != law.slot || d.arguments.len() != law.inputs || d.draws > limit {
        return false;
    }
    let mut entries = law.members.iter().filter(|(id, _)| {
        let f = &model.entities.functions[*id];
        f.kind == FunctionKind::Free && f.name == d.callee
    });
    let Some(&(member, code)) = entries.next() else {
        return false;
    };
    if entries.next().is_some() {
        return false;
    }
    let name = format!("c_{}_sampling_{}", law.ordinal, law.slot);
    let command = format!("sweep_{}_{}", law.ordinal, law.slot);
    let header = serde_json::to_string(&d.prefix).unwrap();
    let axes = serde_json::to_string(&d.axes).unwrap();
    let args = d.arguments.iter().map(word).collect::<Vec<_>>().join(", ");
    let update = word(code);
    let count = d.draws;
    let domain = d.domain;
    let k = law.inputs;
    let slot = law.slot;
    let env = d.axes.len() + 1;
    let reference = &law.reference;
    law.proof.push_str(&format!(
        "
def {command} : HaleIR.Sampling.Sweep {k} where
  prefixLines := {header}
  axes := {axes}
  draws := {count}
  domain := {domain}
  positive := by decide
  slot := ⟨{slot}, by decide⟩
  update := ⟨{member}, {update}⟩
  args := fun j => ([{args}] : List (HaleIR.Expr {env} .word)).get j

theorem {name}_output : HaleIR.Sampling.Rendered {command} {reference} :=
  HaleIR.Sampling.Sweep.certified (d := {command}) {name} {name}_capacity
    (by decide +kernel) rfl (by decide +kernel)
"
    ));
    // One loop makes the calls in the order of the rows. Workers do not,
    // so a crew has a theorem of its own in place of these two.
    let ordered = d.crew.is_none();
    if ordered {
        law.proof.push_str(&format!(
            "
theorem {name}_trace : HaleIR.Sampling.Host.Certified {command} {reference} :=
  HaleIR.Sampling.Host.certified {name}_output

theorem {name}_frames : HaleIR.Sampling.Recording.Certified {command} :=
  HaleIR.Sampling.Recording.certified {name}_output {name}_trace
"
        ));
    }
    law.row["output"] = serde_json::json!({
        "theorem":format!("{name}_output"), "command":command,
        "member":member,"prefix_lines":d.prefix,"axes":d.axes,"draws":count,
        "draws_from_zero_below":domain
    });
    if ordered {
        for part in ["trace", "frames"] {
            law.row["output"][part] =
                serde_json::json!({"theorem":format!("{name}_{part}"), "status":"conditional"});
        }
    }
    law.row["output"]["source"] = match &d.source {
        Ok(source) => command::emit(
            &mut law.proof,
            d,
            source,
            &command,
            &name,
            member,
            &update,
            reference,
        ),
        Err(reason) => serde_json::json!({"status":"open","reason":reason}),
    };
    if let Some(c) = &d.crew {
        law.row["output"]["crew"] =
            crew::emit(&mut law.proof, d, c, &command, &name, member, &update, reference);
    }
    match variance::evaluate(d, law.spec) {
        Ok((num, den)) => {
            let certificate = format!("{name}_error");
            law.proof.push_str(&format!("
theorem {certificate} (rounds : Nat) (positive : 0 < rounds) :
    {command}.squared {reference} rounds = (({num} : Rat) / {den}) / (↑(rounds * {count}) : Rat) := by
  rw [{name}_output.squared rounds positive]
  have coefficient : HaleIR.Sampling.total (fun p => HaleIR.Sampling.variance
      {command}.population ({command}.target {reference} p)) {command}.rows = ({num} : Rat) / {den} := by
    decide +kernel
  rw [coefficient] <;> rfl
"));
            law.row["output"]["variance"] = serde_json::json!({
                "status":"checked","theorem":certificate,"numerator":num,"denominator":den
            });
        }
        Err(reason) => {
            law.row["output"]["variance"] =
                serde_json::json!({"status":"symbolic","reason":reason});
        }
    }
    match visibility::evaluate(d, law.spec) {
        Ok((
            visibility::Counts {
                first,
                later,
                missed,
                overlap,
                boundary,
                cap,
            },
            slices,
        )) => {
            let theorem = format!("{name}_visibility");
            law.proof.push_str(&format!(
                "
theorem {theorem} : HaleIR.Sampling.Visibility.Certified {command} {reference}
    ⟨{first},{later},{missed},{overlap},{boundary}⟩ :=
  HaleIR.Sampling.Visibility.certify {name}_output (by decide +kernel) (by decide +kernel)

theorem {name}_depth : HaleIR.Sampling.Visibility.Depth.Traced {command} {reference} ({cap} : Nat) :=
  HaleIR.Sampling.Visibility.Depth.certified {theorem} (by decide +kernel)
"
            ));
            law.row["output"]["visibility"] = serde_json::json!({
              "status":"checked","theorem":theorem,"first":first,"later":later,"missed":missed,
              "overlap":overlap,"boundary":boundary,
              "depth":{"theorem":format!("{name}_depth"),"gap_upper_bound":cap}
            });
            law.row["output"]["visibility"]["scene"] = match orthographic::infer(d, &slices) {
                Ok(camera) => {
                    let value = camera.lean(d);
                    let id = format!("camera_{}_{}", law.ordinal, law.slot);
                    law.proof.push_str(&format!("
def {id} : HaleIR.Sampling.Visibility.Orthographic.Camera :=
  {value}

theorem {name}_scene : HaleIR.Sampling.Visibility.Orthographic.Certified {id} {command} {reference} ({cap} : Nat) :=
  HaleIR.Sampling.Visibility.Orthographic.certify {name}_output {theorem} {name}_depth
    (by decide +kernel) (by decide +kernel)

theorem {name}_marginal : HaleIR.Sampling.Marginal.Transfer {id} {command} {reference} :=
  HaleIR.Sampling.Marginal.certified {name}_scene {name}_output
"));
                    let mut scene = camera.report(&name);
                    if ordered {
                        law.proof.push_str(&format!("
theorem {name}_recorded : HaleIR.Sampling.Recording.Image {id} {command} {reference} :=
  HaleIR.Sampling.Recording.image {name}_frames {name}_scene {name}_marginal
"));
                        scene["recording"] = serde_json::json!({
                            "theorem":format!("{name}_recorded"), "status":"conditional"
                        });
                    }
                    scene
                }
                Err(reason) => serde_json::json!({"status":"open","reason":reason}),
            };
        }
        Err(reason) => {
            law.row["output"]["visibility"] = serde_json::json!({"status":"open","reason":reason});
        }
    }
    true
}
