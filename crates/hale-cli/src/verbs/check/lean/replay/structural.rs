//! Reify constructor equations as structural definitions. All object
//! names are generated from indices. Discovery supplies a lemma statement,
//! never an axiom, evaluator result or application-specific proof script.
use hale_model::proof::structural::{Equations, Op, Sort, Value};
use hale_types::proof::structural::Proof;
use std::{collections::BTreeSet, fmt::Write};

fn sort(s: Sort) -> String {
    match s {
        Sort::Word => "BitVec 64".into(),
        Sort::Data(i) => format!("D{i}"),
    }
}

fn term(v: &Value) -> String {
    let args = |xs: &[Value]| {
        xs.iter()
            .map(|x| format!(" {}", term(x)))
            .collect::<String>()
    };
    match v {
        Value::Slot(i) => format!("x{i}"),
        Value::Lit(x) => format!("({}#64)", *x as u64),
        Value::Binary(op, a, b) => {
            let sym = match op {
                Op::Add => "+",
                Op::Sub => "-",
                Op::Mul => "*",
            };
            format!("({} {sym} {})", term(a), term(b))
        }
        Value::Apply(i, xs) => format!("(f{i}{})", args(xs)),
        Value::Construct(t, k, xs) => format!("(D{t}.c{k}{})", args(xs)),
    }
}

pub(super) fn statement(out: &mut String, n: u32, p: &Proof<'_>) -> (String, String) {
    let ns = format!("HaleIR.Equations{n}");
    writeln!(out, "\nnamespace {ns}").unwrap();
    let mut sorts = BTreeSet::new();
    for &i in &p.order {
        let f = &p.program.functions[i];
        for t in f.inputs.iter().chain([&f.result]) {
            if let Sort::Data(k) = t {
                sorts.insert(*k);
            }
        }
    }
    for k in sorts {
        writeln!(out, "inductive D{k} where").unwrap();
        for (j, (_, fields)) in p.program.families[k].variants.iter().enumerate() {
            let args = fields
                .iter()
                .map(|t| format!("{} → ", sort(*t)))
                .collect::<String>();
            writeln!(out, "  | c{j} : {args}D{k}").unwrap();
        }
    }
    for &i in &p.order {
        let f = &p.program.functions[i];
        let result = sort(f.result);
        match f
            .equations
            .as_ref()
            .expect("validated constructor equations")
        {
            Equations::Return(v) => {
                let args = f
                    .inputs
                    .iter()
                    .enumerate()
                    .map(|(i, t)| format!(" (x{i} : {})", sort(*t)))
                    .collect::<String>();
                writeln!(out, "def f{i}{args} : {result} := {}", term(v)).unwrap();
            }
            Equations::Cases(rows) => {
                let Sort::Data(k) = f.inputs[0] else {
                    unreachable!()
                };
                let args = f
                    .inputs
                    .iter()
                    .map(|t| format!("{} → ", sort(*t)))
                    .collect::<String>();
                let tail = (1..f.inputs.len())
                    .map(|i| format!(", x{i}"))
                    .collect::<String>();
                writeln!(out, "def f{i} : {args}{result}").unwrap();
                for (j, body) in rows.iter().enumerate() {
                    let vars = (0..p.program.families[k].variants[j].1.len())
                        .map(|v| format!(" x{}", f.inputs.len() + v))
                        .collect::<String>();
                    writeln!(out, "  | .c{j}{vars}{tail} => {}", term(body)).unwrap();
                }
            }
        }
    }
    let defs = p
        .order
        .iter()
        .map(|i| format!("f{i}"))
        .collect::<Vec<_>>()
        .join(", ");
    let family = p.family;
    let (spec_id, reference) = p.spec;
    for (_, i, lemma) in &p.entries {
        let vars = lemma
            .params
            .iter()
            .enumerate()
            .map(|(i, (t, _))| format!(" (x{} : {})", i + 1, sort(*t)))
            .collect::<String>();
        let args = lemma
            .params
            .iter()
            .map(|(_, x)| format!(" {}", term(x)))
            .collect::<String>();
        let general = if lemma.params.is_empty() {
            String::new()
        } else {
            format!(
                " generalizing{}",
                (1..=lemma.params.len())
                    .map(|i| format!(" x{i}"))
                    .collect::<String>()
            )
        };
        let (left, right) = (term(&lemma.left), term(&lemma.right));
        let defs = format!("{defs}, BitVec.add_assoc, BitVec.add_zero, BitVec.zero_add, BitVec.mul_assoc, BitVec.mul_one, BitVec.one_mul");
        writeln!(
            out,
            "theorem induction_{i} (x0 : D{family}){vars} : {left} = {right} := by
  induction x0{general} <;> simp only [{defs}, *]
theorem returns_{i} : HaleIR.SameWord f{i} f{reference} := by
  intro x0 _
  simpa only [{defs}] using induction_{i} x0{args}"
        )
        .unwrap();
    }
    writeln!(out, "end {ns}\n").unwrap();
    let entries = p
        .entries
        .iter()
        .map(|(id, i, _)| format!("⟨{}, {ns}.f{i}⟩", id.index()))
        .collect::<Vec<_>>()
        .join(", ");
    let agree = p
        .entries
        .iter()
        .rev()
        .fold("trivial".to_string(), |rest, (_, i, _)| {
            format!("And.intro {ns}.returns_{i} ({rest})")
        });
    let goal = format!(
        "(@HaleIR.ReturnsLike {ns}.D{family} model {} ⟨{}, {ns}.f{reference}⟩ [{entries}])",
        p.group.index(),
        spec_id.index()
    );
    (
        goal,
        format!("⟨by decide +kernel, by decide +kernel, {agree}⟩"),
    )
}
