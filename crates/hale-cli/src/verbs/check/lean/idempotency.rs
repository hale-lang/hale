//! Method evidence is indexed by resolved function, independently of
//! claims and their ordinal space. Emit the single step once. Lean
//! applies it twice, so a bug in the discovery engine's substitution
//! cannot make a false idempotence claim replay.
mod adapter;
mod call;
mod direct;
mod discovery;
pub(super) use discovery::Discovery;
pub(super) mod functional;
use super::replay;
use hale_model::{
    proof::{Method, Term},
    ApplicationModel,
};
use hale_types::proof::method::{repeated, Repetition};
use serde_json::json;
use std::fmt::Write;
mod lifecycle;
pub(super) mod prefix;
pub(super) mod partition;
mod projection;
mod storage;
mod view;

fn lists(row: &mut serde_json::Value, layout: &std::collections::BTreeMap<String, (usize, usize)>) {
    if !layout.is_empty() {
        row["lists"] = json!(layout.iter().map(|(path, (base, capacity))|
            json!({"path":path,"count_slot":base,"capacity":capacity,"inactive":0})
        ).collect::<Vec<_>>());
    }
}

fn tuple(n: usize, item: impl Fn(usize) -> String) -> String {
    let mut fields: Vec<_> = (0..n).map(item).collect();
    fields.push("()".into());
    format!("({})", fields.join(", "))
}

fn ty(n: usize) -> String {
    format!("{}Unit", "BitVec 64 × ".repeat(n))
}

fn inputs(proofs: &mut String, m: &Method) {
    let mut i = 0;
    for (name, n) in [("s", m.fields.len()), ("a", m.arguments.len())] {
        for k in 0..n {
            writeln!(proofs, "  let x{i} := {name}{}.1", ".2".repeat(k)).unwrap();
            i += 1;
        }
    }
}

fn step(proofs: &mut String, signature: &str, m: &Method) {
    let state = ty(m.fields.len());
    let args = ty(m.arguments.len());
    let (result, reply) = if m.reply_fields.is_some() {
        (
            ty(m.reply.len()),
            tuple(m.reply.len(), |i| replay::expr(&m.reply[i], None)),
        )
    } else {
        let value = m.reply.first().map_or_else(
            || "none".into(),
            |t| format!("some {}", replay::expr(t, None)),
        );
        ("Option (BitVec 64)".into(), value)
    };
    writeln!(
        proofs,
        "def {signature} (s : {state}) (a : {args}) : ({state}) × ({result}) :="
    )
    .unwrap();
    inputs(proofs, m);
    let fields = tuple(m.after.len(), |i| replay::expr(&m.after[i], None));
    writeln!(proofs, "  ({fields}, {reply})").unwrap();
}

pub(super) fn emit(
    model: &ApplicationModel,
    proofs: &mut String,
    derived: bool,
    linked_history: bool,
) -> (
    String,
    Option<String>,
    std::collections::BTreeSet<hale_model::FunctionId>,
) {
    let facts = &model.analyses.proof_bodies;
    let inferred = Discovery::collect(facts);
    let methods = facts.methods.iter().chain(&inferred.leaves);
    let any = methods.clone().any(|(_, m)| m.is_ok());
    let empty = facts.methods.is_empty() && inferred.leaves.is_empty();
    if any || facts.subjects.values().any(Result::is_ok) {
        call::emit(proofs, facts);
    }
    if linked_history
        || !empty
        || facts
            .subjects
            .values()
            .flatten()
            .any(|m| !m.rejections.is_empty())
    {
        proofs.push_str(include_str!(
            "../../../../../../lean/Verification/Immediate.lean"
        ));
    }
    // A linked method can explain a history without proving immediate
    // repetition. Include the shared semantics even for unmarked stores.
    if any || linked_history {
        storage::rules(proofs);
    }
    if empty {
        return (String::new(), None, Default::default());
    }
    let mut rows = Vec::new();
    let mut proven = std::collections::BTreeMap::new();
    for (fid, projection) in methods {
        let id = fid.index();
        let f = &model.entities.functions[id];
        let mut row = json!({
            "function":id, "owner":f.owner.map(|i| i.index()), "method":f.display,
            "theorem":null
        });
        match projection {
            Err(why) => {
                row["status"] = json!("assumed");
                row["reason"] = json!(why);
            }
            Ok(m) => {
                row["fields"] = json!(m.fields);
                lists(&mut row, &m.bounded);
                row["arguments"] = json!(m.arguments);
                if !m.rejections.is_empty() {
                    row["failure_theorem"] = json!(format!("failure_preserves_{id}"));
                    row["rejections"] =
                        json!(m.rejections.iter().map(|r| &r.variant).collect::<Vec<_>>());
                }
                if let Some(names) = &m.reply_fields {
                    row["reply_fields"] = json!(names);
                }
                let verdict = repeated(m);
                let abstracted = matches!(&verdict, Repetition::Proved { constants, .. } if !constants.is_empty());
                match verdict {
                    Repetition::Proved {
                        symbolic,
                        constants,
                    } => {
                        row["status"] = json!("proved");
                        row["theorem"] = json!(positive(proofs, id, &symbolic, &constants, true));
                        proven.insert(*fid, adapter::Storage::leaf(id, m));
                    }
                    Repetition::Refuted(xs) => {
                        let d = m.fields.len();
                        let state = tuple(d, |i| format!("({} : BitVec 64)", xs[i]));
                        let args = tuple(m.arguments.len(), |i| {
                            format!("({} : BitVec 64)", xs[d + i])
                        });
                        step(proofs, &update(id, m), m);
                        guard(proofs, id, m);
                        let name = format!("not_idempotent_{id}");
                        writeln!(
                            proofs,
                            "theorem {name} : ¬ HaleRetry.idempotent method_{id} := by"
                        )
                        .unwrap();
                        writeln!(proofs, "  intro h; exact (by decide +kernel : (method_{id} (method_{id} {state} {args}).1 {args}).1 ≠ (method_{id} {state} {args}).1) (h {state} {args})").unwrap();
                        row["status"] = json!("refuted");
                        row["theorem"] = json!(name);
                        row["counterexample"] = json!({"state":&xs[..d], "arguments":&xs[d..]});
                    }
                    Repetition::Unresolved(reason) => {
                        step(proofs, &update(id, m), m);
                        guard(proofs, id, m);
                        row["status"] = json!("unresolved");
                        row["reason"] = json!(reason);
                    }
                }
                row["projection_theorem"] = json!(projection::emit(proofs, id, m, abstracted));
                if let Some(storage) = proven.get(fid) {
                    storage.contract.emit(proofs, &mut row, id, None);
                }
            }
        }
        rows.push(row);
    }
    adapter::emit(
        model,
        proofs,
        &mut rows,
        derived,
        &mut proven,
        &inferred.calls,
    );
    let (discovered, markers): (Vec<_>, Vec<_>) = rows.into_iter().partition(|r| {
        r["function"]
            .as_u64()
            .is_some_and(|id| inferred.ids.contains(&(id as usize)))
    });
    let mut manifest = String::new();
    let mut summaries = Vec::new();
    for (key, title, rows) in [
        ("idempotency", "@idempotent methods", markers),
        (
            "inferred_repetition",
            "Inferred immediate repetition",
            discovered,
        ),
    ] {
        if rows.is_empty() {
            continue;
        }
        let count = |status: &str| {
            rows.iter()
                .filter(|r| r["source"] != "composition" && r["status"] == status)
                .count()
        };
        let mut summary = format!(
            "{title} — {} proved, {} refuted, {} assumed, {} unresolved",
            count("proved"),
            count("refuted"),
            count("assumed"),
            count("unresolved")
        );
        let mut calls = rows
            .iter()
            .filter(|r| r["source"] == "composition")
            .peekable();
        if calls.peek().is_some() {
            let (ok, open) = calls.fold((0, 0), |(ok, open), r| {
                if r["status"] == "proved" {
                    (ok + 1, open)
                } else {
                    (ok, open + 1)
                }
            });
            write!(
                summary,
                ". Composed callers — {ok} proved, {open} unresolved"
            )
            .unwrap();
        }
        summaries.push(summary);
        writeln!(manifest, "  \"{key}\": {},", json!(rows)).unwrap();
    }
    (
        manifest,
        Some(summaries.join(". ")),
        proven.into_keys().collect(),
    )
}

// A functional projection already defines its step. It can still
// use the same proof and constant abstraction as a newly emitted leaf.
fn positive(
    proofs: &mut String,
    id: usize,
    m: &Method,
    constants: &[Term],
    declare: bool,
) -> String {
    let name = format!("idempotent_{id}");
    let step_name = update(id, m);
    let proof = |step: &str| {
        if m.rejections.is_empty() {
            format!("intro s a; simp [{step}] <;> grind")
        } else {
            format!("apply HaleRetry.guarded_repeat; intro s a first second; simp [{step}, reject_{id}] at first second ⊢ <;> grind")
        }
    };
    let statement = format!("theorem {name} : HaleRetry.idempotent method_{id} :=");
    if constants.is_empty() {
        if declare {
            step(proofs, &step_name, m);
            guard(proofs, id, m);
        }
        writeln!(proofs, "{statement} by\n  {}", proof(&step_name)).unwrap();
    } else {
        let base = m.fields.len() + m.arguments.len();
        let vars = (base..base + constants.len())
            .map(|i| format!("x{i}"))
            .collect::<Vec<_>>()
            .join(" ");
        let values = constants
            .iter()
            .map(|t| replay::expr(t, None))
            .collect::<Vec<_>>()
            .join(" ");
        let helper = format!("step_{id}");
        step(proofs, &format!("{helper} ({vars} : BitVec 64)"), m);
        if declare {
            writeln!(proofs, "def {step_name} := {helper} {values}").unwrap();
            guard(proofs, id, m);
        }
        let mut parametric = format!("({helper} {vars})");
        if !m.rejections.is_empty() {
            parametric = format!("(HaleRetry.guarded reject_{id} {parametric})");
        }
        writeln!(
            proofs,
            "{statement}\n  (show ∀ {vars}, HaleRetry.idempotent {parametric} from by"
        )
        .unwrap();
        writeln!(proofs, "    intro {vars}; {}) {values}", proof(&helper)).unwrap();
    }
    name
}

fn update(id: usize, m: &Method) -> String {
    if m.rejections.is_empty() {
        format!("method_{id}")
    } else {
        format!("commit_{id}")
    }
}

// Emit the rejection law independently of the success proof search.
fn guard(proofs: &mut String, id: usize, m: &Method) {
    if m.rejections.is_empty() {
        return;
    }
    let state = ty(m.fields.len());
    let args = ty(m.arguments.len());
    writeln!(
        proofs,
        "def reject_{id} (s : {state}) (a : {args}) : Option String :="
    )
    .unwrap();
    inputs(proofs, m);
    for case in &m.rejections {
        let cond = replay::condition(&case.guard, None);
        let tag = super::lean_string(&case.variant);
        writeln!(proofs, "  if {cond} then some {tag} else").unwrap();
    }
    writeln!(proofs, "  none").unwrap();
    writeln!(
        proofs,
        "def method_{id} := HaleRetry.guarded reject_{id} commit_{id}"
    )
    .unwrap();
    let root = format!("failure_preserves_{id}");
    writeln!(
        proofs,
        "theorem {root} : HaleRetry.errorsPreserve method_{id} := HaleRetry.guarded_errors _ _"
    )
    .unwrap();
}
