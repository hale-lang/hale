//! Linear implication certificates (F.69, LN4): the check a temporal
//! claim's proof is made of, and the certificate Lean re-checks.
//!
//! A *fact* is an atom `h(x) ≥ 0` over natural-number counters `x`. A
//! certificate that hypotheses `h₁ … hₘ` imply a target `t ≥ 0` is a
//! multiplier `λᵢ ≥ 0` per hypothesis and `κ ≥ 0` such that
//! `κ·t − Σ λᵢ·hᵢ` has every coefficient non-negative and a constant
//! greater than `−κ`. Then at any `x ≥ 0` where the hypotheses hold,
//! `κ·t(x) ≥ Σ λᵢ·hᵢ(x) + const > −κ`: with `κ > 0`, `t(x) > −1`, so
//! `t(x) ≥ 0` over the integers; with `κ = 0`, `0 > 0`, so no such `x`
//! exists and the hypotheses are contradictory.
//!
//! The multipliers are found by Fourier–Motzkin elimination over the
//! system `{hᵢ ≥ 0, xᵥ ≥ 0, −t − 1 ≥ 0}`, each derived row carrying the
//! combination of the original rows it is: a row with no variable and a
//! negative constant is the contradiction, and its combination the
//! certificate. Elimination is complete over the rationals and sound over
//! the integers; a fact that needs integer reasoning beyond the final
//! rounding (`t > −1` gives `t ≥ 0`) is not found, and the check says
//! the implication was not shown. Rows are bounded; a system that grows
//! past the bound is reported the same way, never guessed.

use std::collections::BTreeMap;

use crate::sys::Lin;

/// A certificate: `kappa` for the target and a multiplier per hypothesis,
/// in the order given.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Cert {
    pub kappa: i64,
    pub lambdas: Vec<i64>,
}

/// The most rows elimination may hold at once.
const ROW_BOUND: usize = 4000;

/// A row of the system: `Σ coeffs·x + konst ≥ 0`, and the combination of
/// originals it is (`mult[i]` for hypothesis `i`, then one per variable
/// row, then the negated target last).
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Row {
    coeffs: BTreeMap<usize, i128>,
    konst: i128,
    mult: Vec<i128>,
}

fn gcd(a: i128, b: i128) -> i128 {
    let (mut a, mut b) = (a.abs(), b.abs());
    while b != 0 {
        let t = a % b;
        a = b;
        b = t;
    }
    a
}

impl Row {
    fn normalize(mut self) -> Row {
        let mut g = 0i128;
        for c in self.coeffs.values() {
            g = gcd(g, *c);
        }
        g = gcd(g, self.konst);
        for m in &self.mult {
            g = gcd(g, *m);
        }
        if g > 1 {
            for c in self.coeffs.values_mut() {
                *c /= g;
            }
            self.konst /= g;
            for m in &mut self.mult {
                *m /= g;
            }
        }
        self
    }

    fn combine(&self, a: i128, other: &Row, b: i128) -> Option<Row> {
        let mut coeffs: BTreeMap<usize, i128> = BTreeMap::new();
        for (v, c) in &self.coeffs {
            *coeffs.entry(*v).or_insert(0) += c.checked_mul(a)?;
        }
        for (v, c) in &other.coeffs {
            let x = coeffs.entry(*v).or_insert(0);
            *x = x.checked_add(c.checked_mul(b)?)?;
        }
        coeffs.retain(|_, c| *c != 0);
        let konst = self.konst.checked_mul(a)?.checked_add(other.konst.checked_mul(b)?)?;
        let mut mult = Vec::with_capacity(self.mult.len());
        for (x, y) in self.mult.iter().zip(&other.mult) {
            mult.push(x.checked_mul(a)?.checked_add(y.checked_mul(b)?)?);
        }
        Some(Row { coeffs, konst, mult }.normalize())
    }
}

/// A certificate that `hyps` imply `target ≥ 0` at every non-negative
/// valuation, when elimination finds one.
pub fn implies(hyps: &[Lin], target: &Lin) -> Option<Cert> {
    // The variables any row mentions; each is a natural number.
    let mut vars: Vec<usize> = hyps.iter().chain(std::iter::once(target)).flat_map(|l| l.terms.iter().map(|(v, _)| *v)).collect();
    vars.sort_unstable();
    vars.dedup();
    let width = hyps.len() + vars.len() + 1;
    let mut rows: Vec<Row> = Vec::new();
    let unit = |k: usize| {
        let mut m = vec![0i128; width];
        m[k] = 1;
        m
    };
    for (i, h) in hyps.iter().enumerate() {
        rows.push(Row {
            coeffs: h.terms.iter().map(|(v, c)| (*v, i128::from(*c))).filter(|(_, c)| *c != 0).collect(),
            konst: i128::from(h.konst),
            mult: unit(i),
        });
    }
    for (k, v) in vars.iter().enumerate() {
        rows.push(Row { coeffs: [(*v, 1i128)].into_iter().collect(), konst: 0, mult: unit(hyps.len() + k) });
    }
    // −t − 1 ≥ 0
    rows.push(Row {
        coeffs: target.terms.iter().map(|(v, c)| (*v, -i128::from(*c))).filter(|(_, c)| *c != 0).collect(),
        konst: -i128::from(target.konst) - 1,
        mult: unit(width - 1),
    });
    let found = |rows: &[Row]| rows.iter().find(|r| r.coeffs.is_empty() && r.konst < 0).cloned();
    if let Some(r) = found(&rows) {
        return cert_of(&r, hyps.len(), width);
    }
    for v in &vars {
        let (mut pos, mut neg, mut rest) = (Vec::new(), Vec::new(), Vec::new());
        for r in rows.drain(..) {
            match r.coeffs.get(v).copied().unwrap_or(0) {
                c if c > 0 => pos.push(r),
                c if c < 0 => neg.push(r),
                _ => rest.push(r),
            }
        }
        for p in &pos {
            for n in &neg {
                let a = p.coeffs[v];
                let b = -n.coeffs[v];
                let row = p.combine(b, n, a)?;
                if row.coeffs.values().all(|c| *c >= 0) && row.konst >= 0 {
                    // Trivially true (a sum of non-negatives): it can
                    // contribute no contradiction.
                    continue;
                }
                rest.push(row);
                if rest.len() > ROW_BOUND {
                    return None;
                }
            }
        }
        rest.sort();
        rest.dedup();
        rows = rest;
        if let Some(r) = found(&rows) {
            return cert_of(&r, hyps.len(), width);
        }
    }
    None
}

/// The certificate a contradiction row is: its multipliers on the
/// hypotheses and on the negated target.
fn cert_of(r: &Row, nhyps: usize, width: usize) -> Option<Cert> {
    let kappa = i64::try_from(r.mult[width - 1]).ok()?;
    let lambdas = r.mult[..nhyps].iter().map(|m| i64::try_from(*m).ok()).collect::<Option<Vec<i64>>>()?;
    let c = Cert { kappa, lambdas };
    debug_assert!(c.lambdas.iter().all(|l| *l >= 0) && c.kappa >= 0);
    Some(c)
}

/// The check Lean re-runs: `κ·t − Σ λᵢ·hᵢ` has non-negative
/// coefficients and a constant greater than `−κ`.
pub fn check(hyps: &[Lin], target: &Lin, cert: &Cert) -> bool {
    if cert.kappa < 0 || cert.lambdas.len() != hyps.len() || cert.lambdas.iter().any(|l| *l < 0) {
        return false;
    }
    let mut combo = Lin::default().add_scaled(target, cert.kappa);
    for (h, l) in hyps.iter().zip(&cert.lambdas) {
        combo = combo.add_scaled(h, -l);
    }
    combo.terms.iter().all(|(_, c)| *c >= 0) && combo.konst > -cert.kappa
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lin(terms: &[(usize, i64)], k: i64) -> Lin {
        let mut t: Vec<(usize, i64)> = terms.to_vec();
        t.sort();
        Lin { terms: t, konst: k }
    }

    #[test]
    fn a_guard_carries_a_decrement() {
        // Inv: r - d >= 0 (delivered never passes published); guard
        // r - d - 1 >= 0; after the step d + 1: target r - d - 1 >= 0.
        let inv = lin(&[(0, 1), (1, -1)], 0);
        let guard = lin(&[(0, 1), (1, -1)], -1);
        let target = lin(&[(0, 1), (1, -1)], -1);
        let c = implies(&[inv.clone(), guard.clone()], &target).expect("shown");
        assert!(check(&[inv, guard], &target, &c));
    }

    #[test]
    fn a_false_implication_has_no_certificate() {
        let h = lin(&[(0, 1)], -1); // x >= 1
        let t = lin(&[(1, 1)], -1); // y >= 1
        assert_eq!(implies(&[h], &t), None);
    }

    #[test]
    fn a_contradiction_proves_anything() {
        let a = lin(&[(0, 1)], -1); // x >= 1
        let b = lin(&[(0, -1)], 0); // x <= 0
        let t = lin(&[(1, -1)], -5);
        let c = implies(&[a.clone(), b.clone()], &t).expect("shown");
        assert_eq!(c.kappa, 0);
        assert!(check(&[a, b], &t, &c));
    }

    #[test]
    fn nonnegativity_is_free() {
        let t = lin(&[(0, 2), (1, 3)], 0);
        let c = implies(&[], &t).expect("shown");
        assert!(check(&[], &t, &c));
    }

    #[test]
    fn a_chain_of_two_facts() {
        // a <= b, b <= c  ⊢  a <= c
        let ab = lin(&[(0, -1), (1, 1)], 0);
        let bc = lin(&[(1, -1), (2, 1)], 0);
        let ac = lin(&[(0, -1), (2, 1)], 0);
        let c = implies(&[ab.clone(), bc.clone()], &ac).expect("shown");
        assert!(check(&[ab, bc], &ac, &c));
    }
}
