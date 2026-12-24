//! Encode canonical identities as data, never as Lean names. Unit
//! components are positive reduced ratios from the resolved model.
use hale_model::{
    proof::{
        algebra::InputDomain,
        meaning::{Kind, Meaning, Ratio, Scalar},
    },
    FunctionId,
};

pub(in crate::verbs::check::lean) struct UnitInfo<'a> {
    pub declaration: &'a str,
    pub dimension: &'a str,
    pub unit: &'a str,
    pub scale: &'a Ratio,
}

pub(in crate::verbs::check::lean) fn uniform_quantity_domain<'a>(
    domains: &'a [InputDomain],
    result_domain: Option<&'a InputDomain>,
) -> Option<UnitInfo<'a>> {
    let mut iter = domains.iter().chain(result_domain);
    let first = iter.next()?;
    if first.kind != Some(Kind::Quantity) {
        return None;
    }
    let Meaning::Scalar(decl) = &first.meaning else {
        return None;
    };
    let dimension = first.dimension.as_deref()?;
    let unit = first.unit.as_deref()?;
    let scale = first.scale.as_ref()?;
    let is_pos_nat =
        |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()) && s.bytes().any(|b| b != b'0');
    if !is_pos_nat(&scale.numerator) || !is_pos_nat(&scale.denominator) {
        return None;
    }
    for d in iter {
        if d.kind != Some(Kind::Quantity)
            || d.meaning != first.meaning
            || d.dimension.as_deref() != Some(dimension)
            || d.unit.as_deref() != Some(unit)
            || d.scale.as_ref() != Some(scale)
        {
            return None;
        }
    }
    Some(UnitInfo {
        declaration: decl,
        dimension,
        unit,
        scale,
    })
}

pub(in crate::verbs::check::lean) fn refinement_uniform_quantity<'a>(
    entries: &'a [(
        FunctionId,
        &hale_model::proof::Term,
        Option<hale_model::proof::algebra::Proof>,
    )],
) -> Option<UnitInfo<'a>> {
    let (_, _, Some(first_proof)) = entries.first()? else {
        return None;
    };
    let first =
        uniform_quantity_domain(&first_proof.domains, first_proof.result_domain.as_ref())?;
    for (_, _, opt_p) in &entries[1..] {
        let p = opt_p.as_ref()?;
        let info = uniform_quantity_domain(&p.domains, p.result_domain.as_ref())?;
        if info.declaration != first.declaration
            || info.dimension != first.dimension
            || info.unit != first.unit
            || info.scale != first.scale
        {
            return None;
        }
    }
    Some(first)
}

pub(super) fn define_unit_from_domain(definitions: &mut String, id: &str, info: UnitInfo<'_>) {
    let name = info.declaration.as_bytes();
    let dimension = info.dimension.as_bytes();
    let symbol = info.unit.as_bytes();
    definitions.push_str(&format!(
        "\ndef {id} : HaleIR.Quantity.UnitSpec := ⟨{name:?}, {dimension:?}, {symbol:?}, {}, {}⟩\n",
        info.scale.numerator, info.scale.denominator
    ));
}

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
