//! Replay byte production with structural induction over the same
//! equations that implement the reference. All arithmetic is checked
//! before any conversion to a physical byte.
use super::super::{comparison, sort, term, Equations, Proof, Sort, Value};
use hale_types::proof::structural::range::{Bound, Domain, Step};
use std::fmt::Write;

fn predicate(domain: Domain, x: &str) -> String {
    match domain {
        Domain::Stream { .. } => format!("Exact (words {x})"),
        Domain::Word { exception: None } => format!("{x}.toNat < 256"),
        Domain::Word { exception: Some(k) } => {
            format!("{x}.toNat < 256 ∨ {x} = {}", super::super::literal(k))
        }
    }
}

fn helper(i: usize, args: &[Value], hypothesis: Option<usize>, premise: Option<String>) -> String {
    let mut s = match hypothesis {
        Some(k) => format!("(ih{k}"),
        None => format!("(octets_{i}"),
    };
    for a in args.iter().skip(usize::from(hypothesis.is_some())) {
        write!(s, " {}", term(a)).unwrap();
    }
    if let Some(h) = premise {
        write!(s, " {h}").unwrap();
    }
    s.push(')');
    s
}

fn bound(rule: &Bound, v: &Value) -> String {
    match rule {
        Bound::Head => "(headExact hx)".into(),
        Bound::Literal => "(by decide +kernel)".into(),
        Bound::MaskLeft => "(leftExact (by decide +kernel))".into(),
        Bound::MaskRight => "(rightExact (by decide +kernel))".into(),
        Bound::Helper(guard) => {
            let Value::Apply(i, args) = v else {
                unreachable!()
            };
            let use_proof = helper(*i, args, None, None);
            if let Some(g) = guard {
                let h = format!("_gate{}", g.depth);
                let h = if g.reversed {
                    format!("(Ne.symm {h})")
                } else {
                    h
                };
                format!("(Or.resolve_right {use_proof} {h})")
            } else {
                use_proof
            }
        }
    }
}

fn proof(step: &Step, v: &Value, tail: usize, domain: Domain, depth: usize) -> String {
    let sub = |s, x| proof(s, x, tail, domain, depth);
    match (step, v) {
        (Step::Byte(rule), _) => {
            let exact = bound(rule, v);
            if matches!(domain, Domain::Word { exception: Some(_) }) {
                format!("(Or.inl {exact})")
            } else {
                exact
            }
        }
        (Step::Exception, _) => "(Or.inr rfl)".into(),
        (Step::Terminal, _) => "nilExact".into(),
        (Step::Input, _) => "hx".into(),
        (Step::Tail, _) => "(tailExact hx)".into(),
        (Step::Emit(head, rest), Value::Construct(_, _, xs)) => {
            let head = bound(head, &xs[1 - tail]);
            format!("(consExact {head} {})", sub(rest, &xs[tail]))
        }
        (Step::Either(l, r), Value::Branch(op, test, x, y)) => {
            let cond = comparison(*op, &term(&test[0]), &term(&test[1]));
            let binder = match domain {
                Domain::Word { .. } => "(w : BitVec 64)",
                Domain::Stream { .. } => "w",
            };
            format!(
                "(branchExact (fun {binder} => {}) {cond} {} {} (fun _gate{depth} => {}) (fun _gate{depth} => {}))",
                predicate(domain,"w"),
                term(x),
                term(y),
                proof(l, x, tail, domain, depth+1),
                proof(r, y, tail, domain, depth+1)
            )
        }
        (
            Step::Call {
                hypothesis,
                premise,
            },
            Value::Apply(i, args),
        ) => helper(
            *i,
            args,
            *hypothesis,
            premise.as_ref().map(|h| sub(h, &args[0])),
        ),
        _ => unreachable!("checked emission step has its original source expression"),
    }
}

pub(super) fn emit(out: &mut String, p: &Proof<'_>, ns: &str, tail: usize, parent: &str) {
    let Some(summaries) = &p.bytes else { return };
    writeln!(out, "namespace {ns}\nopen HaleIR.Structural.Output").unwrap();
    for plan in summaries {
        let i = plan.function;
        let f = &p.program.functions[i];
        let n = f.inputs.len();
        let binders = f
            .inputs
            .iter()
            .enumerate()
            .map(|(j, t)| format!(" (x{j} : {})", sort(*t)))
            .collect::<String>();
        let args = (0..n).map(|j| format!(" x{j}")).collect::<String>();
        let requires_input = matches!(
            plan.domain,
            Domain::Stream {
                requires_input: true
            }
        );
        let goal = predicate(plan.domain, &format!("(f{i}{args})"));
        let premise = if requires_input {
            "Exact (words x0) → "
        } else {
            ""
        };
        let intro = if requires_input { "intro hx\n    " } else { "" };
        writeln!(out, "theorem octets_{i}{binders} : {premise}{goal} := by").unwrap();
        match f.equations.as_ref().expect("projected") {
            Equations::Return(v) => {
                if requires_input {
                    writeln!(out, "  intro hx").unwrap();
                }
                writeln!(
                    out,
                    "  exact {}",
                    proof(&plan.arms[0], v, tail, plan.domain, 0)
                )
                .unwrap();
            }
            Equations::Cases(rows) => {
                let Sort::Data(k) = f.inputs[0] else {
                    unreachable!()
                };
                let general = if n == 1 {
                    String::new()
                } else {
                    format!(
                        " generalizing{}",
                        (1..n).map(|j| format!(" x{j}")).collect::<String>()
                    )
                };
                writeln!(out, "  induction x0{general} with").unwrap();
                for (tag, v) in rows.iter().enumerate() {
                    let fields = &p.program.families[k].variants[tag].1;
                    let mut names = (n..n + fields.len())
                        .map(|j| format!(" x{j}"))
                        .collect::<String>();
                    for (j, t) in fields.iter().enumerate() {
                        if *t == Sort::Data(k) {
                            write!(names, " ih{}", n + j).unwrap();
                        }
                    }
                    writeln!(
                        out,
                        "  | c{tag}{names} =>\n    {intro}rw [f{i}]\n    exact {}",
                        proof(&plan.arms[tag], v, tail, plan.domain, 0)
                    )
                    .unwrap();
                }
            }
        }
    }
    writeln!(out, "end {ns}").unwrap();
    let spec = p.spec.1;
    let args = (0..p.program.functions[spec].inputs.len())
        .map(|j| format!(" x{j}"))
        .collect::<String>();
    let capacity = p.capacity.as_ref().unwrap().budget;
    let statement = |i| {
        format!("(∀{args}, HaleIR.Structural.Output.Ready source (.r{i}{args}) stream (f{spec}{args}) x{capacity}.toNat)")
    };
    let piece = |idx, suffix: &str| {
        format!(
            "fun{args} => ⟨{parent}_buffer{}{suffix}{args}, octets_{spec}{args}⟩",
            ".2".repeat(idx)
        )
    };
    let mut goal = statement(spec);
    let mut derivation = piece(p.entries.len(), "");
    for (idx, (_, i, _)) in p.entries.iter().enumerate().rev() {
        goal = format!("{} ∧\n  {goal}", statement(*i));
        derivation = format!("And.intro ({}) ({derivation})", piece(idx, ".1"));
    }
    writeln!(
        out,
        "open {ns} in\ntheorem {parent}_bytes :\n  {goal} :=\n  {derivation}"
    )
    .unwrap();
}
