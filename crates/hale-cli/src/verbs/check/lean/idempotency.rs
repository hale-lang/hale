//! Method evidence is indexed by resolved function, independently of
//! claims and their ordinal space. Emit the single step once. Lean
//! applies it twice, so a bug in the discovery engine's substitution
//! cannot make a false idempotence claim replay.
mod adapter;
use super::replay;
use hale_model::{
    proof::{Method, Term},
    ApplicationModel,
};
use hale_types::proof::method::{repeated, Repetition};
use serde_json::json;
use std::fmt::Write;

fn tuple(n: usize, item: impl Fn(usize) -> String) -> String {
    let mut fields: Vec<_> = (0..n).map(item).collect();
    fields.push("()".into());
    format!("({})", fields.join(", "))
}

fn step(proofs: &mut String, signature: &str, m: &Method) {
    let ty = |n| format!("{}Unit", "BitVec 64 × ".repeat(n));
    let state = ty(m.fields.len());
    let args = ty(m.arguments.len());
    writeln!(
        proofs,
        "def {signature} (s : {state}) (a : {args}) : ({state}) × Option (BitVec 64) :="
    )
    .unwrap();
    let mut i = 0;
    for (name, n) in [("s", m.fields.len()), ("a", m.arguments.len())] {
        for k in 0..n {
            writeln!(proofs, "  let x{i} := {name}{}.1", ".2".repeat(k)).unwrap();
            i += 1;
        }
    }
    let fields = tuple(m.after.len(), |i| replay::expr(&m.after[i], None));
    let reply = m.reply.as_ref().map_or_else(
        || "none".into(),
        |t| format!("some {}", replay::expr(t, None)),
    );
    writeln!(proofs, "  ({fields}, {reply})").unwrap();
}

pub(super) fn emit(
    model: &ApplicationModel,
    proofs: &mut String,
    derived: bool,
) -> (String, Option<String>) {
    let methods = &model.analyses.proof_bodies.methods;
    if methods.is_empty() {
        return (String::new(), None);
    }
    proofs.push_str(include_str!(
        "../../../../../../lean/Verification/Immediate.lean"
    ));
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
                row["arguments"] = json!(m.arguments);
                match repeated(m) {
                    Repetition::Proved {
                        symbolic,
                        constants,
                    } => {
                        row["status"] = json!("proved");
                        row["theorem"] = json!(positive(proofs, id, &symbolic, &constants));
                        proven.insert(*fid, adapter::Storage::leaf(m));
                    }
                    Repetition::Refuted(xs) => {
                        let d = m.fields.len();
                        let state = tuple(d, |i| format!("({} : BitVec 64)", xs[i]));
                        let args = tuple(m.arguments.len(), |i| {
                            format!("({} : BitVec 64)", xs[d + i])
                        });
                        step(proofs, &format!("method_{id}"), m);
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
                        row["status"] = json!("unresolved");
                        row["reason"] = json!(reason);
                    }
                }
            }
        }
        rows.push(row);
    }
    let count = |status: &str| rows.iter().filter(|row| row["status"] == status).count();
    let mut summary = format!(
        "@idempotent methods — {} proved, {} refuted, {} assumed, {} unresolved",
        count("proved"),
        count("refuted"),
        count("assumed"),
        count("unresolved")
    );
    summary.push_str(&adapter::emit(model, proofs, &mut rows, derived, proven));
    (
        format!("  \"idempotency\": {},\n", json!(rows)),
        Some(summary),
    )
}

fn positive(proofs: &mut String, id: usize, m: &Method, constants: &[Term]) -> String {
    let name = format!("idempotent_{id}");
    if constants.is_empty() {
        step(proofs, &format!("method_{id}"), m);
        writeln!(
            proofs,
            "theorem {name} : HaleRetry.idempotent method_{id} := by"
        )
        .unwrap();
        writeln!(proofs, "  intro s a; simp [method_{id}] <;> grind").unwrap();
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
        writeln!(proofs, "def method_{id} := {helper} {values}").unwrap();
        writeln!(
            proofs,
            "theorem {name} : HaleRetry.idempotent method_{id} :="
        )
        .unwrap();
        writeln!(
            proofs,
            "  (show ∀ {vars}, HaleRetry.idempotent ({helper} {vars}) from by"
        )
        .unwrap();
        writeln!(
            proofs,
            "    intro {vars} s a; simp [{helper}] <;> grind) {values}"
        )
        .unwrap();
    }
    name
}
