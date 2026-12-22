//! Synthesize signed interval proofs over the already substituted goal.
//! All bounds are inclusive. Correlation improves the bound on a
//! subtraction only after the uncorrelated range excludes signed wrap.
use hale_model::proof::{Assignment, Compare, Condition, Term};

#[derive(Debug)]
pub enum Certificate {
    Both(Box<Self>, Box<Self>),
    Ordered {
        strict: bool,
        left: Bound,
        right: Bound,
    },
}

#[derive(Debug)]
pub struct Bound {
    pub lo: i64,
    pub hi: i64,
    pub rule: Box<Rule>,
}

#[derive(Debug)]
pub enum Rule {
    Literal(Term),
    Mask(Term, i64),
    Add(Bound, Bound),
    Sub(Bound, Bound),
    Mul(Bound, Bound),
    Exact {
        left: Bound,
        right: Bound,
        tight: Bound,
    },
    Same(Term),
    Lost(Term, i64, i64),
    BySum(Bound),
    ByDiff(Bound),
    ByLeft(Bound),
    ByRight(Bound),
}

pub(super) fn candidate(goal: &Condition<usize>) -> bool {
    match goal {
        Condition::And(a, b) => candidate(a) && candidate(b),
        Condition::Compare(Compare::Lt | Compare::Le | Compare::Gt | Compare::Ge, ..) => true,
        _ => false,
    }
}

pub(super) fn certify(goal: &Condition<usize>) -> Option<Certificate> {
    match goal {
        Condition::And(a, b) => Some(Certificate::Both(certify(a)?.into(), certify(b)?.into())),
        Condition::Compare(op, x, y) => {
            let (x, y) = match op {
                Compare::Lt | Compare::Le => (x, y),
                Compare::Gt | Compare::Ge => (y, x),
                _ => return None,
            };
            let left = bound(x)?;
            let right = bound(y)?;
            let strict = matches!(op, Compare::Lt | Compare::Gt);
            (left.hi < right.lo || (!strict && left.hi == right.lo)).then_some(
                Certificate::Ordered {
                    strict,
                    left,
                    right,
                },
            )
        }
        _ => None,
    }
}

impl Bound {
    fn new(lo: i64, hi: i64, rule: Rule) -> Self {
        Self {
            lo,
            hi,
            rule: Box::new(rule),
        }
    }

    fn via(self, f: impl FnOnce(Bound) -> Rule) -> Self {
        Self::new(self.lo, self.hi, f(self))
    }
}

fn sum(x: Bound, y: Bound) -> Option<Bound> {
    Some(Bound::new(
        x.lo.checked_add(y.lo)?,
        x.hi.checked_add(y.hi)?,
        Rule::Add(x, y),
    ))
}

fn sub(x: Bound, y: Bound) -> Option<Bound> {
    Some(Bound::new(
        x.lo.checked_sub(y.hi)?,
        x.hi.checked_sub(y.lo)?,
        Rule::Sub(x, y),
    ))
}

fn product(x: Bound, y: Bound) -> Option<Bound> {
    let corners = [
        x.lo.checked_mul(y.lo)?,
        x.lo.checked_mul(y.hi)?,
        x.hi.checked_mul(y.lo)?,
        x.hi.checked_mul(y.hi)?,
    ];
    Some(Bound::new(
        *corners.iter().min()?,
        *corners.iter().max()?,
        Rule::Mul(x, y),
    ))
}

/// Certify explicit reference-minus-output observations independently
/// of any enclosing scalar predicate. A refuted aggregate cannot justify
/// an observation or invalidate a separate arithmetic derivation.
pub fn written(update: &Assignment, inputs: usize) -> Vec<Option<(Term, Bound)>> {
    let mut entries = update.stores.iter().map(|_| None).collect::<Vec<_>>();
    let mut work = vec![&update.result];
    while let Some(term) = work.pop() {
        if let Term::Add(a, b) | Term::Sub(a, b) | Term::Mul(a, b) = term {
            work.extend([b.as_ref(), a.as_ref()]);
        }
        let Term::Sub(left, right) = term else {
            continue;
        };
        let Term::Arg(i) = **right else { continue };
        let Some(slot) = i.checked_sub(inputs).filter(|&j| j < entries.len()) else {
            continue;
        };
        if entries[slot].is_some()
            || left
                .bind(&mut |j| (*j < inputs).then_some(Term::Arg(*j)).ok_or(()))
                .is_err()
        {
            continue;
        }
        let value = &update.stores[slot].value;
        let diff = Term::Sub(left.clone(), Box::new(value.clone()));
        let Some(cert) = bound(&diff) else { continue };
        if matches!(cert.rule.as_ref(), Rule::Exact { .. }) {
            entries[slot] = Some((diff, cert));
        }
    }
    entries
}

fn mask(t: &Term) -> Option<(&Term, i64)> {
    if let Term::BitAnd(x, m) = t {
        if let Term::Lit(k) = **m {
            return (k >= 0).then_some((x, k));
        }
    }
    None
}

fn bound(t: &Term) -> Option<Bound> {
    match t {
        Term::Lit(k) => Some(Bound::new(*k, *k, Rule::Literal(t.clone()))),
        Term::Neg(x) => {
            let Term::Lit(n) = **x else { return None };
            let k = n.checked_neg()?;
            Some(Bound::new(k, k, Rule::Literal(t.clone())))
        }
        Term::BitAnd(..) => {
            let (x, k) = mask(t)?;
            Some(Bound::new(0, k, Rule::Mask(x.clone(), k)))
        }
        Term::Add(x, y) => sum(bound(x)?, bound(y)?),
        Term::Mul(x, y) => product(bound(x)?, bound(y)?),
        Term::Sub(x, y) => {
            let (left, right) = (bound(x)?, bound(y)?);
            let lo = left.lo.checked_sub(right.hi)?;
            let hi = left.hi.checked_sub(right.lo)?;
            if let Some(tight) = difference(x, y) {
                if tight.lo >= lo && tight.hi <= hi && (tight.lo, tight.hi) != (lo, hi) {
                    return Some(Bound::new(
                        tight.lo,
                        tight.hi,
                        Rule::Exact { left, right, tight },
                    ));
                }
            }
            Some(Bound::new(lo, hi, Rule::Sub(left, right)))
        }
        _ => None,
    }
}

// Identities here are word identities. The outer Exact rule separately
// proves that interpreting the final difference as an integer is valid.
fn difference(x: &Term, y: &Term) -> Option<Bound> {
    if x == y {
        return Some(Bound::new(0, 0, Rule::Same(x.clone())));
    }
    match (x, y) {
        (Term::BitAnd(..), Term::BitAnd(..)) => {
            let ((a, m), (b, n)) = (mask(x)?, mask(y)?);
            (a == b && m & n == n).then(|| Bound::new(0, m & !n, Rule::Lost(a.clone(), m, n)))
        }
        (Term::Add(a, b), Term::Add(c, d)) => {
            Some(sum(difference(a, c)?, difference(b, d)?)?.via(Rule::BySum))
        }
        (Term::Sub(a, b), Term::Sub(c, d)) => {
            Some(sub(difference(a, c)?, difference(b, d)?)?.via(Rule::ByDiff))
        }
        (Term::Mul(a, b), Term::Mul(c, d)) if a == c => {
            Some(product(bound(a)?, difference(b, d)?)?.via(Rule::ByLeft))
        }
        (Term::Mul(a, b), Term::Mul(c, d)) if b == d => {
            Some(product(difference(a, c)?, bound(b)?)?.via(Rule::ByRight))
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hale_model::proof::Word::{Arg, Lit};

    fn masked(m: i64) -> Term {
        Term::BitAnd(Arg(0).into(), Lit(m).into())
    }

    #[test]
    fn wrap_does_not_justify_an_integer_error_bound() {
        // On words these two differ by at most one low bit. At the
        // signed boundary their mathematical distance can be 2^64 - 1.
        let a = Term::Add(Lit(i64::MAX).into(), masked(1).into());
        let b = Term::Add(Lit(i64::MAX).into(), masked(0).into());
        let d = Term::Sub(a.clone().into(), b.clone().into());
        assert_eq!(d.eval(&|_| 1), 1);
        assert_eq!(a.eval(&|_| 1), i64::MIN);
        assert_eq!(b.eval(&|_| 1), i64::MAX);
        assert!(difference(&a, &b).is_some());
        assert!(bound(&d).is_none());
        assert!(bound(&Term::Sub(Lit(i64::MIN).into(), Lit(1).into())).is_none());
        assert!(bound(&Term::Mul(Lit(i64::MIN).into(), Lit(-1).into())).is_none());
        assert!(bound(&masked(-1)).is_none());
    }

    #[test]
    fn masks_must_observe_the_same_word_and_only_drop_bits() {
        let x = masked(51);
        let mut y = masked(33);
        let r = difference(&x, &y).unwrap();
        assert_eq!((r.lo, r.hi), (0, 18));
        assert!(difference(&x, &masked(41)).is_none());
        if let Term::BitAnd(word, _) = &mut y {
            **word = Arg(1);
        }
        assert!(difference(&x, &y).is_none());
    }
}
