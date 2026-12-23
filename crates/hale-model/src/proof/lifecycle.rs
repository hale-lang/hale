//! Straight-line lifecycle observations keyed by the resolved hook.
//! Each step describes an occurrence conditional on control reaching it.
//! Barriers preserve ordering without certifying unsupported execution.
use crate::{Call, LocusDeclId};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Trace {
    pub owner: LocusDeclId,
    pub steps: Vec<Step>,
}

/// A local denotes a fresh immutable binding in this trace only.
/// Record fields retain source evaluation order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Value {
    Local(u32),
    Int(i64),
    Record {
        name: String,
        fields: Vec<(String, Value)>,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reply {
    Bind(u32),
    /// The source ignores the result. There is no transport observation.
    Discard,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Barrier {
    Assertion,
    Write(Vec<String>),
    Mutable,
    Alias,
    Unresolved,
    Unsupported,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Step {
    Bind {
        slot: u32,
        value: Value,
    },
    /// A copy of the exact resolved call row. The receiver is relative
    /// to this hook's self. A fallback retains the failure continuation.
    Invoke {
        call: Call,
        receiver: Vec<String>,
        args: Vec<Value>,
        reply: Reply,
        fallback: Option<Value>,
    },
    /// A direct write of the prior word plus the indicated literal.
    /// The consumer separately checks disjointness from observed state.
    Increment {
        path: Vec<String>,
        by: i64,
    },
    Barrier(Barrier),
}
