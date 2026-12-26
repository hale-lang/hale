//! Prove the measured payload bound on every return, even for short or
//! invalid inputs. An empty payload still incurs the entire framing cost.
mod slice;

use super::super::{sort, span, term, Equations, Proof, Value};
use hale_types::proof::structural::{Payload, PayloadProof};
use std::fmt::Write;

fn parameters(p: &Proof<'_>, i: usize) -> (String, String, String) {
    let inputs = &p.program.functions[i].inputs;
    let bind = inputs
        .iter()
        .enumerate()
        .map(|(j, &ty)| format!(" (x{j} : {})", sort(ty)))
        .collect();
    let rest = (1..inputs.len())
        .map(|j| format!(" x{j}"))
        .collect::<String>();
    let general = if rest.is_empty() {
        String::new()
    } else {
        format!(" generalizing{rest}")
    };
    (bind, rest, general)
}
fn arguments(args: &[Value]) -> String {
    args.iter()
        .skip(1)
        .map(|v| format!(" {}", term(v)))
        .collect()
}
fn fields(start: usize, n: usize) -> String {
    (start..start + n).map(|i| format!(" x{i}")).collect()
}

// Each leaf was checked on open fields. Lean reconstructs the branch
// condition from the actual equation, including its word semantics.
fn branches(v: &Value, rule: &str, leaf: &impl Fn(&Value) -> String) -> String {
    match v {
        Value::Branch(_, _, yes, no) => format!(
            "({rule} {} {})",
            branches(yes, rule, leaf),
            branches(no, rule, leaf)
        ),
        _ => leaf(v),
    }
}

fn parser(
    out: &mut String,
    p: &Proof<'_>,
    m: &Payload,
    fold: usize,
    advance: usize,
    delay: usize,
    steps: &[Value],
) {
    let k = p.family;
    let result = m.output;
    let tag = m.tails.iter().position(Option::is_some).unwrap();
    let end = 1 - tag;
    let child = m.tails[tag].unwrap();
    let overhead = delay + 1;
    writeln!(
        out,
        "def occupied (n : Nat) (r : D{result}) : Nat :=
  match payload r with
  | none => 0
  | some xs => inputSpan xs + n
theorem branchCost {{n room : Nat}} {{c : Prop}} [Decidable c] {{a b : D{result}}}
    (ha : occupied n a ≤ room) (hb : occupied n b ≤ room) :
    occupied n (if c then a else b) ≤ room := by split <;> assumption
theorem consume {{n room : Nat}} {{r : D{result}}} (h : occupied n r ≤ room) :
    occupied (n+1) r ≤ room+1 := by
  unfold occupied at *
  cases e : payload r <;> simp only [e] at * <;> omega"
    )
    .unwrap();
    let fs = &p.program.functions;
    let (bind, rest, _) = parameters(p, advance);
    let count = fs[advance].inputs.len();
    writeln!(
        out,
        "theorem stepCost{bind} :
    occupied {delay} (f{advance} x0{rest}) ≤ max {delay} (occupied {delay} x0 + 1) := by
  cases x0 with"
    )
    .unwrap();
    for (t, v) in steps.iter().enumerate() {
        let names = fields(count, p.program.families[result].variants[t].1.len());
        let expr = branches(v, "branchCost", &|v| match v {
            Value::Construct(_, i, _) if *i != m.tag => "(Nat.zero_le _)".into(),
            Value::Construct(_, _, xs) if matches!(&xs[m.field],Value::Construct(_,j,_) if *j==end) => {
                "(Nat.le_max_left _ _)".into()
            }
            _ => "(Nat.le_max_right _ _)".into(),
        });
        writeln!(out, "  | c{t}{names} => exact {expr}").unwrap();
    }
    let (bind, rest, general) = parameters(p, fold);
    writeln!(
        out,
        "theorem beforePayload{bind} (h : inputSpan x0 < {delay}) :
    occupied {delay} (f{fold} x0{rest}) = 0 := by"
    )
    .unwrap();
    for i in 0..delay {
        let pad = "  ".repeat(i + 1);
        let name = if i == 0 {
            "x0".to_owned()
        } else {
            format!("tail{i}")
        };
        let mut pattern = ["_".to_owned(), "_".to_owned()];
        pattern[child] = format!("tail{}", i + 1);
        writeln!(
            out,
            "{pad}cases {name} with\n{pad}| c{end} => rfl\n{pad}| c{tag} {} =>",
            pattern.join(" ")
        )
        .unwrap();
    }
    writeln!(
        out,
        "{}simp only [inputSpan] at h\n{}omega",
        "  ".repeat(delay + 1),
        "  ".repeat(delay + 1)
    )
    .unwrap();
    let Equations::Cases(arms) = fs[fold].equations.as_ref().unwrap() else {
        unreachable!()
    };
    let Value::Apply(_, step) = &arms[tag] else {
        unreachable!()
    };
    let Value::Apply(_, recursive) = &step[0] else {
        unreachable!()
    };
    let args = arguments(recursive);
    let step_args = arguments(step);
    let base = fs[fold].inputs.len();
    let names = fields(base, 2);
    let tail = base + child;
    writeln!(
        out,
        "theorem foldCost{bind} :
    occupied {delay} (f{fold} x0{rest}) ≤ inputSpan x0 := by
  induction x0{general} with
  | c{end} => exact Nat.zero_le _
  | c{tag}{names} ih =>
    rcases Nat.lt_or_ge (inputSpan x{tail} + 1) {delay} with h | h
    · rw [beforePayload (D{k}.c{tag}{names}){rest} h]
      exact Nat.zero_le _
    · exact Nat.le_trans (stepCost (f{fold} x{tail}{args}){step_args})
        (Nat.max_le_of_le_of_le h (Nat.succ_le_succ (ih{args})))"
    )
    .unwrap();

    let reference = p.spec.1;
    let (bind, rest, general) = parameters(p, reference);
    let names = fields(fs[reference].inputs.len(), 2);
    let Equations::Cases(arms) = fs[reference].equations.as_ref().unwrap() else {
        unreachable!()
    };
    let expr = branches(&arms[tag], "branchCost", &|v| match v {
        Value::Apply(i, args) if *i == fold => {
            format!("(consume (foldCost {}{}))", term(&args[0]), arguments(args))
        }
        Value::Apply(_, args) => format!("(Nat.le_succ_of_le (ih{}))", arguments(args)),
        _ => "(Nat.zero_le _)".into(),
    });
    writeln!(
        out,
        "theorem parseCost{bind} :
    occupied {overhead} (f{reference} x0{rest}) ≤ inputSpan x0 := by
  induction x0{general} with
  | c{end} => exact Nat.zero_le _
  | c{tag}{names} ih => exact {expr}
theorem payloadBound{bind} (ys : D{k}) (h : payload (f{reference} x0{rest}) = some ys) :
    inputSpan ys + {overhead} ≤ inputSpan x0 := by
  have measured := parseCost x0{rest}
  simp only [occupied,h] at measured
  exact measured"
    )
    .unwrap();
}

pub(super) fn emit(out: &mut String, n: u32, p: &Proof<'_>, ns: &str, m: &Payload) {
    let k = p.family;
    let r = p.spec.1;
    let (bind, rest, _) = parameters(p, r);
    writeln!(out, "namespace {ns}").unwrap();
    span(out, p, k, &m.tails, "inputSpan");
    writeln!(out, "def payload : D{} → Option D{k}", m.output).unwrap();
    for (t, (_, types)) in p.program.families[m.output].variants.iter().enumerate() {
        let names = (0..types.len())
            .map(|j| {
                if (t, j) == (m.tag, m.field) {
                    " xs"
                } else {
                    " _"
                }
            })
            .collect::<String>();
        let value = if t == m.tag { "some xs" } else { "none" };
        writeln!(out, "  | .c{t}{names} => {value}").unwrap();
    }
    match &m.proof {
        PayloadProof::Identity => writeln!(
            out,
            "theorem payloadBound{bind} : payload (f{r} x0{rest}) = some x0 := rfl"
        )
        .unwrap(),
        PayloadProof::Parse {
            fold,
            advance,
            delay,
            steps,
            ..
        } => parser(out, p, m, *fold, *advance, *delay, steps),
    }
    let cond = |v: &str| match m.proof {
        PayloadProof::Identity => format!("payload {v} = some x0"),
        PayloadProof::Parse { delay, .. } => format!(
            "∀ ys, payload {v} = some ys → inputSpan ys + {} ≤ inputSpan x0",
            delay + 1
        ),
    };
    writeln!(out, "end {ns}").unwrap();
    transfer(out, n, p, ns, "size", "payloadBound", cond);
    slice::emit(out, n, p, ns, m);
}

fn transfer(
    out: &mut String,
    n: u32,
    p: &Proof<'_>,
    ns: &str,
    suffix: &str,
    lemma: &str,
    cond: impl Fn(&str) -> String,
) {
    let r = p.spec.1;
    let (bind, rest, _) = parameters(p, r);
    let mut goals = vec![cond(&format!("(f{r} x0{rest})"))];
    let mut proofs = vec![format!("{lemma} x0{rest}")];
    let tuple = format!("x0{rest}").replace(" ", ", ");
    for &(_, i, _) in &p.entries {
        goals.push(format!(
            "(∀ y, Runs source (.call (.r{i} x0{rest})) y → {})",
            cond("y")
        ));
        proofs.push(format!("(fun y run => by rw [(run.unique (run_{i} x0{rest})).trans (returns_{i} ({tuple}) trivial)]; exact {lemma} x0{rest})"));
    }
    writeln!(
        out,
        "open {ns} HaleIR.Structural in
theorem c_{n}_payload_{suffix}{bind} :
    ({}) := by
  exact ⟨{}⟩",
        goals
            .iter()
            .map(|g| format!("({g})"))
            .collect::<Vec<_>>()
            .join(" ∧\n    "),
        proofs.join(",\n    ")
    )
    .unwrap();
}
