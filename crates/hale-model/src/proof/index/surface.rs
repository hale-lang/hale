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
            // A source comparison can fill the last proposition level.
            // Re-expanding != into !(... == ...) would require one more.
            Self::Not(p) => match p.as_ref() {
                Self::Eq(x, y) => format!("{x} != {y}"),
                _ => format!("!({})", p.surface(next)),
            },
            Self::ExistsNat(_) | Self::Odd(_) => {
                // A binder list consumes one proposition depth in the
                // parser, including an innermost abbreviated odd witness.
                let mut body = self;
                let mut i = next;
                let mut out = String::from("exists(");
                while let Self::ExistsNat(p) = body {
                    out.push_str(&format!("x{i}: Nat, "));
                    body = p;
                    i += 1;
                }
                if let Self::Odd(x) = body {
                    out.push_str(&format!("x{i}: Nat, {x} == ((2 * x{i}) + 1)"));
                } else {
                    out.push_str(&body.surface(i));
                }
                out.push(')');
                out
            }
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
