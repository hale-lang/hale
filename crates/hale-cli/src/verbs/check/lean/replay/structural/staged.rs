//! Replay a producer by composing explicitly quantified continuation
//! lemmas. The cut is an arbitrary suffix, not an additional assumption
//! on the user's program. Only the strict child supplies the first lemma.
use super::*;
use hale_types::proof::structural::Staged;

fn binders(types: &[Sort], first: usize) -> (String, String) {
    let mut vars = String::new();
    let mut args = String::new();
    for (j, ty) in types.iter().enumerate() {
        let k = j + first;
        write!(vars, " (x{k} : {})", sort(*ty)).unwrap();
        write!(args, " x{k}").unwrap();
    }
    (vars, args)
}

pub(super) fn emit(
    out: &mut String,
    replay: &Replay<'_>,
    i: usize,
    family: usize,
    plan: &Staged,
) -> String {
    let f = &replay.program.functions[i];
    let n = f.inputs.len();
    let (vars, args) = binders(&f.inputs[1..], 1);
    let general = if args.is_empty() {
        String::new()
    } else {
        format!(" generalizing{args}")
    };
    let forall = if vars.is_empty() {
        String::new()
    } else {
        format!("∀{vars}, ")
    };
    let mut arms = String::new();
    let mut emitted = BTreeSet::new();
    let defs = replay.defs;
    let stage = replay.stage;
    for (tag, arm) in plan.arms.iter().enumerate() {
        let fields = &replay.program.families[family].variants[tag].1;
        let (params, pattern) = binders(fields, n);
        let (cont, mut call) = if let Some((child, reader)) = &arm.continuation {
            let a = n + fields.len();
            let b = a + 1;
            let input = sort(plan.intermediate);
            let result = sort(f.result);
            let read = term(reader);
            (
                format!(" (x{a} : {input}) (x{b} : {result}) (resume : {forall}{read} = x{b})"),
                format!(" ih{child}"),
            )
        } else {
            (String::new(), String::new())
        };
        write!(arms, "  | c{tag}{pattern}{call} => ").unwrap();
        for step in &arm.steps {
            let id = format!("stage_{i}_{}", step.lemma);
            let actual = match &step.arguments {
                Some(slots) => slots.iter().map(|k| format!(" x{k}")).collect::<String>(),
                None => pattern.clone(),
            };
            let next = match &step.actual {
                Some([a, b]) => format!(" ({id}{actual} {} {}{call})", term(a), term(b)),
                None => format!(" {id}{actual}"),
            };
            call = next;
            if !emitted.insert(step.lemma) {
                continue;
            }
            let lemma = &plan.lemmas[step.lemma];
            let mut branches = String::new();
            for (j, check) in lemma.guarded.iter().enumerate() {
                let name = format!("guarded_{id}_{j}");
                guarded::emit(out, &name, check);
                let xs = " _".repeat(check.slots.len());
                write!(branches, "\n  all_goals try exact {name}{xs}").unwrap();
            }
            let route = routes(out, &id, &lemma.bits, replay.guards);
            let left = term(&lemma.left);
            let right = term(&lemma.right);
            writeln!(
                out,
                "private theorem {id}{params}{cont}{vars} :\n    {left} = {right} := by
  skip{stage} <;> simp (config := {{ decide := true }}) only [{defs}, *] <;> try rfl{branches}{route}"
            ).unwrap();
        }
        writeln!(arms, "exact{call}{args}").unwrap();
    }
    let left = term(&plan.left);
    let right = term(&plan.right);
    writeln!(
        out,
        "theorem induction_{i} (x0 : D{family}){vars} : {left} = {right} := by
  induction x0{general} with
{arms}"
    )
    .unwrap();
    format!("exact induction_{i} x0{args}")
}
