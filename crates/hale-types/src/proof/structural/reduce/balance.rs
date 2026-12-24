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
    if bits::agrees(&and(x, y), &Lit(0))
        && bits::agrees(&BitOr(x.clone().into(), y.clone().into()), z)
    {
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
    let (a, b) = (project(&args[0])?, project(&args[1])?);
    let (c, d) = (project(&tests[0])?, project(&tests[1])?);
    // a+d=b+c or a+c=b+d. Either equation suffices, including at wrap.
    let steps = cancel(&a, &b, &c, &d, fuel).or_else(|| cancel(&a, &b, &d, &c, fuel))?;
    *names = slots;
    Some(steps)
}
