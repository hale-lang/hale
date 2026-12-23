//! A candidate witness is a natural expression over the outer telescope.
//! Substitute into the negated body in every arithmetic branch. A failed
//! choice contributes no facts to subsequent attempts.
use super::{linear, Binder, Error, Expr, Meter, Row, Sort, Statement, Value, BUDGET};
use std::fmt::Write;

pub(super) struct Pool {
    first: usize,
    terms: Vec<(Row, String)>,
}

fn scoped(e: &Expr, first: usize) -> bool {
    match e {
        Expr::Lit(_) => true,
        Expr::Arg(i) => *i < first,
        Expr::Rev(x) | Expr::Val(x) | Expr::Scale(_, x) => scoped(x, first),
        Expr::Add(x, y) => scoped(x, first) && scoped(y, first),
    }
}

impl Pool {
    pub(super) fn new(first: usize) -> Self {
        let mut pool = Self {
            first,
            terms: Vec::new(),
        };
        for n in [0, 1] {
            pool.add(Row::constant(n), format!("({n} : Nat)"));
        }
        pool
    }

    fn add(&mut self, row: Row, term: String) {
        if !self.terms.iter().any(|(r, _)| *r == row) {
            self.terms.push((row, term));
        }
    }

    pub(super) fn argument(&mut self, i: usize, sort: Sort) {
        let term = match sort {
            Sort::Nat => format!("x{i}"),
            Sort::Fin(_) => format!("(Fin.val x{i})"),
        };
        self.add(Row::argument(i), term);
    }

    pub(super) fn observe(&mut self, e: &Expr, v: &Value) {
        if let Expr::Scale(k, _) = e {
            self.add(Row::constant((*k).into()), format!("({k} : Nat)"));
        }
        // A zero coefficient may conceal a reference to the very
        // witness being constructed. Check scope on the expression.
        if v.sort == Sort::Nat && scoped(e, self.first) {
            self.add(v.value.clone(), v.lean.clone());
        }
    }

    pub(super) fn prove(
        &self,
        s: &Statement,
        count: usize,
        branches: &[Vec<Row>],
        variables: usize,
        meter: &mut Meter,
    ) -> Result<String, Error> {
        // Single terms first, then unordered pairs (including doubles).
        // A trial costs at least one operation. No larger table is needed.
        let n = self.terms.len();
        let choices: Vec<_> = (0..n)
            .map(|i| (i, None))
            .chain((1..n).flat_map(|i| (i..n).map(move |j| (i, Some(j)))))
            .take(BUDGET + 1)
            .collect();
        // Enumerate simultaneous choices in base choices.len(). Each
        // failed attempt spends from the same meter as elimination.
        let mut attempt = 0;
        loop {
            let mut trial = attempt;
            let mut rows = Vec::new();
            let mut terms = Vec::new();
            for _ in 0..count {
                let (i, j) = choices[trial % choices.len()];
                trial /= choices.len();
                let (mut row, mut term) = self.terms[i].clone();
                if let Some(j) = j {
                    let (other, right) = &self.terms[j];
                    row = row.add(other)?;
                    term = format!("({term} + {right})");
                }
                rows.push(row);
                terms.push(term);
            }
            if trial != 0 {
                return Err(Error::Open);
            }
            meter.charge()?;
            attempt += 1;
            match self.check(&rows, branches, variables, meter) {
                Ok(()) => return Ok(proof(s, terms)),
                Err(Error::Open) => (),
                Err(e) => return Err(e),
            }
        }
    }

    fn check(
        &self,
        rows: &[Row],
        branches: &[Vec<Row>],
        variables: usize,
        meter: &mut Meter,
    ) -> Result<(), Error> {
        for branch in branches {
            let mut substituted = Vec::new();
            for row in branch {
                meter.charge()?;
                substituted.push(row.substitute(self.first, rows)?);
            }
            linear::contradiction(substituted, variables, meter)?;
        }
        Ok(())
    }
}

fn proof(s: &Statement, terms: Vec<String>) -> String {
    let mut proof = String::new();
    if !s.binders.is_empty() {
        proof.push_str("  intro");
        let mut i = 0;
        for (j, b) in s.binders.iter().enumerate() {
            if matches!(b, Binder::Assume(_)) {
                write!(proof, " h{j}").unwrap();
            } else {
                write!(proof, " x{i}").unwrap();
                i += 1;
            }
        }
        proof.push('\n');
    }
    for t in terms {
        writeln!(proof, "  refine ⟨{t}, ?_⟩").unwrap();
    }
    proof
}
