//! Budgeted symbolic reduction. Sampling can only reject a proposed
//! equality. Every admitted equality is checked again by induction.
use super::*;
use Value::*;

mod balance;
pub mod count;
pub mod payload;
pub mod reachable;
mod phases;
mod guarded;
mod fallback;
mod masked;
pub mod spine;
mod offset;
mod pack;
mod split;
mod transport;
pub mod supply;
pub mod cursor;

use super::failure::Failure;
type Checked<T> = Result<T, Failure>;
pub(super) const NORMALIZATION: usize = 131072;
const DEPTH: u8 = 96;
const CONTEXT: usize = 16;
const LINEAR: usize = 4;

fn size(v: &Value) -> usize {
    match v {
        Slot(_) | Lit(_) => 1,
        Binary(_, x, y) => 1 + size(x) + size(y),
        Branch(_, test, yes, no) => 1 + size(&test[0]) + size(&test[1]) + size(yes) + size(no),
        Apply(_, xs) | Construct(_, _, xs) => 1 + xs.iter().map(size).sum::<usize>(),
    }
}

fn spend(fuel: &mut usize, n: usize) -> Checked<()> {
    *fuel = fuel.checked_sub(n).ok_or_else(|| {
        // Charge the operations actually performed, even when a
        // closure search needs a separate normalization allowance.
        let used = NORMALIZATION.saturating_sub(*fuel);
        Failure::spent(
            "structural_normalization",
            NORMALIZATION,
            used,
            used.saturating_add(n),
            "structural normalization budget exceeded",
        )
    })?;
    Ok(())
}

// Replaying an induction can use algebraic rewrites. Matching two
// adjacent endpoints of Eq.trans permits only definitional reduction.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Reduction<'a> {
    Transport {
        producer: usize,
        consumer: usize,
        helpers: &'a [(usize, usize)],
    },
    Induction,
    // Phase induction reduces call arguments before entering the body.
    // Keep those results in the current equation's local slot space.
    Phase(Option<&'a [Value]>, &'a [cursor::Known<'a>]),
    DefaultWord,
    Conversion,
    KeepBuilders(Sort),
    KeepWordCalls,
    Retain(&'a BTreeSet<usize>, Sort, u8),
    Advance(usize, u8),
    // Unfold just these readers on the prefix. Keep other computations
    // of the result intact, down to every operand, for comparison.
    Group(usize, usize),
    Case {
        slot: usize,
        value: i64,
        equal: bool,
    },
}

fn bind(term: &Value, args: &[Value], fuel: &mut usize) -> Checked<Value> {
    bind_with(Reduction::Induction, term, args, fuel)
}

impl Reduction<'_> {
    fn conversion(self) -> bool {
        matches!(
            self,
            Self::Conversion | Self::KeepBuilders(_) | Self::Retain(..) | Self::Advance(..)
        )
    }

    fn decision(self, op: Compare, a: &Value, b: &Value) -> Option<bool> {
        match (a, b) {
            (Lit(x), Lit(y)) => Some(op.holds(*x, *y)),
            _ if !self.conversion() && a == b => Some(op.holds(0, 0)),
            (Slot(i), Lit(n)) | (Lit(n), Slot(i)) if op == Compare::Eq => {
                let Self::Case { slot, value, equal } = self else {
                    return None;
                };
                (*i == slot && *n == value).then_some(equal)
            }
            _ => None,
        }
    }
}

fn bind_with(mode: Reduction<'_>, term: &Value, args: &[Value], fuel: &mut usize) -> Checked<Value> {
    spend(fuel, 1)?;
    let mut sub = |x: &Value| bind_with(mode, x, args, fuel);
    Ok(match term {
        Slot(i) => {
            let x = args.get(*i).ok_or("missing equation argument")?;
            if matches!(mode, Reduction::Phase(..)) && !matches!(x, Lit(_)) {
                // Substitute literals now to select the control branch.
                // The reducer will read every other slot from this frame.
                Slot(*i)
            } else {
                spend(fuel, size(x))?;
                x.clone()
            }
        }
        Lit(k) => Lit(*k),
        Binary(op, x, y) => Binary(*op, sub(x)?.into(), sub(y)?.into()),
        Branch(op, test, yes, no) => {
            // State-machine steps often select a single arm as soon
            // as the phase is bound. Avoid copying the other arms.
            let x = sub(&test[0])?;
            let y = sub(&test[1])?;
            match mode.decision(*op, &x, &y) {
                Some(true) => sub(yes)?,
                Some(false) => sub(no)?,
                None => Branch(*op, Box::new([x, y]), sub(yes)?.into(), sub(no)?.into()),
            }
        }
        Apply(i, xs) => Apply(*i, xs.iter().map(sub).collect::<Checked<_>>()?),
        Construct(t, i, xs) => Construct(*t, *i, xs.iter().map(sub).collect::<Checked<_>>()?),
    })
}

fn matches<'a>(pattern: &Value, term: &'a Value, args: &mut [Option<&'a Value>]) -> bool {
    match (pattern, term) {
        (Slot(i), v) => {
            let Some(slot) = args.get_mut(*i) else {
                return false;
            };
            if let Some(old) = slot {
                *old == v
            } else {
                *slot = Some(v);
                true
            }
        }
        (Lit(a), Lit(b)) => a == b,
        (Binary(op, a, b), Binary(other, c, d)) if op == other => {
            matches(a, c, args) && matches(b, d, args)
        }
        (Construct(t, f, xs), Construct(u, g, ys)) if t == u && f == g => {
            xs.len() == ys.len() && xs.iter().zip(ys).all(|(p, v)| matches(p, v, args))
        }
        (Apply(f, xs), Apply(g, ys)) if f == g => {
            xs.len() == ys.len() && xs.iter().zip(ys).all(|(p, v)| matches(p, v, args))
        }
        _ => false,
    }
}

enum Conclusion<'a> {
    Equation(&'a Value),
    /// A quantified continuation returns this arbitrary result slot.
    Suffix(usize),
}

struct Hypothesis<'a> {
    left: &'a Value,
    arity: usize,
    children: Vec<usize>,
    conclusion: Conclusion<'a>,
}

impl<'a> Hypothesis<'a> {
    fn induction(lemma: &'a Lemma, children: Vec<usize>) -> Self {
        Self {
            left: &lemma.left,
            arity: 1 + lemma.params.len(),
            children,
            conclusion: Conclusion::Equation(&lemma.right),
        }
    }
}

// Right-associate the two monoid operations while preserving the
// order of operands. The emitted proof invokes the corresponding
// bit-vector laws, independently of this search.
fn combine(op: Op, x: Value, mut y: Value, fuel: &mut usize) -> Checked<Value> {
    if op == Op::BitAnd && matches!(&x, Binary(Op::BitAnd, _, mask) if **mask == y) {
        return Ok(x);
    }
    if matches!(op, Op::Add | Op::Mul) {
        let unit = Lit(if op == Op::Add { 0 } else { 1 });
        if x == unit {
            return Ok(y);
        }
        if y == unit {
            return Ok(x);
        }
        // Attach the rightmost operand first. Moving only the left
        // spine leaves (a * (b * c)) * d partially associated.
        let mut pending = vec![x];
        while let Some(term) = pending.pop() {
            if matches!(&term, Binary(inner,_,_) if *inner == op) {
                spend(fuel, 1)?;
                let Binary(_, a, b) = term else {
                    unreachable!()
                };
                pending.push(*a);
                pending.push(*b);
            } else {
                y = Binary(op, term.into(), y.into());
            }
        }
        return Ok(y);
    }
    Ok(Binary(op, x.into(), y.into()))
}

fn reduce(
    ir: &Program,
    term: Value,
    hyp: Option<&Hypothesis<'_>>,
    depth: u8,
    fuel: &mut usize,
) -> Checked<Value> {
    reduce_with(Reduction::Induction, ir, term, hyp, depth, fuel)
}

fn reduce_with(
    mode: Reduction<'_>,
    ir: &Program,
    term: Value,
    hyp: Option<&Hypothesis<'_>>,
    depth: u8,
    fuel: &mut usize,
) -> Checked<Value> {
    let d = depth.checked_sub(1).ok_or_else(|| {
        Failure::limit(
            "structural_reduction_depth",
            DEPTH.into(),
            usize::from(DEPTH) + 1,
            "equation reduction depth exceeded",
        )
    })?;
    spend(fuel, 1)?;
    // Keep other result-producing calls intact, including their inputs.
    // They can occur behind an impossible branch or hand off to the same
    // continuation. Require equality or a checked exclusion of that branch.
    if let Apply(i, _) = &term {
        let other = match mode {
            Reduction::Advance(worker, _) if *i != worker => Some(worker),
            Reduction::Group(left, right) if *i != left && *i != right => Some(left),
            _ => None,
        };
        if other.is_some_and(|worker| ir.functions[*i].result == ir.functions[worker].result) {
            return Ok(term);
        }
    }
    if let (Reduction::Phase(Some(frame), _), Slot(i)) = (mode, &term) {
        let value = frame.get(*i).ok_or("missing phase argument")?;
        spend(fuel, size(value))?;
        return Ok(value.clone());
    }
    let mut sub = |x| reduce_with(mode, ir, x, hyp, d, fuel);
    let (index, args) = match term {
        Apply(f, xs) => (f, xs.into_iter().map(sub).collect::<Checked<Vec<_>>>()?),
        Construct(t, i, xs) => {
            return Ok(Construct(
                t,
                i,
                xs.into_iter().map(sub).collect::<Checked<_>>()?,
            ))
        }
        Branch(op, test, yes, no) => {
            let [a, b] = *test;
            let (x, y) = (sub(a)?, sub(b)?);
            if let Some(taken) = mode.decision(op, &x, &y) {
                return sub(if taken { *yes } else { *no });
            }
            let (yes, no) = (sub(*yes)?, sub(*no)?);
            if !mode.conversion() && yes == no {
                return Ok(yes);
            }
            return Ok(Branch(op, Box::new([x, y]), yes.into(), no.into()));
        }
        Binary(op, x, y) => {
            let (x, y) = (sub(*x)?, sub(*y)?);
            if let (Lit(a), Lit(b)) = (&x, &y) {
                return Ok(Lit(match op {
                    Op::Add => a.wrapping_add(*b),
                    Op::Sub => a.wrapping_sub(*b),
                    Op::Mul => a.wrapping_mul(*b),
                    Op::Rem if *b > 0 => a.wrapping_rem(*b),
                    Op::Rem => {
                        return Err(hale_model::proof::ProjectionIssue::Unsupported(
                            "expected a positive literal modulus",
                        )
                        .into())
                    }
                    Op::BitAnd => a & b,
                    Op::BitOr => a | b,
                    Op::BitXor => a ^ b,
                    Op::Shl => a.wrapping_shl(*b as u32),
                    Op::Shr => ((*a as u64) >> *b) as i64,
                }));
            }
            if mode.conversion() {
                return Ok(Binary(op, x.into(), y.into()));
            }
            return combine(op, x, y, fuel);
        }
        x => return Ok(x),
    };
    if let Reduction::Transport { producer, consumer, helpers } = mode {
        // Keep auxiliary calls opaque. A checked builder equation moves
        // only this consumer, and only to the designated continuation.
        if index != producer && index != consumer {
            return Ok(Apply(index, args));
        }
        if let (true, Some(Apply(id, _))) = (index == consumer, args.first()) {
            if let Some(&(_, hole)) = helpers.iter().find(|(i, _)| i == id) {
                let mut call = args;
                let Apply(id, mut fields) = call.remove(0) else { unreachable!() };
                call.insert(0, fields.remove(hole));
                let tail = reduce_with(mode, ir, Apply(index, call), hyp, d, fuel)?;
                fields.insert(hole, tail);
                return Ok(Apply(id, fields));
            }
        }
    }
    // Leave the common continuation intact. Every argument above
    // still reduces, including the unconsumed suffix and caller state.
    if matches!(mode, Reduction::Retain(ids, ..) if ids.contains(&index)) {
        return Ok(Apply(index, args));
    }
    let f = &ir.functions[index];
    if mode == Reduction::KeepWordCalls
        && f.result == Sort::Word
        && f.inputs.iter().all(|s| *s == Sort::Word)
    {
        return Ok(Apply(index, args));
    }
    // Keep a builder that consumes and returns the result family as
    // an application. Compare its identity and all operands before
    // attempting to expand the result into individual constructors.
    if let Reduction::KeepBuilders(output) = mode {
        if f.result == output
            && f.inputs.contains(&output)
            && matches!(&f.equations, Ok(Equations::Return(Apply(..))))
        {
            return Ok(Apply(index, args));
        }
    }
    // Keep each kernel conversion short. The next stage resumes at
    // this actual call, with the same reduced arguments and case tag.
    let mode = match mode {
        Reduction::Advance(worker, n) if index == worker => {
            if n == 0 {
                return Ok(Apply(index, args));
            }
            Reduction::Advance(worker, n - 1)
        }
        Reduction::Retain(ids, output, n)
            if f.result == output && matches!(f.equations, Ok(Equations::Cases(_))) =>
        {
            if n == 0 {
                return Ok(Apply(index, args));
            }
            Reduction::Retain(ids, output, n - 1)
        }
        _ => mode,
    };
    // From here on, arguments and both arms of a distributed call are
    // in the outer induction scope. Never interpret their free variables
    // as slots in the frame that just produced them.
    // Cursor induction establishes a word observation only for the
    // exact unary call on the corresponding suffix.
    let phase = if let Reduction::Phase(_, known) = mode {
        if let [arg] = args.as_slice() {
            for &(id, value, word) in known {
                if id == index {
                    spend(fuel, size(value))?;
                    if arg == value {
                        return Ok(Lit(word));
                    }
                }
            }
        }
        Some(known)
    } else {
        None
    };
    let mode = if let Some(known) = phase {
        Reduction::Phase(None, known)
    } else {
        mode
    };
    let (body, slots) = match f.equations.as_ref().map_err(Clone::clone)? {
        Equations::Return(body) => (body, args),
        Equations::Cases(cases) => {
            // A consumer can inspect the result of a conditional
            // producer. Distribute only the first (matched) argument.
            if !mode.conversion() && matches!(args.first(), Some(Branch(..))) {
                let mut tail = args.into_iter();
                let Some(Branch(op, test, yes, no)) = tail.next() else {
                    unreachable!()
                };
                let mut left = vec![*yes];
                let mut right = vec![*no];
                for arg in tail {
                    spend(fuel, size(&arg))?;
                    left.push(arg.clone());
                    right.push(arg);
                }
                return reduce_with(
                    mode,
                    ir,
                    Branch(
                        op,
                        test,
                        Apply(index, left).into(),
                        Apply(index, right).into(),
                    ),
                    hyp,
                    d,
                    fuel,
                );
            }
            let Some(Construct(_, tag, fields)) = args.first() else {
                let residual = Apply(index, args);
                if let Some(h) = hyp {
                    let mut bindings = vec![None; h.arity];
                    if matches(h.left, &residual, &mut bindings)
                        && matches!(bindings[0],Some(Slot(i)) if h.children.contains(i))
                    {
                        let rhs = match h.conclusion {
                            Conclusion::Suffix(i) => return Ok(Slot(i)),
                            Conclusion::Equation(term) => term,
                        };
                        let mut actual = vec![];
                        for value in bindings {
                            let v = value.ok_or("unbound induction variable")?;
                            spend(fuel, size(v))?;
                            actual.push(v.clone());
                        }
                        let rhs = bind_with(mode, rhs, &actual, fuel)?;
                        // The child and arguments were already reduced. Reapplying
                        // a reflexive hypothesis would consume depth without progress.
                        if rhs == residual {
                            return Ok(residual);
                        }
                        return reduce_with(mode, ir, rhs, hyp, d, fuel);
                    }
                }
                return Ok(residual);
            };
            let arm = cases.get(*tag).ok_or("missing constructor equation")?;
            let mut slots = args.clone();
            slots.extend_from_slice(fields);
            (arm, slots)
        }
    };
    let body = bind_with(mode, body, &slots, fuel)?;
    if let Some(known) = phase {
        reduce_with(
            Reduction::Phase(Some(&slots), known),
            ir,
            body,
            hyp,
            d,
            fuel,
        )
    } else {
        drop(slots);
        reduce_with(mode, ir, body, hyp, d, fuel)
    }
}

// A residual word equality in a constructor case can use the scalar
// verifier. Compact the payload slots without identifying distinct inputs.
fn word(v: &Value, names: &mut Vec<usize>) -> Option<Term> {
    Some(match v {
        Slot(i) => {
            let pos = names.iter().position(|x| x == i).unwrap_or_else(|| {
                names.push(*i);
                names.len() - 1
            });
            Term::Arg(pos)
        }
        Lit(x) => Term::Lit(*x),
        Branch(op, test, yes, no) => Term::If(
            Condition::Compare(*op, word(&test[0], names)?, word(&test[1], names)?).into(),
            word(yes, names)?.into(),
            word(no, names)?.into(),
        ),
        Binary(op, a, b) => {
            let x = Box::new(word(a, names)?);
            let y = Box::new(word(b, names)?);
            match op {
                Op::Add => Term::Add(x, y),
                Op::Sub => Term::Sub(x, y),
                Op::Mul => Term::Mul(x, y),
                Op::BitAnd => Term::BitAnd(x, y),
                Op::BitOr => Term::BitOr(x, y),
                Op::BitXor => Term::BitXor(x, y),
                Op::Shl | Op::Shr => {
                    let Term::Lit(k @ 0..=63) = *y else {
                        return None;
                    };
                    if matches!(op, Op::Shl) {
                        Term::Shl(x, k as u8)
                    } else {
                        Term::Shr(x, k as u8)
                    }
                }
                _ => return None,
            }
        }
        _ => return None,
    })
}

fn equal(x: &Value, y: &Value, laws: &mut Vec<BitLaw>) -> bool {
    if x == y {
        return true;
    }
    if let (Construct(f, i, xs), Construct(g, j, ys)) = (x, y) {
        return f == g
            && i == j
            && xs.len() == ys.len()
            && xs.iter().zip(ys).all(|(a, b)| equal(a, b, laws));
    }
    if let (Apply(f, xs), Apply(g, ys)) = (x, y) {
        // Two residual calls must name the same resolved function.
        // Compare every argument, including updated cursors.
        return f == g && xs.len() == ys.len() && xs.iter().zip(ys).all(|(a, b)| equal(a, b, laws));
    }
    if bit_law(x, y, false, laws) {
        return true;
    }
    match (x, y) {
        (Binary(op, a, b), Binary(other, c, d)) => {
            op == other && equal(a, c, laws) && equal(b, d, laws)
        }
        (Branch(op, a, left, right), Branch(other, b, yes, no)) => {
            op == other
                && equal(&a[0], &b[0], laws)
                && equal(&a[1], &b[1], laws)
                && equal(left, yes, laws)
                && equal(right, no, laws)
        }
        // A guard known true for every assignment can be removed.
        // Prove the comparison in the same environment as its branch.
        (Branch(Compare::Eq, a, yes, no), _) => selected(a, yes, no, y, laws),
        (_, Branch(Compare::Eq, b, yes, no)) => selected(b, yes, no, x, laws),
        _ => false,
    }
}

fn selected(
    test: &[Value; 2],
    yes: &Value,
    no: &Value,
    other: &Value,
    laws: &mut Vec<BitLaw>,
) -> bool {
    if equal(&test[0], &test[1], laws) {
        equal(yes, other, laws)
    } else {
        bit_law(&test[0], &test[1], true, laws) && equal(no, other, laws)
    }
}

fn bit_law(x: &Value, y: &Value, inverted: bool, laws: &mut Vec<BitLaw>) -> bool {
    let mut inputs = vec![];
    let (Some(left), Some(right)) = (word(x, &mut inputs), word(y, &mut inputs)) else {
        return false;
    };
    let different_at = if inverted {
        let Some(i) = crate::proof::bits::separates(&left, &right) else {
            return false;
        };
        Some(i)
    } else if crate::proof::bits::certifies(&left, &right) {
        None
    } else {
        return false;
    };
    let law = BitLaw {
        different_at,
        inputs: inputs.len(),
        left,
        right,
    };
    if !laws.contains(&law) {
        laws.push(law);
    }
    laws.len() <= 32
}

// Expand wrappers once before looking for a reusable induction equation.
fn normal(ir: &Program, f: usize, g: usize, fuel: &mut usize) -> Checked<Lemma> {
    normal_with(Reduction::Induction, ir, f, g, fuel)
}

fn normal_with(
    mode: Reduction<'_>,
    ir: &Program,
    f: usize,
    g: usize,
    fuel: &mut usize,
) -> Checked<Lemma> {
    let types = &ir.functions[f].inputs;
    let call = |k| Apply(k, (0..types.len()).map(Slot).collect());
    Ok(Lemma {
        params: types
            .iter()
            .enumerate()
            .skip(1)
            .map(|(i, &t)| (t, Slot(i)))
            .collect(),
        left: reduce_with(mode, ir, call(f), None, DEPTH, fuel)?,
        right: reduce_with(mode, ir, call(g), None, DEPTH, fuel)?,
        guarded: vec![],
        bits: vec![],
    })
}

fn induct(
    ir: &Program,
    family: usize,
    lemma: &mut Lemma,
    fuel: &mut usize,
) -> Checked<Option<usize>> {
    induct_case(
        ir,
        family,
        lemma,
        fuel,
        false,
        Reduction::Induction,
        |_, _, _| Ok(None),
    )
}

fn induct_using(
    ir: &Program,
    family: usize,
    lemma: &mut Lemma,
    fuel: &mut usize,
    extended: bool,
    rewrite: impl FnMut(&Value, usize, &mut usize) -> Checked<Option<Value>>,
) -> Checked<bool> {
    induct_case(
        ir,
        family,
        lemma,
        fuel,
        extended,
        Reduction::Induction,
        rewrite,
    )
    .map(|open| open.is_none())
}

fn induct_steps(
    ir: &Program,
    family: usize,
    lemma: &mut Lemma,
    fuel: &mut usize,
    mut rewrite: impl FnMut(&mut Value, &mut Value, &Hypothesis<'_>, &mut usize) -> Checked<()>,
) -> Checked<Option<usize>> {
    let mut laws = Vec::new();
    let mut branches = Vec::new();
    let n = lemma.params.len() + 1;
    for (tag, (_, fields)) in ir.families[family].variants.iter().enumerate() {
        let args = (0..fields.len()).map(|i| Slot(n + i)).collect();
        let mut slots = vec![Construct(family, tag, args)];
        slots.extend((1..n).map(Slot));
        let children = fields
            .iter()
            .enumerate()
            .filter(|(_, t)| **t == Sort::Data(family))
            .map(|(i, _)| n + i)
            .collect();
        let h = Hypothesis::induction(lemma, children);
        let mut eval = |x| {
            reduce_with(
                Reduction::Induction,
                ir,
                bind_with(Reduction::Induction, x, &slots, fuel)?,
                Some(&h),
                DEPTH,
                fuel,
            )
        };
        let context = |failure: Failure| failure.at(ir, family, tag, lemma);
        let (mut left, mut right) = (
            eval(&lemma.left).map_err(context)?,
            eval(&lemma.right).map_err(context)?,
        );
        if left != right {
            rewrite(&mut left, &mut right, &h, fuel).map_err(context)?;
        }
        let checkpoint = laws.len();
        if !equal(&left, &right, &mut laws) {
            laws.truncate(checkpoint);
            let Some(check) = guarded::guarded(left, right, &lemma.params, fields, fuel, true)
            else {
                return Ok(Some(tag));
            };
            branches.push(check);
        }
    }
    lemma.guarded = branches;
    lemma.bits = laws;
    Ok(None)
}

// None means that all constructors closed. Otherwise retain the
// first failed tag without re-evaluating the input.
fn induct_case(
    ir: &Program,
    family: usize,
    lemma: &mut Lemma,
    fuel: &mut usize,
    extended: bool,
    mode: Reduction<'_>,
    mut rewrite: impl FnMut(&Value, usize, &mut usize) -> Checked<Option<Value>>,
) -> Checked<Option<usize>> {
    let mut laws = Vec::new();
    let mut branches = Vec::new();
    let n = lemma.params.len() + 1;
    for (tag, (_, fields)) in ir.families[family].variants.iter().enumerate() {
        let args = (0..fields.len()).map(|i| Slot(n + i)).collect();
        let mut slots = vec![Construct(family, tag, args)];
        slots.extend((1..n).map(Slot));
        let children = fields
            .iter()
            .enumerate()
            .filter(|(_, t)| **t == Sort::Data(family))
            .map(|(i, _)| n + i)
            .collect();
        let h = Hypothesis::induction(lemma, children);
        let mut eval = |x| {
            reduce_with(
                mode,
                ir,
                bind_with(mode, x, &slots, fuel)?,
                Some(&h),
                DEPTH,
                fuel,
            )
        };
        let context = |failure: Failure| failure.at(ir, family, tag, lemma);
        let (mut left, right) = (
            eval(&lemma.left).map_err(context)?,
            eval(&lemma.right).map_err(context)?,
        );
        if left != right {
            if let Some(value) = rewrite(&left, n + fields.len(), fuel).map_err(context)? {
                left = reduce_with(mode, ir, value, Some(&h), DEPTH, fuel).map_err(context)?;
            }
        }
        // A transport certificate contains only the universal builder
        // equations. Require conversion after applying those equations.
        if matches!(mode, Reduction::Transport { .. }) {
            if left != right {
                return Ok(Some(tag));
            }
            continue;
        }
        let checkpoint = laws.len();
        if !equal(&left, &right, &mut laws) {
            laws.truncate(checkpoint);
            let result = if mode == Reduction::DefaultWord {
                fallback::compare(ir, left, right, &lemma.params, fields, fuel)
            } else {
                guarded::guarded(left, right, &lemma.params, fields, fuel, extended)
            };
            let Some(check) = result else {
                return Ok(Some(tag));
            };
            branches.push(check);
        }
    }
    lemma.guarded = branches;
    lemma.bits = laws;
    Ok(None)
}

fn has_input(v: &Value) -> bool {
    match v {
        Slot(_) => true,
        Lit(_) => false,
        Binary(_, x, y) => has_input(x) || has_input(y),
        Branch(_, test, yes, no) => test.iter().any(has_input) || has_input(yes) || has_input(no),
        Apply(_, xs) | Construct(_, _, xs) => xs.iter().any(has_input),
    }
}

// Generalize closed contexts along the path from the observed result
// to the induction input. Keep the closed terms to specialize the lemma.
fn abstract_context(ir: &Program, v: &Value, params: &mut Vec<(Sort, Value)>) -> Checked<Value> {
    match v {
        Slot(i) => Ok(Slot(*i)),
        Apply(f, xs) => {
            let mut terms = vec![];
            for (x, t) in xs.iter().zip(&ir.functions[*f].inputs) {
                terms.push(if has_input(x) {
                    abstract_context(ir, x, params)?
                } else {
                    if params.len() >= CONTEXT {
                        return Err(Failure::limit(
                            "structural_context_variables",
                            CONTEXT,
                            params.len() + 1,
                            "too many context variables",
                        ));
                    }
                    params.push((*t, x.clone()));
                    Slot(params.len())
                });
            }
            Ok(Apply(*f, terms))
        }
        _ => Err("no generalizable application context".into()),
    }
}

// Enumerate well-typed uses of a specification result and the
// generalized inputs. A bit records which inputs a candidate consumes.
// Linear candidates avoid duplicating contexts during discovery.
fn tuples(
    args: &[Sort],
    pool: &[(Sort, Value, u8)],
    fuel: &mut usize,
) -> Checked<Vec<(Vec<Value>, u8)>> {
    let mut partial = vec![(vec![], 0u8)];
    for ty in args {
        let mut next = vec![];
        for (xs, mask) in partial {
            for (t, x, used) in pool {
                spend(fuel, 1)?;
                if ty == t && mask & *used == 0 {
                    let mut values = xs.clone();
                    values.push(x.clone());
                    next.push((values, mask | *used));
                }
            }
        }
        partial = next;
    }
    Ok(partial)
}

mod chain;
mod measure;
pub mod modular;
pub(super) mod prefix;
pub(super) mod rewrite;
mod staged;

// Keep pure computations on words intact while comparing their
// enclosing constructors. Equality still requires all operands.
fn word_calls(ir: &Program, target: usize, spec: usize) -> Option<Lemma> {
    let Sort::Data(family) = *ir.functions[target].inputs.first()? else {
        return None;
    };
    let mode = Reduction::KeepWordCalls;
    let mut fuel = NORMALIZATION;
    let mut lemma = normal_with(mode, ir, target, spec, &mut fuel).ok()?;
    let mut a = lemma.params.clone();
    let mut b = lemma.params.clone();
    let left = abstract_context(ir, &lemma.left, &mut a).ok()?;
    let right = abstract_context(ir, &lemma.right, &mut b).ok()?;
    if a == b && a.len() > lemma.params.len() {
        lemma.left = left;
        lemma.right = right;
        lemma.params = a;
    }
    let tag = induct_case(ir, family, &mut lemma, &mut fuel, false, mode, |_, _, _| {
        Ok(None)
    })
    .ok()?;
    tag.is_none().then_some(lemma)
}

// Rewriting and intermediate composition only use ordinary discovery.
fn discover(
    ir: &Program,
    target: usize,
    spec: usize,
    dependencies: &mut Vec<usize>,
) -> Checked<Derivation> {
    discover_with_search(ir, target, spec, dependencies, false)
}

pub(super) fn discover_with_search(
    ir: &Program,
    target: usize,
    spec: usize,
    dependencies: &mut Vec<usize>,
    search: bool,
) -> Checked<Derivation> {
    if let Some(proof) = chain::precompose(ir, target, spec, dependencies) {
        return Ok(proof);
    }
    if let Some(proof) = modular::discover(ir, target, spec, search) {
        return Ok(Derivation::Modular(proof));
    }
    if let Some(summary) = measure::discover(ir, target, spec) {
        return Ok(Derivation::Measure(summary));
    }
    let arity = ir.functions[target].inputs.len();
    let call = |f| Apply(f, (0..arity).map(Slot).collect());
    match equation_with_search(
        ir,
        &ir.functions[target].inputs,
        call(target),
        call(spec),
        dependencies,
        search,
    ) {
        Ok(l) => Ok(Derivation::Direct(l)),
        Err(mut why) => chain::compose(ir, target, spec, dependencies)
            .map(|c| Derivation::Compose(Box::new(c)))
            .or_else(|| prefix::search(ir, target, spec).map(Derivation::Prefixes))
            .or_else(|| staged::discover(ir, target, spec).map(Derivation::Staged))
            .or_else(|| {
                if !search {
                    return None;
                }
                let exhausted = why
                    .budget()
                    .is_some_and(|b| b.name == "structural_normalization");
                under_constructors(ir, target, spec, dependencies)
                    .or_else(|| {
                        reachable::discover(ir, target, spec)
                            .map(|p| Derivation::FoldResults(Box::new(p)))
                            .or_else(|| fallback::discover(ir, target, spec))
                            .or_else(|| phases::discover(ir, target, spec, &mut why))
                            .or_else(|| cursor::discover(ir, target, spec))
                    })
                    .or_else(|| {
                        if exhausted && matches!(ir.functions[target].result, Sort::Data(_)) {
                            word_calls(ir, target, spec).map(Derivation::Direct)
                        } else {
                            None
                        }
                    })
            })
            .ok_or(why),
    }
}

// When identical constructors surround two traversals, an induction
// on the whole expression does not match their recursive calls. Retain
// the context and prove the sole differing field for all inputs. Every
// other field must agree by conversion, including arbitrary parameters.
fn under_constructors(
    ir: &Program,
    target: usize,
    spec: usize,
    dependencies: &[usize],
) -> Option<Derivation> {
    let arity = ir.functions[target].inputs.len();
    let mut fuel = NORMALIZATION;
    let mut side = |f| {
        reduce_with(
            Reduction::Conversion,
            ir,
            Apply(f, (0..arity).map(Slot).collect()),
            None,
            DEPTH,
            &mut fuel,
        )
        .ok()
    };
    let mut context = side(target)?;
    let reference = side(spec)?;
    let mut left = &mut context;
    let mut right = &reference;
    let mut hole = None;
    while matches!(left, Construct(..)) {
        let (Construct(a, tag, xs), Construct(b, other, ys)) = (left, right) else {
            return None;
        };
        if a != b || tag != other || xs.len() != ys.len() {
            return None;
        }
        spend(&mut fuel, xs.len()).ok()?;
        let mut different = xs.iter().zip(ys).enumerate().filter(|(_, (x, y))| x != y);
        let (j, _) = different.next()?;
        if different.next().is_some() {
            return None;
        }
        hole = Some(ir.families[*a].variants[*tag].1[j]);
        left = &mut xs[j];
        right = &ys[j];
    }
    let hole = hole?;
    let (Apply(f, _), Apply(g, _)) = (&*left, right) else {
        return None;
    };
    if ir.functions[*f].result != hole || ir.functions[*g].result != hole {
        return None;
    }
    let a = std::mem::replace(left, Slot(arity));
    // An argument used only in a sibling field remains in the outer
    // equality. A recursive call in the inner lemma cannot bind it.
    // Keep the subject first and restore the original slots at the use.
    let mut signature = Vec::new();
    let mut external = Vec::new();
    let mut local = (0..arity).map(Slot).collect::<Vec<_>>();
    for (j, &ty) in ir.functions[target].inputs.iter().enumerate() {
        if j == 0 || !transport::independent(&a, j) || !transport::independent(right, j) {
            local[j] = Slot(signature.len());
            signature.push(ty);
            external.push(Slot(j));
        }
    }
    let mut rename = |v| bind_with(Reduction::Conversion, v, &local, &mut fuel).ok();
    let mut lemma = equation_with_search(
        ir,
        &signature,
        rename(&a)?,
        rename(right)?,
        dependencies,
        true,
    )
    .ok()?;
    for (_, arg) in &mut lemma.params {
        *arg = bind_with(Reduction::Conversion, arg, &external, &mut fuel).ok()?;
    }
    Some(Derivation::Congruence {
        context,
        hole,
        lemma,
    })
}

fn equation(
    ir: &Program,
    inputs: usize,
    call: Value,
    reference: Value,
    dependencies: &[usize],
) -> Checked<Lemma> {
    equation_with_search(
        ir,
        &ir.functions[inputs].inputs,
        call,
        reference,
        dependencies,
        false,
    )
}

fn equation_with_search(
    ir: &Program,
    signature: &[Sort],
    call: Value,
    reference: Value,
    dependencies: &[usize],
    search: bool,
) -> Checked<Lemma> {
    let mut fuel = NORMALIZATION;
    // Keep all user inputs arbitrary. Additional call arguments may
    // be generalized later but can never stand for a public input.
    let Some(Sort::Data(family)) = signature.first().copied() else {
        return Err("expected constructor input".into());
    };
    let arity = signature.len();
    let public: Vec<_> = (1..arity).map(|i| (signature[i], Slot(i))).collect();
    let mut direct = Lemma {
        bits: vec![],
        guarded: vec![],
        left: call.clone(),
        right: reference.clone(),
        params: public.clone(),
    };
    // Only a constructor equation can match an induction hypothesis
    // on its recursive calls. A nonrecursive entry always unfolds.
    // Avoid normalizing all its cases twice against the same budget.
    let recursive = matches!(&direct.left, Apply(i, _) if matches!(ir.functions[*i].equations, Ok(Equations::Cases(_))));
    let mut first = None;
    if recursive {
        let Some(tag) = induct(ir, family, &mut direct, &mut fuel)? else {
            return Ok(direct);
        };
        first = Some((tag, &direct));
    }
    let normal = reduce(ir, call, None, DEPTH, &mut fuel)?;
    let mut unfolded = Lemma {
        left: normal.clone(),
        right: reduce(ir, reference.clone(), None, DEPTH, &mut fuel)?,
        params: public.clone(),
        bits: vec![],
        guarded: vec![],
    };
    // Wrappers over a producer and a consumer must recur on the
    // composition. The recursive call need not mention the wrapper.
    if !recursive || unfolded.left != direct.left || unfolded.right != direct.right {
        let Some(tag) = induct(ir, family, &mut unfolded, &mut fuel)? else {
            return Ok(unfolded);
        };
        first.get_or_insert((tag, &unfolded));
    }
    let unresolved = |why: Failure| match first {
        Some((tag, lemma)) => why.at(ir, family, tag, lemma),
        None => why,
    };
    // Two traversals can carry additional state. Generalize corresponding
    // arguments independently, even if several start with the same value.
    // The induction hypothesis still has to match on each recursive call.
    let mut params = public.clone();
    let left = abstract_context(ir, &normal, &mut params).map_err(unresolved)?;
    let mut framed = None;
    if params.len() > public.len() {
        let mut other = public.clone();
        if let Ok(right) = abstract_context(ir, &unfolded.right, &mut other) {
            if params == other {
                let mut shared = Lemma {
                    bits: vec![],
                    guarded: vec![],
                    left: left.clone(),
                    right,
                    params: params.clone(),
                };
                if induct(ir, family, &mut shared, &mut fuel)?.is_none() {
                    return Ok(shared);
                }
            } else if search && public.len() < other.len() && other.len() < params.len() {
                framed = Some((right, other));
            }
        }
    }
    // A producer and its consumer can start with the same state and
    // advance it together. Try sharing equal runs of closed arguments
    // while keeping all other arguments fixed. Equal seeds only propose
    // a relation. Every constructor must reestablish the shared slots.
    for len in (1..=(params.len() - public.len()) / 2).rev() {
        for i in public.len()..=params.len() - 2 * len {
            for j in (i + len..=params.len() - len).rev() {
                spend(&mut fuel, 1)?;
                let shared = &params[i..i + len];
                if shared != &params[j..j + len] {
                    continue;
                }
                let mut slots = vec![Slot(0)];
                slots.extend(params.iter().map(|(_, v)| v.clone()));
                for k in 0..len {
                    slots[i + k + 1] = Slot(arity + k);
                    slots[j + k + 1] = Slot(arity + k);
                }
                let mut candidate = Lemma {
                    bits: vec![],
                    guarded: vec![],
                    left: bind(&left, &slots, &mut fuel)?,
                    right: unfolded.right.clone(),
                    params: public.iter().chain(shared).cloned().collect(),
                };
                if induct(ir, family, &mut candidate, &mut fuel)?.is_none() {
                    return Ok(candidate);
                }
            }
        }
    }
    if !matches!(&reference, Apply(f,_) if ir.functions[*f].result == Sort::Word) {
        // The reference can carry just the evolving state, with extra
        // fixed framing arguments on either side in the implementation.
        // Bind only a contiguous tuple with identical sorts and seeds.
        // Every successor must still establish the shared substitution.
        if let Some((right, other)) = framed {
            let shared = &other[public.len()..];
            for (offset, run) in params[public.len()..].windows(shared.len()).enumerate() {
                if run != shared {
                    continue;
                }
                let mut slots = vec![Slot(0)];
                slots.extend(params.iter().map(|(_, v)| v.clone()));
                for k in 0..shared.len() {
                    slots[arity + offset + k] = Slot(arity + k);
                }
                let mut candidate = Lemma {
                    bits: vec![],
                    guarded: vec![],
                    left: bind_with(Reduction::Conversion, &left, &slots, &mut fuel)?,
                    right: right.clone(),
                    params: other.clone(),
                };
                if induct(ir, family, &mut candidate, &mut fuel)?.is_none() {
                    return Ok(candidate);
                }
            }
        }
        return Err(unresolved(
            "induction did not establish the complete returned value".into(),
        ));
    }
    // A single additional accumulator can be generalized independently
    // of any public inputs. Only the fresh slot may be specialized to an
    // identity. The induction still quantifies over every public argument.
    if let [(Sort::Word, init)] = &params[public.len()..] {
        for (op, identity) in [(Op::Add, 0), (Op::Mul, 1)] {
            if init != &Lit(identity) {
                continue;
            }
            // Specializing at the original argument recovers the
            // observation by the left or right identity law.
            for (a, b) in [
                (reference.clone(), Slot(arity)),
                (Slot(arity), reference.clone()),
            ] {
                let mut candidate = Lemma {
                    bits: vec![],
                    guarded: vec![],
                    left: left.clone(),
                    right: Binary(op, a.into(), b.into()),
                    params: params.clone(),
                };
                if induct(ir, family, &mut candidate, &mut fuel)?.is_none() {
                    return Ok(candidate);
                }
            }
        }
    }
    if params.is_empty() || !public.is_empty() {
        return Err(unresolved(
            "induction does not establish all constructor cases".into(),
        ));
    }
    // Bound the separate search for linear contexts and its use mask.
    if params.len() > LINEAR {
        return Err(Failure::spent(
            "structural_linear_arguments",
            LINEAR,
            0,
            params.len(),
            "too many arguments for linear context search",
        ));
    }
    let mut pool = vec![(Sort::Word, reference.clone(), 1u8)];
    for (i, (t, _)) in params.iter().enumerate() {
        pool.push((*t, Slot(i + 1), 1 << (i + 1)));
    }
    let all = (1u8 << pool.len()) - 1;
    let base = pool.clone();
    let sorts: BTreeSet<_> = params.iter().map(|(t, _)| *t).collect();
    for t in sorts {
        let Sort::Data(k) = t else { continue };
        for (i, (_, fields)) in ir.families[k].variants.iter().enumerate() {
            if fields.is_empty() {
                continue;
            }
            for (args, mask) in tuples(fields, &base, &mut fuel)? {
                pool.push((t, Construct(k, i, args), mask));
            }
        }
    }
    let mut original = vec![Slot(0)];
    original.extend(params.iter().map(|(_, v)| v.clone()));
    for &g in dependencies {
        let f = &ir.functions[g];
        if f.result != Sort::Word {
            continue;
        }
        for (args, mask) in tuples(&f.inputs, &pool, &mut fuel)? {
            if mask != all {
                continue;
            }
            let right = Apply(g, args);
            // A lemma also has to imply the user's original observation.
            let specialized = bind(&right, &original, &mut fuel)?;
            if reduce(ir, specialized, None, DEPTH, &mut fuel)? != reference {
                continue;
            }
            let mut lemma = Lemma {
                bits: vec![],
                guarded: vec![],
                left: left.clone(),
                right,
                params: params.clone(),
            };
            if induct(ir, family, &mut lemma, &mut fuel)?.is_none() {
                return Ok(lemma);
            }
        }
    }
    Err(unresolved(
        "no structural lemma within the discovery budget".into(),
    ))
}

// Small arbitrary words can miss a parser's interesting branch.
// Use literals from the actual comparison guards as additional payloads.
// They only propose inputs. Neither a guard nor a failed proof is evidence
// of a counterexample.
fn guard_samples(ir: &Program, functions: [usize; 2], fuel: &mut usize) -> Option<Vec<i64>> {
    let mut samples = vec![];
    for f in functions {
        let Equations::Cases(rows) = ir.functions[f].equations.as_ref().ok()? else {
            continue;
        };
        for row in rows {
            let mut work = vec![row];
            while let Some(term) = work.pop() {
                spend(fuel, 1).ok()?;
                let Branch(_, test, yes, no) = term else {
                    continue;
                };
                for arg in test.iter() {
                    if let Lit(x) = arg {
                        if !matches!(*x, -1..=1) && !samples.contains(x) {
                            samples.push(*x);
                            if samples.len() == 8 {
                                return Some(samples);
                            }
                        }
                    }
                }
                work.extend([no.as_ref(), yes.as_ref()]);
            }
        }
    }
    Some(samples)
}

// A counterexample is two different closed executions. Exhausting
// this search says nothing about the existence of other inputs.
pub(super) fn witness(
    ir: &Program,
    family: usize,
    actual: usize,
    spec: usize,
    search: bool,
) -> Option<String> {
    let mut fuel = 65536;
    let variants = &ir.families[family].variants;
    let mut leaves = vec![];
    for (tag, (_, fields)) in variants.iter().enumerate() {
        if fields.iter().all(|t| *t == Sort::Word) {
            for n in [0, 1, -1] {
                leaves.push(Construct(family, tag, vec![Lit(n); fields.len()]));
                if fields.is_empty() {
                    break;
                }
            }
        }
    }
    let display = |v: &Value| {
        fn render(ir: &Program, v: &Value) -> String {
            match v {
                Lit(n) => n.to_string(),
                Construct(t, i, xs) => {
                    let name = &ir.families[*t].variants[*i].0;
                    let args = xs.iter().map(|x| render(ir, x)).collect::<Vec<_>>();
                    format!("{name}({})", args.join(", "))
                }
                _ => unreachable!("closed input"),
            }
        }
        render(ir, v)
    };
    // A second inductive argument is independent of the induction
    // spine. Use only closed values of its declared family as witnesses.
    let inputs = &ir.functions[spec].inputs;
    let extra = |t: Sort, n: i64| -> Option<Value> {
        let Sort::Data(id) = t else {
            return Some(Lit(n));
        };
        let rows = &ir.families[id].variants;
        let (tag, (_, fields)) = rows
            .iter()
            .enumerate()
            .find(|(_, (_, fields))| fields.iter().all(|t| *t == Sort::Word))?;
        let leaf = Construct(id, tag, vec![Lit(n); fields.len()]);
        if n != 0 {
            if let Some((tag, (_, fields))) = rows.iter().enumerate().find(|(_, (_, fields))| {
                fields.contains(&Sort::Data(id))
                    && fields
                        .iter()
                        .all(|s| *s == Sort::Word || *s == Sort::Data(id))
            }) {
                // Distinct adjacent payloads expose an implementation
                // that rereads its initial cursor after advancing.
                let attach = |value: i64, child: &Value| {
                    let xs = fields
                        .iter()
                        .map(|t| match t {
                            Sort::Word => Lit(value),
                            Sort::Data(_) => child.clone(),
                        })
                        .collect();
                    Construct(id, tag, xs)
                };
                return Some(if n == 2 {
                    attach(n, &attach(1, &leaf))
                } else {
                    attach(n, &leaf)
                });
            }
        }
        Some(leaf)
    };
    let run = |f, args: &[Value], fuel: &mut usize| {
        reduce(ir, Apply(f, args.to_vec()), None, DEPTH, fuel).ok()
    };
    // Sample a second layer as well. A function dropping the tail of
    // a list can agree on every tree of depth one. Cap each frontier
    // and charge both closed executions against the same fuel budget.
    let mut children = vec![];
    let rounds = if search { 3 } else { 2 };
    for round in 0..rounds {
        if round == 1 && children.is_empty() {
            continue;
        }
        // Preserve both original frontiers and their budget. Only use
        // the remaining fuel for shallow inputs drawn from the guards.
        let probes = if round == 2 {
            guard_samples(ir, [actual, spec], &mut fuel)?
        } else {
            vec![]
        };
        let tails = if round == 1 { &children } else { &leaves };
        let seeds = if round == 2 {
            probes.len()
        } else {
            tails.len().clamp(3, 12)
        };
        let mut next = vec![];
        for seed in 0..seeds {
            for (tag, (_, fields)) in variants.iter().enumerate() {
                // An embedded family is an independent input. A value
                // from the induction spine never witnesses its type.
                let Some(args) = fields
                    .iter()
                    .enumerate()
                    .map(|(i, t)| {
                        let n = i + seed;
                        if *t == Sort::Data(family) {
                            return tails.get(n % tails.len().max(1)).cloned();
                        }
                        extra(*t, probes.get(seed).copied().unwrap_or([0, 1, -1][n % 3]))
                    })
                    .collect::<Option<Vec<_>>>()
                else {
                    continue;
                };
                let input = Construct(family, tag, args);
                let samples: &[i64] = if inputs.len() == 1 {
                    &[0]
                } else if inputs[1..].iter().any(|s| matches!(s, Sort::Data(_))) {
                    &[0, 1, -1, 2]
                } else {
                    &[0, 1, -1]
                };
                for &n in samples {
                    let mut args = vec![input.clone()];
                    for &t in &inputs[1..] {
                        args.push(extra(t, n)?);
                    }
                    let (a, b) = (run(actual, &args, &mut fuel)?, run(spec, &args, &mut fuel)?);
                    if a != b {
                        let tail = args[1..]
                            .iter()
                            .map(|v| format!(", {}", display(v)))
                            .collect::<String>();
                        return Some(format!(
                            "on {}{tail} `{}` returns {}, `{}` returns {}",
                            display(&input),
                            ir.functions[actual].name,
                            display(&a),
                            ir.functions[spec].name,
                            display(&b)
                        ));
                    }
                }
                if round == 0
                    && fields.iter().any(|t| matches!(t, Sort::Data(_)))
                    && next.len() < 32
                {
                    next.push(input);
                }
            }
        }
        children = next;
    }
    None
}

#[test]
fn refused_charge_leaves_unused_work_and_records_the_full_request() {
    let mut fuel = NORMALIZATION;
    spend(&mut fuel, NORMALIZATION - 3).unwrap();
    let error = spend(&mut fuel, 7).unwrap_err();
    assert_eq!(fuel, 3);
    let Refusal::Open(report) = error.report("actual", "spec", None) else {
        panic!()
    };
    let [b] = &report.budgets[..] else { panic!() };
    assert_eq!(b.name, "structural_normalization");
    assert_eq!(b.configured, NORMALIZATION);
    assert_eq!(b.consumed, NORMALIZATION - 3);
    assert_eq!(b.requested, Some(NORMALIZATION + 4));
}
