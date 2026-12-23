//! Replay additive observations against the actual recursive definition.
//! In particular a prior transformation is never replaced by a trusted
//! offset or by the mere name of its specification.
use super::*;
use hale_model::proof::structural::Program;
use hale_types::proof::structural::Measure;

pub(super) fn emit(
    out: &mut String,
    ir: &Program,
    target: usize,
    reference: usize,
    m: &Measure,
    extra: &str,
    guards: &str,
) -> String {
    let h = m.observer;
    let mut prior = String::new();
    for step in &m.steps {
        let i = step.function;
        let f = &ir.functions[i];
        let vars = f
            .inputs
            .iter()
            .enumerate()
            .map(|(j, t)| format!(" (x{j} : {})", sort(*t)))
            .collect::<String>();
        let args = (0..f.inputs.len())
            .map(|j| format!(" x{j}"))
            .collect::<String>();
        let base = step.input;
        let delta = term(&step.delta);
        let name = format!("increment_{target}_{i}");
        let branch = if matches!(f.equations, Ok(Equations::Return(Value::Branch(..)))) {
            "\n  all_goals try split"
        } else {
            ""
        };
        writeln!(out,"private theorem {name}{vars} : f{h} (f{i}{args}) = f{h} x{base} + {delta} := by
  simp only [f{i}]{branch}
  all_goals simp only [f{h}{prior}, BitVec.add_assoc, BitVec.add_zero, BitVec.zero_add, BitVec.reduceAdd]
  all_goals try rfl").unwrap();
        write!(prior, ", {name}").unwrap();
    }
    // Simplify typed evaluation before comparing the two sides. Direct
    // conversion of a long sum of choices can exhaust kernel reduction
    // in the nested Bool/Prop guards, even for an eight-bit window.
    let route = routes_with(
        out,
        &format!("observed_{target}"),
        &m.laws,
        guards,
        "simpa [HaleIR.eval] using result",
    );
    format!("simp only [f{target}, f{reference}{extra}{prior}]{route}")
}
