//! Exhaustive checking over a shared finite expression. Replaying the
//! substitution must recover both original terms, including their tests.
use hale_model::proof::{Condition, Term};

#[derive(Debug)]
pub struct Window {
    pub source: Term,
    pub mask: i64,
    pub left: Term,
    pub right: Term,
}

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
