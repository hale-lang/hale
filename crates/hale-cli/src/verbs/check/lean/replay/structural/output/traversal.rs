//! Prove the bound at each call in order, then transport it to
//! executions of every implementation by the original refinement.
use super::super::{measure, span, term, Proof, Value};
use hale_types::proof::structural::Traversal;
use std::fmt::Write;

fn args(xs: &[Value]) -> String {
    xs.iter().map(|x| format!(" {}", term(x))).collect()
}

// The proof must work for either outcome of every condition. No
// range facts about the operands are needed to justify a choice.
fn branch(out: &mut String, t: &Traversal<'_>, v: &Value, indent: &str) {
    match v {
        Value::Branch(_, _, a, b) => {
            writeln!(out, "{indent}refine withinChoice ?_ ?_").unwrap();
            for arm in [a, b] {
                branch(out, t, arm, indent);
            }
        }
        Value::Construct(_, tag, fields) => {
            if let Some(j) = t.tails[*tag] {
                let Value::Apply(_, next) = &fields[j] else {
                    unreachable!()
                };
                writeln!(
                    out,
                    "{indent}exact Nat.succ_le_succ (ih{})",
                    args(&next[1..])
                )
                .unwrap();
            } else {
                writeln!(out, "{indent}exact Nat.zero_le _").unwrap();
            }
        }
        Value::Apply(_, next) => {
            writeln!(
                out,
                "{indent}exact Nat.le_succ_of_le (ih{})",
                args(&next[1..])
            )
            .unwrap();
        }
        _ => unreachable!("checked traversal"),
    }
}

fn fields(first: usize, len: usize) -> String {
    (first..first + len).map(|i| format!(" x{i}")).collect()
}

pub(super) fn emit(out: &mut String, n: u32, p: &Proof<'_>, ns: &str, t: &Traversal<'_>) {
    let r = p.spec.1;
    let f = &p.program.functions[r];
    let last = t.stages.last().unwrap();
    let output = t.output;
    writeln!(out, "namespace {ns}").unwrap();
    span(out, p, last.input, &last.tails, "inputSpan");
    span(out, p, output, &t.tails, "span");
    writeln!(
        out,
        "private theorem withinChoice {{p : Prop}} [Decidable p] {{x y : D{output}}} {{n : Nat}}
    (a : span x ≤ n) (b : span y ≤ n) : span (if p then x else y) ≤ n := by
  split <;> assumption"
    )
    .unwrap();
    let mut composed = String::new();
    for (i, s) in t.stages.iter().enumerate().rev() {
        let w = s.function;
        let inputs = &p.program.functions[w].inputs;
        let (bind, names) = measure::binders(inputs);
        let count = if i + 1 == t.stages.len() {
            "inputSpan"
        } else {
            "span"
        };
        let general = if inputs.len() == 1 {
            String::new()
        } else {
            format!(" generalizing{}", fields(1, inputs.len() - 1))
        };
        writeln!(
            out,
            "private theorem traversal_{i}{bind} :
    span (f{w}{names}) ≤ {count} x0 := by
  induction x0{general} with"
        )
        .unwrap();
        for (tag, v) in s.arms.iter().enumerate() {
            let bind = fields(
                inputs.len(),
                p.program.families[s.input].variants[tag].1.len(),
            );
            let ih = if s.tails[tag].is_some() { " ih" } else { "" };
            writeln!(out, "  | c{tag}{bind}{ih} =>\n    rw [f{w}]").unwrap();
            branch(out, t, v, "    ");
        }
        let call = format!("(traversal_{i}{})", args(s.args));
        composed = if composed.is_empty() {
            call
        } else {
            format!("(Nat.le_trans {call} {composed})")
        };
    }

    let (bind, names) = measure::binders(&f.inputs);
    let (size, proof) = if let Some(h) = &t.prepared {
        let k = p.family;
        let mut proof = String::from("by\n  cases x0 with");
        writeln!(out, "def preparedSpan : D{k} → Nat").unwrap();
        for (tag, (_, types)) in p.program.families[k].variants.iter().enumerate() {
            let vars = fields(f.inputs.len(), types.len());
            let (rhs, step) = if tag == h.tag {
                (
                    format!("inputSpan (f{} x{})", h.producer, f.inputs.len() + h.field),
                    composed.as_str(),
                )
            } else {
                ("0".to_owned(), "Nat.le_refl 0")
            };
            writeln!(out, "  | .c{tag}{vars} => {rhs}").unwrap();
            write!(proof, "\n  | c{tag}{vars} => exact {step}").unwrap();
        }
        ("preparedSpan", proof)
    } else {
        ("inputSpan", composed)
    };
    let tuple = format!("({})", names.trim().replace(' ', ", "));
    let goal = format!("span (f{r}{names}) ≤ {size} x0");
    writeln!(
        out,
        "theorem traversalBound{bind} : {goal} := {proof}\nend {ns}"
    )
    .unwrap();
    let mut goals = vec![goal];
    let mut results = vec![format!("traversalBound{names}")];
    for (_, i, _) in &p.entries {
        goals.push(format!(
            "(∀ y, Runs source (.call (.r{i}{names})) y → span y ≤ {size} x0)"
        ));
        results.push(format!("(fun y run => Nat.le_trans (Nat.le_of_eq (congrArg span ((run.unique (run_{i}{names})).trans (returns_{i} {tuple} trivial)))) (traversalBound{names}))"));
    }
    writeln!(
        out,
        "open {ns} HaleIR.Structural in
theorem c_{n}_traversal_bound{bind} :
    {} :=\n  ⟨{}⟩",
        goals.join(" ∧\n    "),
        results.join(",\n    ")
    )
    .unwrap();
}
