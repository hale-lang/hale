//! The emitter can be exercised with model data alone.
use hale_lean::{expr, interval, named_word};
use hale_model::proof::{
    interval::{Bound, Certificate, Rule},
    Compare, Condition, Term,
};

#[test]
fn changed_input_reaches_the_guard_and_the_branch() {
    let guard = Condition::Compare(Compare::Lt, Term::Arg(0), Term::Lit(-1));
    let term = Term::If(
        Box::new(guard),
        Box::new(Term::Arg(0)),
        Box::new(Term::Arg(1)),
    );
    assert_eq!(
        expr(&term, Some(0)),
        "(if ((other).toInt < ((-1 : BitVec 64)).toInt) then other else x1)"
    );
    assert_eq!(
        named_word(&term, &|i| ["reading", "fallback"][i].into(), |v| format!(
            "(word {v})"
        )),
        "(if ((reading).toInt < ((word -1)).toInt) then reading else fallback)"
    );
}

#[test]
fn a_descending_comparison_uses_the_ascending_certificate() {
    let goal = Condition::Compare(Compare::Gt, Term::Lit(4), Term::Lit(-3));
    let literal = |v| Bound::new(v, v, Rule::Literal(Term::Lit(v)));
    let cert = Certificate::Ordered {
        strict: true,
        left: literal(-3),
        right: literal(4),
    };
    let mut defs = String::new();
    let (proof, deltas) = interval::statement(&mut defs, 0, 0, "", &goal, &cert);
    assert_eq!(
        proof,
        "HaleIR.Range.lt (HaleIR.Range.literal (-3 : BitVec 64)) (HaleIR.Range.literal (4 : BitVec 64)) (by decide +kernel)"
    );
    assert!(defs.is_empty() && deltas.is_empty());
}

#[test]
fn structural_guards_keep_signed_comparisons_and_word_patterns() {
    use hale_lean::structural::term;
    use hale_model::proof::structural::{Op, Value::*};

    let value = Branch(
        Compare::Lt,
        Box::new([Slot(0), Lit(-1)]),
        Box::new(Construct(
            1,
            0,
            vec![Binary(Op::Shr, Slot(0).into(), Lit(3).into())],
        )),
        Box::new(Apply(2, vec![Slot(1)])),
    );
    assert_eq!(
        term(&value),
        "(if ((x0).toInt < ((18446744073709551615#64)).toInt) then (D1.c0 (x0 >>> (3 : Nat))) else (f2 x1))"
    );
}
