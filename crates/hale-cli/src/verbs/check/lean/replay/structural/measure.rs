//! Replay additive observations against the actual recursive definition.
//! In particular a prior transformation is never replaced by a trusted
//! offset or by the mere name of its specification.
use super::*;

mod countdown;
use hale_model::proof::structural::Program;
use hale_types::proof::structural::Measure;

pub(super) fn binders(inputs: &[Sort]) -> (String, String) {
    let mut vars = String::new();
    let mut args = String::new();
    for (j, ty) in inputs.iter().enumerate() {
        write!(vars, " (x{j} : {})", sort(*ty)).unwrap();
        write!(args, " x{j}").unwrap();
    }
    (vars, args)
}

pub(super) fn emit(
    out: &mut String,
    ir: &Program,
    target: usize,
    reference: usize,
    m: &Measure,
    extra: &str,
    guards: &str,
) -> String {
    if let Some(bounds) = &m.countdown {
        return countdown::emit(out, ir, target, reference, m, bounds, (extra, guards));
    }
    let h = m.observer;
    // Put the observed child first before simplifying that child.
    // Commuting every addition would also reorder the payload sums
    // that the separate bit-equality certificates must match exactly.
    let mut reorder = String::new();
    let observer = &ir.functions[h];
    if let Ok(Equations::Cases(arms)) = &observer.equations {
        if arms.iter().any(|arm| {
            matches!(arm, Value::Binary(Op::Add, _, b)
            if matches!(&**b, Value::Apply(g, _) if *g == h))
        }) {
            let (vars, args) = binders(&observer.inputs);
            writeln!(
                out,
                "private theorem weight_{target} (w : BitVec 64){vars} :
    w + f{h}{args} = f{h}{args} + w := BitVec.add_comm _ _"
            )
            .unwrap();
            reorder = format!(", ↓weight_{target}");
        }
    }
    let mut prior = String::new();
    for step in &m.steps {
        let i = step.function;
        let f = &ir.functions[i];
        let (vars, args) = binders(&f.inputs);
        let base = step.input;
        let params = step
            .parameters
            .iter()
            .map(|p| format!(" {}", term(p)))
            .collect::<String>();
        let delta = term(&step.delta);
        let name = format!("increment_{target}_{i}");
        let branch = if matches!(f.equations, Ok(Equations::Return(Value::Branch(..)))) {
            "\n  all_goals try split"
        } else {
            ""
        };
        writeln!(out,"private theorem {name}{vars} : f{h} (f{i}{args}){params} = f{h} x{base}{params} + {delta} := by
  simp only [f{i}]{branch}
  all_goals simp only [f{h}{reorder}{prior}, eq_self, ite_true, ite_false, BitVec.reduceEq, BitVec.add_assoc, BitVec.add_zero, BitVec.zero_add, BitVec.reduceAdd]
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
