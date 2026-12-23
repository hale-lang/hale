//! Source-independent logic of signed, wrapping 64-bit words.
//! A specification uses names. A closed verification condition uses only
//! positional inputs. Control choices and clauses use the same predicates.
use std::fmt::{self, Display};

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Reference {
    Current(String),
    Old(String),
    /// Inline list and whether to read the pre-state.
    Count(String, bool),
    /// Inline list, pre-state flag, signed index and fallback value.
    Element(String, bool, i64, i64),
    /// A field of the successful record reply, selected by name.
    Reply(String),
    Result,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Word<V> {
    Lit(i64),
    Arg(V),
    Neg(Box<Self>),
    Add(Box<Self>, Box<Self>),
    Sub(Box<Self>, Box<Self>),
    Mul(Box<Self>, Box<Self>),
    BitAnd(Box<Self>, Box<Self>),
    BitOr(Box<Self>, Box<Self>),
    BitXor(Box<Self>, Box<Self>),
    BitNot(Box<Self>),
    /// Logical left shift by a checked count in 0 through 63.
    Shl(Box<Self>, u8),
    /// Logical right shift by a checked count in 0 through 63.
    Shr(Box<Self>, u8),
    /// Count, invariant increment and initial accumulator of a finite recurrence.
    Repeat(Box<Self>, Box<Self>, Box<Self>),
    If(Box<Condition<V>>, Box<Self>, Box<Self>),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Compare {
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
}

impl Compare {
    pub fn symbol(self) -> &'static str {
        match self {
            Self::Eq => "==",
            Self::Ne => "!=",
            Self::Lt => "<",
            Self::Le => "<=",
            Self::Gt => ">",
            Self::Ge => ">=",
        }
    }

    pub fn holds(self, a: i64, b: i64) -> bool {
        match self {
            Self::Eq => a == b,
            Self::Ne => a != b,
            Self::Lt => a < b,
            Self::Le => a <= b,
            Self::Gt => a > b,
            Self::Ge => a >= b,
        }
    }

    pub fn negate(self) -> Self {
        match self {
            Self::Eq => Self::Ne,
            Self::Ne => Self::Eq,
            Self::Lt => Self::Ge,
            Self::Le => Self::Gt,
            Self::Gt => Self::Le,
            Self::Ge => Self::Lt,
        }
    }

    pub fn reverse(self) -> Self {
        match self {
            Self::Lt => Self::Gt,
            Self::Le => Self::Ge,
            Self::Gt => Self::Lt,
            Self::Ge => Self::Le,
            x => x,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Condition<V> {
    Bool(bool),
    Compare(Compare, Word<V>, Word<V>),
    Not(Box<Self>),
    And(Box<Self>, Box<Self>),
    Or(Box<Self>, Box<Self>),
    Implies(Box<Self>, Box<Self>),
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Formula {
    /// Outer universal binders, not including implicit function parameters.
    pub binders: Vec<String>,
    /// The body of the quantified formula, over declaration-local names.
    pub body: Condition<Reference>,
}

impl<V> Word<V> {
    pub fn nodes(&self) -> usize {
        1 + match self {
            Self::Arg(_) | Self::Lit(_) => 0,
            Self::Neg(x) | Self::BitNot(x) => x.nodes(),
            Self::Shl(x, _) | Self::Shr(x, _) => x.nodes() + 1,
            Self::BitAnd(x, y) | Self::BitOr(x, y) | Self::BitXor(x, y) => x.nodes() + y.nodes(),
            Self::Add(x, y) | Self::Sub(x, y) | Self::Mul(x, y) => x.nodes() + y.nodes(),
            Self::Repeat(n, x, s) => n.nodes() + x.nodes() + s.nodes(),
            Self::If(p, x, y) => p.nodes() + x.nodes() + y.nodes(),
        }
    }
    pub fn bind<W, E>(&self, f: &mut impl FnMut(&V) -> Result<Word<W>, E>) -> Result<Word<W>, E> {
        Ok(match self {
            Self::Arg(v) => return f(v),
            Self::Lit(n) => Word::Lit(*n),
            Self::Neg(x) => Word::Neg(x.bind(f)?.into()),
            Self::BitNot(x) => Word::BitNot(x.bind(f)?.into()),
            Self::Shl(x, k) => Word::Shl(x.bind(f)?.into(), *k),
            Self::Shr(x, k) => Word::Shr(x.bind(f)?.into(), *k),
            Self::BitAnd(x, y) => Word::BitAnd(x.bind(f)?.into(), y.bind(f)?.into()),
            Self::BitOr(x, y) => Word::BitOr(x.bind(f)?.into(), y.bind(f)?.into()),
            Self::BitXor(x, y) => Word::BitXor(x.bind(f)?.into(), y.bind(f)?.into()),
            Self::Add(x, y) => Word::Add(x.bind(f)?.into(), y.bind(f)?.into()),
            Self::Sub(x, y) => Word::Sub(x.bind(f)?.into(), y.bind(f)?.into()),
            Self::Repeat(x, y, s) => {
                Word::Repeat(x.bind(f)?.into(), y.bind(f)?.into(), s.bind(f)?.into())
            }
            Self::Mul(x, y) => Word::Mul(x.bind(f)?.into(), y.bind(f)?.into()),
            Self::If(p, x, y) => Word::If(p.bind(f)?.into(), x.bind(f)?.into(), y.bind(f)?.into()),
        })
    }

    pub fn eval(&self, get: &impl Fn(&V) -> i64) -> i64 {
        match self {
            Self::Arg(v) => get(v),
            Self::Lit(n) => *n,
            Self::Neg(x) => x.eval(get).wrapping_neg(),
            Self::BitNot(x) => !x.eval(get),
            Self::Shl(x, k) => x.eval(get).checked_shl(*k as u32).unwrap_or(0),
            Self::Shr(x, k) => (x.eval(get) as u64).checked_shr(*k as u32).unwrap_or(0) as i64,
            Self::BitAnd(x, y) => x.eval(get) & y.eval(get),
            Self::BitOr(x, y) => x.eval(get) | y.eval(get),
            Self::BitXor(x, y) => x.eval(get) ^ y.eval(get),
            Self::Add(x, y) => x.eval(get).wrapping_add(y.eval(get)),
            Self::Sub(x, y) => x.eval(get).wrapping_sub(y.eval(get)),
            Self::Repeat(x, y, s) => s
                .eval(get)
                .wrapping_add(x.eval(get).max(0).wrapping_mul(y.eval(get))),
            Self::Mul(x, y) => x.eval(get).wrapping_mul(y.eval(get)),
            Self::If(p, x, y) => {
                if p.eval(get) {
                    x.eval(get)
                } else {
                    y.eval(get)
                }
            }
        }
    }
}

impl<V> Condition<V> {
    pub fn nodes(&self) -> usize {
        1 + match self {
            Self::Bool(_) => 0,
            Self::Compare(_, x, y) => x.nodes() + y.nodes(),
            Self::Not(x) => x.nodes(),
            Self::And(x, y) | Self::Or(x, y) | Self::Implies(x, y) => x.nodes() + y.nodes(),
        }
    }
    pub fn bind<W, E>(
        &self,
        f: &mut impl FnMut(&V) -> Result<Word<W>, E>,
    ) -> Result<Condition<W>, E> {
        Ok(match self {
            Self::Bool(b) => Condition::Bool(*b),
            Self::Compare(op, x, y) => Condition::Compare(*op, x.bind(f)?, y.bind(f)?),
            Self::Not(x) => Condition::Not(x.bind(f)?.into()),
            Self::And(x, y) => Condition::And(x.bind(f)?.into(), y.bind(f)?.into()),
            Self::Or(x, y) => Condition::Or(x.bind(f)?.into(), y.bind(f)?.into()),
            Self::Implies(x, y) => Condition::Implies(x.bind(f)?.into(), y.bind(f)?.into()),
        })
    }

    pub fn eval(&self, get: &impl Fn(&V) -> i64) -> bool {
        match self {
            Self::Bool(b) => *b,
            Self::Compare(op, x, y) => op.holds(x.eval(get), y.eval(get)),
            Self::Not(x) => !x.eval(get),
            Self::And(x, y) => x.eval(get) && y.eval(get),
            Self::Or(x, y) => x.eval(get) || y.eval(get),
            Self::Implies(x, y) => !x.eval(get) || y.eval(get),
        }
    }
}

impl Display for Reference {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Current(name) => write!(f, "{name}"),
            Self::Old(name) => write!(f, "old({name})"),
            Self::Count(name, false) => write!(f, "{name}.count()"),
            Self::Count(name, true) => write!(f, "old({name}.count())"),
            Self::Element(name, false, i, k) => write!(f, "({name}.at({i}) or {k})"),
            Self::Element(name, true, i, k) => write!(f, "old({name}.at({i}) or {k})"),
            Self::Reply(field) => write!(f, "result.{field}"),
            Self::Result => write!(f, "result"),
        }
    }
}

impl<V: Display> Display for Word<V> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Lit(n) => write!(f, "{n}"),
            Self::Arg(x) => write!(f, "{x}"),
            Self::Neg(x) => write!(f, "(-{x})"),
            Self::BitNot(x) => write!(f, "(~{x})"),
            Self::Shl(x, k) => write!(f, "({x} << {k})"),
            Self::Shr(x, k) => write!(f, "({x} >> {k})"),
            Self::BitAnd(x, y) => write!(f, "({x} & {y})"),
            Self::BitOr(x, y) => write!(f, "({x} | {y})"),
            Self::BitXor(x, y) => write!(f, "({x} ^ {y})"),
            Self::Add(x, y) => write!(f, "({x} + {y})"),
            Self::Sub(x, y) => write!(f, "({x} - {y})"),
            Self::Repeat(x, y, s) => write!(f, "repeat_add({x}, {y}, {s})"),
            Self::Mul(x, y) => write!(f, "({x} * {y})"),
            Self::If(p, x, y) => write!(f, "choose({p}, {x}, {y})"),
        }
    }
}

impl<V: Display> Display for Condition<V> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Bool(b) => write!(f, "{b}"),
            Self::Compare(op, x, y) => write!(f, "({x} {} {y})", op.symbol()),
            Self::Not(p) => write!(f, "(!{p})"),
            Self::And(x, y) => write!(f, "({x} && {y})"),
            Self::Or(x, y) => write!(f, "({x} || {y})"),
            Self::Implies(x, y) => write!(f, "implies({x}, {y})"),
        }
    }
}

impl Display for Formula {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for x in &self.binders {
            write!(f, "forall({x}, ")?;
        }
        write!(f, "{}", self.body)?;
        for _ in &self.binders {
            write!(f, ")")?;
        }
        Ok(())
    }
}
