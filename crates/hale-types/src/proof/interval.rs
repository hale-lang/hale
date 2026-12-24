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
    HighMask(Term, Bound),
    ByMask(Term, Bound),
    ByOffset(Term, Bound),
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

#[derive(Clone, Copy)]
enum Reference<'a> {
    Absent,
    One(&'a Term),
    Conflict,
}

/// Collect every pre-state reference before attempting any proof. Use
/// eager boolean conjunction throughout so a post-state operand cannot
/// hide a second observation in a sibling expression or guard.
struct References<'a> {
    inputs: usize,
    slots: Vec<Reference<'a>>,
}

impl<'a> References<'a> {
    fn condition(&mut self, guard: &'a Condition<usize>) -> bool {
        use Condition::*;
        match guard {
            Bool(_) => true,
            Compare(_, x, y) => self.word(x) & self.word(y),
            Not(c) => self.condition(c),
            And(x, y) | Or(x, y) | Implies(x, y) => self.condition(x) & self.condition(y),
        }
    }

    fn word(&mut self, term: &'a Term) -> bool {
        use hale_model::proof::Word::*;
        match term {
            Lit(_) => true,
            Arg(i) => *i < self.inputs,
            Neg(x) | BitNot(x) | Shl(x, _) | Shr(x, _) => self.word(x),
            Add(x, y) | Mul(x, y) | BitAnd(x, y) | BitOr(x, y) | BitXor(x, y) => {
                self.word(x) & self.word(y)
            }
            Repeat(n, x, y) => self.word(n) & self.word(x) & self.word(y),
            If(c, x, y) => self.condition(c) & self.word(x) & self.word(y),
            Sub(x, y) => {
                let prior = self.word(x);
                let rhs = self.word(y);
                if let (true, Arg(i)) = (prior, y.as_ref()) {
                    if let Some(slot) = i
                        .checked_sub(self.inputs)
                        .and_then(|j| self.slots.get_mut(j))
                    {
                        *slot = match *slot {
                            Reference::Absent => Reference::One(x),
                            Reference::One(old) if old == x.as_ref() => Reference::One(old),
                            _ => Reference::Conflict,
                        };
                    }
                }
                prior && rhs
            }
        }
    }
}

/// Certify explicit reference-minus-output observations independently
/// of any enclosing scalar predicate. A refuted aggregate cannot justify
/// an observation or invalidate a separate arithmetic derivation.
pub fn written(update: &Assignment, inputs: usize) -> Vec<Option<(Term, Bound)>> {
    let mut references = References {
        inputs,
        slots: vec![Reference::Absent; update.stores.len()],
    };
    references.word(&update.result);
    references
        .slots
        .into_iter()
        .zip(&update.stores)
        .map(|(reference, cell)| {
            let Reference::One(left) = reference else {
                return None;
            };
            let diff = Term::Sub(Box::new(left.clone()), Box::new(cell.value.clone()));
            let cert = bound(&diff)?;
            matches!(cert.rule.as_ref(), Rule::Exact { .. }).then_some((diff, cert))
        })
        .collect()
}

fn mask(t: &Term) -> Option<(&Term, i64)> {
    if let Term::BitAnd(x, m) = t {
        if let Term::Lit(k) = **m {
            return (k >= 0).then_some((x, k));
        }
    }
    None
}

// For a mask retaining the sign bit, the discarded contribution
// is a nonnegative word. Keep the original mask term for replay.
fn discarded(m: &Term) -> Option<i64> {
    let signed = match m {
        Term::Lit(n) => *n,
        Term::Neg(x) => {
            let Term::Lit(n) = **x else { return None };
            n.checked_neg()?
        }
        Term::BitNot(x) => {
            let Term::Lit(n) = **x else { return None };
            !n
        }
        _ => return None,
    };
    (signed < 0).then_some(!signed)
}

fn bound(t: &Term) -> Option<Bound> {
    match t {
        Term::Lit(k) => Some(Bound::new(*k, *k, Rule::Literal(t.clone()))),
        Term::Neg(x) => {
            let Term::Lit(n) = **x else { return None };
            let k = n.checked_neg()?;
            Some(Bound::new(k, k, Rule::Literal(t.clone())))
        }
        Term::BitAnd(x, m) => {
            if let Some((word, k)) = mask(t) {
                return Some(Bound::new(0, k, Rule::Mask(word.clone(), k)));
            }
            let loss = discarded(m)?;
            let input = bound(x)?;
            Some(Bound::new(
                input.lo.checked_sub(loss)?,
                input.hi,
                Rule::HighMask((**m).clone(), input),
            ))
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
    if let Term::BitAnd(base, m) = y {
        if let Some(loss) = discarded(m) {
            let before = difference(x, base)?;
            return Some(Bound::new(
                before.lo,
                before.hi.checked_add(loss)?,
                Rule::ByMask((**m).clone(), before),
            ));
        }
    }
    match (x, y) {
        (_, Term::Add(base, offset)) if x == base.as_ref() => {
            let delta = bound(offset)?;
            Some(Bound::new(
                delta.hi.checked_neg()?,
                delta.lo.checked_neg()?,
                Rule::ByOffset(x.clone(), delta),
            ))
        }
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
    fn unprovable_alternatives_still_conflict_inside_guards_and_masks() {
        let reference = Term::Sub(masked(15).into(), Arg(1).into());
        let alternative = Term::Sub(Arg(0).into(), Arg(1).into());
        let check = |result| {
            let update = Assignment {
                port: 1,
                stores: vec![hale_model::proof::WordStore {
                    index: Lit(0),
                    value: masked(12),
                    readback: vec![Lit(0), Lit(0)],
                }],
                result,
            };
            written(&update, 1)[0].is_some()
        };
        assert!(check(reference.clone()));
        assert!(!check(alternative.clone()));
        let guarded = |test| {
            Term::If(
                Condition::Compare(Compare::Lt, test, Lit(0)).into(),
                reference.clone().into(),
                Lit(0).into(),
            )
        };
        assert!(check(guarded(reference.clone())));
        assert!(!check(guarded(alternative.clone())));
        assert!(!check(Term::Add(
            reference.into(),
            Term::BitAnd(alternative.into(), Lit(0).into()).into(),
        )));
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
    fn biased_mask_bounds_follow_the_word_and_exclude_wrap() {
        let x = Term::Sub(masked(31).into(), Lit(8).into());
        let bias = Term::BitAnd(Arg(1).into(), Lit(3).into());
        let cleared = Term::BitNot(Lit(10).into());
        let rounded = Term::BitAnd(
            Term::Add(x.clone().into(), bias.into()).into(),
            cleared.into(),
        );
        let diff = Term::Sub(x.clone().into(), rounded.clone().into());
        let got = bound(&diff).unwrap();
        assert!(matches!(*got.rule, Rule::Exact { .. }));
        assert_eq!((got.lo, got.hi), (-3, 10));
        let mut values = Vec::new();
        for src in 0..32 {
            for offset in 0..4 {
                let read = |j: &usize| [src, offset][*j];
                let mathematical = x.eval(&read) - rounded.eval(&read);
                assert_eq!(diff.eval(&read), mathematical);
                values.push(mathematical);
            }
        }
        assert_eq!(
            values
                .into_iter()
                .fold((0, 0), |(lo, hi), v| (lo.min(v), hi.max(v))),
            (-3, 10)
        );

        // The modular identity holds even when the bias would cross
        // the sign bit. It cannot certify the mathematical difference.
        let top = Lit(i64::MAX);
        let overflow = Term::BitAnd(
            Term::Add(top.clone().into(), Lit(1).into()).into(),
            Lit(-8).into(),
        );
        assert!(difference(&top, &overflow).is_some());
        assert!(bound(&Term::Sub(top.into(), overflow.into())).is_none());
        assert!(difference(&Arg(2), &rounded).is_none());
        assert!(bound(&Term::BitAnd(Lit(i64::MIN).into(), Lit(-2).into())).is_none());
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
