//! Suggest a closed expected-error coefficient for a small index space.
//! Lean recomputes the rational expression from the executable terms.
//! If evaluation is unsuitable the symbolic error identity still applies.
use hale_model::proof::{Condition, SampledOutput, Term};

const MAX_WORK: u64 = 1 << 17;

// Avoid reducing data-dependent recursions inside a kernel decision.
fn finite(t: &Term) -> bool {
    match t {
        Term::Arg(_) | Term::Lit(_) => true,
        Term::Neg(x) => finite(x),
        Term::Add(x, y) | Term::Sub(x, y) | Term::Mul(x, y) => finite(x) && finite(y),
        Term::If(c, x, y) => guard(c) && finite(x) && finite(y),
        _ => false,
    }
}

fn guard(p: &Condition<usize>) -> bool {
    match p {
        Condition::Bool(_) => true,
        Condition::Compare(_, x, y) => finite(x) && finite(y),
        Condition::Not(x) => guard(x),
        Condition::And(x, y) | Condition::Or(x, y) | Condition::Implies(x, y) => {
            guard(x) && guard(y)
        }
    }
}

pub(super) fn cells(d: &SampledOutput, spec: &Term) -> Result<u64, &'static str> {
    const WORK: &str = "finite_evaluation_budget";
    if !finite(spec) || !d.arguments.iter().all(finite) {
        return Err("unsupported_finite_evaluation");
    }
    let cells = d
        .axes
        .iter()
        .try_fold(1u64, |v, n| v.checked_mul(*n))
        .ok_or(WORK)?;
    let nodes = spec.nodes() + d.arguments.iter().map(Term::nodes).sum::<usize>() + d.axes.len();
    // Include the length of both recursive list traversals. A tiny
    // expression alone is no reason to normalize a huge population.
    let work = cells
        .checked_mul(d.domain)
        .and_then(|size| {
            size.checked_mul((nodes as u64).checked_add(cells)?.checked_add(d.domain)?)
        })
        .ok_or(WORK)?;
    if work > MAX_WORK || d.axes.len() > 32 || cells == 0 || d.domain == 0 {
        return Err(WORK);
    }
    Ok(cells)
}

// Slot zero is filled by the draw. The remaining inputs use the
// source's mixed-radix coordinate order.
pub(super) fn position(d: &SampledOutput, mut index: u64) -> Vec<i64> {
    let mut env = vec![0i64; d.axes.len() + 1];
    for (pos, width) in env[1..].iter_mut().zip(&d.axes).rev() {
        *pos = (index % width) as i64;
        index /= width;
    }
    env
}

// Contributions use wrapping arithmetic. Moments use checked
// mathematical integers, including at i64::MIN.
pub(super) fn evaluate(d: &SampledOutput, spec: &Term) -> Result<(u64, u64), &'static str> {
    const OVERFLOW: &str = "moment_out_of_range";
    let cells = cells(d, spec)?;
    let n = i128::from(d.domain);
    let mut total = 0i128;
    let mut values = vec![0i64; d.arguments.len()];
    for index in 0..cells {
        let mut env = position(d, index);
        let (mut sum, mut squares) = (0i128, 0i128);
        for draw in 0..d.domain {
            env[0] = draw as i64;
            for (arg, t) in values.iter_mut().zip(&d.arguments) {
                *arg = t.eval(&|i| env[*i]);
            }
            values[d.slot] = 0;
            let y = i128::from(spec.eval(&|i| values[*i]));
            sum = sum.checked_add(y).ok_or(OVERFLOW)?;
            squares = squares.checked_add(y * y).ok_or(OVERFLOW)?;
        }
        let numerator = n
            .checked_mul(squares)
            .and_then(|v| v.checked_sub(sum.checked_mul(sum)?))
            .ok_or(OVERFLOW)?;
        total = total.checked_add(numerator).ok_or(OVERFLOW)?;
    }
    let den = n * n;
    let (mut a, mut b) = (total, den);
    while b != 0 {
        (a, b) = (b, a % b);
    }
    Ok((
        u64::try_from(total / a).map_err(|_| OVERFLOW)?,
        (den / a) as u64,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn closed_evaluation_has_independent_limits() {
        let mut d = SampledOutput {
            source: Err("no source command"),
            prefix: vec![],
            axes: vec![3, 2],
            draws: 1,
            domain: 2,
            callee: String::new(),
            slot: 0,
            arguments: vec![Term::Lit(0), Term::Arg(0)],
            crew: None,
        };
        assert_eq!(evaluate(&d, &Term::Arg(1)), Ok((3, 2)));
        assert_eq!(
            evaluate(&d, &Term::Lit(i64::MIN)),
            Err("moment_out_of_range")
        );
        let recursive = Term::Repeat(
            Term::Arg(1).into(),
            Term::Lit(3).into(),
            Term::Lit(4).into(),
        );
        assert_eq!(
            evaluate(&d, &recursive),
            Err("unsupported_finite_evaluation")
        );
        d.axes = vec![i64::MAX as u64, 9];
        assert_eq!(evaluate(&d, &Term::Arg(1)), Err("finite_evaluation_budget"));
    }
}
