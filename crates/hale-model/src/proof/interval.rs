//! Signed interval certificates: what the interval engine found about a
//! substituted goal, as data. All bounds are inclusive. The engine that
//! finds them (`hale_types::proof::interval`) and the text a Lean emitter
//! renders them as stay outside this crate; this is the result they share.
use super::{algebra::RingAtom, Condition, Term};

#[derive(Debug, Clone)]
pub enum Certificate {
    Both(Box<Self>, Box<Self>),
    Ordered {
        strict: bool,
        left: Bound,
        right: Bound,
    },
}

#[derive(Debug, Clone)]
pub struct Bound {
    pub lo: i64,
    pub hi: i64,
    pub rule: Box<Rule>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RefineKind {
    Lt,
    NotLt,
    Le,
    NotLe,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClampStepKind {
    LowerLt,
    LowerLe,
    LowerGeSwap,
    LowerGtSwap,
    UpperGt,
    UpperGe,
    UpperLeSwap,
    UpperLtSwap,
}

#[derive(Debug, Clone)]
pub enum ClampRule {
    Id(Term),
    Step {
        kind: ClampStepKind,
        x: Term,
        cmp: Term,
        c: Term,
        rest_term: Term,
        rest: Box<ClampRule>,
    },
}

#[derive(Debug, Clone)]
pub struct ClampCert {
    pub term: Term,
    pub inner: Term,
    pub lo: i64,
    pub hi: i64,
    pub rule: ClampRule,
}

#[derive(Debug, Clone)]
pub enum Rule {
    Literal(Term),
    WordBounds(Term),
    Mask(Term, i64),
    LowMaskBounds {
        mask: Term,
        bits: u8,
        inner: Bound,
    },
    HighMask(Term, Bound),
    ByMask(Term, Bound),
    ByLowMaskRight {
        mask: Term,
        bits: u8,
        right_bound: Bound,
        diff: Bound,
    },
    ByLowMaskLeft {
        mask: Term,
        bits: u8,
        left_bound: Bound,
        diff: Bound,
    },
    ByOffset(Term, Bound),
    Neg(Bound),
    Shl(Bound, u8),
    Shr(Bound, u8),
    Add(Bound, Bound),
    Sub(Bound, Bound),
    Mul(Bound, Bound),
    Choose {
        cond: Condition<usize>,
        yes: Bound,
        no: Bound,
    },
    ChooseWith {
        cond: Condition<usize>,
        hyp_yes: String,
        hyp_no: String,
        yes: Bound,
        no: Bound,
    },
    GuardRefine {
        kind: RefineKind,
        hyp: String,
        threshold: Term,
        base: Bound,
    },
    ClampBounds {
        clamp: ClampCert,
        inner: Bound,
    },
    Exact {
        left: Bound,
        right: Bound,
        tight: Bound,
    },
    Same(Term),
    Lost(Term, i64, i64),
    ByNeg(Bound),
    ByAddRight(Bound, Bound),
    BySubRight(Bound, Bound),
    ByAddLeft(Bound, Bound),
    BySubLeft(Bound, Bound),
    BySum(Bound),
    ByDiff(Bound),
    ByLeft(Bound),
    ByRight(Bound),
    ByBilinear(Bound),
    ByBilinearAlt(Bound),
    ShrDiff {
        left: Bound,
        right: Bound,
        diff: Bound,
        shift: u8,
    },
    ClampBothDiff {
        left_clamp: ClampCert,
        right_clamp: ClampCert,
        left_inner: Bound,
        right_inner: Bound,
        diff: Bound,
    },
    ClampRightDiff {
        right_clamp: ClampCert,
        left_inner: Bound,
        right_inner: Bound,
        diff: Bound,
    },
    ClampLeftDiff {
        left_clamp: ClampCert,
        left_inner: Bound,
        right_inner: Bound,
        diff: Bound,
    },
    ByAlgebra {
        target: Term,
        paired: Term,
        atoms: Vec<RingAtom>,
        inner: Bound,
    },
}

impl Bound {
    /// A bound `[lo, hi]` justified by `rule`.
    pub fn new(lo: i64, hi: i64, rule: Rule) -> Self {
        Self {
            lo,
            hi,
            rule: Box::new(rule),
        }
    }

    /// The same interval, justified by a rule built from this bound.
    pub fn via(self, f: impl FnOnce(Bound) -> Rule) -> Self {
        Self::new(self.lo, self.hi, f(self))
    }

    /// `hi - lo`, exact.
    pub fn width(&self) -> i128 {
        (self.hi as i128) - (self.lo as i128)
    }
}

/// Whether a completed certificate rests on an algebraic (ring) step anywhere.
pub fn uses_algebra_cert(c: &Certificate) -> bool {
    match c {
        Certificate::Both(a, b) => uses_algebra_cert(a) || uses_algebra_cert(b),
        Certificate::Ordered { left, right, .. } => {
            uses_algebra_bound(left) || uses_algebra_bound(right)
        }
    }
}

/// Whether a completed bound rests on an algebraic (ring) step anywhere.
pub fn uses_algebra_bound(b: &Bound) -> bool {
    match b.rule.as_ref() {
        Rule::ByAlgebra { .. } => true,
        Rule::Literal(_) | Rule::WordBounds(_) | Rule::Mask(..) | Rule::Same(_) | Rule::Lost(..) => {
            false
        }
        Rule::HighMask(_, x)
        | Rule::LowMaskBounds { inner: x, .. }
        | Rule::ByMask(_, x)
        | Rule::ByOffset(_, x)
        | Rule::Neg(x)
        | Rule::Shl(x, _)
        | Rule::Shr(x, _)
        | Rule::GuardRefine { base: x, .. }
        | Rule::ClampBounds { inner: x, .. }
        | Rule::ByNeg(x)
        | Rule::BySum(x)
        | Rule::ByDiff(x)
        | Rule::ByLeft(x)
        | Rule::ByRight(x)
        | Rule::ByBilinear(x)
        | Rule::ByBilinearAlt(x) => uses_algebra_bound(x),
        Rule::Add(x, y)
        | Rule::Sub(x, y)
        | Rule::Mul(x, y)
        | Rule::Choose { yes: x, no: y, .. }
        | Rule::ChooseWith { yes: x, no: y, .. }
        | Rule::ByAddRight(x, y)
        | Rule::BySubRight(x, y)
        | Rule::ByAddLeft(x, y)
        | Rule::BySubLeft(x, y)
        | Rule::ByLowMaskRight {
            right_bound: x,
            diff: y,
            ..
        }
        | Rule::ByLowMaskLeft {
            left_bound: x,
            diff: y,
            ..
        } => uses_algebra_bound(x) || uses_algebra_bound(y),
        Rule::Exact { left, right, tight } => {
            uses_algebra_bound(left) || uses_algebra_bound(right) || uses_algebra_bound(tight)
        }
        Rule::ShrDiff {
            left, right, diff, ..
        }
        | Rule::ClampBothDiff {
            left_inner: left,
            right_inner: right,
            diff,
            ..
        }
        | Rule::ClampRightDiff {
            left_inner: left,
            right_inner: right,
            diff,
            ..
        }
        | Rule::ClampLeftDiff {
            left_inner: left,
            right_inner: right,
            diff,
            ..
        } => uses_algebra_bound(left) || uses_algebra_bound(right) || uses_algebra_bound(diff),
    }
}
