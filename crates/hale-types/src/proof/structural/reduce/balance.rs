//! Prove two equality tests agree by balancing their four operands in
//! the wrapping word group. Every non-syntactic cancellation needs an
//! independently checked bit equation. No signed ordering is inferred.
use super::*;
use crate::proof::bits;

fn flatten<'a>(v: &'a Term, out: &mut Vec<&'a Term>) -> Option<()> {
    if let Term::Add(x, y) = v {
        flatten(x, out)?;
        flatten(y, out)
    } else {
        (out.len() < 8).then(|| out.push(v))
    }
}

fn pair(x: &Term, y: &Term, z: &Term, fuel: &mut usize) -> Option<WordFact> {
    use hale_model::proof::Word::{BitAnd, BitOr, BitXor, Lit};
    spend(fuel, 2 * (x.nodes() + y.nodes() + z.nodes()) + 2).ok()?;
    let and = |a: &Term, b: &Term| BitAnd(a.clone().into(), b.clone().into());
    let union = BitOr(x.clone().into(), y.clone().into());
    if bits::agrees(&and(x, y), &Lit(0)) && (&union == z || bits::agrees(&union, z)) {
        return Some(WordFact::Join(x.clone(), y.clone(), z.clone()));
    }
    for (a, b) in [(x, y), (y, x)] {
        if bits::agrees(&and(a, z), a)
            && bits::agrees(&BitXor(a.clone().into(), z.clone().into()), b)
        {
            return Some(WordFact::Complement(a.clone(), b.clone(), z.clone()));
        }
    }
    None
}

// Match a pair of addends to one opposing term, preserving multiplicity.
// An ambiguous or incomplete greedy match may leave the claim open.
fn combine(xs: &mut Vec<&Term>, ys: &mut Vec<&Term>, fuel: &mut usize) -> Option<WordFact> {
    for (i, &x) in xs.iter().enumerate() {
        for (j, &y) in xs.iter().enumerate().skip(i + 1) {
            for (k, &z) in ys.iter().enumerate() {
                if let Some(step) = pair(x, y, z, fuel) {
                    xs.remove(j);
                    xs.remove(i);
                    ys.remove(k);
                    return Some(step);
                }
            }
        }
    }
    None
}

fn cancel(a: &Term, b: &Term, c: &Term, d: &Term, fuel: &mut usize) -> Option<Vec<WordFact>> {
    let (mut xs, mut ys) = (vec![], vec![]);
    flatten(a, &mut xs)?;
    flatten(d, &mut xs)?;
    flatten(b, &mut ys)?;
    flatten(c, &mut ys)?;
    let mut facts = vec![];
    for i in (0..xs.len()).rev() {
        let x = xs[i];
        for (j, &y) in ys.iter().enumerate() {
            spend(fuel, x.nodes() + y.nodes()).ok()?;
            if x != y {
                if !bits::agrees(x, y) {
                    continue;
                }
                facts.push(WordFact::Equal(x.clone(), y.clone()));
            }
            xs.remove(i);
            ys.remove(j);
            break;
        }
    }
    while !(xs.is_empty() && ys.is_empty()) {
        facts.push(combine(&mut xs, &mut ys, fuel).or_else(|| combine(&mut ys, &mut xs, fuel))?);
    }
    Some(facts)
}

// Match whole addends before any cancellation. A repeated word
// consumes one occurrence at a time. No signed range premise is needed.
fn reordered(a: &Term, b: &Term, fuel: &mut usize) -> Option<()> {
    if !matches!((a, b), (Term::Add(..), Term::Add(..))) {
        return None;
    }
    let (mut xs, mut ys) = (vec![], vec![]);
    flatten(a, &mut xs)?;
    flatten(b, &mut ys)?;
    if xs.len() != ys.len() {
        return None;
    }
    for x in xs {
        spend(fuel, x.nodes() * ys.len()).ok()?;
        let pos = ys.iter().position(|y| x == *y)?;
        ys.swap_remove(pos);
    }
    Some(())
}

// A scaled word may contribute to a packed field even when the
// register is unrestricted. Keep all bits until the actual shift.
fn field(v: &Term, facts: &mut Vec<WordFact>) -> Term {
    if let Term::Mul(x, m) = v {
        if let Term::Lit(n) = **m {
            if (n as u64).is_power_of_two() {
                let k = n.trailing_zeros() as u8;
                facts.push(WordFact::Scale((**x).clone(), k));
                return Term::Shl(x.clone(), k);
            }
        }
    }
    v.clone()
}

pub(super) fn sum(a: &Term, b: &Term, fuel: &mut usize) -> Option<Vec<WordFact>> {
    let (x, y, other) = match (a, b) {
        (Term::Add(x, y), z) | (z, Term::Add(x, y)) => (x, y, z),
        _ => return None,
    };
    if reordered(a, b, fuel).is_some() {
        return Some(vec![WordFact::Reordered(a.clone(), b.clone())]);
    }
    if !matches!(other, Term::Add(..) | Term::BitOr(..)) {
        return None;
    }
    spend(fuel, a.nodes() + b.nodes()).ok()?;
    let mut facts = vec![];
    let left = field(x, &mut facts);
    let right = field(y, &mut facts);
    if let Term::Add(u, v) = other {
        let a = Term::Add(left.into(), right.into());
        let b = Term::Add(field(u, &mut facts).into(), field(v, &mut facts).into());
        if facts.is_empty() {
            return None;
        }
        if a != b {
            reordered(&a, &b, fuel)?;
            facts.push(WordFact::Reordered(a, b));
        }
    } else {
        facts.push(pair(&left, &right, other, fuel)?);
    }
    Some(facts)
}

pub(super) fn guard(
    op: Compare,
    args: &[Value; 2],
    tests: &[Value; 2],
    names: &mut Vec<usize>,
    fuel: &mut usize,
) -> Option<Vec<WordFact>> {
    if !matches!(op, Compare::Eq | Compare::Ne) {
        return None;
    }
    let mut slots = names.clone();
    let mut project = |v: &Value| {
        spend(fuel, size(v)).ok()?;
        word(v, &mut slots)
    };
    // Remainder is opaque to the bit checker. An equality of the
    // complete dividends passes through an unchanged divisor, even
    // for negative or wrapped intermediates.
    for i in 0..2 {
        if let (Binary(Op::Rem, a, m), Binary(Op::Rem, b, n)) = (&args[i], &tests[i]) {
            if args[1 - i] == tests[1 - i] && m == n && a != b {
                let (x, y) = (project(a)?, project(b)?);
                let facts = sum(&x, &y, fuel)?;
                *names = slots;
                return Some(facts);
            }
        }
    }
    let (a, b) = (project(&args[0])?, project(&args[1])?);
    let (c, d) = (project(&tests[0])?, project(&tests[1])?);
    // a+d=b+c or a+c=b+d. Either equation suffices, including at wrap.
    let steps = cancel(&a, &b, &c, &d, fuel).or_else(|| cancel(&a, &b, &d, &c, fuel))?;
    *names = slots;
    Some(steps)
}
