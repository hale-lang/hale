//! Encode canonical identities as data, never as Lean names. Unit
//! components are positive reduced ratios from the resolved model.
use hale_model::{proof::meaning::Scalar, FunctionId};

fn unit(definitions: &mut String, id: &str, u: &Scalar) {
    let r = u.scale.as_ref().expect("resolved quantity scale");
    let name = u.declaration.as_bytes();
    let dimension = u.dimension.as_ref().expect("quantity dimension").as_bytes();
    let symbol = u.unit.as_ref().expect("quantity denomination").as_bytes();
    definitions.push_str(&format!(
        "\ndef {id} : HaleIR.Quantity.UnitSpec := ⟨{name:?}, {dimension:?}, {symbol:?}, {}, {}⟩\n",
        r.numerator, r.denominator
    ));
}

pub(super) fn arithmetic(
    definitions: &mut String,
    prefix: &str,
    u: &Scalar,
    inputs: usize,
    goal: &hale_model::proof::Condition<usize>,
) -> (String, String) {
    unit(definitions, prefix, u);
    let args = (0..inputs)
        .map(|i| format!("x{i}"))
        .collect::<Vec<_>>()
        .join(" ");
    let clause = super::condition(goal, None);
    (
        format!("(HaleIR.Quantity.ExactArithmetic {prefix} ∧ ∀ {args} : BitVec 64, {clause})"),
        format!(
            "⟨HaleIR.Quantity.arithmetic {prefix} (by decide), {}⟩",
            super::SOLVE
        ),
    )
}

pub(super) fn conversion(
    definitions: &mut String,
    prefix: &str,
    source: &Scalar,
    target: &Scalar,
    d: u64,
    reference: FunctionId,
    implementations: &[FunctionId],
) -> (String, String) {
    let s = format!("{prefix}_in");
    let t = format!("{prefix}_out");
    unit(definitions, &s, source);
    unit(definitions, &t, target);
    let operation = |id: FunctionId| format!("{prefix}_f{}", id.index());
    let mut ids = implementations.to_vec();
    ids.push(reference);
    ids.sort_by_key(|f| f.index());
    ids.dedup();
    for id in ids {
        // Only the checked half-even projection with the same scale
        // enters this rule. Keep a separate operation for each body.
        definitions.push_str(&format!(
            "def {} (x : BitVec 64) := HaleIR.Quantity.halfEven {d} x\n",
            operation(id)
        ));
    }
    let expected = operation(reference);
    let law = format!("HaleIR.Quantity.converts {s} {t} {d} (by decide)");
    let mut statement = format!("(∀ x, HaleIR.Quantity.Accepts {s} {t} x ({expected} x))");
    let mut proof = format!("({law}).physical");
    for &id in implementations.iter().rev() {
        let actual = operation(id);
        statement = format!("(∀ x, {actual} x = {expected} x) ∧ {statement}");
        proof = format!("And.intro (fun _ => rfl) ({proof})");
    }
    (
        format!("(HaleIR.Quantity.Converts {s} {t} {d} ∧ {statement})"),
        format!("And.intro ({law}) ({proof})"),
    )
}
