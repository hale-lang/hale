//! Render already selected model data as Lean source. The compiler owns
//! discovery and verdicts. The generated terms still require kernel checking.
//! The caller supplies generated Lean identifiers and literal syntax.
#![forbid(unsafe_code)]

use hale_model::proof::{Compare, Condition, Term};

pub mod capacity;
pub mod interval;
pub mod structural;

/// A positional word. A changed argument is bound as `other` in a second execution.
pub fn expr(t: &Term, changed: Option<usize>) -> String {
    render_expr(t, changed, |k| format!("({k} : BitVec 64)"))
}

/// Use the literal representation required by a structural rewrite.
pub fn render_expr(t: &Term, changed: Option<usize>, literal: fn(i64) -> String) -> String {
    named_word(t, &|i| parameter(i, changed), literal)
}

fn parameter(i: usize, changed: Option<usize>) -> String {
    if Some(i) == changed {
        "other".into()
    } else {
        format!("x{i}")
    }
}

/// Use the same operations, literal representation and signed comparisons
/// for positional proof roots and the public definitions in Main.
pub fn named_word(t: &Term, arg: &dyn Fn(usize) -> String, literal: fn(i64) -> String) -> String {
    let child = |x| named_word(x, arg, literal);
    match t {
        Term::Arg(i) => arg(*i),
        Term::Lit(k) => literal(*k),
        Term::Neg(x) => format!("(-{})", child(x)),
        Term::BitNot(x) => format!("({} ^^^ {})", child(x), literal(-1)),
        Term::Shl(x, k) => format!("({} <<< ({k} : Nat))", child(x)),
        Term::Shr(x, k) => format!("({} >>> ({k} : Nat))", child(x)),
        Term::BitAnd(x, y) => format!("({} &&& {})", child(x), child(y)),
        Term::BitOr(x, y) => format!("({} ||| {})", child(x), child(y)),
        Term::BitXor(x, y) => format!("({} ^^^ {})", child(x), child(y)),
        Term::Add(x, y) => format!("({} + {})", child(x), child(y)),
        Term::Sub(x, y) => format!("({} - {})", child(x), child(y)),
        Term::If(p, x, y) => format!(
            "(if {} then {} else {})",
            named_condition(p, arg, literal),
            child(x),
            child(y)
        ),
        Term::Mul(x, y) => format!("({} * {})", child(x), child(y)),
        Term::Repeat(n, x, s) => format!(
            "(HaleControl.repeatAdd {} {} {})",
            child(n),
            child(x),
            child(s)
        ),
    }
}

/// A proposition over positional words, using signed comparisons.
pub fn condition(c: &Condition<usize>, changed: Option<usize>) -> String {
    named_condition(c, &|i| parameter(i, changed), |k| {
        format!("({k} : BitVec 64)")
    })
}

/// Keep the word representation the same inside and outside guards.
/// Structural rewrites need exact literal syntax on both sides.
pub fn named_condition(
    c: &Condition<usize>,
    arg: &dyn Fn(usize) -> String,
    literal: fn(i64) -> String,
) -> String {
    let sub = |p| named_condition(p, arg, literal);
    match c {
        Condition::Bool(b) => if *b { "True" } else { "False" }.into(),
        Condition::Compare(op, a, b) => {
            let x = named_word(a, arg, literal);
            let y = named_word(b, arg, literal);
            match op {
                Compare::Eq => format!("({x} = {y})"),
                Compare::Ne => format!("({x} ≠ {y})"),
                c => format!("(({x}).toInt {} ({y}).toInt)", c.symbol()),
            }
        }
        Condition::Not(p) => format!("(¬ {})", sub(p)),
        Condition::And(p, q) => format!("({} ∧ {})", sub(p), sub(q)),
        Condition::Or(p, q) => format!("({} ∨ {})", sub(p), sub(q)),
        Condition::Implies(p, q) => format!("({} → {})", sub(p), sub(q)),
    }
}
