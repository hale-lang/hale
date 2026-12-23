//! Each row states sum(coeff[i] * x[i]) + constant >= 0.
//! Eliminate a variable by combining every lower bound with every
//! upper bound. Rounding is valid because the unknowns are integral.
//! This search is incomplete. Only a contradiction closes a branch.
use super::{Error, Meter};

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct Row {
    coefficients: Vec<i128>,
    constant: i128,
}

fn gcd(mut a: u128, mut b: u128) -> u128 {
    while b != 0 {
        (a, b) = (b, a % b);
    }
    a
}

impl Row {
    pub fn constant(k: i128) -> Self {
        Self {
            coefficients: Vec::new(),
            constant: k,
        }
    }

    pub fn argument(i: usize) -> Self {
        let mut coefficients = vec![0; i + 1];
        coefficients[i] = 1;
        Self {
            coefficients,
            constant: 0,
        }
    }

    fn at(&self, i: usize) -> i128 {
        self.coefficients.get(i).copied().unwrap_or(0)
    }

    pub fn scale(mut self, k: i128) -> Result<Self, Error> {
        for x in self.coefficients.iter_mut().chain([&mut self.constant]) {
            *x = x.checked_mul(k).ok_or(Error::Coefficient)?;
        }
        Ok(self)
    }

    pub fn add(mut self, y: &Self) -> Result<Self, Error> {
        self.coefficients
            .resize(self.coefficients.len().max(y.coefficients.len()), 0);
        for (x, y) in self.coefficients.iter_mut().zip(&y.coefficients) {
            *x = x.checked_add(*y).ok_or(Error::Coefficient)?;
        }
        self.constant = self
            .constant
            .checked_add(y.constant)
            .ok_or(Error::Coefficient)?;
        Ok(self)
    }

    pub fn sub(self, y: &Self) -> Result<Self, Error> {
        self.add(&y.clone().scale(-1)?)
    }

    /// Simultaneously replace fresh goal variables with terms over the
    /// original telescope. Auxiliary columns (for example parity) survive.
    pub(super) fn substitute(&self, first: usize, values: &[Self]) -> Result<Self, Error> {
        let mut row = self.clone();
        for (i, term) in values.iter().enumerate() {
            let k = self.at(first + i);
            if k != 0 {
                row.coefficients[first + i] = 0;
                row = row.add(&term.clone().scale(k)?)?;
            }
        }
        Ok(row)
    }

    fn normalize(&mut self) -> Result<(), Error> {
        while self.coefficients.last() == Some(&0) {
            self.coefficients.pop();
        }
        let g = self
            .coefficients
            .iter()
            .fold(0, |g, x| gcd(g, x.unsigned_abs()));
        if g > 1 {
            let k = i128::try_from(g).map_err(|_| Error::Coefficient)?;
            for x in &mut self.coefficients {
                *x /= k;
            }
            self.constant = self.constant.div_euclid(k);
        }
        Ok(())
    }
}

pub(super) fn contradiction(
    mut rows: Vec<Row>,
    vars: usize,
    meter: &mut Meter,
) -> Result<(), Error> {
    let mut indices: Vec<_> = (0..vars).collect();
    loop {
        for row in &mut rows {
            row.normalize()?;
            if row.coefficients.is_empty() && row.constant < 0 {
                return Ok(());
            }
        }
        rows.retain(|r| !r.coefficients.is_empty());
        if rows.is_empty() {
            return Err(Error::Open);
        }
        rows.sort_unstable();
        rows.dedup();
        let cost = |i: usize| {
            let lo = rows.iter().filter(|r| r.at(i) > 0).count();
            let hi = rows.iter().filter(|r| r.at(i) < 0).count();
            // Prefer integral pivots. Eliminating a variable whose
            // coefficients have magnitude > 1 can lose a congruence.
            let nonunit = rows.iter().any(|r| r.at(i).unsigned_abs() > 1);
            (nonunit, lo * hi)
        };
        let next = (0..indices.len())
            .min_by_key(|k| cost(indices[*k]))
            .ok_or(Error::Open)?;
        let i = indices.swap_remove(next);
        let mut keep = Vec::new();
        let mut positive = Vec::new();
        let mut negative = Vec::new();
        for r in rows {
            match r.at(i).cmp(&0) {
                std::cmp::Ordering::Equal => keep.push(r),
                std::cmp::Ordering::Greater => positive.push(r),
                std::cmp::Ordering::Less => negative.push(r),
            }
        }
        for a in &positive {
            for b in &negative {
                meter.charge()?;
                let k = b.at(i).checked_neg().ok_or(Error::Coefficient)?;
                keep.push(a.clone().scale(k)?.add(&b.clone().scale(a.at(i))?)?);
            }
        }
        rows = keep;
    }
}
