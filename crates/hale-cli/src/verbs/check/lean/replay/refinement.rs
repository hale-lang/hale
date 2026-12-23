//! Reify both original model terms. Normalization and sample inputs are
//! discovery tools only. The kernel reduces a typed interpreter independently.
use hale_model::{
    proof::{Compare, Condition, Term},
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

pub(super) fn agreement(actual: &Term, expected: &Term) -> &'static str {
    if hale_types::proof::bits::agrees(actual, expected) {
        "HaleIR.Bits.checked (by decide +kernel)"
    } else {
        "by intro ρ; simp only [HaleIR.eval] <;> first | grind | grind [BitVec.eq_of_toInt_eq]"
    }
}

/// Replay the two original expressions over the typed interpreter.
/// For a finite window the kernel must also unify the independently
/// substituted bodies with the exact requested equality.
pub(super) fn bit_equality(inputs: usize, x: &Term, y: &Term) -> Option<String> {
    use hale_types::proof::bits;
    if bits::agrees(x, y) {
        return Some(format!(
            "@HaleIR.Bits.checked {inputs} {} {} (by decide +kernel)",
            word(x), word(y)
        ));
    }
    let w = bits::window(x, y)?;
    Some(format!(
        "@HaleIR.Bits.masked {inputs} {} ({} : BitVec 64) {} {} (by decide +kernel)",
        word(&w.source), w.mask, word(&w.left), word(&w.right)
    ))
}

pub(super) fn statement(
    group: GroupId,
    inputs: usize,
    reference: (FunctionId, &Term),
    entries: &[(FunctionId, &Term)],
) -> (String, String) {
    let body = |(id, t): (FunctionId, &Term)| format!("⟨{}, {}⟩", id.index(), word(t));
    let members = entries
        .iter()
        .copied()
        .map(body)
        .collect::<Vec<_>>()
        .join(", ");
    let goal = format!(
        "(@HaleIR.Refines {inputs} model {} {} [{members}])",
        group.index(),
        body(reference)
    );
    let proof = entries.iter().rev().fold("trivial".to_string(), |rest, (_, actual)| {
        let proof = match bit_equality(inputs, actual, reference.1) {
            Some(term) => format!("by have h := {term}; exact h"),
            None => "by intro ρ; simp only [HaleIR.eval] <;> first | grind | grind [BitVec.eq_of_toInt_eq]".into(),
        };
        format!("And.intro ({proof}) ({rest})")
    });
    (
        goal,
        format!("HaleIR.checked (by decide +kernel) ({proof})"),
    )
}
