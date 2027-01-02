//! Lean syntax shared by structural replay and linked program evidence.
use hale_model::proof::{
    structural::{Op, Sort, Value},
    Compare,
};

pub fn sort(s: Sort) -> String {
    match s {
        Sort::Word => "BitVec 64".into(),
        Sort::Data(i) => format!("D{i}"),
    }
}

// BitVec's identity lemmas use the explicit-width literal. Preserve
// that form in both the equations and their payload rewrite rules.
pub fn literal(x: i64) -> String {
    format!("({}#64)", x as u64)
}

pub fn comparison(op: Compare, a: &str, b: &str) -> String {
    match op {
        Compare::Eq => format!("({a} = {b})"),
        Compare::Ne => format!("({a} ≠ {b})"),
        c => format!("(({a}).toInt {} ({b}).toInt)", c.symbol()),
    }
}

/// Render a checked constructor equation. Word shifts carry literal counts.
///
/// # Panics
///
/// Panics if a shift has a nonliteral count.
pub fn term(v: &Value) -> String {
    let args = |xs: &[Value]| {
        xs.iter()
            .map(|x| format!(" {}", term(x)))
            .collect::<String>()
    };
    match v {
        Value::Slot(i) => format!("x{i}"),
        Value::Lit(x) => literal(*x),
        Value::Branch(op, test, yes, no) => format!(
            "(if {} then {} else {})",
            comparison(*op, &term(&test[0]), &term(&test[1])),
            term(yes),
            term(no)
        ),
        Value::Binary(op, a, b) => {
            let sym = match op {
                Op::Add => "+",
                Op::Sub => "-",
                Op::Mul => "*",
                Op::Rem => return format!("(BitVec.srem {} {})", term(a), term(b)),
                Op::BitAnd => "&&&",
                Op::BitOr => "|||",
                Op::BitXor => "^^^",
                Op::Shl | Op::Shr => {
                    let Value::Lit(k) = **b else {
                        unreachable!("checked shift")
                    };
                    let shift = if matches!(op, Op::Shl) { "<<<" } else { ">>>" };
                    return format!("({} {shift} ({k} : Nat))", term(a));
                }
            };
            format!("({} {sym} {})", term(a), term(b))
        }
        Value::Apply(i, xs) => format!("(f{i}{})", args(xs)),
        Value::Construct(t, k, xs) => format!("(D{t}.c{k}{})", args(xs)),
    }
}

/// Propose the native reader's symbolic term for a writer seed. Slots
/// number the terminal helper's own arguments. A fixed flag may have been
/// propagated into a conditional xor, so keep the test on the original
/// slot. Lean must still check the plan against the linked helper.
pub fn seed_word(value: &Value, arguments: &[Value]) -> Option<String> {
    use Value::*;
    let sub = |x| seed_word(x, arguments);
    match value {
        Slot(i) if *i < arguments.len() => Some(format!(".arg {i}")),
        Lit(n) => Some(format!(".lit {}", *n as u64)),
        Binary(Op::BitAnd, x, y) => Some(format!(".band ({}) ({})", sub(x)?, sub(y)?)),
        Binary(Op::BitXor, x, y) => Some(format!(".bxor ({}) ({})", sub(x)?, sub(y)?)),
        Binary(Op::Shr, x, n) => {
            let Lit(bits @ 1..=63) = &**n else {
                return None;
            };
            Some(format!(".shr ({}) {bits}", sub(x)?))
        }
        Branch(Compare::Eq, test, yes, no) => {
            let [Slot(i), Lit(0)] = &**test else {
                return None;
            };
            let Binary(Op::BitXor, base, flag) = &**no else {
                return None;
            };
            let Lit(n) = arguments.get(*i)? else {
                return None;
            };
            if base != yes || **flag != Slot(*i) || *n == 0 {
                return None;
            }
            Some(format!(
                ".bxor ({}) (.pick 8 .eq (.arg {i}) (.lit 0) (.lit 0) (.lit {}))",
                sub(yes)?,
                *n as u64
            ))
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use Value::*;

    #[test]
    fn seed_words_preserve_helper_slots_and_flag_values() {
        let args = [Lit(9), Slot(3)];
        let masked = Binary(Op::BitAnd, Slot(1).into(), Lit(15).into());
        let flipped = Binary(Op::BitXor, masked.clone().into(), Slot(0).into());
        let guard = Branch(
            Compare::Eq,
            [Slot(0), Lit(0)].into(),
            masked.into(),
            flipped.into(),
        );
        assert_eq!(
            seed_word(&guard, &args).as_deref(),
            Some(".bxor (.band (.arg 1) (.lit 15)) (.pick 8 .eq (.arg 0) (.lit 0) (.lit 0) (.lit 9))")
        );
        assert_eq!(seed_word(&guard, &[Slot(1), Slot(3)]), None);
        assert_eq!(seed_word(&guard, &[Lit(0), Slot(3)]), None);
    }

    #[test]
    fn unsupported_seed_words_leave_discovery_to_the_reader() {
        let args = [Slot(1)];
        assert_eq!(seed_word(&Slot(1), &args), None);
        for n in [Slot(0), Lit(64), Lit(-1)] {
            assert_eq!(
                seed_word(&Binary(Op::Shr, Slot(0).into(), n.into()), &args),
                None
            );
        }
        assert_eq!(
            seed_word(&Binary(Op::Rem, Slot(0).into(), Lit(3).into()), &args),
            None
        );
    }
}
