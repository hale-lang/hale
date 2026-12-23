//! Replay the original lexical slots and range order independently
//! from the closed terms in the projected reduction.
use super::word;
use hale_model::proof::{Print, SampledBinding, SampledCommand, SampledLine, SampledOutput};
use std::fmt::Write;

pub(super) fn emit(
    proof: &mut String,
    d: &SampledOutput,
    source: &SampledCommand,
    sweep: &str,
    name: &str,
    member: usize,
    update: &str,
    reference: &str,
) -> serde_json::Value {
    let Print::Signed(output) = &source.output else {
        return serde_json::json!({"status":"open","reason":"expected_signed_output"});
    };
    let header = source
        .header
        .iter()
        .map(|line| match line {
            SampledLine::Text(text) => format!(".text {}", serde_json::to_string(text).unwrap()),
            SampledLine::Signed(n) => format!(".signed ({n} : BitVec 64)"),
        })
        .collect::<Vec<_>>()
        .join(", ");
    let slots = d.axes.len() + 2 + source.locals.len();
    let args = source
        .arguments
        .iter()
        .map(word)
        .collect::<Vec<_>>()
        .join(", ");
    let mut block = format!(
        "(.assign ⟨{member}, {update}⟩ (fun i => ([{args}] : List (HaleIR.Expr {slots} .word)).get i))"
    );
    for binding in source.locals.iter().rev() {
        block = match binding {
            SampledBinding::Draw(limit) => format!("(.draw {limit} {block})"),
            SampledBinding::Word(term) => format!("(.bind {} {block})", word(term)),
        };
    }
    let mut ranges = format!(
        "(.cell (.lit ({} : BitVec 64)) {} {block} (.arg ⟨{output}, by decide⟩))",
        source.initial, d.draws,
    );
    let mut shape = String::from("(.cell (fun _ => rfl) ⟨by simp only [Block.bound] <;> rfl, rfl, fun _ _ _ _ => rfl⟩ (fun _ _ => rfl))");
    for limit in d.axes.iter().rev() {
        ranges = format!("(.loop {limit} {ranges})");
        shape = format!("(.loop {shape})");
    }
    let inputs = d.arguments.len();
    let entry = format!("{sweep}_source");
    let theorem = format!("{name}_command");
    writeln!(
        proof,
        "
open HaleIR.Sampling.Command in
set_option maxRecDepth 4096 in
def {entry} : Source {inputs} where
  prefixLines := [{header}]
  ranges := {ranges}

open HaleIR.Sampling.Command in
set_option maxRecDepth 4096 in
theorem {theorem} : Projects {entry} {sweep} {reference} :=
  project rfl {shape} {name}_trace"
    )
    .unwrap();
    serde_json::json!({
        "status":"checked", "theorem":theorem, "entry":entry,
        "bindings":source.locals.len(), "printed_slot":output,
        "observations":["accepted_tapes","ordered_events","failure_and_post_state"],
        "requires":["typed_entry_extraction","ordered_host_trace"]
    })
}
