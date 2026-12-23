use super::{id, text, Result};
use hale_types::proof::deduction::{self, Form, Id, Step};
use serde_json::{json, Value};
use std::collections::BTreeMap;

// The same open syntax node can occur in different scopes. Intern an
// actual bound variable by its introducing context, not its printed name
// or de Bruijn distance. Keep opaque terms distinct across contexts.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord)]
enum Key {
    Variable(usize),
    Atom(usize),
    App(Id, Id),
    Scoped(usize, usize),
}

fn application(forms: &[Form], keys: &[Key], nodes: &Value, f: Id, x: Id) -> Form {
    let op = |i: usize| -> Option<&str> {
        let Key::Atom(n) = keys[i] else { return None };
        let parts = nodes[n]["components"].as_array()?;
        (parts.len() == 1).then(|| parts[0].as_str()).flatten()
    };
    if let Form::Apply(h, a) = forms[f] {
        match op(h) {
            Some("And") => return Form::And(a, x),
            Some("Or") => return Form::Or(a, x),
            Some("Iff") => return Form::Iff(a, x),
            _ => (),
        }
        if let Form::Apply(eq, _) = forms[h] {
            if op(eq) == Some("Eq") {
                return Form::Equal(h, a, x);
            }
        }
    }
    Form::Apply(f, x)
}

pub(super) fn propose(
    row: &Value,
    hyps: &[Option<usize>],
    goal: usize,
) -> Result<std::result::Result<Option<Step>, deduction::Exhausted>> {
    let nodes = &row["nodes"];
    let mut forms = vec![];
    let mut keys = vec![];
    let mut ids = BTreeMap::new();
    let mut uses: Vec<Id> = vec![];
    for occ in row["occurrences"].as_array().ok_or("missing occurrences")? {
        let expr = id(&occ["expr"])?;
        let ctx = id(&occ["context"])?;
        let node = &nodes[expr];
        let child = |i: usize| -> Result<Id> {
            uses.get(id(&occ["children"][i])?)
                .copied()
                .ok_or("missing operand".into())
        };
        let (key, form) = match text(node, "op")? {
            "bvar" => {
                let mut owner = ctx;
                for _ in 0..id(&node["index"])? {
                    let p = owner.checked_sub(1).ok_or("missing binder")?;
                    owner = id(&row["contexts"][p]["parent"])?;
                }
                if owner == 0 {
                    return Err("escaping variable".into());
                }
                (Key::Variable(owner), Form::Atom)
            }
            "app" => {
                let f = child(0)?;
                let x = child(1)?;
                (Key::App(f, x), application(&forms, &keys, nodes, f, x))
            }
            "const" | "sort" | "nat" | "str" | "literal" => {
                let shape = if node["components"] == json!(["True"]) {
                    Form::True
                } else if node["components"] == json!(["False"]) {
                    Form::False
                } else {
                    Form::Atom
                };
                (Key::Atom(expr), shape)
            }
            "forall" if occ["proof_binder"] == true => {
                (Key::Scoped(expr, ctx), Form::Implies(child(0)?, child(1)?))
            }
            _ => (Key::Scoped(expr, ctx), Form::Atom),
        };
        let i = if let Some(i) = ids.get(&key) {
            *i
        } else {
            let i = forms.len();
            ids.insert(key.clone(), i);
            keys.push(key);
            forms.push(form);
            i
        };
        uses.push(i);
    }
    let hypotheses = hyps.iter().map(|h| h.map(|i| uses[i])).collect::<Vec<_>>();
    Ok(deduction::discover(&forms, &hypotheses, uses[goal]))
}

pub(super) fn encode(step: &Step) -> Value {
    match step {
        Step::Local(i) => json!({"op":"hyp","slot":i}),
        Step::Projection(i, right) => json!({"op":"project","slot":i,"right":right}),
        Step::Absurd(i) => json!({"op":"absurd","slot":i}),
        Step::Truth => json!({"op":"truth"}),
        Step::Refl => json!({"op":"refl"}),
        Step::Chain(path) => json!({"op":"chain","path":path}),
        Step::Congruence(path) => json!({"op":"congr","path":path}),
        Step::Both(a, b) => json!({"op":"and","a":encode(a),"b":encode(b)}),
        Step::Equivalence(a, b) => json!({"op":"iff","a":encode(a),"b":encode(b)}),
        Step::Injection(right, p) => json!({"op":"or","right":right,"proof":encode(p)}),
        Step::Introduce(p) => json!({"op":"intro","proof":encode(p)}),
    }
}
