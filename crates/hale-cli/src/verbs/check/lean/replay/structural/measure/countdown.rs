//! Thread an arbitrary residual through straight-line constructor
//! builders. Only the reader equations and earlier helper theorems can
//! establish the transfer. The bound is checked on natural numbers.
use super::*;

fn arguments(args: &[Value]) -> String {
    args.iter().map(|v| format!(" {}", term(v))).collect()
}

struct Replay<'a> {
    ir: &'a Program,
    target: usize,
    m: &'a Measure,
}

impl Replay<'_> {
    // Each step grows the sequence from its input toward the head.
    // The reader consumes the resulting prefix in the opposite order.
    fn proof(&self, v: &Value, read: &str) -> String {
        let h = self.m.observer;
        let target = self.target;
        let (prior, next) = match v {
            Value::Slot(i) => return format!("(HaleIR.Structural.Advances.stop {read} x{i})"),
            Value::Construct(t, tag, fields) => {
                let k = self.ir.families[*t].variants[*tag]
                    .1
                    .iter()
                    .position(|ty| *ty == Sort::Data(*t))
                    .expect("checked recursive field");
                let x = term(&fields[k]);
                let y = term(v);
                let proof = format!("(HaleIR.Structural.Advances.single {read} {x} {y} (by
    intro k next
    have rev := Ne.symm next
    simp only [f{h}, ne_eq, next, rev, not_false_eq_true, not_true_eq_false, eq_self, ite_false, ite_true, BitVec.reduceEq, BitVec.add_sub_cancel]))");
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
            let prev = self.proof(prior, read);
            format!("(HaleIR.Structural.Advances.chain {prev} {next})")
        }
    }
}

pub(super) fn emit(
    out: &mut String,
    ir: &Program,
    target: usize,
    reference: usize,
    m: &Measure,
    countdown: &hale_types::proof::structural::Countdown,
    (extra, guards): (&str, &str),
) -> String {
    let p = Replay { ir, target, m };
    let h = m.observer;
    for (step, bound) in m.steps.iter().zip(&countdown.bounds) {
        let i = step.function;
        let f = &ir.functions[i];
        let (vars, args) = binders(&f.inputs);
        let base = step.input;
        let read = format!("(fun seq k => f{h} seq k{})", arguments(&step.parameters));
        let delta = term(&step.delta);
        let Ok(Equations::Return(body)) = &f.equations else {
            unreachable!()
        };
        writeln!(
            out,
            "private theorem prefix_{target}_{i}{vars} :
    HaleIR.Structural.Advances {read} x{base} (f{i}{args}) {delta} {bound} := by
  simp only [f{i}]"
        )
        .unwrap();
        let branch = |v| {
            let proof = p.proof(v, &read);
            format!("simpa only [BitVec.reduceAdd, BitVec.add_zero, BitVec.zero_add, BitVec.reduceEq, ite_true, ite_false] using
    (HaleIR.Structural.Advances.widen {proof} {bound} (by decide +kernel))")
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
        format!(
            "have count : {middle} = {requested} := by
    simp only [↓route_prefix_count_{target}_0]
  simp only [{tests}] at count
  simp only [f{target}, count]"
        )
    } else {
        format!("simp only [f{target}]{route}")
    };
    writeln!(out,"private theorem consume_{target}{vars} :
    f{target}{args} = f{h} x0 0#64{params} := by
  refine Eq.trans ?_ (HaleIR.Structural.Advances.complete (prefix_{target}_{root}{builder}) (by decide +kernel))
  {compare}").unwrap();
    format!("refine Eq.trans (consume_{target}{args}) ?_
  cases x0 <;> simp only [f{h}, f{reference}{extra}, eq_self, ne_eq, not_true_eq_false, ite_true, ite_false, BitVec.reduceEq]")
}
