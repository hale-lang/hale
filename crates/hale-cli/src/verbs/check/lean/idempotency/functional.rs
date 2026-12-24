//! Check a normalized method observation by executing its original writes
//! or its direct call. The call theorem consumes the callee's projection
//! proof even when immediate repetition is refuted or unclaimed.
use super::{projection, step, tuple, ty};
use hale_model::{
    proof::{Adapter, Method, MethodSource},
    ApplicationModel, FunctionId,
};
use serde_json::{json, Value};
use std::{collections::BTreeSet, fmt::Write};

pub(super) fn slot(name: &str, i: usize) -> String {
    format!("{name}{}.1", ".2".repeat(i))
}

pub(super) struct Frame {
    pub parent: String,
    pub before: String,
    pub request: String,
    pub check: String,
}

pub(super) fn frame(id: usize, a: &Adapter, d: usize) -> Frame {
    let k = a.offset;
    let field = |i| slot("s", if i < k { i } else { i + d });
    let parent = tuple(a.frame.len(), field);
    let before = tuple(d, |i| slot("s", k + i));
    let request = format!("(request_{id} {parent} a)");
    let target = a.target.index();
    let frame = format!("Functional.method_{id}, request_{id}, resume_{id}, capture_{id}, HaleIR.runWrites, HaleIR.write, HaleIR.eval");
    let check = if a.fallback.is_some() {
        format!("simp only [Functional.method_{target}, HaleRetry.guarded]
  cases rejected : Functional.reject_{target} {before} {request}
  all_goals simp [{frame}, adapt_{id}, Functional.reject_{target}, Functional.commit_{target}] at rejected ⊢ <;> grind")
    } else {
        format!("first | rfl | simp [Functional.method_{target}, {frame}] <;> grind")
    };
    Frame {
        parent,
        before,
        request,
        check,
    }
}

fn call(out: &mut String, id: usize, m: &Method, a: &Adapter, callee: &Method, edges: &str) {
    let d = callee.fields.len();
    let k = a.offset;
    let target = a.target.index();
    let Frame {
        parent,
        before,
        request,
        check,
    } = frame(id, a, d);
    let after = tuple(m.fields.len(), |i| {
        if (k..k + d).contains(&i) {
            slot("o.1", i - k)
        } else {
            slot("s", i)
        }
    });
    let (read, result) = if a.fallback.is_some() {
        (format!("adapt_{id} {parent} a o.2"), "v".to_owned())
    } else {
        ("o.2".to_owned(), format!("(resume_{id} {parent} a v)"))
    };
    let (rt, reply) = if a.result_field.is_some() {
        (ty(1), format!("({result}, ())"))
    } else {
        ("Option (BitVec 64)".to_string(), format!("some {result}"))
    };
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
  let v ← {read}
  pure ({after}, {reply})

theorem method_behavior_{id} :
    HaleIR.ReturnsStep Functional.invoke_{id} Functional.method_{id} ∧
    (⟨.calls, {id}, {target}, none⟩ : Edge) ∈ {edges} := by
  refine ⟨?_, by decide +kernel⟩
  rintro ⟨s,a⟩ _
  change Functional.invoke_{id} s a = some (Functional.method_{id} s a)
  unfold Functional.invoke_{id}
  rw [HaleIR.ReturnsStep.at_call {law}]
  {check}"
    )
    .unwrap();
}

pub(in crate::verbs::check::lean) fn emit(
    model: &ApplicationModel,
    out: &mut String,
    derived: bool,
    caller_sites: &[(usize, usize)],
    stable: &BTreeSet<FunctionId>,
    summary: &mut Option<String>,
) -> (String, Vec<Value>, BTreeSet<usize>) {
    let mut local = BTreeSet::new();
    let facts = &model.analyses.proof_bodies;
    let methods = &facts.subjects;
    if !methods.values().any(Result::is_ok) {
        return Default::default();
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
    let mut views = super::view::Views::default();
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
            let mut row = json!({"function":id,"method":name,"canonical_method":model.entities.functions[id].name,
                "fields":m.fields,"arguments":m.arguments,
                "reply_fields":m.reply_fields,"theorem":format!("method_behavior_{id}")});
            super::lists(&mut row, &m.bounded);
            writeln!(out, "\nnamespace Functional").unwrap();
            step(out, &super::update(id, m), m);
            match &m.program {
                MethodSource::Frame(frame) => {
                    if !m.bounded.is_empty() {
                        row["instruction_count"] = json!(frame.writes.len());
                        row["list_writes"] = json!(frame.list_writes);
                    }
                    let execution = if m.rejections.is_empty() {
                        format!("execute_{id}")
                    } else {
                        row["rejections"] =
                            json!(m.rejections.iter().map(|r| &r.variant).collect::<Vec<_>>());
                        super::guard(out, id, m);
                        format!("(HaleRetry.guarded admission_{id} execute_{id})")
                    };
                    projection::emit(out, id, m, false);
                    writeln!(
                        out,
                        "def invoke_{id} s a := some ({execution} s a)
end Functional

theorem method_behavior_{id} :
    HaleIR.ReturnsStep Functional.invoke_{id} Functional.method_{id} := by
  rintro ⟨s,a⟩ _
  unfold Functional.invoke_{id}
  rw [Functional.method_projection_{id}]"
                    )
                    .unwrap();
                }
                MethodSource::Call(a) => {
                    writeln!(out, "end Functional").unwrap();
                    let callee = methods[&a.target].as_ref().expect("checked callee");
                    call(out, id, m, a, callee, edges);
                    row["callee"] = json!(a.target.index());
                    row["site"] = json!(a.site);
                    if a.fallback.is_some() {
                        row["rejection_handler"] = json!(format!("adapt_{id}"));
                    }
                    row["child"] = json!(a.child);
                    row["offset"] = json!(a.offset);
                    row["edge_source"] = Value::from(if derived { "full" } else { "slice" });
                }
            }
            if stable.contains(&fid) {
                views.emit(out, &mut row, fid, m);
            } else if matches!(m.program, MethodSource::Call(_)) {
                super::direct::emit(out, &mut row, id, m);
                if row["direct_repetition"]["status"] == "proved" {
                    local.insert(id);
                }
            }
            rows.push(row);
        }
    }
    let direct: Vec<_> = rows
        .iter()
        .filter_map(|r| r.get("direct_repetition"))
        .collect();
    if !direct.is_empty() {
        let count = |status: &str| direct.iter().filter(|r| r["status"] == status).count();
        let text = summary.get_or_insert_with(String::new);
        if !text.is_empty() {
            text.push_str(". ");
        }
        write!(
            text,
            "Direct caller checks — {} proved, {} refuted, {} unresolved",
            count("proved"),
            count("refuted"),
            count("unresolved")
        )
        .unwrap();
    }
    let lifecycle = if derived {
        super::lifecycle::emit(model, out, caller_sites, &rows)
    } else {
        Vec::new()
    };
    let mut extra = format!("  \"method_projections\": {},\n", json!(rows));
    if !lifecycle.is_empty() {
        writeln!(extra, "  \"lifecycle_pairs\": {},", json!(lifecycle)).unwrap();
    }
    (extra, lifecycle, local)
}
