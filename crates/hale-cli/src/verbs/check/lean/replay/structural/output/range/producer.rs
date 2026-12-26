//! A producer may need more selected fields internally than its
//! consumer. Forget the extra fields by induction on the same value.
use super::*;
use crate::verbs::check::lean::structural_functions;
use hale_types::proof::structural::{range, spine};
use std::collections::BTreeSet;

fn implication(out: &mut String, p: &Proof<'_>, ns: &str, supply: &range::Transport) {
    let k = p.family;
    let target = &p.bytes.as_ref().unwrap().transport.as_ref().unwrap().fields[&k];
    let source = &supply.fields[&k];
    writeln!(out,"theorem supplies (x : D{k}) (h : selected_{k} x) : {ns}.selected_{k} x := by\n  induction x with").unwrap();
    for (tag, (_, types)) in p.program.families[k].variants.iter().enumerate() {
        write!(out, "  | c{tag}").unwrap();
        for j in 0..types.len() {
            write!(out, " x{j}").unwrap();
        }
        for (j, ty) in types.iter().enumerate() {
            if *ty == Sort::Data(k) {
                write!(out, " ih{j}").unwrap();
            }
        }
        let mut proof = String::from("True.intro");
        for &(_, j) in target.range((tag, 0)..=(tag, usize::MAX)).rev() {
            let pos = source.range((tag, 0)..(tag, j)).count();
            let mut field = format!("h{}.1", ".2".repeat(pos));
            if types[j] == Sort::Data(k) {
                field = format!("(ih{j} {field})");
            }
            proof = format!("(And.intro {field} {proof})");
        }
        writeln!(
            out,
            " =>\n    rw [selected_{k}] at h\n    rw [{ns}.selected_{k}]\n    exact {proof}"
        )
        .unwrap();
    }
}

pub(super) fn emit(out: &mut String, p: &Proof<'_>, ns: &str, tail: usize) {
    let order = structural_functions(p);
    let mut seen = BTreeSet::new();
    for (_, member, _) in &p.entries {
        for site in spine::reader_uses(p, *member, &order) {
            let Some(Value::Apply(i, _)) = site.arguments.first() else {
                continue;
            };
            if !seen.insert(*i) {
                continue;
            }
            let Some(batch) = range::producer(p, &order, *i) else {
                continue;
            };
            let inner = format!("{ns}.Prepared{i}");
            facts(out, p, &inner, tail, &batch);
            writeln!(out, "namespace {inner}\nopen HaleIR.Structural.Output").unwrap();
            let types = &p.program.functions[*i].inputs;
            let args = (0..types.len())
                .map(|j| format!(" x{j}"))
                .collect::<String>();
            let term = format!("(f{i}{args})");
            let k = p.family;
            let (predicate, via) = if k == p.capacity.as_ref().unwrap().result {
                (format!("Exact (words {term})"), "")
            } else {
                implication(out, p, ns, batch.transport.as_ref().unwrap());
                (format!("{ns}.selected_{k} {term}"), "supplies _ ")
            };
            writeln!(
                out,
                "theorem established{} : {predicate} := {via}(octets_{i}{args})\nend {inner}",
                binders(types)
            )
            .unwrap();
        }
    }
}
