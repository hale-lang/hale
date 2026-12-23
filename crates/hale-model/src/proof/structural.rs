//! First-order, total constructor equations over signed words and
//! inductive payloads. A rejected equation affects only its callers.
use std::collections::BTreeMap;

/// Input, result or pattern-slot type in a checked equation.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Sort {
    Word,
    Data(usize),
}

/// A single-field wrapper with an exhaustive tagged payload.
#[derive(Clone, Debug)]
pub struct Family {
    /// Canonical record type.
    pub record: String,
    /// Canonical field containing the tag and payload.
    pub field: String,
    /// Enumeration declaration supplying the constructors.
    pub tags: String,
    /// Constructor names and field types, in declaration order.
    pub variants: Vec<(String, Vec<Sort>)>,
}

/// Binary word instructions use the scalar IR's wrapping semantics.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Op {
    Add,
    Sub,
    Mul,
    /// Signed remainder with a strictly positive literal divisor.
    Rem,
    BitAnd,
    BitOr,
    BitXor,
    Shl,
    Shr,
}

/// Parameters have the first slots, then the bound payload fields.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Value {
    Slot(usize),
    Lit(i64),
    Binary(Op, Box<Value>, Box<Value>),
    /// Compare two words in source order, then evaluate the selected arm.
    Branch(super::Compare, Box<[Value; 2]>, Box<Value>, Box<Value>),
    Construct(usize, usize, Vec<Value>),
    Apply(usize, Vec<Value>),
}

#[derive(Clone, Debug)]
pub enum Equations {
    Return(Value),
    /// Exactly one arm per constructor of input zero, in tag order.
    Cases(Vec<Value>),
}

#[derive(Clone, Debug)]
pub struct Function {
    /// Canonical name of the resolved free function.
    pub name: String,
    /// Positional argument types.
    pub inputs: Vec<Sort>,
    /// Successful return type.
    pub result: Sort,
    /// Full typed definition, or the exact projection failure.
    pub equations: Result<Equations, super::ProjectionIssue>,
}

/// Source observations of a free entry with pure structural inputs.
/// All values are closed. Apply and Construct use the same indices as
/// the containing program's equations. No assertion is assumed true.
#[derive(Clone, Debug)]
pub struct Command {
    /// Equality operands in statement order. Stop at the first failure.
    pub equalities: Vec<(Value, Value)>,
    /// The argument of the final signed println, reached only on success.
    pub printed: Value,
    /// Validated transitive dependencies, with callees before callers.
    pub order: Vec<usize>,
}

#[derive(Default, Clone, Debug)]
pub struct Program {
    /// Earlier families may occur as fields. A self-reference
    /// denotes a recursive child of the current inductive family.
    pub families: Vec<Family>,
    /// Canonical declaration names mapped to function indices.
    pub symbols: BTreeMap<String, usize>,
    /// Calls index this table even in a partially supported program.
    pub functions: Vec<Function>,
    /// A complete closed entry when every statement is supported.
    pub command: Option<Command>,
}
