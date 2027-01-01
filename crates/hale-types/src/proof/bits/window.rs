//! Exhaustive checking over a shared finite expression. Replaying the
//! substitution must recover both original terms, including their tests.
use hale_model::proof::{Condition, Term};

// The window is model data (`hale_model::proof::bits::Window`, F.40, the
// proof seam): a shared finite expression with the two terms it stands in.
pub use hale_model::proof::bits::Window;

// Traverse operands and predicates together. Failure at an uncovered
// variable rejects this abstraction, even on a rarely taken branch.
fn rewrite(word: &mut Term, replace: &mut impl FnMut(&mut Term) -> bool) -> bool {
    if replace(word) {
        return true;
    }
    use hale_model::proof::Word::*;
    match word {
        Arg(_) => false,
        Lit(_) => true,
        Neg(x) | BitNot(x) | Shl(x, _) | Shr(x, _) => rewrite(x, replace),
        Add(a, b) | Sub(a, b) | Mul(a, b) | BitAnd(a, b) | BitOr(a, b) | BitXor(a, b) => {
            rewrite(a, replace) && rewrite(b, replace)
        }
        If(p, x, y) => tests(p, replace) && rewrite(x, replace) && rewrite(y, replace),
        Repeat(..) => false,
    }
}

fn tests(p: &mut Condition<usize>, replace: &mut impl FnMut(&mut Term) -> bool) -> bool {
    use Condition::*;
    match p {
        Bool(_) => true,
        Compare(_, x, y) => rewrite(x, replace) && rewrite(y, replace),
        Not(q) => tests(q, replace),
        And(x, y) | Or(x, y) | Implies(x, y) => tests(x, replace) && tests(y, replace),
    }
}

pub(in crate::proof) const VALUES: usize = 1024;
const WORK: usize = 524_288;
pub(in crate::proof) const CANDIDATES: usize = 8;

use hale_syntax::error::ProofBudget;

#[derive(Debug)]
pub(in crate::proof) enum Outcome {
    Certified(Box<Window>),
    Witness(usize, i64),
    Exhausted(ProofBudget),
    Unknown,
}

pub fn window(x: &Term, y: &Term) -> Option<Window> {
    match search(x, y) {
        Outcome::Certified(w) => Some(*w),
        _ => None,
    }
}

fn exhausted(name: &'static str, configured: usize, consumed: usize, requested: usize) -> Outcome {
    let mut limit = crate::proof::diagnostic::limit(name, configured, requested);
    limit.consumed = consumed;
    Outcome::Exhausted(limit)
}

/// Find a masked operand dominating every free variable. All candidates
/// must lie on the path to the first variable. The table always starts at
/// zero, so even sparse masks are safe overestimates.
pub(in crate::proof) fn search(x: &Term, y: &Term) -> Outcome {
    if x == y {
        return Outcome::Unknown;
    }
    let mut candidates = Vec::new();
    let mut count = 0;
    let mut collect = |t: &mut Term| {
        if let Term::BitAnd(_, mask) = t {
            if matches!(**mask, Term::Lit(0..)) {
                count += 1;
                if count <= CANDIDATES {
                    candidates.push(t.clone());
                }
            }
        }
        false
    };
    if rewrite(&mut x.clone(), &mut collect) {
        rewrite(&mut y.clone(), &mut collect);
    }
    let mut result = if count > CANDIDATES {
        exhausted("window_candidates", CANDIDATES, CANDIDATES, count)
    } else {
        Outcome::Unknown
    };
    let mut used = 0;
    for cut in candidates.into_iter().rev() {
        let (mut left, mut right) = (x.clone(), y.clone());
        let mut replace = |t: &mut Term| {
            if *t == cut {
                *t = Term::Arg(0);
                true
            } else {
                false
            }
        };
        if !rewrite(&mut left, &mut replace) || !rewrite(&mut right, &mut replace) {
            continue;
        }
        let Term::BitAnd(source, mask) = cut else {
            unreachable!()
        };
        let Term::Lit(mask) = *mask else {
            unreachable!()
        };
        let size = usize::try_from(mask)
            .unwrap_or(usize::MAX)
            .saturating_add(1);
        if size > VALUES {
            result = exhausted("window_values", VALUES, 0, size);
            continue;
        }
        let cost = left.nodes() + right.nodes();
        let requested = used + cost * size;
        if requested > WORK {
            result = exhausted("window_node_visits", WORK, used, requested);
            continue;
        }
        let mut equal = true;
        for i in 0..=mask {
            used += cost;
            if left.eval(&|_| i) != right.eval(&|_| i) {
                equal = false;
                // The mask range can strictly contain the actual image.
                // A table discrepancy alone cannot refute the claim.
                if let Term::Arg(index) = *source {
                    if i & mask == i {
                        return Outcome::Witness(index, i);
                    }
                }
                break;
            }
        }
        if equal {
            return Outcome::Certified(Box::new(Window {
                source: *source,
                mask,
                left,
                right,
            }));
        }
    }
    result
}

// Recover a low mask for a shift, even when the mask was applied to
// the packed inputs before shifting. Replay checks the original field
// against its masked form at all 64 positions.
fn shift_mask(t: &Term) -> Option<i64> {
    if !matches!(t, Term::Shr(..)) || 2 * t.nodes() + 2 > super::ROUTE_NODES || !super::supported(t)
    {
        return None;
    }
    let top = (0..64)
        .rev()
        .find(|&i| !matches!(super::route(t, i), super::Wire::Fixed(false)))?;
    let mask = (2u128 << top) - 1;
    (mask < VALUES as u128).then_some(mask as i64)
}

// All variables, including those in predicates, must pass through the
// same field. Reuse the ordinary table budgets. A discrepancy on the
// larger domain is never a counterexample to the original claim.
pub(in crate::proof) fn inferred(signal: &Term) -> Option<Window> {
    let mut cut = None;
    let mut body = signal.clone();
    if !rewrite(&mut body, &mut |t| {
        if cut.is_none() {
            cut = shift_mask(t).map(|mask| (t.clone(), mask));
        }
        let Some((field, mask)) = &cut else {
            return false;
        };
        if t != field {
            return false;
        }
        *t = Term::BitAnd(Term::Arg(0).into(), Term::Lit(*mask).into());
        true
    }) {
        return None;
    }
    let (source, mask) = cut?;
    let w = window(&body, &Term::Lit(1))?;
    if w.source != Term::Arg(0) || w.mask != mask {
        return None;
    }
    Some(Window { source, ..w })
}

#[cfg(test)]
mod tests {
    use super::*;
    use hale_model::proof::Compare;
    use hale_model::proof::Word::*;

    #[test]
    fn shifted_field_needs_full_coverage_and_an_exhaustive_guard() {
        let field = Shr(BitAnd(Arg(1).into(), Lit(0xf0).into()).into(), 4);
        let test = |v, n, other: Term| {
            If(
                Condition::Compare(Compare::Lt, v, Lit(n)).into(),
                other.into(),
                Lit(0).into(),
            )
        };
        let w = inferred(&test(field.clone(), 16, Lit(1))).unwrap();
        assert_eq!(w.source, field);
        assert_eq!(w.mask, 15);
        assert!(inferred(&test(field.clone(), 15, Lit(1))).is_none());
        assert!(inferred(&test(field, 16, Arg(0))).is_none());
        assert!(inferred(&test(Shr(Arg(1).into(), 4), 16, Lit(1))).is_none());
    }
}
