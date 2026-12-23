//! Discover finite-index facts without treating a size as a machine
//! word. The input has no source text, declaration names or proofs.
//! A candidate must still be elaborated and checked by a kernel.
use hale_model::proof::index::{Binder, Expr, Proposition, Statement};
use linear::Row;

mod linear;
mod witness;
pub mod word;

#[derive(Debug, PartialEq, Eq)]
pub struct Candidate {
    pub proposition: String,
    pub proof: String,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Error {
    Invalid(&'static str),
    Limit { configured: usize, consumed: usize },
    Coefficient,
    Open,
}

const BUDGET: usize = 4096;
/// Maximum number of binders, proposition nodes and expression nodes
/// in one expanded statement. Repeated occurrences count separately.
pub const MAX_NODES: usize = 256;

#[derive(Default)]
struct Meter(usize);
impl Meter {
    fn charge(&mut self) -> Result<(), Error> {
        if self.0 == BUDGET {
            return Err(Error::Limit {
                configured: BUDGET,
                consumed: self.0,
            });
        }
        self.0 += 1;
        Ok(())
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Sort {
    Nat,
    Fin(usize),
}

struct Value {
    lean: String,
    sort: Sort,
    value: Row,
}

#[derive(Default)]
struct Context {
    data: Vec<Sort>,
    branches: Vec<Vec<Row>>,
    variables: usize,
    parity: bool,
    rev: bool,
    ext: bool,
    nodes: usize,
    meter: Meter,
    witnesses: Option<witness::Pool>,
}

impl Context {
    fn node(&mut self) -> Result<(), Error> {
        if self.nodes == MAX_NODES {
            return Err(Error::Limit {
                configured: MAX_NODES,
                consumed: self.nodes,
            });
        }
        self.nodes += 1;
        Ok(())
    }

    fn expression(&mut self, e: &Expr) -> Result<Value, Error> {
        self.node()?;
        let (lean, sort, value) = match e {
            Expr::Arg(i) => (
                format!("x{i}"),
                *self
                    .data
                    .get(*i)
                    .ok_or(Error::Invalid("unknown position"))?,
                Row::argument(*i),
            ),
            Expr::Rev(x) => {
                let a = self.expression(x)?;
                let Sort::Fin(n) = a.sort else {
                    return Err(Error::Invalid("reversal requires a finite index"));
                };
                self.rev = true;
                // n - (i+1) is exact since every inhabitant satisfies i < n.
                (
                    format!("(Fin.rev {})", a.lean),
                    a.sort,
                    Row::argument(n).sub(&a.value)?.add(&Row::constant(-1))?,
                )
            }
            Expr::Val(x) => {
                let a = self.expression(x)?;
                if a.sort == Sort::Nat {
                    return Err(Error::Invalid("value requires a finite index"));
                }
                (format!("(Fin.val {})", a.lean), Sort::Nat, a.value)
            }
            Expr::Lit(n) => (
                format!("({n} : Nat)"),
                Sort::Nat,
                Row::constant((*n).into()),
            ),
            Expr::Add(x, y) => {
                let a = self.natural(x)?;
                let b = self.natural(y)?;
                (
                    format!("({} + {})", a.lean, b.lean),
                    Sort::Nat,
                    a.value.add(&b.value)?,
                )
            }
            Expr::Scale(k, x) => {
                let a = self.natural(x)?;
                (
                    format!("({k} * {})", a.lean),
                    Sort::Nat,
                    a.value.scale((*k).into())?,
                )
            }
        };
        let result = Value { lean, sort, value };
        if let Some(pool) = &mut self.witnesses {
            pool.observe(e, &result);
        }
        Ok(result)
    }

    fn natural(&mut self, e: &Expr) -> Result<Value, Error> {
        let a = self.expression(e)?;
        if a.sort != Sort::Nat {
            return Err(Error::Invalid("expected a natural number"));
        }
        Ok(a)
    }

    fn require(&mut self, row: Row) -> Result<(), Error> {
        for branch in &mut self.branches {
            self.meter.charge()?;
            branch.push(row.clone());
        }
        Ok(())
    }

    fn equality(&mut self, delta: Row, positive: bool) -> Result<(), Error> {
        let neg = delta.clone().scale(-1)?;
        if positive {
            self.require(delta)?;
            self.require(neg)
        } else {
            // A strict inequality in one of the two directions.
            let mut others = Vec::new();
            for branch in &mut self.branches {
                for _ in 0..=branch.len() {
                    self.meter.charge()?;
                }
                let mut other = branch.clone();
                branch.push(delta.clone().add(&Row::constant(-1))?);
                other.push(neg.clone().add(&Row::constant(-1))?);
                others.push(other);
            }
            self.branches.extend(others);
            Ok(())
        }
    }

    fn proposition(&mut self, p: &Proposition, positive: bool) -> Result<String, Error> {
        use Proposition::*;
        self.node()?;
        match p {
            ExistsNat(_) => Err(Error::Invalid(
                "only leading existential goals are supported",
            )),
            Not(p) => Ok(format!("(¬ {})", self.proposition(p, !positive)?)),
            Eq(x, y) => {
                let a = self.expression(x)?;
                let b = self.expression(y)?;
                if a.sort != b.sort {
                    return Err(Error::Invalid("equality requires equal sorts"));
                }
                self.ext |= a.sort != Sort::Nat;
                self.equality(a.value.sub(&b.value)?, positive)?;
                Ok(format!("({} = {})", a.lean, b.lean))
            }
            Odd(x) => {
                let a = self.natural(x)?;
                self.parity = true;
                let half = Row::argument(self.variables);
                self.variables += 1;
                self.require(half.clone())?;
                let remainder = Row::constant(i128::from(positive));
                self.equality(a.value.sub(&half.scale(2)?)?.sub(&remainder)?, true)?;
                Ok(format!("(∃ k : Nat, {} = 2*k+1)", a.lean))
            }
            Le(x, y) | Lt(x, y) => {
                let a = self.natural(x)?;
                let b = self.natural(y)?;
                let strict = matches!(p, Lt(..));
                let symbol = if strict { "<" } else { "≤" };
                let gap = if positive {
                    b.value.sub(&a.value)?
                } else {
                    a.value.sub(&b.value)?
                };
                self.require(gap.add(&Row::constant(-i128::from(strict == positive)))?)?;
                Ok(format!("({} {symbol} {})", a.lean, b.lean))
            }
        }
    }
}

const PARITY: &str = "  have parity (n : Nat) : (∃ k : Nat, n = 2*k+1) ↔ n%2 = 1 := by
    constructor
    · rintro ⟨k,h⟩; omega
    · intro h; exact ⟨n/2,by omega⟩\n";

/// Attempt a proof by contradiction in each branch of integer linear
/// arithmetic. Leading existential goals use scoped natural witnesses,
/// including pairwise sums, under the same shared arithmetic budget.
/// Replay works on the original dependent proposition.
pub fn discover(s: &Statement) -> Result<Candidate, Error> {
    let first = s
        .binders
        .iter()
        .filter(|b| !matches!(b, Binder::Assume(_)))
        .count();
    let mut c = Context {
        variables: first,
        branches: vec![vec![]],
        ..Context::default()
    };
    // Reserve the existential columns before any auxiliary variables are
    // allocated. They are not in scope until after the last hypothesis.
    let mut body = &s.conclusion;
    while let Proposition::ExistsNat(p) = body {
        c.node()?;
        c.variables += 1;
        body = p;
    }
    let count = c.variables - first;
    if count > 0 {
        c.witnesses = Some(witness::Pool::new(first));
    }
    let mut proposition = String::new();
    for b in &s.binders {
        c.node()?;
        let i = c.data.len();
        let sort = match b {
            Binder::Nat => {
                proposition.push_str(&format!("∀ x{i} : Nat, "));
                Sort::Nat
            }
            Binder::Fin(n) => {
                if c.data.get(*n) != Some(&Sort::Nat) {
                    return Err(Error::Invalid("invalid index bound"));
                }
                proposition.push_str(&format!("∀ x{i} : Fin x{n}, "));
                c.require(
                    Row::argument(*n)
                        .sub(&Row::argument(i))?
                        .add(&Row::constant(-1))?,
                )?;
                Sort::Fin(*n)
            }
            Binder::Assume(p) => {
                proposition.push_str(&format!("{} → ", c.proposition(p, true)?));
                continue;
            }
        };
        c.require(Row::argument(i))?;
        if let Some(pool) = &mut c.witnesses {
            pool.argument(i, sort);
        }
        c.data.push(sort);
    }
    for i in first..first + count {
        proposition.push_str(&format!("(∃ x{i} : Nat, "));
        c.data.push(Sort::Nat);
    }
    proposition.push_str(&c.proposition(body, false)?);
    proposition.push_str(&")".repeat(count));
    let mut proof = String::from("by\n");
    if let Some(pool) = c.witnesses.take() {
        proof.push_str(&pool.prove(s, count, &c.branches, c.variables, &mut c.meter)?);
    } else {
        for branch in c.branches {
            linear::contradiction(branch, c.variables, &mut c.meter)?;
        }
        if !s.binders.is_empty() {
            proof.push_str("  intros\n");
        }
    }
    let mut rules = Vec::new();
    if c.ext {
        rules.push("Fin.ext_iff");
    }
    if c.rev {
        rules.push("Fin.val_rev");
    }
    if c.parity {
        proof.push_str(PARITY);
        rules.push("parity");
    }
    if !rules.is_empty() {
        proof.push_str(&format!("  simp only [{}] at * <;> ", rules.join(", ")));
    } else {
        proof.push_str("  ");
    }
    proof.push_str("omega");
    Ok(Candidate { proposition, proof })
}
