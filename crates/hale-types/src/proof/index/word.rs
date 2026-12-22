//! Transfer nonnegative, guarded affine word calculations to exact
//! natural arithmetic. Every node gets its own checked range fact.
use super::{discover, Binder, Candidate, Error, Expr, Proposition, Statement};
use crate::proof::diagnostic::{limit, Search};
use hale_model::proof::{Compare, Condition, Term};
use std::collections::BTreeSet;

type Goal = Condition<usize>;

#[derive(Debug)]
pub struct Proof {
    pub inputs: usize,
    pub goal: Goal,
    pub constants: BTreeSet<u64>,
    pub hypotheses: usize,
    pub obligations: Vec<Candidate>,
    pub conclusion: Claim,
}

#[derive(Debug)]
pub enum Claim {
    Both(Box<Self>, Box<Self>),
    Order {
        strict: bool,
        a: Calculation,
        b: Calculation,
        reason: usize,
    },
}

#[derive(Debug)]
pub enum Calculation {
    Input(usize),
    Literal(u64),
    Step {
        op: Operation,
        x: Box<Self>,
        y: Box<Self>,
        fits: usize,
    },
}
#[derive(Debug)]
pub enum Operation {
    Add,
    ScaleLeft,
    ScaleRight,
}

struct Context<'a> {
    search: &'a mut Search,
    binders: Vec<Binder>,
    obligations: Vec<Candidate>,
    constants: BTreeSet<u64>,
    used: BTreeSet<usize>,
}

fn order(c: &Goal) -> Option<(bool, &Term, &Term)> {
    let Condition::Compare(op, a, b) = c else {
        return None;
    };
    match op {
        Compare::Le => Some((false, a, b)),
        Compare::Lt => Some((true, a, b)),
        Compare::Ge => Some((false, b, a)),
        Compare::Gt => Some((true, b, a)),
        _ => None,
    }
}

fn comparison(strict: bool, x: Expr, y: Expr) -> Proposition {
    if strict {
        Proposition::Lt(x, y)
    } else {
        Proposition::Le(x, y)
    }
}

impl Context<'_> {
    fn atom(&mut self, t: &Term) -> Option<Expr> {
        match t {
            Term::Arg(i) => {
                self.used.insert(*i);
                Some(Expr::Arg(*i))
            }
            Term::Lit(k) => {
                let k = u64::try_from(*k).ok()?;
                self.constants.insert(k);
                Some(Expr::Lit(k))
            }
            _ => None,
        }
    }

    fn assume(&mut self, c: &Goal) -> Option<()> {
        if let Condition::And(x, y) = c {
            self.assume(x)?;
            return self.assume(y);
        }
        let (strict, x, y) = order(c)?;
        let p = comparison(strict, self.atom(x)?, self.atom(y)?);
        self.binders.push(Binder::Assume(p));
        Some(())
    }

    // Do not silently replace negative arguments by zero. Nonnegativity
    // follows only from explicit lower bounds and their transitive closure.
    fn nonnegative(&self) -> bool {
        let mut known = BTreeSet::new();
        loop {
            let n = known.len();
            for b in &self.binders {
                let Binder::Assume(
                    Proposition::Le(lo, Expr::Arg(i)) | Proposition::Lt(lo, Expr::Arg(i)),
                ) = b
                else {
                    continue;
                };
                if matches!(lo, Expr::Lit(_)) || matches!(lo,Expr::Arg(j) if known.contains(j)) {
                    known.insert(*i);
                }
            }
            if n == known.len() {
                return self.used.is_subset(&known);
            }
        }
    }

    fn prove(&mut self, conclusion: Proposition) -> Option<usize> {
        let s = Statement {
            binders: self.binders.clone(),
            conclusion,
        };
        let candidate = match discover(&s) {
            Ok(candidate) => candidate,
            Err(Error::Limit {
                configured,
                consumed,
            }) => {
                let resource = if configured == super::MAX_NODES {
                    "index_statement_nodes"
                } else {
                    "index_row_operations"
                };
                self.search
                    .record_limit(limit(resource, configured, consumed + 1));
                return None;
            }
            Err(_) => return None,
        };
        let i = self.obligations.len();
        self.obligations.push(candidate);
        Some(i)
    }

    fn calculation(&mut self, t: &Term) -> Option<(Expr, Calculation)> {
        use Operation::*;
        let (op, x, y) = match t {
            Term::Arg(i) => {
                self.used.insert(*i);
                return Some((Expr::Arg(*i), Calculation::Input(*i)));
            }
            Term::Lit(k) => {
                let k = u64::try_from(*k).ok()?;
                return Some((Expr::Lit(k), Calculation::Literal(k)));
            }
            Term::Add(x, y) => (Add, x, y),
            Term::Mul(x, y) if matches!(**x, Term::Lit(_)) => (ScaleLeft, x, y),
            Term::Mul(x, y) if matches!(**y, Term::Lit(_)) => (ScaleRight, x, y),
            _ => return None,
        };
        let (a, x) = self.calculation(x)?;
        let (b, y) = self.calculation(y)?;
        let term = match (&op, a, b) {
            (Add, a, b) => Expr::Add(a.into(), b.into()),
            (ScaleLeft, Expr::Lit(k), b) => Expr::Scale(k, b.into()),
            (ScaleRight, a, Expr::Lit(k)) => Expr::Scale(k, a.into()),
            _ => return None,
        };
        let fits = self.prove(Proposition::Lt(term.clone(), Expr::Lit(1 << 63)))?;
        Some((
            term,
            Calculation::Step {
                op,
                x: x.into(),
                y: y.into(),
                fits,
            },
        ))
    }

    fn claim(&mut self, c: &Goal) -> Option<Claim> {
        if let Condition::And(x, y) = c {
            return Some(Claim::Both(self.claim(x)?.into(), self.claim(y)?.into()));
        }
        let (strict, left, right) = order(c)?;
        let (x, a) = self.calculation(left)?;
        let (y, b) = self.calculation(right)?;
        let reason = self.prove(comparison(strict, x, y))?;
        Some(Claim::Order {
            strict,
            a,
            b,
            reason,
        })
    }
}

pub(in crate::proof) fn prove(inputs: usize, goal: &Goal, search: &mut Search) -> Option<Proof> {
    let Condition::Implies(guard, post) = goal else {
        return None;
    };
    for (name, requested) in [
        ("index_projection_nodes", goal.nodes()),
        ("index_inputs", inputs),
    ] {
        if requested > super::MAX_NODES {
            let mut budget = limit(name, super::MAX_NODES, requested);
            // The admission check rejects the request before projection.
            budget.consumed = 0;
            search.record_limit(budget);
            return None;
        }
    }
    let mut c = Context {
        search,
        binders: vec![Binder::Nat; inputs],
        obligations: vec![],
        constants: BTreeSet::new(),
        used: BTreeSet::new(),
    };
    c.assume(guard)?;
    let hypotheses = c.binders.len() - inputs;
    let conclusion = c.claim(post)?;
    if !c.nonnegative() {
        return None;
    }
    Some(Proof {
        inputs,
        goal: goal.clone(),
        constants: c.constants,
        hypotheses,
        obligations: c.obligations,
        conclusion,
    })
}
