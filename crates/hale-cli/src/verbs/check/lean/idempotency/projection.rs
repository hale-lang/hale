//! Replay the frame *before* Rust substitutes locals or earlier stores.
//! A wrong final field, stale reply, or changed admission guard must fail
//! even if the simplified update is itself idempotent.
use super::{
    replay::refinement::{flag, word},
    tuple, ty, update, Method,
};
use std::fmt::Write;

pub(super) fn initial(m: &Method, n: usize, state: &str, args: &str) -> String {
    let mut slots = Vec::new();
    for (name, size) in [(state, m.fields.len()), (args, m.arguments.len())] {
        slots.extend((0..size).map(|i| format!("{name}{}.1", ".2".repeat(i))));
    }
    slots.resize(n, "0".to_owned());
    format!("fun i => ([{}] : List (BitVec 64)).get i", slots.join(", "))
}

pub(super) fn emit(out: &mut String, id: usize, m: &Method, abstracted: bool) -> String {
    let hale_model::proof::MethodSource::Frame(frame) = &m.program else {
        unreachable!("call steps have their own projection");
    };
    let n = frame.width;
    let state = ty(m.fields.len());
    let args = ty(m.arguments.len());
    let initial = format!(
        "  let start : HaleIR.Inputs {n} := {}",
        initial(m, n, "s", "a")
    );
    let inputs = format!("(s : {state}) (a : {args})");
    let writes = frame
        .writes
        .iter()
        .map(|(slot, rhs)| format!("⟨⟨{slot}, by decide⟩, {}⟩", word(rhs)))
        .collect::<Vec<_>>()
        .join(",\n  ");
    writeln!(
        out,
        "def writes_{id} : List (HaleIR.Put {n}) := [\n  {writes}]"
    )
    .unwrap();
    let fields = tuple(m.fields.len(), |i| format!("finish ⟨{i}, by decide⟩"));
    let value = |i: usize| {
        format!(
            "(@HaleIR.eval {n} finish .word {})",
            word(&frame.returns[i])
        )
    };
    let (result, reply) = if m.reply_fields.is_some() {
        (ty(frame.returns.len()), tuple(frame.returns.len(), value))
    } else {
        let reply = if frame.returns.is_empty() {
            "none".into()
        } else {
            format!("some {}", value(0))
        };
        ("Option (BitVec 64)".into(), reply)
    };
    writeln!(
        out,
        "def execute_{id} {inputs} : ({state}) × ({result}) :=\n{initial}"
    )
    .unwrap();
    writeln!(
        out,
        "  let finish := HaleIR.runWrites writes_{id} start\n  ({fields}, {reply})"
    )
    .unwrap();
    let step = update(id, m);
    let extra = if abstracted {
        format!(", step_{id}")
    } else {
        String::new()
    };
    // Reduce frame slots before general simplification can rewrite
    // their Fin literals to casts and obscure the addresses.
    writeln!(out, "theorem writes_checked_{id} : execute_{id} = {step} := by
  funext s a
  first | rfl | (simp only [execute_{id}, writes_{id}, HaleIR.runWrites, HaleIR.write, HaleIR.eval, {step}{extra}, ite_true, ite_false, decide_eq_true_eq, Bool.and_eq_true, Bool.or_eq_true, Bool.not_eq_true, decide_eq_false_iff_not] <;> first | rfl | simp <;> grind)").unwrap();
    let root = format!("method_projection_{id}");
    if m.rejections.is_empty() {
        writeln!(
            out,
            "theorem {root} : execute_{id} = method_{id} := writes_checked_{id}"
        )
        .unwrap();
    } else {
        writeln!(
            out,
            "def admission_{id} {inputs} : Option String :=\n{initial}"
        )
        .unwrap();
        for case in &m.rejections {
            let expr = flag(&case.guard);
            let tag = super::super::lean_string(&case.variant);
            writeln!(
                out,
                "  if (@HaleIR.eval {n} start .flag {expr} : Bool) then some {tag} else"
            )
            .unwrap();
        }
        writeln!(out, "  none\ntheorem {root} : HaleRetry.guarded admission_{id} execute_{id} = method_{id} := by
  have same : admission_{id} = reject_{id} := by
    funext s a
    simp [admission_{id}, reject_{id}, HaleIR.eval] <;> grind
  rw [same, writes_checked_{id}]
  rfl").unwrap();
    }
    root
}
