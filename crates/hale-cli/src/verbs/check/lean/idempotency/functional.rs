//! Check a normalized method observation by executing its original writes
//! or its direct call. The call theorem consumes the callee's projection
//! proof even when immediate repetition is refuted or unclaimed.
use super::{adapter::value, projection, step, tuple, ty};
use hale_model::{
    proof::{Adapter, Method, MethodSource},
    ApplicationModel, FunctionId,
};
use serde_json::{json, Value};
use std::{collections::BTreeSet, fmt::Write};

fn slot(name: &str, i: usize) -> String {
    format!("{name}{}.1", ".2".repeat(i))
}

fn call(out: &mut String, id: usize, m: &Method, a: &Adapter, callee: &Method, edges: &str) {
    let d = callee.fields.len();
    let k = a.offset;
    let field = |i| slot("s", if i < k { i } else { i + d });
    let mut env: Vec<_> = (0..a.frame.len()).map(field).collect();
    env.extend((0..a.arguments.len()).map(|i| slot("a", i)));
    let before = tuple(d, |i| slot("s", k + i));
    let request = tuple(a.prepare.len(), |i| value(&a.prepare[i], &env));
    let after = tuple(m.fields.len(), |i| {
        if (k..k + d).contains(&i) {
            slot("o.1", i - k)
        } else {
            slot("s", i)
        }
    });
    env.push("v".to_owned());
    let result = value(&a.response, &env);
    let (rt, reply) = if a.result_field.is_some() {
        (ty(1), format!("({result}, ())"))
    } else {
        ("Option (BitVec 64)".to_string(), format!("some {result}"))
    };
    let target = a.target.index();
    let s = ty(m.fields.len());
    let args = ty(m.arguments.len());
    let law = if matches!(callee.program, MethodSource::Call(_)) {
        format!("method_behavior_{target}.1")
    } else {
        format!("method_behavior_{target}")
    };
    writeln!(
        out,
        "def Functional.invoke_{id} (s : {s}) (a : {args}) : Option (({s}) × ({rt})) := do
  let o ← Functional.invoke_{target} {before} {request}
  let v ← o.2
  pure ({after}, {reply})

theorem method_behavior_{id} :
    HaleIR.ReturnsStep Functional.invoke_{id} Functional.method_{id} ∧
    (⟨.calls, {id}, {target}, none⟩ : Edge) ∈ {edges} := by
  refine ⟨?_, by decide +kernel⟩
  rintro ⟨s,a⟩ _
  change Functional.invoke_{id} s a = some (Functional.method_{id} s a)
  unfold Functional.invoke_{id}
  rw [HaleIR.ReturnsStep.at_call {law}]
  first | rfl | simp [Functional.method_{target}, Functional.method_{id}, HaleIR.eval] <;> grind"
    )
    .unwrap();
}

pub(in crate::verbs::check::lean) fn emit(
    model: &ApplicationModel,
    out: &mut String,
    derived: bool,
) -> String {
    let facts = &model.analyses.proof_bodies;
    let methods = &facts.subjects;
    if !methods.values().any(Result::is_ok) {
        return String::new();
    }
    if !facts.methods.values().any(Result::is_ok) {
        out.push_str(include_str!(
            "../../../../../../../lean/Verification/Writes.lean"
        ));
    }
    let edges = if derived {
        "full.edges"
    } else {
        let es: Vec<_> = methods
            .iter()
            .filter_map(|(fid, m)| {
                let MethodSource::Call(a) = &m.as_ref().ok()?.program else {
                    return None;
                };
                Some(format!(
                    "⟨.calls, {}, {}, none⟩",
                    fid.index(),
                    a.target.index()
                ))
            })
            .collect();
        writeln!(
            out,
            "\ndef functionalEdges : List Edge := [{}]",
            es.join(", ")
        )
        .unwrap();
        "functionalEdges"
    };
    let mut done = BTreeSet::<FunctionId>::new();
    let mut rows = Vec::new();
    // Only successful acyclic projections enter this table.
    for &root in methods.keys() {
        let mut chain = Vec::new();
        let mut fid = root;
        while !done.contains(&fid) {
            let Some(Ok(m)) = methods.get(&fid) else {
                break;
            };
            chain.push((fid, m));
            let MethodSource::Call(a) = &m.program else {
                break;
            };
            fid = a.target;
        }
        for (fid, m) in chain.into_iter().rev() {
            let id = fid.index();
            done.insert(fid);
            let name = &model.entities.functions[id].display;
            let mut row = json!({"function":id,"method":name,"fields":m.fields,"arguments":m.arguments,
                "reply_fields":m.reply_fields,"theorem":format!("method_behavior_{id}")});
            writeln!(out, "\nnamespace Functional").unwrap();
            step(out, &format!("method_{id}"), m);
            match &m.program {
                MethodSource::Frame(_) => {
                    projection::emit(out, id, m, false);
                    writeln!(
                        out,
                        "def invoke_{id} s a := some (execute_{id} s a)
end Functional

theorem method_behavior_{id} :
    HaleIR.ReturnsStep Functional.invoke_{id} Functional.method_{id} := by
  rintro ⟨s,a⟩ _
  change some (Functional.execute_{id} s a) = some (Functional.method_{id} s a)
  rw [Functional.method_projection_{id}]"
                    )
                    .unwrap();
                }
                MethodSource::Call(a) => {
                    writeln!(out, "end Functional").unwrap();
                    let callee = methods[&a.target].as_ref().expect("checked callee");
                    call(out, id, m, a, callee, edges);
                    row["callee"] = json!(a.target.index());
                    row["child"] = json!(a.child);
                    row["offset"] = json!(a.offset);
                    row["edge_source"] = Value::from(if derived { "full" } else { "slice" });
                }
            }
            rows.push(row);
        }
    }
    format!("  \"method_projections\": {},\n", json!(rows))
}
