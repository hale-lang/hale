//! Reify both original model terms. Normalization and sample inputs are
//! discovery tools only. The kernel reduces a typed interpreter independently.
use hale_model::{
    proof::{algebra::Proof, Compare, Condition, Term},
    FunctionId, GroupId,
};

pub(in crate::verbs::check::lean) fn word(t: &Term) -> String {
    match t {
        Term::Arg(i) => format!("(.arg ⟨{i}, by decide⟩)"),
        Term::Lit(k) => format!("(.lit ({k} : BitVec 64))"),
        Term::Neg(x) => format!("(.neg {})", word(x)),
        Term::BitNot(x) => format!("(.bxor {} (.lit (-1 : BitVec 64)))", word(x)),
        Term::Shl(x,k) => format!("(.shl {} ⟨{k}, by decide⟩)", word(x)),
        Term::Shr(x,k) => format!("(.shr {} ⟨{k}, by decide⟩)", word(x)),
        Term::BitAnd(x,y) => format!("(.band {} {})",word(x),word(y)),
        Term::BitOr(x,y) => format!("(.bor {} {})",word(x),word(y)),
        Term::BitXor(x,y) => format!("(.bxor {} {})",word(x),word(y)),
        Term::Add(a, b) => format!("(.add {} {})", word(a), word(b)),
        Term::Sub(a, b) => format!("(.sub {} {})", word(a), word(b)),
        Term::Mul(a, b) => format!("(.mul {} {})", word(a), word(b)),
        Term::If(p, x, y) => format!("(.choose {} {} {})", flag(p), word(x), word(y)),
        Term::Repeat(k, x, s) => format!("(.repeatAdd {} {} {})", word(k), word(x), word(s)),
    }
}

pub(in crate::verbs::check::lean) fn flag(p: &Condition<usize>) -> String {
    match p {
        Condition::Bool(b) => format!("(.flag {b})"),
        Condition::Compare(op, a, b) => {
            let (x, y) = (word(a), word(b));
            match op {
                Compare::Eq => format!("(.eq {x} {y})"),
                Compare::Ne => format!("(.negated (.eq {x} {y}))"),
                Compare::Lt => format!("(.lt {x} {y})"),
                Compare::Le => format!("(.le {x} {y})"),
                Compare::Gt => format!("(.lt {y} {x})"),
                Compare::Ge => format!("(.le {y} {x})"),
            }
        }
        Condition::Not(x) => format!("(.negated {})", flag(x)),
        Condition::And(a, b) => format!("(.both {} {})", flag(a), flag(b)),
        Condition::Or(a, b) => format!("(.either {} {})", flag(a), flag(b)),
        Condition::Implies(a, b) => format!("(.either (.negated {}) {})", flag(a), flag(b)),
    }
}

pub(in crate::verbs::check::lean) fn term_has_if(t: &Term) -> bool {
    match t {
        Term::Lit(_) | Term::Arg(_) => false,
        Term::Neg(x) | Term::BitNot(x) | Term::Shl(x, _) | Term::Shr(x, _) => term_has_if(x),
        Term::Add(a, b)
        | Term::Sub(a, b)
        | Term::Mul(a, b)
        | Term::BitAnd(a, b)
        | Term::BitOr(a, b)
        | Term::BitXor(a, b) => term_has_if(a) || term_has_if(b),
        Term::Repeat(k, x, s) => term_has_if(k) || term_has_if(x) || term_has_if(s),
        Term::If(..) => true,
    }
}

/// Replay the two original expressions over the typed interpreter.
/// For a finite window the kernel must also unify the independently
/// substituted bodies with the exact requested equality.
pub(super) fn bit_equality(inputs: usize, x: &Term, y: &Term) -> Option<String> {
    bit_equality_with(inputs, x, y, |_| "(by decide +kernel)".to_owned())
}

pub(super) fn bit_equality_with(
    inputs: usize,
    x: &Term,
    y: &Term,
    table: impl FnOnce(&hale_model::proof::bits::Window) -> String,
) -> Option<String> {
    use hale_types::proof::bits;
    if bits::agrees(x, y) {
        return Some(format!(
            "@HaleIR.Bits.checked {inputs} {} {} (by decide +kernel)",
            word(x), word(y)
        ));
    }
    let w = bits::window(x, y)?;
    Some(format!(
        "@HaleIR.Bits.masked {inputs} {} ({} : BitVec 64) {} {} {}",
        word(&w.source),
        w.mask,
        word(&w.left),
        word(&w.right),
        table(&w)
    ))
}

/// Reuse the same member proof in the law and in execution transfer.
pub(super) fn agreement(
    ordinal: u32,
    idx: usize,
    inputs: usize,
    actual: &Term,
    spec: &Term,
    algebra: bool,
) -> String {
    if !algebra {
        return bit_equality(inputs, actual, spec)
            .map(|term| format!("by have h := {term}; exact h"))
            .unwrap_or_else(|| {
                format!(
                    "by intro ρ; simp only [HaleIR.eval] <;> exact ({})",
                    super::SOLVE
                )
            });
    }
    let helper = format!("algebra_refines_{ordinal}_{idx}");
    let args: String = (0..inputs)
        .map(|i| format!(" (ρ (⟨{i}, by decide⟩ : Fin {inputs}))"))
        .collect();
    let intro_binder = if inputs == 0 { "_" } else { "ρ" };
    if term_has_if(actual) || term_has_if(spec) {
        format!("by intro {intro_binder}; refine HaleIR.eq_evalProp ?_; exact {helper}{args}")
    } else {
        format!("by intro {intro_binder}; exact {helper}{args}")
    }
}

pub(super) fn statement(
    definitions: &mut String,
    ordinal: u32,
    group: GroupId,
    inputs: usize,
    reference: (FunctionId, &Term),
    entries: &[(FunctionId, &Term, Option<Proof>)],
) -> (String, String) {
    let body = |(id, t): (FunctionId, &Term)| format!("⟨{}, {}⟩", id.index(), word(t));
    let members = entries
        .iter()
        .map(|(id, t, _)| body((*id, *t)))
        .collect::<Vec<_>>()
        .join(", ");
    let goal = format!(
        "(@HaleIR.Refines {inputs} model {} {} [{members}])",
        group.index(),
        body(reference)
    );
    let mut entry_proofs = Vec::with_capacity(entries.len());
    for (idx, (_, actual, alg_proof)) in entries.iter().enumerate() {
        if let Some(ap) = alg_proof {
            let helper = format!("algebra_refines_{ordinal}_{idx}");
            let (stmt, cert_body) =
                hale_types::proof::algebra::emit_lean_statement_and_proof(ap)
                    .expect("checked Carrier::INT algebraic refinement certificate");
            definitions.push_str(&format!("\ntheorem {helper} : {stmt} := {cert_body}\n"));
        }
        entry_proofs.push(agreement(
            ordinal,
            idx,
            inputs,
            actual,
            reference.1,
            alg_proof.is_some(),
        ));
    }
    let proof = entry_proofs
        .into_iter()
        .rfold("trivial".to_string(), |rest, p| {
            format!("And.intro ({p}) ({rest})")
        });
    let refines_proof = format!("HaleIR.checked (by decide +kernel) ({proof})");
    if let Some(info) = super::quantity::refinement_uniform_quantity(entries) {
        let prefix = format!("measure_refines_{ordinal}");
        super::quantity::define_unit_from_domain(definitions, &prefix, info);
        (
            format!("(HaleIR.Quantity.ExactArithmetic {prefix} ∧ {goal})"),
            format!(
                "⟨HaleIR.Quantity.arithmetic {prefix} (by decide +kernel), {refines_proof}⟩"
            ),
        )
    } else {
        (goal, refines_proof)
    }
}
