//! Synthesize signed interval proofs over the already substituted goal.
//! All bounds are inclusive. Correlation improves the bound on a
//! subtraction only after the uncorrelated range excludes signed wrap.
use hale_model::proof::{algebra::RingAtom, Assignment, Compare, Condition, Term};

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

pub fn uses_algebra_cert(c: &Certificate) -> bool {
    match c {
        Certificate::Both(a, b) => uses_algebra_cert(a) || uses_algebra_cert(b),
        Certificate::Ordered { left, right, .. } => {
            uses_algebra_bound(left) || uses_algebra_bound(right)
        }
    }
}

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

pub(super) fn candidate(goal: &Condition<usize>) -> bool {
    match goal {
        Condition::And(a, b) => candidate(a) && candidate(b),
        Condition::Compare(Compare::Lt | Compare::Le | Compare::Gt | Compare::Ge, ..) => true,
        _ => false,
    }
}

const MAX_DIFF_STEPS: usize = 8_192;

struct SearchState {
    steps: usize,
    exhausted: bool,
    bound_memo: std::collections::HashMap<Term, Option<Bound>>,
    diff_memo: std::collections::HashMap<(Term, Term, u8, bool), Option<Bound>>,
}

impl SearchState {
    fn new() -> Self {
        Self {
            steps: MAX_DIFF_STEPS,
            exhausted: false,
            bound_memo: std::collections::HashMap::new(),
            diff_memo: std::collections::HashMap::new(),
        }
    }

    fn step(&mut self) -> bool {
        if let Some(next) = self.steps.checked_sub(1) {
            self.steps = next;
            true
        } else {
            self.exhausted = true;
            false
        }
    }
}

pub(super) fn certify(goal: &Condition<usize>) -> Option<Certificate> {
    let mut state = SearchState::new();
    certify_with_state(goal, &mut state)
}

fn certify_with_state(goal: &Condition<usize>, state: &mut SearchState) -> Option<Certificate> {
    match goal {
        Condition::And(a, b) => Some(Certificate::Both(
            certify_with_state(a, state)?.into(),
            certify_with_state(b, state)?.into(),
        )),
        Condition::Compare(op, x, y) => {
            let (x, y) = match op {
                Compare::Lt | Compare::Le => (x, y),
                Compare::Gt | Compare::Ge => (y, x),
                _ => return None,
            };
            let left = bound_with_state(x, state)?;
            let right = bound_with_state(y, state)?;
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

    fn width(&self) -> i128 {
        (self.hi as i128) - (self.lo as i128)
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

fn const_word_val(t: &Term) -> Option<i64> {
    match t {
        Term::Lit(k) => Some(*k),
        Term::Neg(x) => {
            let Term::Lit(n) = **x else { return None };
            n.checked_neg()
        }
        _ => None,
    }
}

fn recognize_clamp_node(t: &Term) -> Option<ClampCert> {
    let Term::If(cond, yes, no) = t else {
        return None;
    };
    let Condition::Compare(op, lhs, rhs) = cond.as_ref() else {
        return None;
    };

    let try_step = |kind: ClampStepKind,
                    is_lower: bool,
                    cand_x: &Term,
                    cmp_term: &Term,
                    c_term: &Term,
                    rest_term: &Term|
     -> Option<ClampCert> {
        let cmp_val = const_word_val(cmp_term)?;
        let c_val = const_word_val(c_term)?;
        let rest_cert = if rest_term == cand_x {
            ClampCert {
                term: cand_x.clone(),
                inner: cand_x.clone(),
                lo: i64::MIN,
                hi: i64::MAX,
                rule: ClampRule::Id(cand_x.clone()),
            }
        } else {
            let sub_cert = recognize_clamp_node(rest_term)?;
            if &sub_cert.inner != cand_x {
                return None;
            }
            sub_cert
        };
        if c_val < rest_cert.lo || c_val > rest_cert.hi {
            return None;
        }
        let threshold_ok = match kind {
            ClampStepKind::LowerLt
            | ClampStepKind::LowerGeSwap
            | ClampStepKind::UpperGe
            | ClampStepKind::UpperLtSwap => {
                cmp_val == c_val || c_val.checked_add(1) == Some(cmp_val)
            }
            ClampStepKind::LowerLe
            | ClampStepKind::LowerGtSwap
            | ClampStepKind::UpperGt
            | ClampStepKind::UpperLeSwap => {
                cmp_val == c_val || cmp_val.checked_add(1) == Some(c_val)
            }
        };
        if !threshold_ok {
            return None;
        }
        let (lo, hi) = if is_lower {
            (c_val, rest_cert.hi)
        } else {
            (rest_cert.lo, c_val)
        };
        Some(ClampCert {
            term: t.clone(),
            inner: cand_x.clone(),
            lo,
            hi,
            rule: ClampRule::Step {
                kind,
                x: cand_x.clone(),
                cmp: cmp_term.clone(),
                c: c_term.clone(),
                rest_term: rest_term.clone(),
                rest: Box::new(rest_cert.rule),
            },
        })
    };

    // Match the exact Lean `<` / `≤` orientation produced by `replay::condition`:
    // `(Lt, a, b)` and `(Gt, b, a)` both denote `a.toInt < b.toInt`.
    // `(Le, a, b)` and `(Ge, b, a)` both denote `a.toInt ≤ b.toInt`.
    let (strict, low_side, high_side) = match op {
        Compare::Lt => (true, lhs, rhs),
        Compare::Gt => (true, rhs, lhs),
        Compare::Le => (false, lhs, rhs),
        Compare::Ge => (false, rhs, lhs),
        Compare::Eq | Compare::Ne => return None,
    };

    if strict {
        // Guard denotes `low_side.toInt < high_side.toInt`.
        // Case 1: `x = low_side, cmp = high_side` (`if x < cmp then yes else no`)
        if let Some(cert) = try_step(ClampStepKind::LowerLt, true, low_side, high_side, yes, no) {
            return Some(cert);
        }
        if let Some(cert) =
            try_step(ClampStepKind::UpperLtSwap, false, low_side, high_side, no, yes)
        {
            return Some(cert);
        }
        // Case 2: `cmp = low_side, x = high_side` (`if cmp < x then yes else no`)
        if let Some(cert) = try_step(ClampStepKind::UpperGt, false, high_side, low_side, yes, no) {
            return Some(cert);
        }
        if let Some(cert) =
            try_step(ClampStepKind::LowerGtSwap, true, high_side, low_side, no, yes)
        {
            return Some(cert);
        }
    } else {
        // Guard denotes `low_side.toInt ≤ high_side.toInt`.
        // Case 1: `x = low_side, cmp = high_side` (`if x ≤ cmp then yes else no`)
        if let Some(cert) = try_step(ClampStepKind::LowerLe, true, low_side, high_side, yes, no) {
            return Some(cert);
        }
        if let Some(cert) =
            try_step(ClampStepKind::UpperLeSwap, false, low_side, high_side, no, yes)
        {
            return Some(cert);
        }
        // Case 2: `cmp = low_side, x = high_side` (`if cmp ≤ x then yes else no`)
        if let Some(cert) = try_step(ClampStepKind::UpperGe, false, high_side, low_side, yes, no) {
            return Some(cert);
        }
        if let Some(cert) =
            try_step(ClampStepKind::LowerGeSwap, true, high_side, low_side, no, yes)
        {
            return Some(cert);
        }
    }
    None
}

#[derive(Clone)]
struct GuardFact {
    target: Term,
    bound: Bound,
}

#[derive(Clone, Default)]
struct GuardEnv {
    depth: usize,
    facts: Vec<GuardFact>,
}

impl GuardEnv {
    fn lookup(&self, t: &Term) -> Option<Bound> {
        self.facts
            .iter()
            .rev()
            .find(|f| &f.target == t)
            .map(|f| f.bound.clone())
    }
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

/// Certify an unconditional value range `[lo, hi]` for a word expression
/// (for example a saturated output channel in `[-128, 127]` or `[0, 255]`).
pub fn term_bound(t: &Term) -> Option<Bound> {
    bound(t)
}

/// Certify a correlated mathematical error bound `[lo, hi]` on `reference - approx`
/// after proving that `reference - approx` does not wrap in 64-bit signed arithmetic.
pub fn difference_bound(reference: &Term, approx: &Term) -> Option<Bound> {
    let diff = Term::Sub(Box::new(reference.clone()), Box::new(approx.clone()));
    let cert = bound(&diff)?;
    matches!(cert.rule.as_ref(), Rule::Exact { .. }).then_some(cert)
}

fn low_mask_bits(k: i64) -> Option<u8> {
    if k <= 0 {
        return None;
    }
    let next = (k as u64).checked_add(1)?;
    if !next.is_power_of_two() {
        return None;
    }
    let bits = next.trailing_zeros() as u8;
    (bits < 63).then_some(bits)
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
    let mut state = SearchState::new();
    bound_with_state(t, &mut state)
}

fn bound_with_state(t: &Term, state: &mut SearchState) -> Option<Bound> {
    bound_in_env(t, &GuardEnv::default(), state)
}

fn guard_refinements(
    cond: &Condition<usize>,
    env: &GuardEnv,
    hyp_yes: &str,
    hyp_no: &str,
    state: &mut SearchState,
) -> Option<(Option<GuardFact>, Option<GuardFact>)> {
    let Condition::Compare(op, lhs, rhs) = cond else {
        return None;
    };
    let (strict, low_side, high_side) = match op {
        Compare::Lt => (true, lhs, rhs),
        Compare::Gt => (true, rhs, lhs),
        Compare::Le => (false, lhs, rhs),
        Compare::Ge => (false, rhs, lhs),
        Compare::Eq | Compare::Ne => return None,
    };

    if let Some(k) = const_word_val(high_side) {
        // `low_side < k` or `low_side ≤ k`
        let base = bound_in_env(low_side, env, state)
            .unwrap_or_else(|| Bound::new(i64::MIN, i64::MAX, Rule::WordBounds(low_side.clone())));
        let yes_fact = if strict {
            k.checked_sub(1).and_then(|hi_cap| {
                let hi = base.hi.min(hi_cap);
                (base.lo <= hi).then(|| GuardFact {
                    target: low_side.clone(),
                    bound: Bound::new(
                        base.lo,
                        hi,
                        Rule::GuardRefine {
                            kind: RefineKind::Lt,
                            hyp: hyp_yes.to_owned(),
                            threshold: high_side.clone(),
                            base: base.clone(),
                        },
                    ),
                })
            })
        } else {
            let hi = base.hi.min(k);
            (base.lo <= hi).then(|| GuardFact {
                target: low_side.clone(),
                bound: Bound::new(
                    base.lo,
                    hi,
                    Rule::GuardRefine {
                        kind: RefineKind::Le,
                        hyp: hyp_yes.to_owned(),
                        threshold: high_side.clone(),
                        base: base.clone(),
                    },
                ),
            })
        };
        let no_fact = if strict {
            let lo = base.lo.max(k);
            (lo <= base.hi).then(|| GuardFact {
                target: low_side.clone(),
                bound: Bound::new(
                    lo,
                    base.hi,
                    Rule::GuardRefine {
                        kind: RefineKind::NotLt,
                        hyp: hyp_no.to_owned(),
                        threshold: high_side.clone(),
                        base,
                    },
                ),
            })
        } else {
            k.checked_add(1).and_then(|lo_cap| {
                let lo = base.lo.max(lo_cap);
                (lo <= base.hi).then(|| GuardFact {
                    target: low_side.clone(),
                    bound: Bound::new(
                        lo,
                        base.hi,
                        Rule::GuardRefine {
                            kind: RefineKind::NotLe,
                            hyp: hyp_no.to_owned(),
                            threshold: high_side.clone(),
                            base,
                        },
                    ),
                })
            })
        };
        return Some((yes_fact, no_fact));
    }

    if let Some(k) = const_word_val(low_side) {
        // `k < high_side` or `k ≤ high_side`
        // Note: in `Interval.lean`, `refineLt` expects `x.toInt < k.toInt`.
        // When the literal `k` is on the left (`k < x`), `¬ (k < x)` is `x ≤ k`
        // (`refineNotLt` gives `lo ≤ max a k` on `low_side`, not `high_side`).
        // Wait: for `k < high_side`, `high_side` is the second operand!
        // `Interval.lean`'s `refine*` take `x` on the LEFT of `<` / `≤`, so only
        // refine when `target` is `low_side` (`x < k`, `x ≤ k`, `k > x`, `k ≥ x`).
        let _ = k;
    }
    None
}

fn bound_in_env(t: &Term, env: &GuardEnv, state: &mut SearchState) -> Option<Bound> {
    if let Some(refined) = env.lookup(t) {
        return Some(refined);
    }
    if env.facts.is_empty() {
        if let Some(cached) = state.bound_memo.get(t) {
            return cached.clone();
        }
    }
    let res = match t {
        Term::Lit(k) => Some(Bound::new(*k, *k, Rule::Literal(t.clone()))),
        Term::Neg(x) => {
            if let Term::Lit(n) = **x {
                let k = n.checked_neg()?;
                return Some(Bound::new(k, k, Rule::Literal(t.clone())));
            }
            let bx = bound_in_env(x, env, state)?;
            let lo = bx.hi.checked_neg()?;
            let hi = bx.lo.checked_neg()?;
            Some(Bound::new(lo, hi, Rule::Neg(bx)))
        }
        Term::Shl(x, k) => {
            if *k >= 63 {
                return None;
            }
            let bx = bound_in_env(x, env, state)?;
            let scale = 1i64 << (*k as u32);
            let lo = bx.lo.checked_mul(scale)?;
            let hi = bx.hi.checked_mul(scale)?;
            Some(Bound::new(lo, hi, Rule::Shl(bx, *k)))
        }
        Term::Shr(x, k) => {
            if *k >= 64 {
                return None;
            }
            let bx = bound_in_env(x, env, state)?;
            if bx.lo < 0 {
                return None;
            }
            let (lo, hi) = if *k == 63 {
                (0, 0)
            } else {
                (bx.lo >> (*k as u32), bx.hi >> (*k as u32))
            };
            Some(Bound::new(lo, hi, Rule::Shr(bx, *k)))
        }
        Term::BitAnd(x, m) => {
            if let Some((word, k)) = mask(t) {
                if let Some(bits) = low_mask_bits(k) {
                    if let Some(bx) = bound_in_env(word, env, state) {
                        if bx.lo >= 0 && bx.hi <= k && (bx.lo, bx.hi) != (0, k) {
                            return Some(Bound::new(
                                bx.lo,
                                bx.hi,
                                Rule::LowMaskBounds {
                                    mask: (**m).clone(),
                                    bits,
                                    inner: bx,
                                },
                            ));
                        }
                    }
                }
                return Some(Bound::new(0, k, Rule::Mask(word.clone(), k)));
            }
            let loss = discarded(m)?;
            let input = bound_in_env(x, env, state)?;
            Some(Bound::new(
                input.lo.checked_sub(loss)?,
                input.hi,
                Rule::HighMask((**m).clone(), input),
            ))
        }
        Term::Add(x, y) => sum(bound_in_env(x, env, state)?, bound_in_env(y, env, state)?),
        Term::Mul(x, y) => product(bound_in_env(x, env, state)?, bound_in_env(y, env, state)?),
        Term::Sub(x, y) => {
            let (left, right) = (bound_in_env(x, env, state)?, bound_in_env(y, env, state)?);
            let lo = left.lo.checked_sub(right.hi)?;
            let hi = left.hi.checked_sub(right.lo)?;
            if env.facts.is_empty() {
                if let Some(tight) = difference_with_depth(x, y, 2, true, state) {
                    if tight.lo >= lo && tight.hi <= hi && (tight.lo, tight.hi) != (lo, hi) {
                        let out = Some(Bound::new(
                            tight.lo,
                            tight.hi,
                            Rule::Exact { left, right, tight },
                        ));
                        if !state.exhausted {
                            state.bound_memo.insert(t.clone(), out.clone());
                        }
                        return out;
                    }
                }
            }
            Some(Bound::new(lo, hi, Rule::Sub(left, right)))
        }
        Term::If(cond, yes, no) => {
            if let Some(clamp) = recognize_clamp_node(t) {
                let inner = bound_in_env(&clamp.inner, env, state).unwrap_or_else(|| {
                    Bound::new(
                        i64::MIN,
                        i64::MAX,
                        Rule::WordBounds(clamp.inner.clone()),
                    )
                });
                let lo = clamp.lo.max(clamp.hi.min(inner.lo));
                let hi = clamp.lo.max(clamp.hi.min(inner.hi));
                let out = Some(Bound::new(lo, hi, Rule::ClampBounds { clamp, inner }));
                if env.facts.is_empty() && !state.exhausted {
                    state.bound_memo.insert(t.clone(), out.clone());
                }
                return out;
            }
            if env.depth < 8 {
                let hyp_yes = format!("hif_p_{}", env.depth);
                let hyp_no = format!("hif_np_{}", env.depth);
                if let Some((yes_fact, no_fact)) =
                    guard_refinements(cond, env, &hyp_yes, &hyp_no, state)
                {
                    if yes_fact.is_some() || no_fact.is_some() {
                        let mut env_yes = env.clone();
                        env_yes.depth += 1;
                        if let Some(f) = yes_fact {
                            env_yes.facts.push(f);
                        }
                        let mut env_no = env.clone();
                        env_no.depth += 1;
                        if let Some(f) = no_fact {
                            env_no.facts.push(f);
                        }
                        if let (Some(by), Some(bn)) = (
                            bound_in_env(yes, &env_yes, state),
                            bound_in_env(no, &env_no, state),
                        ) {
                            let out = Some(Bound::new(
                                by.lo.min(bn.lo),
                                by.hi.max(bn.hi),
                                Rule::ChooseWith {
                                    cond: (**cond).clone(),
                                    hyp_yes,
                                    hyp_no,
                                    yes: by,
                                    no: bn,
                                },
                            ));
                            if env.facts.is_empty() && !state.exhausted {
                                state.bound_memo.insert(t.clone(), out.clone());
                            }
                            return out;
                        }
                    }
                }
            }
            let by = bound_in_env(yes, env, state)?;
            let bn = bound_in_env(no, env, state)?;
            Some(Bound::new(
                by.lo.min(bn.lo),
                by.hi.max(bn.hi),
                Rule::Choose {
                    cond: (**cond).clone(),
                    yes: by,
                    no: bn,
                },
            ))
        }
        _ => None,
    };
    if env.facts.is_empty() && !state.exhausted {
        state.bound_memo.insert(t.clone(), res.clone());
    }
    res
}

fn pick_tighter(current: &mut Option<Bound>, candidate: Option<Bound>) {
    let Some(cand) = candidate else { return };
    match current {
        None => *current = Some(cand),
        Some(prev) if cand.width() < prev.width() => *current = Some(cand),
        Some(_) => {}
    }
}

// Identities here are word identities. The outer Exact rule separately
// proves that interpreting the final difference as an integer is valid.
#[cfg(test)]
fn difference(x: &Term, y: &Term) -> Option<Bound> {
    let mut state = SearchState::new();
    difference_with_depth(x, y, 2, true, &mut state)
}

fn difference_with_depth(
    x: &Term,
    y: &Term,
    alg_depth: u8,
    allow_offset: bool,
    state: &mut SearchState,
) -> Option<Bound> {
    if x == y {
        return Some(Bound::new(0, 0, Rule::Same(x.clone())));
    }
    let key = (x.clone(), y.clone(), alg_depth, allow_offset);
    if let Some(cached) = state.diff_memo.get(&key) {
        return cached.clone();
    }
    if !state.step() {
        return None;
    }
    let res = difference_uncached(x, y, alg_depth, allow_offset, state);
    if !state.exhausted {
        state.diff_memo.insert(key, res.clone());
    }
    res
}

fn difference_uncached(
    x: &Term,
    y: &Term,
    alg_depth: u8,
    allow_offset: bool,
    state: &mut SearchState,
) -> Option<Bound> {
    // Saturation / clamp error propagation.
    let cx = recognize_clamp_node(x);
    let cy = recognize_clamp_node(y);
    if let (Some(lc), Some(rc)) = (&cx, &cy) {
        if (lc.lo, lc.hi) == (rc.lo, rc.hi) {
            if let (Some(hu), Some(hv), Some(hdiff)) = (
                bound_with_state(&lc.inner, state),
                bound_with_state(&rc.inner, state),
                difference_with_depth(&lc.inner, &rc.inner, alg_depth, true, state),
            ) {
                if hu.lo.checked_sub(hv.hi).is_some() && hu.hi.checked_sub(hv.lo).is_some() {
                    let lo = 0i64.min(hdiff.lo);
                    let hi = 0i64.max(hdiff.hi);
                    return Some(Bound::new(
                        lo,
                        hi,
                        Rule::ClampBothDiff {
                            left_clamp: lc.clone(),
                            right_clamp: rc.clone(),
                            left_inner: hu,
                            right_inner: hv,
                            diff: hdiff,
                        },
                    ));
                }
            }
        }
    }
    if let Some(rc) = &cy {
        if let (Some(hu), Some(hv), Some(hdiff)) = (
            bound_with_state(x, state),
            bound_with_state(&rc.inner, state),
            difference_with_depth(x, &rc.inner, alg_depth, true, state),
        ) {
            if hu.lo.checked_sub(hv.hi).is_some() && hu.hi.checked_sub(hv.lo).is_some() {
                if let (Some(clip_lo), Some(clip_hi)) =
                    (hu.lo.checked_sub(rc.lo), hu.hi.checked_sub(rc.hi))
                {
                    let lo = clip_lo.min(0i64.min(hdiff.lo));
                    let hi = clip_hi.max(0i64.max(hdiff.hi));
                    return Some(Bound::new(
                        lo,
                        hi,
                        Rule::ClampRightDiff {
                            right_clamp: rc.clone(),
                            left_inner: hu,
                            right_inner: hv,
                            diff: hdiff,
                        },
                    ));
                }
            }
        }
    }
    if let Some(lc) = &cx {
        if let (Some(hu), Some(hv), Some(hdiff)) = (
            bound_with_state(&lc.inner, state),
            bound_with_state(y, state),
            difference_with_depth(&lc.inner, y, alg_depth, true, state),
        ) {
            if hu.lo.checked_sub(hv.hi).is_some() && hu.hi.checked_sub(hv.lo).is_some() {
                if let (Some(clip_lo), Some(clip_hi)) =
                    (lc.lo.checked_sub(hv.hi), lc.hi.checked_sub(hv.lo))
                {
                    let lo = clip_lo.min(0i64.min(hdiff.lo));
                    let hi = clip_hi.max(0i64.max(hdiff.hi));
                    return Some(Bound::new(
                        lo,
                        hi,
                        Rule::ClampLeftDiff {
                            left_clamp: lc.clone(),
                            left_inner: hu,
                            right_inner: hv,
                            diff: hdiff,
                        },
                    ));
                }
            }
        }
    }

    if let Term::BitAnd(base, m) = y {
        if let Some((_, k)) = mask(y) {
            if let Some(bits) = low_mask_bits(k) {
                if let Some(hy) = bound_with_state(base, state) {
                    if hy.lo >= 0 && hy.hi <= k {
                        if let Some(hdiff) =
                            difference_with_depth(x, base, alg_depth, allow_offset, state)
                        {
                            return Some(Bound::new(
                                hdiff.lo,
                                hdiff.hi,
                                Rule::ByLowMaskRight {
                                    mask: (**m).clone(),
                                    bits,
                                    right_bound: hy,
                                    diff: hdiff,
                                },
                            ));
                        }
                    }
                }
            }
        }
        if let Some(loss) = discarded(m) {
            if let Some(before) = difference_with_depth(x, base, alg_depth, true, state) {
                if let Some(hi) = before.hi.checked_add(loss) {
                    return Some(Bound::new(
                        before.lo,
                        hi,
                        Rule::ByMask((**m).clone(), before),
                    ));
                }
            }
        }
    }
    if let Term::BitAnd(base, m) = x {
        if let Some((_, k)) = mask(x) {
            if let Some(bits) = low_mask_bits(k) {
                if let Some(hx) = bound_with_state(base, state) {
                    if hx.lo >= 0 && hx.hi <= k {
                        if let Some(hdiff) =
                            difference_with_depth(base, y, alg_depth, allow_offset, state)
                        {
                            return Some(Bound::new(
                                hdiff.lo,
                                hdiff.hi,
                                Rule::ByLowMaskLeft {
                                    mask: (**m).clone(),
                                    bits,
                                    left_bound: hx,
                                    diff: hdiff,
                                },
                            ));
                        }
                    }
                }
            }
        }
    }

    let direct = match (x, y) {
        (_, Term::Add(base, offset)) if x == base.as_ref() => {
            bound_with_state(offset, state).and_then(|delta| {
                Some(Bound::new(
                    delta.hi.checked_neg()?,
                    delta.lo.checked_neg()?,
                    Rule::ByOffset(x.clone(), delta),
                ))
            })
        }
        (Term::BitAnd(..), Term::BitAnd(..)) => {
            if let (Some((a, m)), Some((b, n))) = (mask(x), mask(y)) {
                (a == b && m & n == n)
                    .then(|| Bound::new(0, m & !n, Rule::Lost(a.clone(), m, n)))
            } else {
                None
            }
        }
        (Term::Neg(a), Term::Neg(b)) => {
            difference_with_depth(a, b, alg_depth, allow_offset, state).and_then(|d| {
                Some(Bound::new(
                    d.hi.checked_neg()?,
                    d.lo.checked_neg()?,
                    Rule::ByNeg(d),
                ))
            })
        }
        (Term::Add(a, b), Term::Add(c, d)) => {
            if let (Some(da), Some(db)) = (
                difference_with_depth(a, c, alg_depth, false, state),
                difference_with_depth(b, d, alg_depth, false, state),
            ) {
                let is_sum = |t: &Term| matches!(t, Term::Add(..) | Term::Sub(..) | Term::Neg(..));
                let cross_alg = alg_depth > 0
                    && (is_sum(a) || is_sum(b) || is_sum(c) || is_sum(d))
                    && da.width() > 0
                    && db.width() > 0
                    && (uses_algebra_bound(&da) || uses_algebra_bound(&db));
                let mut cand = sum(da, db).map(|s| s.via(Rule::BySum));
                if cross_alg {
                    pick_tighter(&mut cand, algebraic_difference(x, y, alg_depth - 1, state));
                }
                cand
            } else {
                None
            }
        }
        (Term::Sub(a, b), Term::Sub(c, d)) => {
            if let (Some(da), Some(db)) = (
                difference_with_depth(a, c, alg_depth, false, state),
                difference_with_depth(b, d, alg_depth, false, state),
            ) {
                let is_sum = |t: &Term| matches!(t, Term::Add(..) | Term::Sub(..) | Term::Neg(..));
                let cross_alg = alg_depth > 0
                    && (is_sum(a) || is_sum(b) || is_sum(c) || is_sum(d))
                    && da.width() > 0
                    && db.width() > 0
                    && (uses_algebra_bound(&da) || uses_algebra_bound(&db));
                let mut cand = sub(da, db).map(|s| s.via(Rule::ByDiff));
                if cross_alg {
                    pick_tighter(&mut cand, algebraic_difference(x, y, alg_depth - 1, state));
                }
                cand
            } else {
                None
            }
        }
        (Term::Mul(a, b), Term::Mul(c, d)) if a == c => {
            if let (Some(ba), Some(dbd)) = (
                bound_with_state(a, state),
                difference_with_depth(b, d, alg_depth, true, state),
            ) {
                product(ba, dbd).map(|p| p.via(Rule::ByLeft))
            } else {
                None
            }
        }
        (Term::Mul(a, b), Term::Mul(c, d)) if b == d => {
            if let (Some(dac), Some(bb)) = (
                difference_with_depth(a, c, alg_depth, true, state),
                bound_with_state(b, state),
            ) {
                product(dac, bb).map(|p| p.via(Rule::ByRight))
            } else {
                None
            }
        }
        (Term::Mul(a, b), Term::Mul(c, d)) => {
            let mut best = None;
            if let Some(dac) = difference_with_depth(a, c, alg_depth, true, state) {
                if let Some(dbd) = difference_with_depth(b, d, alg_depth, true, state) {
                    if let (Some(ba), Some(bd)) =
                        (bound_with_state(a, state), bound_with_state(d, state))
                    {
                        let c1 = product(ba, dbd.clone())
                            .zip(product(dac.clone(), bd))
                            .and_then(|(p1, p2)| sum(p1, p2))
                            .map(|s| s.via(Rule::ByBilinear));
                        pick_tighter(&mut best, c1);
                    }
                    if let (Some(bb), Some(bc)) =
                        (bound_with_state(b, state), bound_with_state(c, state))
                    {
                        let c2 = product(dac, bb)
                            .zip(product(bc, dbd))
                            .and_then(|(p1, p2)| sum(p1, p2))
                            .map(|s| s.via(Rule::ByBilinearAlt));
                        pick_tighter(&mut best, c2);
                    }
                }
            }
            best
        }
        (Term::Shr(v, k1), Term::Shr(u, k2)) if k1 == k2 && *k1 < 63 => {
            if let (Some(hv), Some(hu)) = (bound_with_state(v, state), bound_with_state(u, state))
            {
                if hv.lo >= 0
                    && hu.lo >= 0
                    && hv.lo.checked_sub(hu.hi).is_some()
                    && hv.hi.checked_sub(hu.lo).is_some()
                {
                    difference_with_depth(v, u, alg_depth, true, state).and_then(|hdiff| {
                        let s: i128 = 1i128 << (*k1 as u32);
                        let lo128 = (hdiff.lo as i128).div_euclid(s);
                        let hi128 = -((-(hdiff.hi as i128)).div_euclid(s));
                        let lo = i64::try_from(lo128).ok()?;
                        let hi = i64::try_from(hi128).ok()?;
                        Some(Bound::new(
                            lo,
                            hi,
                            Rule::ShrDiff {
                                left: hv,
                                right: hu,
                                diff: hdiff,
                                shift: *k1,
                            },
                        ))
                    })
                } else {
                    None
                }
            } else {
                None
            }
        }
        _ => None,
    };
    let mut best = direct;
    if best.is_none() && allow_offset {
        // Peel a single unmatched outer bias/offset without exponential re-peeling.
        if let Term::Add(y_core, z) = y {
            if let Some(bz) = bound_with_state(z, state) {
                if let Some(dxy) = difference_with_depth(x, y_core, 0, false, state) {
                    if let (Some(lo), Some(hi)) =
                        (dxy.lo.checked_sub(bz.hi), dxy.hi.checked_sub(bz.lo))
                    {
                        pick_tighter(
                            &mut best,
                            Some(Bound::new(lo, hi, Rule::ByAddRight(dxy, bz))),
                        );
                    }
                }
            }
        }
        if let Term::Sub(y_core, z) = y {
            if let Some(bz) = bound_with_state(z, state) {
                if let Some(dxy) = difference_with_depth(x, y_core, 0, false, state) {
                    if let (Some(lo), Some(hi)) =
                        (dxy.lo.checked_add(bz.lo), dxy.hi.checked_add(bz.hi))
                    {
                        pick_tighter(
                            &mut best,
                            Some(Bound::new(lo, hi, Rule::BySubRight(dxy, bz))),
                        );
                    }
                }
            }
        }
        if let Term::Add(x_core, z) = x {
            if let Some(bz) = bound_with_state(z, state) {
                if let Some(dxy) = difference_with_depth(x_core, y, 0, false, state) {
                    if let (Some(lo), Some(hi)) =
                        (dxy.lo.checked_add(bz.lo), dxy.hi.checked_add(bz.hi))
                    {
                        pick_tighter(
                            &mut best,
                            Some(Bound::new(lo, hi, Rule::ByAddLeft(dxy, bz))),
                        );
                    }
                }
            }
        }
        if let Term::Sub(x_core, z) = x {
            if let Some(bz) = bound_with_state(z, state) {
                if let Some(dxy) = difference_with_depth(x_core, y, 0, false, state) {
                    if let (Some(lo), Some(hi)) =
                        (dxy.lo.checked_sub(bz.hi), dxy.hi.checked_sub(bz.lo))
                    {
                        pick_tighter(
                            &mut best,
                            Some(Bound::new(lo, hi, Rule::BySubLeft(dxy, bz))),
                        );
                    }
                }
            }
        }
    }

    if best.is_none() && alg_depth > 0 {
        best = algebraic_difference(x, y, alg_depth - 1, state);
    }
    best
}

const MAX_FLATTEN_SUMMANDS: usize = 32;

fn flatten_signed_sum(
    t: &Term,
    positive: bool,
    distribute_mul: bool,
    pos: &mut Vec<Term>,
    neg: &mut Vec<Term>,
) -> bool {
    if pos.len() + neg.len() > MAX_FLATTEN_SUMMANDS {
        return false;
    }
    match t {
        Term::Lit(0) => true,
        Term::Add(a, b) => {
            flatten_signed_sum(a, positive, distribute_mul, pos, neg)
                && flatten_signed_sum(b, positive, distribute_mul, pos, neg)
        }
        Term::Sub(a, b) => {
            flatten_signed_sum(a, positive, distribute_mul, pos, neg)
                && flatten_signed_sum(b, !positive, distribute_mul, pos, neg)
        }
        Term::Neg(a) => flatten_signed_sum(a, !positive, distribute_mul, pos, neg),
        Term::Mul(a, b)
            if distribute_mul
                && matches!(b.as_ref(), Term::Add(..) | Term::Sub(..) | Term::Neg(..))
                && pos.len() + neg.len() + 2 <= MAX_FLATTEN_SUMMANDS =>
        {
            match b.as_ref() {
                Term::Add(u, v) => {
                    flatten_signed_sum(
                        &Term::Mul(a.clone(), u.clone()),
                        positive,
                        distribute_mul,
                        pos,
                        neg,
                    ) && flatten_signed_sum(
                        &Term::Mul(a.clone(), v.clone()),
                        positive,
                        distribute_mul,
                        pos,
                        neg,
                    )
                }
                Term::Sub(u, v) => {
                    flatten_signed_sum(
                        &Term::Mul(a.clone(), u.clone()),
                        positive,
                        distribute_mul,
                        pos,
                        neg,
                    ) && flatten_signed_sum(
                        &Term::Mul(a.clone(), v.clone()),
                        !positive,
                        distribute_mul,
                        pos,
                        neg,
                    )
                }
                Term::Neg(u) => flatten_signed_sum(
                    &Term::Mul(a.clone(), u.clone()),
                    !positive,
                    distribute_mul,
                    pos,
                    neg,
                ),
                _ => unreachable!(),
            }
        }
        Term::Mul(a, b)
            if distribute_mul
                && matches!(a.as_ref(), Term::Add(..) | Term::Sub(..) | Term::Neg(..))
                && pos.len() + neg.len() + 2 <= MAX_FLATTEN_SUMMANDS =>
        {
            match a.as_ref() {
                Term::Add(u, v) => {
                    flatten_signed_sum(
                        &Term::Mul(u.clone(), b.clone()),
                        positive,
                        distribute_mul,
                        pos,
                        neg,
                    ) && flatten_signed_sum(
                        &Term::Mul(v.clone(), b.clone()),
                        positive,
                        distribute_mul,
                        pos,
                        neg,
                    )
                }
                Term::Sub(u, v) => {
                    flatten_signed_sum(
                        &Term::Mul(u.clone(), b.clone()),
                        positive,
                        distribute_mul,
                        pos,
                        neg,
                    ) && flatten_signed_sum(
                        &Term::Mul(v.clone(), b.clone()),
                        !positive,
                        distribute_mul,
                        pos,
                        neg,
                    )
                }
                Term::Neg(u) => flatten_signed_sum(
                    &Term::Mul(u.clone(), b.clone()),
                    !positive,
                    distribute_mul,
                    pos,
                    neg,
                ),
                _ => unreachable!(),
            }
        }
        _ => {
            if positive {
                pos.push(t.clone());
            } else {
                neg.push(t.clone());
            }
            pos.len() + neg.len() <= MAX_FLATTEN_SUMMANDS
        }
    }
}

/// Normalize `x - y` across commutative-ring reassociation, zero-point distribution,
/// and shared-term cancellation, pairing correlated atoms and certifying the ring
/// identity in `BitVec 64` via `HaleIR.Algebra.eq_of_norm` + `HaleIR.Range.byEqual`.
fn algebraic_difference(
    x: &Term,
    y: &Term,
    next_alg_depth: u8,
    state: &mut SearchState,
) -> Option<Bound> {
    if state.exhausted {
        return None;
    }
    let target = Term::Sub(Box::new(x.clone()), Box::new(y.clone()));

    // Fast path: check if `x - y` normalizes directly to a constant in `Z/2^64Z`.
    let cfg = hale_model::proof::algebra::Limits::default();
    let mut limits = Vec::new();
    let mut fuel = super::algebra::ring::Fuel::new(&cfg, &mut limits);
    let mut table = super::algebra::ring::AtomTable::new();
    let orig_poly = table.term_to_poly(&target, &mut fuel)?;
    if orig_poly.is_empty() {
        let zero = Term::Lit(0);
        return Some(Bound::new(
            0,
            0,
            Rule::ByAlgebra {
                target,
                paired: zero.clone(),
                atoms: table.atoms,
                inner: Bound::new(0, 0, Rule::Literal(zero)),
            },
        ));
    }
    if orig_poly.len() == 1 {
        if let Some(&c) = orig_poly.get(&vec![]) {
            let k = c as i64;
            let lit = Term::Lit(k);
            return Some(Bound::new(
                k,
                k,
                Rule::ByAlgebra {
                    target,
                    paired: lit.clone(),
                    atoms: table.atoms,
                    inner: Bound::new(k, k, Rule::Literal(lit)),
                },
            ));
        }
    }

    // Only attempt summand pairing when flattening exposes multiple or cancelled summands.
    if !matches!(
        x,
        Term::Add(..) | Term::Sub(..) | Term::Neg(..) | Term::Mul(..)
    ) && !matches!(
        y,
        Term::Add(..) | Term::Sub(..) | Term::Neg(..) | Term::Mul(..)
    ) {
        return None;
    }

    let mut best = None;
    if let Some((cand, all_paired)) =
        algebraic_pair_attempt(x, y, &target, &cfg, next_alg_depth, false, state)
    {
        best = Some(cand);
        if all_paired {
            return best;
        }
    }
    if let Some((cand, _)) =
        algebraic_pair_attempt(x, y, &target, &cfg, next_alg_depth, true, state)
    {
        pick_tighter(&mut best, Some(cand));
    }
    best
}

fn algebraic_pair_attempt(
    x: &Term,
    y: &Term,
    target: &Term,
    cfg: &hale_model::proof::algebra::Limits,
    next_alg_depth: u8,
    distribute_mul: bool,
    state: &mut SearchState,
) -> Option<(Bound, bool)> {
    let mut pos = Vec::new();
    let mut neg = Vec::new();
    if !flatten_signed_sum(x, true, distribute_mul, &mut pos, &mut neg)
        || !flatten_signed_sum(y, false, distribute_mul, &mut pos, &mut neg)
    {
        return None;
    }

    // Cancel identical positive and negative summands.
    let mut cancelled_any = false;
    let mut i = 0;
    while i < pos.len() {
        if let Some(j) = neg.iter().position(|n| n == &pos[i]) {
            pos.remove(i);
            neg.remove(j);
            cancelled_any = true;
        } else {
            i += 1;
        }
    }

    // Greedily pair correlated `(p_i, n_j)` summands by tightest error width,
    // checking both `+(p_i - n_j)` and `-(n_j - p_i)` so asymmetric rules (`Lost`, `ByMask`, `ByOffset`) work in both signs.
    let mut pos_bounds: Vec<Option<Bound>> = pos
        .iter()
        .map(|t| bound_with_state(t, state))
        .collect();
    let mut neg_bounds: Vec<Option<Bound>> = neg
        .iter()
        .map(|t| bound_with_state(t, state))
        .collect();
    let mut acc: Option<(Term, Bound)> = None;
    let mut paired_any = false;
    while !pos.is_empty() && !neg.is_empty() {
        let mut best_pair: Option<(usize, usize, bool, Bound)> = None;
        for (pi, p_term) in pos.iter().enumerate() {
            for (nj, n_term) in neg.iter().enumerate() {
                if state.exhausted {
                    return None;
                }
                let uncorr = pos_bounds[pi]
                    .as_ref()
                    .zip(neg_bounds[nj].as_ref())
                    .map(|(bp, bn)| {
                        (bp.hi as i128 - bn.lo as i128) - (bp.lo as i128 - bn.hi as i128)
                    });
                for (reverse, cand_opt) in [
                    (
                        false,
                        difference_with_depth(p_term, n_term, next_alg_depth, false, state),
                    ),
                    (
                        true,
                        difference_with_depth(n_term, p_term, next_alg_depth, false, state),
                    ),
                ] {
                    let Some(d) = cand_opt else {
                        continue;
                    };
                    if p_term != n_term {
                        if let Some(uw) = uncorr {
                            if d.width() >= uw {
                                continue;
                            }
                        }
                    }
                    let replace = match &best_pair {
                        None => true,
                        Some((_, _, _, prev)) => d.width() < prev.width(),
                    };
                    if replace {
                        best_pair = Some((pi, nj, reverse, d));
                    }
                }
            }
        }
        let Some((pi, nj, reverse, d)) = best_pair else {
            break;
        };
        let p_term = pos.remove(pi);
        pos_bounds.remove(pi);
        let n_term = neg.remove(nj);
        neg_bounds.remove(nj);
        paired_any = true;
        if !reverse {
            let pair_term = Term::Sub(Box::new(p_term), Box::new(n_term));
            acc = Some(match acc {
                None => (pair_term, d),
                Some((prev_t, prev_b)) => (
                    Term::Add(Box::new(prev_t), Box::new(pair_term)),
                    sum(prev_b, d)?,
                ),
            });
        } else {
            let rev_term = Term::Sub(Box::new(n_term), Box::new(p_term));
            acc = Some(match acc {
                None => {
                    let lo = d.hi.checked_neg()?;
                    let hi = d.lo.checked_neg()?;
                    (
                        Term::Neg(Box::new(rev_term)),
                        Bound::new(lo, hi, Rule::Neg(d)),
                    )
                }
                Some((prev_t, prev_b)) => (
                    Term::Sub(Box::new(prev_t), Box::new(rev_term)),
                    sub(prev_b, d)?,
                ),
            });
        }
    }

    if !cancelled_any && !paired_any {
        return None;
    }
    let all_paired = pos.is_empty() && neg.is_empty();

    for p_term in pos {
        let bp = bound_with_state(&p_term, state)?;
        acc = Some(match acc {
            None => (p_term, bp),
            Some((prev_t, prev_b)) => (
                Term::Add(Box::new(prev_t), Box::new(p_term)),
                sum(prev_b, bp)?,
            ),
        });
    }
    for n_term in neg {
        match acc {
            Some((prev_t, prev_b)) => {
                let bn = bound_with_state(&n_term, state)?;
                acc = Some((
                    Term::Sub(Box::new(prev_t), Box::new(n_term)),
                    sub(prev_b, bn)?,
                ));
            }
            None => {
                let neg_t = Term::Neg(Box::new(n_term));
                let bn = bound_with_state(&neg_t, state)?;
                acc = Some((neg_t, bn));
            }
        }
    }

    let (paired, inner) = acc.unwrap_or_else(|| {
        let zero = Term::Lit(0);
        (zero.clone(), Bound::new(0, 0, Rule::Literal(zero)))
    });

    // Verify exact `BitVec 64` polynomial equivalence over the shared `AtomTable`.
    let mut check_limits = Vec::new();
    let mut check_fuel = super::algebra::ring::Fuel::new(cfg, &mut check_limits);
    let mut check_table = super::algebra::ring::AtomTable::new();
    let p_target = check_table.term_to_poly(target, &mut check_fuel)?;
    let p_paired = check_table.term_to_poly(&paired, &mut check_fuel)?;
    if p_target != p_paired {
        return None;
    }

    Some((
        Bound::new(
            inner.lo,
            inner.hi,
            Rule::ByAlgebra {
                target: target.clone(),
                paired,
                atoms: check_table.atoms,
                inner,
            },
        ),
        all_paired,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use hale_model::proof::Word::{Arg, Lit};

    fn masked(m: i64) -> Term {
        Term::BitAnd(Arg(0).into(), Lit(m).into())
    }

    fn masked_arg(i: usize, m: i64) -> Term {
        Term::BitAnd(Arg(i).into(), Lit(m).into())
    }

    fn clamp_i8(x: Term) -> Term {
        Term::If(
            Condition::Compare(Compare::Lt, x.clone(), Term::Neg(Lit(128).into())).into(),
            Term::Neg(Lit(128).into()).into(),
            Term::If(
                Condition::Compare(Compare::Gt, x.clone(), Lit(127)).into(),
                Lit(127).into(),
                x.into(),
            )
            .into(),
        )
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
        assert!(bound(&Term::Neg(Lit(i64::MIN).into())).is_none());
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

    #[test]
    fn bilinear_shift_clamp_and_algebraic_reassociation_compose_tightly() {
        // Dual-quantized bilinear product: x in [-8, 7], w in [-8, 7],
        // qx drops bit 0 (error [0, 1]), qw drops bit 0 (error [0, 1]).
        let rx0 = Term::Sub(masked_arg(0, 15).into(), Lit(8).into());
        let qx0 = Term::Sub(masked_arg(0, 14).into(), Lit(8).into());
        let rw0 = Term::Sub(masked_arg(1, 15).into(), Lit(8).into());
        let qw0 = Term::Sub(masked_arg(1, 14).into(), Lit(8).into());

        let rx1 = Term::Sub(masked_arg(2, 15).into(), Lit(8).into());
        let qx1 = Term::Sub(masked_arg(2, 14).into(), Lit(8).into());
        let rw1 = Term::Sub(masked_arg(3, 15).into(), Lit(8).into());
        let qw1 = Term::Sub(masked_arg(3, 14).into(), Lit(8).into());

        // Loop accumulator `((0 + p0) + p1)` vs reordered sum `(q1 + q0)`.
        let ref_acc = Term::Add(
            Term::Add(
                Lit(0).into(),
                Term::Mul(rx0.into(), rw0.into()).into(),
            )
            .into(),
            Term::Mul(rx1.into(), rw1.into()).into(),
        );
        let approx_acc = Term::Add(
            Term::Mul(qx1.into(), qw1.into()).into(),
            Term::Mul(qx0.into(), qw0.into()).into(),
        );

        let diff_acc = difference_bound(&ref_acc, &approx_acc).unwrap();
        assert!(uses_algebra_bound(&diff_acc));
        assert!(diff_acc.lo >= -32 && diff_acc.hi <= 30);

        // Offset-binary round-to-nearest right shift by 2 (`((acc + 2 + 256) >> 2) - 64`)
        // followed by i8 saturation `[-128, 127]`.
        let rescale = |acc: Term| {
            Term::Sub(
                Term::Shr(
                    Term::Add(acc.into(), Lit(258).into()).into(),
                    2,
                )
                .into(),
                Lit(64).into(),
            )
        };
        let ref_scaled = rescale(ref_acc);
        let approx_sat = clamp_i8(rescale(approx_acc));

        // Unconditional output range of saturated stage even on unbounded Arg(9):
        let unbounded_sat = term_bound(&clamp_i8(Arg(9))).unwrap();
        assert_eq!((unbounded_sat.lo, unbounded_sat.hi), (-128, 127));

        // Reference scaled fits in [-32, 32], well inside [-128, 127], so no clipping occurs.
        let end_diff = difference_bound(&ref_scaled, &approx_sat).unwrap();
        assert!(end_diff.lo >= -9 && end_diff.hi <= 8);

        // Logical right shift on potentially negative input must be rejected.
        let neg_shr = Term::Shr(Term::Sub(masked(15).into(), Lit(1).into()).into(), 1);
        assert!(term_bound(&neg_shr).is_none());
    }

    #[test]
    fn four_tap_loop_against_permuted_tree_pairs_all_summands() {
        let full_sample = |i| Term::Sub(masked_arg(i, 63).into(), Lit(32).into());
        let quant_sample = |i| Term::Sub(masked_arg(i, 62).into(), Lit(32).into());
        let full_tap = |i| Term::Sub(masked_arg(4 + i, 31).into(), Lit(16).into());
        let quant_tap = |i| Term::Sub(masked_arg(4 + i, 30).into(), Lit(16).into());
        let p = |i| Term::Mul(full_sample(i).into(), full_tap(i).into());
        let q = |i| Term::Mul(quant_sample(i).into(), quant_tap(i).into());

        // 4-tap sequential loop: `((((0 + p0) + p1) + p2) + p3)`
        let mut loop_low = Lit(0);
        for i in 0..4 {
            loop_low = Term::Add(loop_low.into(), p(i).into());
        }
        // Permuted 2x2 pairwise tree: `(q0 + q2) + (q1 + q3)`
        let tree_low = Term::Add(
            Term::Add(q(0).into(), q(2).into()).into(),
            Term::Add(q(1).into(), q(3).into()).into(),
        );
        let rescale_q5 = |acc: Term| {
            Term::Sub(
                Term::Shr(
                    Term::Add(Term::Add(acc.into(), Lit(16).into()).into(), Lit(4096).into())
                        .into(),
                    5,
                )
                .into(),
                Lit(128).into(),
            )
        };
        let ref_low = rescale_q5(loop_low);
        let mid0 = clamp_i8(rescale_q5(tree_low));
        let d_low = difference_bound(&ref_low, &mid0).unwrap();
        assert_eq!((d_low.lo, d_low.hi), (-6, 6));
    }

    #[test]
    fn deeply_nested_redundant_low_masks_finish_promptly_and_keep_independent_bounds() {
        let nest = |arg: usize, layers: usize| {
            let mut t = Arg(arg);
            for _ in 0..layers {
                t = Term::BitAnd(t.into(), Lit(255).into());
            }
            t
        };
        let x16 = nest(0, 16);
        let y16 = nest(1, 16);
        let diff = Term::Sub(x16.clone().into(), y16.clone().into());
        assert_eq!(diff.nodes(), 67);

        let start = std::time::Instant::now();
        // Uncorrelated inputs have no `Exact` improvement in `written`,
        // and `written` must return immediately via memoized difference search.
        let update = Assignment {
            port: 2,
            stores: vec![hale_model::proof::WordStore {
                index: Lit(0),
                value: y16.clone(),
                readback: vec![Lit(0)],
            }],
            result: Term::Sub(x16.into(), Arg(2).into()),
        };
        let obs = written(&update, 2);
        assert_eq!(obs.len(), 1);
        assert!(obs[0].is_none());

        // Independent `[0, 255] - [0, 255] = [-255, 255]` bounds remain available.
        let b = term_bound(&diff).expect("independent bounds available");
        assert_eq!((b.lo, b.hi), (-255, 255));
        let goal = Condition::And(
            Condition::Compare(Compare::Ge, diff.clone(), Term::Neg(Lit(255).into())).into(),
            Condition::Compare(Compare::Le, diff, Lit(255)).into(),
        );
        assert!(certify(&goal).is_some());
        assert!(
            start.elapsed() < std::time::Duration::from_millis(250),
            "memoized low-mask search took {:?}",
            start.elapsed()
        );
    }
}
