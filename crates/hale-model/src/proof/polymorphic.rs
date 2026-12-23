//! Homogeneous equalities over independently quantified sorts. Every
//! occurrence refers to a binder by position, independent of source names.
use std::fmt::{self, Display};

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Statement {
    /// Complete telescope, outermost first. Premises follow all data.
    pub binders: Vec<Binder>,
    pub assumptions: Vec<(Expr, Expr)>,
    pub conclusion: (Expr, Expr),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Binder {
    /// Universe ordinal in first-use order. A level may be shared.
    Sort(usize),
    /// Type introduced by a preceding Sort binder.
    Value(usize),
    /// Domain and codomain refer to preceding Sort binders.
    Function(usize, usize),
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Expr {
    /// Absolute position in the complete telescope.
    Var(usize),
    /// Application of a unary function binder.
    App(usize, Box<Expr>),
}

impl Display for Expr {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut e = self;
        let mut nested = 0;
        while let Self::App(i, arg) = e {
            write!(f, "x{i}(")?;
            nested += 1;
            e = arg;
        }
        if let Self::Var(i) = e {
            write!(f, "x{i}")?;
        }
        for _ in 0..nested {
            f.write_str(")")?;
        }
        Ok(())
    }
}

impl Display for Statement {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if !self.binders.is_empty() {
            f.write_str("forall(")?;
            for (i, b) in self.binders.iter().enumerate() {
                write!(f, "x{i}: ")?;
                match b {
                    Binder::Sort(u) => write!(f, "Sort<u{u}>, ")?,
                    Binder::Value(a) => write!(f, "x{a}, ")?,
                    Binder::Function(a, b) => write!(f, "fn(x{a}) -> x{b}, ")?,
                }
            }
        }
        for (a, b) in &self.assumptions {
            write!(f, "implies({a} == {b}, ")?;
        }
        write!(f, "{} == {}", self.conclusion.0, self.conclusion.1)?;
        for _ in &self.assumptions {
            f.write_str(")")?;
        }
        if !self.binders.is_empty() {
            f.write_str(")")?;
        }
        Ok(())
    }
}
