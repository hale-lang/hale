//! Congruence closure of the local homogeneous equations. The model has
//! no global symbols or project proofs. Replay uses only reflexivity and
//! primitive equality elimination, including when proving congruence.
use hale_model::proof::polymorphic::{Binder, Expr, Statement};
use std::{collections::BTreeMap, fmt::Write};

/// Binders, equality nodes and all expression occurrences before sharing.
pub const MAX_NODES: usize = 256;
/// Class member inspections during merging and application visits during
/// saturation. Every round charges the same counter.
pub const MAX_STEPS: usize = 4096;

#[derive(Debug, PartialEq, Eq)]
pub struct Candidate {
    pub levels: Vec<String>,
    pub proposition: String,
    pub proof: String,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Error {
    Invalid(&'static str),
    Limit { configured: usize, consumed: usize },
    Open,
}

// The outer application fixes the result type. Walk inward checking each
// domain without recursively descending into untrusted input.
fn infer(bs: &[Binder], mut e: &Expr) -> Result<Binder, &'static str> {
    let mut expected = None;
    let mut result = None;
    loop {
        let (ty, next) = match e {
            Expr::Var(i) => (*bs.get(*i).ok_or("unknown variable")?, None),
            Expr::App(i, x) => {
                let Some(Binder::Function(a, b)) = bs.get(*i) else {
                    return Err("expected a bound unary function");
                };
                e = x;
                (Binder::Value(*b), Some(Binder::Value(*a)))
            }
        };
        if expected.is_some_and(|t| ty != t) {
            return Err("argument does not have the function's domain type");
        }
        let outer = *result.get_or_insert(ty);
        if next.is_none() {
            return Ok(outer);
        }
        expected = next;
    }
}

/// Check scope and sorts independently of proof search. Sharing a universe
/// does not identify the types introduced by two distinct binders.
pub fn validate(s: &Statement) -> Result<(), &'static str> {
    let mut levels = 0;
    for (i, b) in s.binders.iter().enumerate() {
        let sort = |j| matches!(s.binders[..i].get(j), Some(Binder::Sort(_)));
        match *b {
            Binder::Sort(u) if u == levels => levels += 1,
            Binder::Sort(u) if u < levels => (),
            Binder::Sort(_) => return Err("universe ordinals must follow first-use order"),
            Binder::Value(a) if sort(a) => (),
            Binder::Function(a, b) if sort(a) && sort(b) => (),
            _ => return Err("expected a preceding sort binder"),
        }
    }
    for (a, b) in s.assumptions.iter().chain([&s.conclusion]) {
        if infer(&s.binders, a)? != infer(&s.binders, b)? {
            return Err("equality requires identical types");
        }
    }
    Ok(())
}

fn charge(used: &mut usize, cap: usize) -> Result<(), Error> {
    if *used == cap {
        return Err(Error::Limit {
            configured: cap,
            consumed: *used,
        });
    }
    *used += 1;
    Ok(())
}

/// A term carries a proof of equality to its current representative.
/// Joining classes introduces local proof names to avoid duplicating paths.
struct Term {
    lean: String,
    root: usize,
    size: usize,
    reason: String,
}

#[derive(Default)]
struct Closure {
    terms: Vec<Term>,
    apps: BTreeMap<(usize, usize), usize>,
    proof: String,
    facts: usize,
    nodes: usize,
    steps: usize,
}

fn reverse(a: &str, eq: &str) -> String {
    format!("(Eq.rec (motive := fun z _ => z = {a}) (Eq.refl {a}) {eq})")
}

fn chain(a: &str, first: &str, second: &str) -> String {
    format!("(Eq.rec (motive := fun z _ => {a} = z) {first} {second})")
}

impl Closure {
    fn insert(&mut self, lean: String) -> usize {
        let root = self.terms.len();
        let reason = format!("(Eq.refl {lean})");
        self.terms.push(Term {
            lean,
            root,
            size: 1,
            reason,
        });
        root
    }

    fn intern(&mut self, e: &Expr) -> Result<usize, Error> {
        charge(&mut self.nodes, MAX_NODES)?;
        match e {
            Expr::Var(i) => Ok(*i),
            Expr::App(f, x) => {
                let arg = self.intern(x)?;
                if let Some(id) = self.apps.get(&(*f, arg)) {
                    return Ok(*id);
                }
                let id = self.insert(format!("(x{f} {})", self.terms[arg].lean));
                self.apps.insert((*f, arg), id);
                Ok(id)
            }
        }
    }

    fn equation(&mut self, (a, b): &(Expr, Expr)) -> Result<(usize, usize), Error> {
        charge(&mut self.nodes, MAX_NODES)?;
        Ok((self.intern(a)?, self.intern(b)?))
    }

    fn path(&self, a: usize, b: usize) -> String {
        let (x, y) = (&self.terms[a], &self.terms[b]);
        debug_assert_eq!(x.root, y.root);
        if a == b {
            return format!("(Eq.refl {})", x.lean);
        }
        if y.root == b {
            return x.reason.clone();
        }
        let back = reverse(&y.lean, &y.reason);
        if x.root == a {
            back
        } else {
            chain(&x.lean, &x.reason, &back)
        }
    }

    fn fact(&mut self, a: usize, b: usize, reason: &str) -> String {
        let name = format!("p{}", self.facts);
        self.facts += 1;
        writeln!(
            self.proof,
            "  have {name} : {} = {} := {reason}",
            self.terms[a].lean, self.terms[b].lean
        )
        .unwrap();
        name
    }

    fn merge(&mut self, a: usize, b: usize, reason: String) -> Result<bool, Error> {
        let (left, right) = (self.terms[a].root, self.terms[b].root);
        if left == right {
            return Ok(false);
        }
        // Orient the proof from the smaller class to the larger one.
        if self.terms[left].size > self.terms[right].size {
            return self.merge(b, a, reverse(&self.terms[a].lean, &reason));
        }
        let mut edge = reason;
        if a != left {
            edge = chain(&self.terms[left].lean, &self.path(left, a), &edge);
        }
        if b != right {
            edge = chain(&self.terms[left].lean, &edge, &self.path(b, right));
        }
        let link = self.fact(left, right, &edge);
        self.terms[right].size += self.terms[left].size;
        for i in 0..self.terms.len() {
            charge(&mut self.steps, MAX_STEPS)?;
            let term = &self.terms[i];
            if term.root == left {
                let reason = if i == left {
                    link.clone()
                } else {
                    self.fact(i, right, &chain(&term.lean, &term.reason, &link))
                };
                self.terms[i].reason = reason;
                self.terms[i].root = right;
            }
        }
        Ok(true)
    }

    fn solve(&mut self, (lhs, rhs): (usize, usize)) -> Result<(), Error> {
        // Only applications occurring in the statement are needed.
        // Repeat after a merge changes a previously visited signature.
        let apps: Vec<_> = self.apps.iter().map(|(&(f, x), &i)| (f, x, i)).collect();
        while self.terms[lhs].root != self.terms[rhs].root {
            let mut signatures = BTreeMap::new();
            let mut changed = false;
            for &(f, x, a) in &apps {
                charge(&mut self.steps, MAX_STEPS)?;
                let key = (self.terms[f].root, self.terms[x].root);
                let Some((g, y, b)) = signatures.insert(key, (f, x, a)) else {
                    continue;
                };
                if self.terms[a].root == self.terms[b].root {
                    continue;
                }
                let start = &self.terms[a].lean;
                let mut proof = format!("(Eq.refl {start})");
                if x != y {
                    proof = format!(
                        "(Eq.rec (motive := fun z _ => {start} = (x{f} z)) {proof} {})",
                        self.path(x, y)
                    );
                }
                if f != g {
                    proof = format!(
                        "(Eq.rec (motive := fun z _ => {start} = (z {})) {proof} {})",
                        self.terms[y].lean,
                        self.path(f, g)
                    );
                }
                changed |= self.merge(a, b, proof)?;
            }
            if !changed {
                return Err(Error::Open);
            }
        }
        writeln!(self.proof, "  exact {}", self.path(lhs, rhs)).unwrap();
        Ok(())
    }
}

/// Close a single telescope. No fact outside its local premises is read.
pub fn discover(s: &Statement) -> Result<Candidate, Error> {
    validate(s).map_err(Error::Invalid)?;
    let mut c = Closure::default();
    let mut levels = vec![];
    let mut proposition = String::new();
    c.proof.push_str("by\n  intro");
    for (i, b) in s.binders.iter().enumerate() {
        charge(&mut c.nodes, MAX_NODES)?;
        let ty = match *b {
            Binder::Sort(u) => {
                if u == levels.len() {
                    levels.push(format!("u{u}"));
                }
                format!("Sort u{u}")
            }
            Binder::Value(j) => format!("x{j}"),
            Binder::Function(a, b) => format!("x{a} → x{b}"),
        };
        write!(proposition, "∀ x{i} : {ty}, ").unwrap();
        write!(c.proof, " x{i}").unwrap();
        c.insert(format!("x{i}"));
    }
    let mut premises = vec![];
    for (i, eq) in s.assumptions.iter().enumerate() {
        let (a, b) = c.equation(eq)?;
        write!(
            proposition,
            "({} = {}) → ",
            c.terms[a].lean, c.terms[b].lean
        )
        .unwrap();
        write!(c.proof, " h{i}").unwrap();
        premises.push((a, b));
    }
    let (lhs, rhs) = c.equation(&s.conclusion)?;
    write!(
        proposition,
        "({} = {})",
        c.terms[lhs].lean, c.terms[rhs].lean
    )
    .unwrap();
    c.proof.push('\n');
    for (i, (a, b)) in premises.into_iter().enumerate() {
        if c.terms[lhs].root == c.terms[rhs].root {
            break;
        }
        c.merge(a, b, format!("h{i}"))?;
    }
    c.solve((lhs, rhs))?;
    Ok(Candidate {
        levels,
        proposition,
        proof: c.proof,
    })
}
