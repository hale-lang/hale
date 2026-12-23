//! Typed, first-order projections of selected laws over an ApplicationModel.
//! A table belongs to one model and one selection, like ClaimIrTable. The
//! producer supplies lossless, model-qualified symbol, sort and origin keys.
//! Statements are requirements. Only independently established rows may be
//! used as facts. The model never caches proof search or a verdict.
use std::collections::BTreeMap;

/// Stable source identity, not a proposition key or proof label.
pub type Table = BTreeMap<String, Statement>;

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Statement {
    /// Data binders, outermost first. An application retains its result
    /// sort even for constants, abstract domains and opaque operations.
    pub binders: Vec<String>,
    /// Premises in introduction order, scoped to this statement.
    pub assumptions: Vec<Term>,
    pub conclusion: Term,
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Term {
    /// A scoped data binder, never a global name or local proof.
    Var(usize),
    App {
        sort: String,
        symbol: String,
        args: Vec<Term>,
    },
}

impl Term {
    /// Homogeneous equality. The shared checker verifies the operand sorts.
    pub fn eq(lhs: Term, rhs: Term) -> Self {
        Self::App {
            sort: "Prop".into(),
            symbol: "=".into(),
            args: vec![lhs, rhs],
        }
    }

    pub fn equality(&self) -> Option<(&Term, &Term)> {
        if let Self::App { sort, symbol, args } = self {
            if let [a, b] = args.as_slice() {
                if sort == "Prop" && symbol == "=" {
                    return Some((a, b));
                }
            }
        }
        None
    }
}

/// A proof leaf either uses a local assumption or supplies every
/// argument and local hypothesis required by an earlier fact.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Source {
    Local(usize),
    Fact {
        id: String,
        arguments: Vec<Term>,
        hypotheses: Vec<usize>,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Link {
    pub source: Source,
    pub reverse: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Rule {
    /// Instantiate a checked statement and discharge each premise.
    Apply {
        fact: String,
        arguments: Vec<Term>,
        premises: Vec<Source>,
    },
    /// Follow oriented homogeneous equalities. With an argument index,
    /// lift a single equality into that position of a common application.
    Equality {
        path: Vec<Link>,
        argument: Option<usize>,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Fact {
    /// Zero is reserved for independently checked seeds.
    pub round: usize,
    pub rule: Option<Rule>,
}
