//! Recheck universal equations for prefix builders before using them
//! in an induction. Only the current builder unfolds in each proof.
use super::*;
use hale_types::proof::structural::Transport;

pub(super) fn emit(
    out: &mut String,
    replay: &Replay<'_>,
    i: usize,
    family: usize,
    plan: &Transport,
) -> String {
    let Transport {
        producer,
        consumer,
        helpers,
        lemma,
    } = plan;
    let c = &replay.program.functions[*consumer];
    let Ok(Equations::Cases(rows)) = &c.equations else {
        unreachable!()
    };
    let mut rules = format!("branch_{consumer}");
    for k in 1..=rows.len() {
        write!(rules, ", f{consumer}.eq_{k}").unwrap();
    }
    for &(id, hole) in helpers {
        let inputs = &replay.program.functions[id].inputs;
        let n = inputs.len();
        let vars = inputs
            .iter()
            .chain(c.inputs.iter().skip(1))
            .enumerate()
            .map(|(k, ty)| format!(" (x{k} : {})", sort(*ty)))
            .collect::<String>();
        let mut args = (0..n).map(Value::Slot).collect::<Vec<_>>();
        let apply = |v| {
            let mut xs = vec![v];
            xs.extend((n..n + c.inputs.len() - 1).map(Value::Slot));
            Value::Apply(*consumer, xs)
        };
        let lhs = term(&apply(Value::Apply(id, args.clone())));
        args[hole] = apply(Value::Slot(hole));
        let rhs = term(&Value::Apply(id, args));
        let name = format!("through_{i}_{id}");
        writeln!(
            out,
            "private theorem {name}{vars} : {lhs} = {rhs} := by
  simp only [f{id}, {rules}]"
        )
        .unwrap();
        write!(rules, ", {name}").unwrap();
    }
    write!(rules, ", f{producer}, {ARITHMETIC}, {}", replay.guards).unwrap();
    let args = induction(
        out,
        &i.to_string(),
        family,
        lemma,
        "",
        &rules,
        replay.guards,
    );
    format!("exact induction_{i} x0{args}")
}
