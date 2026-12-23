//! Replay the fixed point as ordinary predicates and implications.
//! A consumer can assume exactly the fields proved by its callers.
use super::{bound, comparison, helper, sort, term, Proof, Sort, Value};
use hale_types::proof::structural::range::{Fact, Transport};
use std::fmt::Write;

fn predicate(output: usize, ty: Sort, x: &str) -> String {
    match ty {
        Sort::Word => format!("{x}.toNat < 256"),
        Sort::Data(k) if k == output => format!("Exact (words {x})"),
        Sort::Data(k) => format!("selected_{k} {x}"),
    }
}

fn assumptions(output: usize, types: &[Sort], inputs: &[usize]) -> (String, String) {
    let mut premises = String::new();
    let mut names = String::new();
    for &j in inputs {
        write!(
            premises,
            "{} → ",
            predicate(output, types[j], &format!("x{j}"))
        )
        .unwrap();
        write!(names, " h{j}").unwrap();
    }
    (premises, names)
}

struct Replay<'a> {
    p: &'a Proof<'a>,
    t: &'a Transport,
    output: usize,
    tail: usize,
}

impl Replay<'_> {
    fn prove(
        &self,
        arm: Option<(usize, usize)>,
        fact: &Fact,
        value: &Value,
        ty: Sort,
        depth: usize,
    ) -> String {
        let sub = |f: &Fact, v: &Value, t| self.prove(arm, f, v, t, depth);
        match (fact, value) {
            (Fact::Input(i), _) => format!("h{i}"),
            (Fact::Field(pos), _) => {
                let (k, tag) = arm.expect("field of matched input");
                if k == self.output {
                    if *pos == self.tail {
                        "(tailExact h0)".into()
                    } else {
                        "(headExact h0)".into()
                    }
                } else {
                    let index = self.t.fields[&k].range((tag, 0)..(tag, *pos)).count();
                    format!("h0{}.1", ".2".repeat(index))
                }
            }
            (Fact::Word(rule), _) => bound(rule, value),
            (Fact::Constructor(fields), Value::Construct(k, tag, xs)) => {
                let types = &self.p.program.families[*k].variants[*tag].1;
                let field = |(i, rule): &(usize, Fact)| sub(rule, &xs[*i], types[*i]);
                if *k == self.output {
                    if fields.is_empty() {
                        "nilExact".into()
                    } else {
                        format!(
                            "(consExact {} {})",
                            field(&fields[1 - self.tail]),
                            field(&fields[self.tail])
                        )
                    }
                } else {
                    fields
                        .iter()
                        .rev()
                        .fold("True.intro".into(), |proof, item| {
                            format!("(And.intro {} {proof})", field(item))
                        })
                }
            }
            (Fact::Either(a, b), Value::Branch(op, test, x, y)) => {
                let cond = comparison(*op, &term(&test[0]), &term(&test[1]));
                format!(
                    "(branchExact (fun (w : {}) => {}) {cond} {} {} (fun _gate{depth} => {}) (fun _gate{depth} => {}))",
                    sort(ty),
                    predicate(self.output,ty,"w"),
                    term(x),
                    term(y),
                    self.prove(arm,a,x,ty,depth+1),
                    self.prove(arm,b,y,ty,depth+1)
                )
            }
            (Fact::Call { child, premises }, Value::Apply(i, args)) => {
                let types = &self.p.program.functions[*i].inputs;
                let evidence = premises
                    .iter()
                    .map(|(j, f)| sub(f, &args[*j], types[*j]))
                    .collect::<Vec<_>>();
                helper(
                    *i,
                    args,
                    *child,
                    (!evidence.is_empty()).then(|| evidence.join(" ")),
                )
            }
            _ => unreachable!("transport step follows projected equation"),
        }
    }
}

pub(super) fn emit(
    out: &mut String,
    p: &Proof<'_>,
    t: &Transport,
    tail: usize,
) -> (String, String) {
    let output = p.capacity.as_ref().unwrap().result;
    let replay = Replay { p, t, output, tail };
    // The projection orders embedded families before their users.
    for (&k, fields) in &t.fields {
        if k == output {
            continue;
        }
        writeln!(out, "def selected_{k} : D{k} → Prop").unwrap();
        for (tag, (_, types)) in p.program.families[k].variants.iter().enumerate() {
            write!(out, "  | .c{tag}").unwrap();
            for j in 0..types.len() {
                if fields.contains(&(tag, j)) {
                    write!(out, " w{j}").unwrap();
                } else {
                    out.push_str(" _");
                }
            }
            out.push_str(" => ");
            for &(_, j) in fields.range((tag, 0)..=(tag, usize::MAX)) {
                write!(out, "{} ∧ ", predicate(output, types[j], &format!("w{j}"))).unwrap();
            }
            out.push_str("True\n");
        }
    }
    for transfer in &t.functions {
        let i = transfer.function;
        let f = &p.program.functions[i];
        let (premises, names) = assumptions(output, &f.inputs, &transfer.inputs);
        let unfold =
            transfer.inputs.contains(&0) && matches!(f.inputs[0],Sort::Data(k) if k!=output);
        super::induction(
            out,
            p,
            i,
            super::Inputs {
                premises: &premises,
                names: &names,
                unfold,
            },
            |x| predicate(output, f.result, x),
            |arm, value| {
                replay.prove(
                    arm,
                    &transfer.arms[arm.map_or(0, |(_, tag)| tag)],
                    value,
                    f.result,
                    0,
                )
            },
        );
    }
    assumptions(output, &p.program.functions[p.spec.1].inputs, &t.inputs)
}
