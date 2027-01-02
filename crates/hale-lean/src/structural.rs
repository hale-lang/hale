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
