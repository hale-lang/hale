//! First-order, total constructor equations over signed words and
//! inductive payloads. A rejected equation affects only its callers.
use super::Term;
use std::collections::{BTreeMap, BTreeSet};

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

// The measurement family (F.40, the proof seam): what the structural
// search found about an additive observer, as data the Lean emitter reads
// by name. Search stays in `hale-types`; this is its result.

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BitLaw {
    pub inputs: usize,
    pub left: Term,
    pub right: Term,
    /// A universally inverted output bit, or None for word equality.
    pub different_at: Option<u8>,
}

/// Additive change or countdown through a sequence of helper calls.
/// Each helper is proved once for an arbitrary input accumulator.
#[derive(Debug)]
pub struct Measure {
    pub observer: usize,
    pub steps: Vec<Increment>,
    /// For countdowns, a no-wrap bound for every helper in dependency order.
    pub countdown: Option<Countdown>,
    pub laws: Vec<BitLaw>,
}

#[derive(Debug)]
pub struct Countdown {
    pub bounds: Vec<u64>,
    /// If every emitted cell agrees, expose the builder equation too.
    pub repetition: Option<Repetition>,
    /// An optional common projection, with independent route proofs for
    /// the original tests and the final shared-window equality.
    pub factored: Option<(Value, Value)>,
}

/// Full constructors for a homogeneous prefix. In each expression the
/// slot after the function inputs holds the original suffix.
#[derive(Debug)]
pub struct Repetition {
    pub cells: Vec<Value>,
    pub result: Value,
}

#[derive(Debug)]
pub struct Increment {
    pub function: usize,
    pub input: usize,
    /// The observer's remaining arguments expressed in the helper's binders.
    pub parameters: Vec<Value>,
    pub delta: Value,
}

// The structural search's results that need nothing of `Guarded` (the second cut
// of the proof seam): word-level facts, the byte-output cell, and the reduce
// leaves. Search and Lean text stay in `hale-types` and the emitter.

/// An equation instantiated at a test in the original indicator.
#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub enum Offset {
    /// Subtraction is zero exactly when the original operands are equal.
    Zero,
    /// A contiguous low mask on the difference from a literal base.
    Window {
        /// Input ordinal within the indicator.
        slot: usize,
        /// First included word.
        lo: i64,
        /// Low bits retained.
        mask: i64,
        /// Last included word.
        hi: i64,
    },
}

/// Unconditional equations over the compacted word inputs of a Guarded law.
#[derive(Debug)]
pub enum WordFact {
    Equal(Term, Term),
    Reordered(Term, Term),
    /// A power-of-two scale is a left shift, including at wrap.
    Scale(Term, u8),
    /// Disjoint bits and their union.
    Join(Term, Term, Term),
    /// A submask and its complement within the third operand.
    Complement(Term, Term, Term),
}

#[derive(Debug)]
pub struct ResidueLaw {
    pub left: Value,
    pub right: Value,
    pub modulus: i64,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Packing {
    pub sum: Term,
    pub bits: BitLaw,
}

#[derive(Debug)]
pub enum Recovery {
    Mask(Value, Value, Vec<BitLaw>),
    Fields(Value, Value, Vec<Packing>),
}

#[derive(Debug)]
pub enum Comparison {
    Same,
    Impossible,
    Words,
    Left(Box<Self>, Box<Self>),
    Right(Box<Self>, Box<Self>),
    /// Both results inspect the same resolved condition. Check both arms.
    Shared(Box<Self>, Box<Self>),
    /// A changed operand of the same comparison. Replay checks its
    /// signed remainder equality and both outcomes of the test.
    Aligned(Box<ResidueLaw>, Box<Self>, Box<Self>),
    /// Recheck bit identities and cancel the sums in the original tests.
    Balanced(Vec<WordFact>, Box<Self>, Box<Self>),
    /// Result payloads that agree at all 64 bit positions.
    Routed(Box<(Term, Term)>),
    /// Whole-word equality, including routed or permuted addends.
    Sum(Vec<WordFact>),
    Apply(Box<Self>, Box<Self>),
}

impl Comparison {
    /// Whether any step of this comparison rests on an alignment argument.
    pub fn uses_alignment(&self) -> bool {
        match self {
            Self::Aligned(..) | Self::Balanced(..) | Self::Sum(..) => true,
            Self::Left(a, b) | Self::Right(a, b) | Self::Shared(a, b) | Self::Apply(a, b) => {
                a.uses_alignment() || b.uses_alignment()
            }
            Self::Same | Self::Impossible | Self::Words | Self::Routed(..) => false,
        }
    }
}

/// A reversible view of each emitted cell. The terminal itself is
/// returned separately, with any fields it carries. A word must still
/// fit a byte before the caller can publish the result.
#[derive(Debug)]
pub struct ByteOutput {
    pub tag: usize,
    pub tail: usize,
}

/// Derivation of an upper bound for one result. Every call proves
/// the bound on each relevant argument before reusing the callee's law.
#[derive(Debug)]
pub enum Limit {
    Zero,
    Given(usize),
    Either(Box<Self>, Box<Self>),
    Call(usize, Vec<Self>),
    Child(usize, Vec<Self>),
}

/// For each tag, the field carrying a residual sequence and its type.
/// Count only recursive links of the cursor itself, never wrapper nodes.
pub type Spans = BTreeMap<usize, Vec<Option<(usize, usize)>>>;

#[derive(Debug)]
pub struct Supply {
    pub spine: usize,
    pub empty: usize,
    pub link: usize,
    pub tail: usize,
    pub fold: usize,
    pub extension: usize,
    pub original: Value,
    pub extra: Value,
    pub advance: Value,
    pub exposed: Value,
    pub spans: Spans,
    pub summaries: Vec<(usize, Vec<Limit>)>,
    pub step: Limit,
}

#[derive(Debug)]
pub struct ModularCase {
    pub fields: usize,
    pub tail: Option<usize>,
    /// One range proof for each summary on the current constructor.
    pub bounds: Vec<Value>,
    /// Actual recursive arguments, excluding the strict tail.
    pub updates: Vec<Value>,
    /// Component equalities after one use of the induction hypothesis.
    pub components: Vec<(Value, Value)>,
}

#[derive(Debug)]
pub struct Modular {
    pub modulus: i64,
    pub fold: usize,
    pub formula: usize,
    pub seeds: Vec<i64>,
    pub summaries: Vec<usize>,
    pub observe: Option<usize>,
    /// Equality of two observations on arbitrary word components.
    /// A recursive step uses the formula's own observation on both sides.
    pub terminal: Option<(usize, BitLaw)>,
    pub cases: Vec<ModularCase>,
}

#[derive(Debug)]
pub enum MapCount {
    Fixed {
        stride: usize,
        suffix: usize,
    },
    /// The phase at each offset, starting with the actual initializer.
    Aligned {
        phases: Vec<i64>,
    },
}

#[derive(Debug)]
pub struct MapSize {
    pub worker: usize,
    pub input_tails: Vec<Option<usize>>,
    pub output: usize,
    pub output_tails: Vec<Option<usize>>,
    pub count: MapCount,
}

#[derive(Debug)]
pub enum PayloadProof {
    Identity,
    Parse {
        fold: usize,
        advance: usize,
        delay: usize,
        steps: Vec<Value>,
        /// The advance argument that prepends the unmodified input word.
        /// Only present when the first successful payload is empty.
        copied: Option<usize>,
    },
}

#[derive(Debug)]
pub struct Payload {
    pub output: usize,
    pub tag: usize,
    pub field: usize,
    pub tails: Vec<Option<usize>>,
    pub proof: PayloadProof,
}

// Slot zero is the structural input. All other slots are numbered
// by their position in the original signature, including state inputs.
/// Most inputs a structural subject may have: slot zero and up to seven words or
/// states. Shared by the capacity search and the emitter's theorem naming.
pub const MAX_INPUTS: usize = 8;

/// A position in the result type contributing one element to its
/// length, or a terminal constructor carrying no tail. Only linear
/// result families have this sequence interpretation.
#[derive(Debug)]
pub struct Capacity {
    /// A public function whose own traversal establishes the bound.
    /// It can be a member when the reference computes the result in passes.
    pub subject: usize,
    pub limiter: usize,
    /// The public word passed through to the limiting traversal.
    pub budget: usize,
    pub input: usize,
    pub result: usize,
    pub tails: Vec<Option<usize>>,
    /// Direct constructor helpers unfolded in the limiting traversal.
    pub constructors: BTreeSet<usize>,
}

impl Capacity {
    /// A second recursive constructor would lose its tag. Extra fields
    /// would disappear on readback. Keep those families length-only.
    pub fn byte_output(&self, ir: &Program) -> Option<ByteOutput> {
        Self::cell(ir, self.result, &self.tails)
    }


    /// The reversible byte cell of a result family with these tails, if it has one.
    pub fn cell(ir: &Program, result: usize, tails: &[Option<usize>]) -> Option<ByteOutput> {
        let mut cells = tails.iter()
            .enumerate()
            .filter_map(|(i, t)| t.map(|j| (i, j)));
        let (tag, tail) = cells.next()?;
        if cells.next().is_some() || tails.len() < 2 {
            return None;
        }
        let fields = &ir.families.get(result)?.variants.get(tag)?.1;
        match (tail, fields.as_slice()) {
            (0, [Sort::Data(t), Sort::Word]) | (1, [Sort::Word, Sort::Data(t)])
                if *t == result =>
            {
                Some(ByteOutput { tag, tail })
            }
            _ => None,
        }
    }


    /// For each constructor of the family, the field carrying its recursive tail.
    pub fn tails(ir: &Program, result: usize) -> Option<Vec<Option<usize>>> {
        let mut tails = Vec::new();
        for (_, fields) in &ir.families[result].variants {
            let mut more = fields
                .iter()
                .enumerate()
                .filter(|(_, t)| **t == Sort::Data(result))
                .map(|(i, _)| i);
            tails.push(more.next());
            if more.next().is_some() {
                return None;
            }
        }
        Some(tails)
    }

}
