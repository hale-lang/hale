//! Replay a command with several workers: which cells each one has, that
//! its step sees a cell only through what it sends, and that the shares
//! of every cell add up to the reduction the reference is stated for.
use super::word;
use hale_model::proof::{SampledCrew, SampledLine, SampledOutput};
use std::fmt::Write;

fn words(xs: &[hale_model::proof::Term]) -> String {
    xs.iter().map(word).collect::<Vec<_>>().join(", ")
}

#[allow(clippy::too_many_arguments)]
pub(super) fn emit(
    proof: &mut String,
    d: &SampledOutput,
    c: &SampledCrew,
    sweep: &str,
    name: &str,
    member: usize,
    update: &str,
    reference: &str,
) -> serde_json::Value {
    let k = d.arguments.len();
    let n = d.axes.len();
    let entry = format!("{sweep}_crew");
    let header = c
        .header
        .iter()
        .map(|line| match line {
            SampledLine::Text(text) => format!(".text {}", serde_json::to_string(text).unwrap()),
            SampledLine::Signed(n) => format!(".signed ({n} : BitVec 64)"),
        })
        .collect::<Vec<_>>()
        .join(", ");
    proof.push_str("\nsection\nopen HaleIR.Sampling.Command HaleIR.Sampling.Fleet\n");
    let mut steps = String::from("(fun _ h => nomatch h)");
    for (i, t) in c.tasks.iter().enumerate().rev() {
        let dims = t.dims.len();
        // The step's scope is the indices, the total and the counter,
        // then the draw.
        let args = t
            .arguments
            .iter()
            .enumerate()
            .map(|(at, x)| {
                let raw = x
                    .bind::<usize, ()>(&mut |v| {
                        Ok(hale_model::proof::Term::Arg(if *v == dims {
                            dims + 2
                        } else {
                            *v
                        }))
                    })
                    .unwrap();
                word(&if at == d.slot {
                    hale_model::proof::Term::Arg(dims)
                } else {
                    raw
                })
            })
            .collect::<Vec<_>>()
            .join(", ");
        writeln!(
            proof,
            "def {entry}_{i} : HaleIR.Sampling.Fleet.Task {k} {n} where
  dims := {:?}
  coords := fun i => ([{}] : List (HaleIR.Expr {dims} .word)).get i
  count := {}
  step := .draw {} (.assign ⟨{member}, {update}⟩ (fun i => ([{args}] : List (HaleIR.Expr {} .word)).get i))",
            t.dims,
            words(&t.coords),
            t.draws,
            d.domain,
            dims + 3,
        )
        .unwrap();
        steps = format!("(List.forall_mem_cons.mpr ⟨⟨by decide +kernel, rfl, fun _ _ _ _ => rfl⟩, {steps}⟩)");
    }
    let tasks = (0..c.tasks.len())
        .map(|i| format!("{entry}_{i}"))
        .collect::<Vec<_>>()
        .join(", ");
    writeln!(
        proof,
        "def {entry} : HaleIR.Sampling.Fleet.Source {k} {n} where
  prefixLines := [{header}]
  tasks := [{tasks}]
  index := {}
  size := {}
  expect := {}
end

theorem {name}_sums : HaleIR.Sampling.Fleet.Reduced {sweep} {reference} :=
  HaleIR.Sampling.Fleet.reduced {name} (by decide +kernel) rfl

theorem {name}_crew : HaleIR.Sampling.Fleet.Renders ({entry}.crew {}) {sweep} {reference} :=
  HaleIR.Sampling.Fleet.source {name}_output {name}_sums {steps} (by decide +kernel)",
        word(&c.index),
        c.size,
        c.expect,
        d.domain,
    )
    .unwrap();
    serde_json::json!({
        "status":"checked", "theorem":format!("{name}_crew"), "sums":format!("{name}_sums"),
        "entry":entry, "workers":c.tasks.len(), "threads":c.threads,
        "messages":c.expect, "cells":c.size,
        "collector":c.collector, "handler":c.handler, "topic":c.topic,
        "payload":c.payload, "counter":c.counter,
        "tasks":c.tasks.iter().map(|t| serde_json::json!({
            "locus":t.locus, "fields":t.fields, "draws":t.draws
        })).collect::<Vec<_>>()
    })
}
