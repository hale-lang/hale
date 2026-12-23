//! Saturate signed comparisons and use the resulting *equalities* in
//! the ring of wrapping words. Multiplying or adding to an inequality
//! could reverse it through overflow, so these domains meet only at '='.
use super::{decide::mask, diagnostic::limit};
use hale_model::proof::{Compare, Condition, Term};
use hale_syntax::error::ProofBudget;
use std::collections::BTreeMap;

const TERMS: usize = 24;
const DEGREE: usize = 16;
const MONOMIALS: usize = 128;
type Poly = BTreeMap<Vec<usize>, u64>;
const WORK: usize = 4096;
const FACTS: usize = 64;
struct Work<'a> {
    remaining: usize,
    limits: &'a mut Vec<ProofBudget>,
}
impl Work<'_> {
    fn spend(&mut self) -> Option<()> {
        if self.remaining == 0 {
            self.record("polynomial_steps", WORK, WORK + 1);
            return None;
        }
        self.remaining -= 1;
        Some(())
    }
    fn record(&mut self, name: &'static str, budget: usize, requested: usize) {
        if !self.limits.iter().any(|b| b.name == name) {
            self.limits.push(limit(name, budget, requested));
        }
    }
}

fn add(fuel: &mut Work<'_>, p: &mut Poly, key: Vec<usize>, delta: u64) -> Option<()> {
    let n = p.get(&key).copied().unwrap_or(0).wrapping_add(delta);
    if n == 0 {
        p.remove(&key);
    } else {
        p.insert(key, n);
    }
    if p.len() > MONOMIALS {
        fuel.record("monomials", MONOMIALS, p.len());
    }
    (p.len() <= MONOMIALS).then_some(())
}

fn polynomial(t: &Term, aliases: &BTreeMap<usize, Term>, fuel: &mut Work<'_>) -> Option<Poly> {
    fuel.spend()?;
    let mut p = Poly::new();
    match t {
        Term::Lit(x) => add(fuel, &mut p, vec![], *x as u64)?,
        Term::Arg(i) => match aliases.get(i).unwrap_or(t) {
            Term::Arg(j) => add(fuel, &mut p, vec![*j], 1)?,
            Term::Lit(k) => add(fuel, &mut p, vec![], *k as u64)?,
            _ => return None,
        },
        Term::Neg(x) => {
            p = polynomial(x, aliases, fuel)?;
            for v in p.values_mut() {
                *v = v.wrapping_neg();
            }
        }
        Term::Add(x, y) | Term::Sub(x, y) => {
            p = polynomial(x, aliases, fuel)?;
            for (key, v) in polynomial(y, aliases, fuel)? {
                add(
                    fuel,
                    &mut p,
                    key,
                    if matches!(t, Term::Sub(..)) {
                        v.wrapping_neg()
                    } else {
                        v
                    },
                )?
            }
        }
        Term::Mul(x, y) => {
            let lhs = polynomial(x, aliases, fuel)?;
            let rhs = polynomial(y, aliases, fuel)?;
            for (a, u) in &lhs {
                for (b, v) in &rhs {
                    fuel.spend()?;
                    if a.len() + b.len() > DEGREE {
                        fuel.record("polynomial_degree", DEGREE, a.len() + b.len());
                        return None;
                    }
                    let mut key = a.clone();
                    key.extend(b);
                    key.sort_unstable();
                    add(fuel, &mut p, key, u.wrapping_mul(*v))?
                }
            }
        }
        Term::BitAnd(..)
        | Term::BitOr(..)
        | Term::BitXor(..)
        | Term::Shl(..)
        | Term::Shr(..)
        | Term::BitNot(..)
        | Term::If(..)
        | Term::Repeat(..) => return None,
    }
    Some(p)
}

// Each bit is a possible order (<, =, >). Propagate only relations
// that hold for all surviving choices of the two incident comparisons.
fn compose(x: u8, y: u8) -> u8 {
    if x & 1 != 0 && y & 4 != 0 || x & 4 != 0 && y & 1 != 0 {
        return 7;
    }
    let mut out = x & y;
    if x & 2 != 0 {
        out |= y
    }
    if y & 2 != 0 {
        out |= x
    }
    out
}

pub(super) fn entails(
    op: Compare,
    a: &Term,
    b: &Term,
    facts: &[(Condition<usize>, bool)],
    limits: &mut Vec<ProofBudget>,
) -> bool {
    let mut aliases = BTreeMap::new();
    if facts.len() > FACTS {
        limits.push(limit("comparison_facts", FACTS, facts.len()));
    }
    if !facts.is_empty() && facts.len() <= FACTS {
        let mut terms = vec![a, b];
        let mut edges = vec![];
        for (p, yes) in facts {
            let Condition::Compare(c, x, y) = p else {
                continue;
            };
            let mut index = |t| {
                if let Some(i) = terms.iter().position(|v| *v == t) {
                    i
                } else {
                    terms.push(t);
                    terms.len() - 1
                }
            };
            let i = index(x);
            let j = index(y);
            if terms.len() > TERMS {
                limits.push(limit("comparison_terms", TERMS, terms.len()));
                return false;
            }
            edges.push((i, j, if *yes { *c } else { c.negate() }));
        }
        let n = terms.len();
        let mut r = [[7u8; TERMS]; TERMS];
        for (i, x) in terms.iter().enumerate() {
            r[i][i] = 2;
            for (j, y) in terms.iter().enumerate() {
                if let (Term::Lit(u), Term::Lit(v)) = (x, y) {
                    r[i][j] = if u < v {
                        1
                    } else if u == v {
                        2
                    } else {
                        4
                    };
                }
            }
        }
        for (i, j, c) in edges {
            r[i][j] &= mask(c);
            r[j][i] &= mask(c.reverse());
        }
        loop {
            let mut changed = false;
            for k in 0..n {
                for i in 0..n {
                    if r[i][k] == 7 {
                        continue;
                    }
                    for j in 0..n {
                        let reach = r[i][j] & compose(r[i][k], r[k][j]);
                        if reach == 0 {
                            return true;
                        } // impossible branch
                        if reach != r[i][j] {
                            r[i][j] = reach;
                            changed = true;
                        }
                    }
                }
            }
            if r[0][1] & !mask(op) == 0 {
                return true;
            }
            if !changed {
                break;
            }
        }
        // All members of a class use the same literal or input.
        for (i, t) in terms.iter().enumerate() {
            let Term::Arg(x) = t else { continue };
            let mut best = *x;
            for (j, other) in terms.iter().enumerate() {
                if r[i][j] != 2 {
                    continue;
                }
                match other {
                    Term::Lit(v) => {
                        aliases.insert(*x, Term::Lit(*v));
                        break;
                    }
                    Term::Arg(y) => best = best.min(*y),
                    _ => {}
                }
            }
            aliases.entry(*x).or_insert(Term::Arg(best));
        }
    }
    if !op.holds(0, 0) {
        return false;
    }
    let mut fuel = Work {
        remaining: WORK,
        limits,
    };
    matches!((polynomial(a,&aliases,&mut fuel),polynomial(b,&aliases,&mut fuel)),(Some(l),Some(r)) if l==r)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn composition_preserves_every_possible_order() {
        for xy in 1..8 {
            for yz in 1..8 {
                let sign = |x, y| {
                    if x < y {
                        1
                    } else if x == y {
                        2
                    } else {
                        4
                    }
                };
                let mut expected = 0;
                for x in 0..3 {
                    for y in 0..3 {
                        for z in 0..3 {
                            if sign(x, y) & xy != 0 && sign(y, z) & yz != 0 {
                                expected |= sign(x, z);
                            }
                        }
                    }
                }
                assert_eq!(compose(xy, yz), expected);
            }
        }
    }
}
