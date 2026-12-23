//! Exact sizes and finite positions used in proof obligations.
//! No finite machine representation of a size is assumed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Statement {
    /// Outer to inner, including hypotheses at their original positions.
    pub binders: Vec<Binder>,
    /// What follows from precisely those binders.
    pub conclusion: Proposition,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Binder {
    Nat,
    /// An index into a preceding natural argument, by data position.
    Fin(usize),
    /// An implication. A hypothesis never occupies a data position.
    Assume(Proposition),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Expr {
    /// Zero-based position counting Nat and Fin binders only.
    Arg(usize),
    /// Finite reversal keeps its original index type.
    Rev(Box<Self>),
    /// Project a finite position to its natural value.
    Val(Box<Self>),
    /// A natural literal. Variables and computed values remain unbounded.
    Lit(u64),
    Add(Box<Self>, Box<Self>),
    Scale(u64, Box<Self>),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Proposition {
    Eq(Expr, Expr),
    Le(Expr, Expr),
    Lt(Expr, Expr),
    Odd(Expr),
    Not(Box<Self>),
}
