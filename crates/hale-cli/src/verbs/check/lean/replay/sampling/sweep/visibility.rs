//! Check every potential alternative in mathematical signed arithmetic.
//! The finite search only proposes the layer counts. The kernel evaluates
//! the original operands and checks all alternatives, including hidden ones.
use hale_model::proof::{Compare, Condition, SampledOutput, Term};

type Result<T> = std::result::Result<T, &'static str>;

#[derive(Default, Debug, PartialEq, Eq)]
pub(super) struct Counts {
    pub first: u64,
    pub later: u64,
    pub missed: u64,
    pub overlap: u64,
    pub boundary: u64,
    pub cap: u64,
}

fn gate(p: &Condition<usize>, args: &[i64]) -> Result<(bool, bool, u64)> {
    let Condition::Compare(op, l, r) = p else {
        return Err("unsupported_comparison");
    };
    let (x, y) = (integer(l, args)?, integer(r, args)?);
    let hit = match op {
        Compare::Le => x <= y,
        Compare::Lt => x < y,
        Compare::Ge => x >= y,
        Compare::Gt => x > y,
        _ => return Err("unsupported_comparison"),
    };
    // Only positive gaps affect the squared longitudinal distance.
    // A signed subtraction would lose a gap from MIN to MAX.
    Ok((hit, x == y, if hit { x.abs_diff(y) } else { 0 }))
}

fn integer(t: &Term, args: &[i64]) -> Result<i64> {
    match t {
        Term::Arg(i) => Some(args[*i]),
        Term::Lit(v) => Some(*v),
        Term::Add(x, y) => integer(x, args)?.checked_add(integer(y, args)?),
        Term::Sub(x, y) => integer(x, args)?.checked_sub(integer(y, args)?),
        Term::Mul(x, y) => integer(x, args)?.checked_mul(integer(y, args)?),
        Term::Neg(x) => integer(x, args)?.checked_neg(),
        Term::If(p, x, y) => {
            let (l, r) = (integer(x, args)?, integer(y, args)?);
            Some(if gate(p, args)?.0 { l } else { r })
        }
        _ => return Err("unsupported_integer_operation"),
    }
    .ok_or("integer_overflow")
}

impl Counts {
    fn add(&mut self, mut t: &Term, args: &[i64]) -> Result<()> {
        let mut hits = 0;
        let mut boundary = false;
        let mut first = true;
        while let Term::If(p, yes, no) = t {
            let (hit, tie, gap) = gate(p, args)?;
            self.cap = self.cap.max(gap);
            integer(yes, args)?;
            if hit {
                if hits == 0 {
                    if first {
                        self.first += 1
                    } else {
                        self.later += 1
                    }
                }
                hits += 1;
            }
            boundary |= tie;
            first = false;
            t = no;
        }
        if first {
            return Err("no_priority_choices");
        }
        integer(t, args)?;
        self.missed += u64::from(hits == 0);
        self.overlap += u64::from(hits > 1);
        self.boundary += u64::from(boundary);
        Ok(())
    }
}

pub(super) fn evaluate(d: &SampledOutput, spec: &Term) -> Result<Counts> {
    let cells = super::variance::cells(d, spec)?;
    let mut counts = Counts::default();
    let mut args = vec![0i64; d.arguments.len()];
    for index in 0..cells {
        let mut env = super::variance::position(d, index);
        for draw in 0..d.domain {
            env[0] = draw as i64;
            for (v, arg) in args.iter_mut().zip(&d.arguments) {
                *v = integer(arg, &env)?;
            }
            args[d.slot] = 0;
            counts.add(spec, &args)?;
        }
    }
    Ok(counts)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn closed_and_open_boundaries_do_not_share_ties() {
        let guard = |op| Box::new(Condition::Compare(op, Term::Arg(0), Term::Lit(2)));
        let cut = |first, second| {
            Term::If(
                guard(first),
                Term::Lit(1).into(),
                Term::If(guard(second), Term::Lit(2).into(), Term::Lit(3).into()).into(),
            )
        };
        let mut c = Counts::default();
        c.add(&cut(Compare::Lt, Compare::Le), &[2]).unwrap();
        c.add(&cut(Compare::Le, Compare::Le), &[2]).unwrap();
        c.add(&cut(Compare::Lt, Compare::Lt), &[2]).unwrap();
        assert_eq!(
            c,
            Counts {
                first: 1,
                later: 1,
                missed: 1,
                overlap: 1,
                boundary: 3,
                cap: 0,
            }
        );
        let overflow = Term::If(
            guard(Compare::Lt),
            Term::Lit(1).into(),
            Term::Add(Term::Lit(i64::MAX).into(), Term::Lit(1).into()).into(),
        );
        assert_eq!(c.add(&overflow, &[0]), Err("integer_overflow"));
        let wide = Condition::Compare(Compare::Le, Term::Lit(i64::MIN), Term::Lit(i64::MAX));
        assert_eq!(gate(&wide, &[]), Ok((true, false, u64::MAX)));
        let reversed = Condition::Compare(Compare::Lt, Term::Lit(i64::MAX), Term::Lit(i64::MIN));
        assert_eq!(gate(&reversed, &[]), Ok((false, false, 0)));
    }
}
