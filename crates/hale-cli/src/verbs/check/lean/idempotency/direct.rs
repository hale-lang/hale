//! A non-idempotent operation can still be stable on every request
//! prepared by a particular caller. Check the projected caller itself
//! when a proof through the unrestricted operation is unavailable.
use super::{positive, repeated, tuple, Method, Repetition};
use serde_json::{json, Value};
use std::fmt::Write;

pub(super) fn emit(out: &mut String, row: &mut Value, id: usize, m: &Method) {
    let behavior = format!("(HaleIR.ReturnsStep.at_call method_behavior_{id}.1)");
    row["direct_repetition"] = match repeated(m) {
        Repetition::Proved {
            symbolic,
            constants,
        } => {
            writeln!(out, "namespace Functional").unwrap();
            let law = positive(out, id, &symbolic, &constants, false);
            let name = format!("invocations_{id}");
            writeln!(
                out,
                "end Functional
theorem {name} : HaleCore.Retry.Invocations Functional.invoke_{id} Functional.method_{id} :=
  HaleCore.Retry.invocations {behavior} Functional.{law}
{}",
                super::view::lost_retry(id, &behavior, &format!("Functional.{law}"))
            )
            .unwrap();
            json!({"status":"proved", "theorem":name, "lost_retry":format!("lost_retry_{id}")})
        }
        Repetition::Refuted(xs) => {
            let d = m.fields.len();
            let state = tuple(d, |i| format!("({} : BitVec 64)", xs[i]));
            let args = tuple(m.arguments.len(), |i| {
                format!("({} : BitVec 64)", xs[d + i])
            });
            let name = format!("retry_witness_{id}");
            writeln!(
                out,
                "theorem {name} : HaleCore.Retry.ChangesOnRetry Functional.invoke_{id} {state} {args} :=
  HaleCore.Retry.changesOnRetry {behavior} {state} {args} (by decide +kernel)"
            ).unwrap();
            json!({"status":"refuted", "theorem":name,
                "counterexample":{"state":&xs[..d], "arguments":&xs[d..]}})
        }
        Repetition::Unresolved(reason) => {
            json!({"status":"unresolved", "theorem":null, "reason":reason})
        }
    };
}
