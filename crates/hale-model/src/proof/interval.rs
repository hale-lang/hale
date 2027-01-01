//! The signed interval certificate: what the interval prover (the
//! analyzer's `proof::interval`) found for a goal, as data the Lean
//! emitter renders and a replay rechecks. All bounds are inclusive. The
//! search that produces it stays with the analyzer; this is its result.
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
    pub fn new(lo: i64, hi: i64, rule: Rule) -> Self {
        Self {
            lo,
            hi,
            rule: Box::new(rule),
        }
    }

    pub fn via(self, f: impl FnOnce(Bound) -> Rule) -> Self {
        Self::new(self.lo, self.hi, f(self))
    }

    pub fn width(&self) -> i128 {
        (self.hi as i128) - (self.lo as i128)
    }
}
