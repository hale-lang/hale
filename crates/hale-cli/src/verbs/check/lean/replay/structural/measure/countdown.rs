//! Prove the exact repeated constructor when all payloads agree. More
//! general streams retain their reader-specific countdown proof. Both
//! arguments check the size bound on natural numbers.
use super::*;
use hale_model::proof::structural::Countdown;

fn arguments(args: &[Value]) -> String {
    args.iter().map(|v| format!(" {}", term(v))).collect()
}

fn push(cell: &Value, n: usize) -> String {
    let Value::Construct(t, _, _) = cell else {
        unreachable!()
    };
    format!("(fun x{n} : D{t} => {})", term(cell))
}

fn consume_one(h: usize) -> String {
    format!("have rev := Ne.symm next
    simp only [f{h}, ne_eq, next, rev, not_false_eq_true, not_true_eq_false, eq_self, ite_false, ite_true, BitVec.reduceEq, BitVec.add_sub_cancel]")
}

struct Replay<'a> {
    ir: &'a Program,
    target: usize,
    m: &'a Measure,
    repeated: bool,
}

impl Replay<'_> {
    fn relation(&self) -> &'static str {
        if self.repeated {
            "Builds"
        } else {
            "Advances"
        }
    }

    // Each step grows the sequence from its input toward the head.
    // The reader consumes the resulting prefix in the opposite order.
    fn proof(&self, v: &Value, action: &str) -> String {
        let relation = self.relation();
        let target = self.target;
        let (prior, next) = match v {
            Value::Slot(i) => return format!("(HaleIR.Structural.{relation}.stop {action} x{i})"),
            Value::Construct(t, tag, fields) => {
                let k = self.ir.families[*t].variants[*tag]
                    .1
                    .iter()
                    .position(|ty| *ty == Sort::Data(*t))
                    .expect("checked recursive field");
                let x = term(&fields[k]);
                let extra = if self.repeated {
                    String::new()
                } else {
                    format!(
                        " {} (by\n    intro k next\n    {})",
                        term(v),
                        consume_one(self.m.observer)
                    )
                };
                let proof = format!("(HaleIR.Structural.{relation}.single {action} {x}{extra})");
                (&fields[k], proof)
            }
            Value::Apply(i, args) => {
                let step = self
                    .m
                    .steps
                    .iter()
                    .find(|s| s.function == *i)
                    .expect("prior helper");
                let actual = arguments(args);
                (&args[step.input], format!("(prefix_{target}_{i}{actual})"))
            }
            _ => unreachable!("checked constructor path"),
        };
        if matches!(prior, Value::Slot(_)) {
            next
        } else {
            let prev = self.proof(prior, action);
            format!("(HaleIR.Structural.{relation}.chain {prev} {next})")
        }
    }
}

pub(super) fn emit(
    out: &mut String,
    ir: &Program,
    target: usize,
    reference: usize,
    m: &Measure,
    countdown: &Countdown,
    (extra, guards): (&str, &str),
) -> String {
    let repeat = countdown.repetition.as_ref();
    let p = Replay {
        ir,
        target,
        m,
        repeated: repeat.is_some(),
    };
    let relation = p.relation();
    let h = m.observer;
    for (j, (step, bound)) in m.steps.iter().zip(&countdown.bounds).enumerate() {
        let i = step.function;
        let f = &ir.functions[i];
        let (vars, args) = binders(&f.inputs);
        let base = step.input;
        let action = match repeat {
            Some(r) => push(&r.cells[j], f.inputs.len()),
            None => format!("(fun seq k => f{h} seq k{})", arguments(&step.parameters)),
        };
        let delta = term(&step.delta);
        let Ok(Equations::Return(body)) = &f.equations else {
            unreachable!()
        };
        writeln!(
            out,
            "private theorem prefix_{target}_{i}{vars} :
    HaleIR.Structural.{relation} {action} x{base} (f{i}{args}) {delta} {bound} := by
  simp only [f{i}]"
        )
        .unwrap();
        let branch = |v| {
            let proof = p.proof(v, &action);
            format!("simpa only [BitVec.reduceAdd, BitVec.add_zero, BitVec.zero_add, BitVec.reduceEq, ite_true, ite_false] using
    (HaleIR.Structural.{relation}.widen {proof} {bound} (by decide +kernel))")
        };
        if let Value::Branch(_, _, a, b) = body {
            writeln!(out, "  split\n  · {}\n  · {}", branch(a), branch(b)).unwrap();
        } else {
            writeln!(out, "  {}", branch(body)).unwrap();
        }
    }
    let Ok(Equations::Return(Value::Apply(_, xs))) = &ir.functions[target].equations else {
        unreachable!()
    };
    let Value::Apply(root, actual) = &xs[0] else {
        unreachable!()
    };
    let params = arguments(&xs[2..]);
    let (vars, args) = binders(&ir.functions[target].inputs);
    let builder = arguments(actual);
    let route = routes_with(
        out,
        &format!("prefix_count_{target}"),
        &m.laws,
        guards,
        "simpa [HaleIR.eval] using result",
    );
    let compare = if let Some((left, right)) = &countdown.factored {
        // First apply the shared-window equality, then use the
        // individual projection equations to restore the original tests.
        let middle = term(left);
        let requested = term(right);
        let tests = (1..m.laws.len())
            .map(|i| format!("↓route_prefix_count_{target}_{i}"))
            .collect::<Vec<_>>()
            .join(", ");
        let finish = if repeat.is_some() {
            "exact count".to_string()
        } else {
            format!("simp only [f{target}, count]")
        };
        format!(
            "have count : {middle} = {requested} := by
    simp only [↓route_prefix_count_{target}_0]
  simp only [{tests}] at count
  {finish}"
        )
    } else if repeat.is_none() {
        format!("simp only [f{target}]{route}")
    } else if route.is_empty() {
        "rfl".to_string()
    } else {
        route.trim().to_string()
    };
    let built = format!("(prefix_{target}_{root}{builder})");
    let proof = if let Some(r) = repeat {
        let cell = push(&r.result, ir.functions[target].inputs.len());
        let count = term(&xs[1]);
        writeln!(
            out,
            "theorem ordered_{target}{vars} :
    f{root}{builder} = Nat.repeat {cell} ({count}).toNat x0 := by
  refine HaleIR.Structural.Builds.complete {built} (by decide +kernel) ?_
  {compare}"
        )
        .unwrap();
        let step = consume_one(h);
        format!(
            "rw [f{target}, ordered_{target}{args}]
  refine HaleIR.Structural.Builds.consume {cell} (fun seq k => f{h} seq k{params}) x0 {count} ?_
  · intro seq k next
    {step}"
        )
    } else {
        format!("refine Eq.trans ?_ (HaleIR.Structural.Advances.complete {built} (by decide +kernel))\n  {compare}")
    };
    writeln!(
        out,
        "private theorem consume_{target}{vars} :
    f{target}{args} = f{h} x0 0#64{params} := by
  {proof}"
    )
    .unwrap();
    format!("refine Eq.trans (consume_{target}{args}) ?_
  cases x0 <;> simp only [f{h}, f{reference}{extra}, eq_self, ne_eq, not_true_eq_false, ite_true, ite_false, BitVec.reduceEq]")
}
