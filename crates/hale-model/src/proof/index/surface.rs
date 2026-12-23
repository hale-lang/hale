//! Canonical source spelling. Only the typed binder position matters.
use super::index::{Binder, Expr, Proposition, Statement};
use std::fmt::{self, Display};

impl Display for Expr {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Arg(i) => write!(f, "x{i}"),
            Self::Rev(x) => write!(f, "{x}.rev()"),
            Self::Val(x) => write!(f, "{x}.val"),
            Self::Lit(n) => write!(f, "{n}"),
            Self::Add(a, b) => write!(f, "({a} + {b})"),
            Self::Scale(k, x) => write!(f, "({k} * {x})"),
        }
    }
}

impl Proposition {
    pub fn surface(&self, next: usize) -> String {
        match self {
            Self::Eq(x, y) => format!("{x} == {y}"),
            Self::Le(x, y) => format!("{x} <= {y}"),
            Self::Lt(x, y) => format!("{x} < {y}"),
            Self::Not(p) => format!("!({})", p.surface(next)),
            Self::Odd(x) => format!("exists(x{next}: Nat, {x} == ((2 * x{next}) + 1))"),
            Self::ExistsNat(p) => format!("exists(x{next}: Nat, {})", p.surface(next + 1)),
        }
    }
}

impl Display for Statement {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut i = 0;
        let mut open = 0;
        let mut group = false;
        for b in &self.binders {
            match b {
                Binder::Assume(p) => {
                    write!(f, "implies({}, ", p.surface(i))?;
                    open += 1;
                    group = false;
                }
                Binder::Nat | Binder::Fin(_) => {
                    if !group {
                        write!(f, "forall(")?;
                        open += 1;
                        group = true;
                    }
                    if let Binder::Fin(n) = b {
                        write!(f, "x{i}: Fin<x{n}>, ")?;
                    } else {
                        write!(f, "x{i}: Nat, ")?;
                    }
                    i += 1;
                }
            }
        }
        write!(f, "{}{}", self.conclusion.surface(i), ")".repeat(open))
    }
}
