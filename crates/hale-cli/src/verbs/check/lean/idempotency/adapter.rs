//! The caller theorem depends on the actual callee theorem, not on its
//! annotation or a second copy of its update. Arguments and replies are
//! evaluated as typed IR in the same order as the projected slots.
use super::ty;
use hale_model::{proof::Adapter, ApplicationModel};
use serde_json::{json, Value};
use std::{collections::BTreeMap, fmt::Write};

/// The outer frame of a child step remains the outer frame through
/// same-receiver adapters. Keep its type separate from the leaf state.
pub(super) struct Storage {
    fields: Vec<String>,
    bounded: BTreeMap<String, (usize, usize)>,
    outer: Vec<String>,
    composed: bool,
    pub(super) contract: super::storage::Contract,
}

impl Storage {
    pub(super) fn leaf(id: usize, m: &super::Method) -> Self {
        Self {
            fields: m.fields.clone(),
            bounded: m.bounded.clone(),
            outer: vec![],
            composed: false,
            contract: super::storage::Contract::new(id, m),
        }
    }
}

fn emit_step(out: &mut String, id: usize, a: &Adapter, derived: bool, nested: bool, framed: bool) {
    let target = a.target.index();
    let (bind, parent) = if a.child.is_some() {
        (format!(" (p : {})", ty(a.frame.len())), "p")
    } else {
        (String::new(), "()")
    };
    let bind = format!("{bind} (a : {})", ty(a.arguments.len()));
    writeln!(out, "def prepare_{id}{bind} := request_{id} {parent} a").unwrap();
    if a.fallback.is_some() {
        writeln!(out, "def reply_{id}{bind} := adapt_{id} {parent} a").unwrap();
    } else {
        writeln!(
            out,
            "def reply_{id}{bind} (r : Option (BitVec 64)) := r.map (resume_{id} {parent} a)"
        )
        .unwrap();
    }
    let (rule, respond) = if a.child.is_some() {
        ("throughChild", format!("(fun p => reply_{id} p a)"))
    } else {
        ("throughSelf", format!("(reply_{id} a)"))
    };
    let stable = if nested {
        format!("idempotent_{target}.1")
    } else {
        format!("idempotent_{target}")
    };
    let edges = if derived {
        "full.edges"
    } else {
        "adapterEdges"
    };
    writeln!(out, "def method_{id} := fun s a => HaleCore.Retry.{rule} prepare_{id} method_{target} {respond} s a").unwrap();
    let frame = if framed {
        format!(" ∧\n    HaleCore.Retry.frames method_{id}")
    } else {
        String::new()
    };
    let kept = if framed { ", fun _ _ => rfl" } else { "" };
    writeln!(out, "theorem idempotent_{id} : HaleRetry.idempotent method_{id} ∧\n    (⟨.calls, {id}, {target}, none⟩ : Edge) ∈ {edges}{frame} := by").unwrap();
    writeln!(out, "  refine ⟨?_, by decide +kernel{kept}⟩\n  intro s a\n  exact HaleCore.Retry.{rule}_repeat prepare_{id} {respond} {stable} s a").unwrap();
}

pub(super) fn emit(
    model: &ApplicationModel,
    proofs: &mut String,
    rows: &mut Vec<Value>,
    derived: bool,
    proven: &mut BTreeMap<hale_model::FunctionId, Storage>,
) -> String {
    let facts = &model.analyses.proof_bodies;
    if facts.adapters.is_empty() {
        return String::new();
    }
    if !derived {
        let edges = facts
            .adapters
            .iter()
            .filter_map(|(id, a)| {
                a.as_ref()
                    .ok()
                    .map(|a| format!("⟨.calls, {}, {}, none⟩", id.index(), a.target.index()))
            })
            .collect::<Vec<_>>();
        writeln!(
            proofs,
            "def adapterEdges : List Edge := [{}]",
            edges.join(", ")
        )
        .unwrap();
    }
    let mut count = 0;
    for (fid, projection) in &facts.adapters {
        let id = fid.index();
        let f = &model.entities.functions[id];
        let mut row = json!({"function":id,"owner":f.owner.map(|i|i.index()),"method":f.display,
            "source":"composition","theorem":null,"status":"unresolved"});
        match projection {
            Err(why) => row["reason"] = json!(why),
            Ok(a) => {
                let target = a.target.index();
                row["callee"] = json!(target);
                row["child"] = json!(a.child);
                row["frame"] = json!(a.frame);
                row["arguments"] = json!(a.arguments);
                row["reply_field"] = json!(a.result_field);
                if a.fallback.is_some() {
                    row["rejection_handler"] = json!(format!("adapt_{id}"));
                }
                if let Some(storage) = proven.get(&a.target) {
                    let mut fields = a.frame.clone();
                    fields.extend(storage.fields.iter().map(|f| match &a.child {
                        Some(name) => format!("{name}.{f}"),
                        None => f.clone(),
                    }));
                    let bounded = storage
                        .bounded
                        .iter()
                        .map(|(path, (base, cap))| {
                            let path = a
                                .child
                                .as_ref()
                                .map_or_else(|| path.clone(), |child| format!("{child}.{path}"));
                            (path, (base + a.frame.len(), *cap))
                        })
                        .collect();
                    super::lists(&mut row, &bounded);
                    let outer = if a.child.is_some() {
                        a.frame.clone()
                    } else {
                        storage.outer.clone()
                    };
                    emit_step(proofs, id, a, derived, storage.composed, !outer.is_empty());
                    storage.contract.emit(proofs, &mut row, id, Some(a));
                    row["preserved_fields"] = json!(outer);
                    row["status"] = json!("proved");
                    row["theorem"] = json!(format!("idempotent_{id}"));
                    row["fields"] = json!(fields);
                    row["edge_source"] = json!(if derived { "full" } else { "slice" });
                    proven.insert(
                        *fid,
                        Storage {
                            fields,
                            bounded,
                            outer,
                            composed: true,
                            contract: storage.contract.clone(),
                        },
                    );
                    count += 1;
                } else {
                    row["reason"] = json!("the selected callee has no repetition proof");
                }
            }
        }
        rows.push(row);
    }
    format!(
        ". Composed callers — {count} proved, {} unresolved",
        facts.adapters.len() - count
    )
}
