//! The theorem exposes the invocation, post-state and reply before
//! substitution. The solved arithmetic condition supplies only a witness.
use super::{condition, expr};
use hale_model::proof::{Condition, Method, MethodSource};

pub(super) fn statement(
    id: usize,
    m: &Method,
    inputs: usize,
    post: &Condition<usize>,
) -> (String, String) {
    let d = m.fields.len();
    let arity = d + m.arguments.len();
    let vars = |i: usize, n: usize| (i..i + n).map(|k| format!("x{k}")).collect::<Vec<_>>();
    let tuple = |i, n| {
        let mut words = vars(i, n);
        words.push("()".into());
        if words.len() == 1 {
            "()".into()
        } else {
            format!("({})", words.join(", "))
        }
    };
    let start = tuple(0, d);
    let request = tuple(d, arity - d);
    let finish = tuple(inputs, d);
    let reply = if m.reply_fields.is_some() {
        tuple(inputs + d, m.reply.len())
    } else if m.reply.is_empty() {
        "none".into()
    } else {
        format!("some x{}", inputs + d)
    };
    let before = vars(0, inputs).join(" ");
    let after = vars(inputs, d + m.reply.len()).join(" ");
    let property = condition(post, None);
    let clause = format!("(∀ {before} : BitVec 64, ∃ {after} : BitVec 64, Functional.invoke_{id} {start} {request} = some ({finish}, {reply}) ∧ {property})");
    let proof = if matches!(m.program, MethodSource::Call(_)) {
        format!("method_behavior_{id}.1")
    } else {
        format!("method_behavior_{id}")
    };
    let values = m
        .after
        .iter()
        .chain(&m.reply)
        .map(|t| expr(t, None))
        .collect::<Vec<_>>()
        .join(", ");
    let witness = format!("by intro {before}; rw [HaleIR.ReturnsStep.at_call {proof}]; exact ⟨{values}, rfl, by first | grind | grind [BitVec.eq_of_toInt_eq]⟩");
    (clause, witness)
}
