//! First-order, total constructor equations over signed words and
//! inductive payloads. A rejected equation affects only its callers.
use super::{Compare, Term};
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

// The Guarded group (the fourth cut of the proof seam): the structural
// search's results that name a `Guarded` law, the cursor and result
// inductions, the byte expansion and consumption, and the reader machine.
// Search, fuel and mutation stay in `hale-types`.

/// Evidence for a constructor comparison that needs a word-level
/// condition to show that some of its arms cannot be reached.
#[derive(Debug)]
pub struct Guarded {
    pub slots: Vec<(usize, Sort)>,
    pub left: Value,
    pub right: Value,
    pub names: Vec<usize>,
    pub indicator: Term,
    /// A finite guard domain recovered from the routing of a shifted field.
    pub range: Option<super::bits::Window>,
    pub structure: Comparison,
    /// Word tests discharged by the opt-in offset comparison.
    pub offsets: Vec<Offset>,
    /// Original terms and the checked field or mask projection.
    pub recovery: Option<Recovery>,
}

/// The arguments abstracted by the proof and their original specializations.
#[derive(Debug)]
pub struct Lemma {
    pub params: Vec<(Sort, Value)>,
    pub left: Value,
    pub right: Value,
    pub bits: Vec<BitLaw>,
    pub guarded: Vec<Guarded>,
}

/// A consumer commutes with each builder at the indicated argument.
#[derive(Debug)]
pub struct Transport {
    pub producer: usize,
    pub consumer: usize,
    pub helpers: Vec<(usize, usize)>,
    pub lemma: Lemma,
}

/// Induction on a producer whose recursive cases can be checked in
/// stages, each over an arbitrary suffix and its observed result.
#[derive(Debug)]
pub struct Staged {
    pub left: Value,
    pub right: Value,
    pub intermediate: Sort,
    pub lemmas: Vec<Lemma>,
    pub arms: Vec<StagedArm>,
}

#[derive(Debug)]
pub struct StagedArm {
    /// The recursive child and the consumer applied to the suffix slot.
    pub continuation: Option<(usize, Value)>,
    pub steps: Vec<Stage>,
}

#[derive(Debug)]
pub struct Stage {
    /// Actual constructor slots for a shared continuation lemma.
    /// The original arm passes its fields in declaration order.
    pub arguments: Option<Vec<usize>>,
    /// Actual suffixes supplied to this general step, starting with the
    /// induction hypothesis. A terminal step does not need a suffix.
    pub actual: Option<[Value; 2]>,
    pub lemma: usize,
}

/// One exhaustive pattern for a comparison without recursive assumptions.
/// The field slots follow the unchanged parameters of the caller.
#[derive(Debug)]
pub struct Inspection {
    pub input: Value,
    pub fields: Vec<Sort>,
    pub paths: [Vec<Conversion>; 2],
    pub guard: Option<Guarded>,
}

/// A checked equality along one side of a reader comparison.
#[derive(Debug)]
pub enum Conversion {
    /// Apply the separately checked reader equation to the actual operands.
    Reader { context: Value, args: Vec<Value> },
    /// Definitional reduction, possibly over an arbitrary unread suffix.
    Reduce {
        left: Value,
        right: Value,
        suffix: Option<(Sort, Value)>,
    },
    /// Congruence over all occurrences of one proved word equality.
    /// The hole is the first slot after the case fields.
    Word {
        context: Value,
        equation: Box<Guarded>,
    },
}

/// One constructor pattern in a complete recursive case split.
/// Only the final case can assume the equation on a strict tail.
#[derive(Debug)]
pub struct Prefix {
    pub input: Value,
    pub fields: Vec<Sort>,
    pub tail: Option<usize>,
    pub laws: Vec<BitLaw>,
    pub guard: Option<Box<Guarded>>,
}

/// For h(p(x), y) and k(q(x), y), prove h(z, y) = k(m(z), y)
/// for every z and m(p(x)) = q(x) for every x.
#[derive(Debug)]
pub struct Composition {
    pub producer: usize,
    pub consumer: usize,
    pub intermediate: usize,
    pub reference_producer: usize,
    pub reference_consumer: usize,
    pub outer: Lemma,
    pub inner: Lemma,
}

#[derive(Debug)]
pub struct Case {
    pub prefix: usize,
    pub steps: usize,
    pub child: Option<usize>,
    pub bits: Vec<BitLaw>,
    pub closed: bool,
    pub prefix_rule: Option<(usize, Lemma)>,
}

#[derive(Debug)]
pub struct CursorProof {
    pub family: usize,
    pub spine: usize,
    pub empty: usize,
    pub link: usize,
    pub tail: usize,
    pub reader: usize,
    pub cursor: Value,
    pub observers: Vec<(usize, Lemma)>,
    pub cases: Vec<Case>,
}

#[derive(Debug)]
pub struct ResultState {
    pub parameters: Vec<Sort>,
    pub result: Value,
    pub equality: Option<Guarded>,
    pub witnesses: Vec<Value>,
}

#[derive(Debug)]
pub struct FoldResults {
    pub cell: ByteOutput,
    pub steps: [Value; 2],
    pub states: Vec<ResultState>,
}

#[derive(Debug)]
pub struct Segment {
    /// In construction order, from suffix to head.
    pub heads: Vec<Value>,
    /// None for a leaf, otherwise the registers passed with the child.
    pub next: Option<Vec<Value>>,
}

#[derive(Debug)]
pub struct Expansion {
    pub member: usize,
    pub worker: usize,
    pub output: usize,
    pub cell: ByteOutput,
    pub initial: Vec<i64>,
    pub fixed: Vec<bool>,
    pub prefix: Vec<Value>,
    pub arms: Vec<Segment>,
    pub suffix: usize,
    pub stride: usize,
    pub bytes: bool,
}


impl Expansion {
    pub fn overhead(&self) -> usize {
        self.prefix.len() + self.suffix
    }

}

#[derive(Debug)]
pub enum Step {
    Test(Compare, [Value; 2], Box<Step>, Box<Step>),
    // A call without an output node passes the complete result on.
    Return {
        call: Option<Vec<Value>>,
        output: Option<(usize, Vec<Option<Value>>)>,
    },
}

#[derive(Debug)]
pub struct Machine {
    pub worker: usize,
    /// Number of forwarded words before the contiguous block of literals.
    pub control: usize,
    /// Nonconstant selectors and the literal successors to check at replay.
    pub choices: Vec<(Value, Vec<i64>)>,
    /// Total caller-supplied words, in their original order.
    pub forwarded: usize,
    /// Disjoint bit insertions discovered in word helpers.
    pub inserts: BTreeSet<(u64, u32)>,
    pub initial: Vec<i64>,
    pub phases: Vec<(i64, Vec<Step>)>,
    pub helpers: BTreeSet<usize>,
    pub shifts: BTreeSet<(u64, u32)>,
}

#[derive(Debug)]
pub struct Consumption {
    pub member: usize,
    pub machine: Machine,
    pub output: usize,
    pub cell: ByteOutput,
    pub stride: usize,
    pub credits: Vec<usize>,
}

// The Derivation group (the fifth cut of the proof seam): a structural proof
// and every auxiliary induction it rests on, with the pure traversals that
// count and classify them. Search stays in `hale-types`.

/// One independently proved universal equation used while reducing
/// constructor cases of an outer structural induction.
#[derive(Debug)]
pub struct FoldStep {
    pub entry: usize,
    pub reference: usize,
    pub left: Value,
    pub right: Value,
    pub proof: Derivation,
}

/// One equality used at a particular application site. The slot
/// following the public parameters is the hole in the context.
#[derive(Debug)]
pub struct Rewrite {
    pub entry: usize,
    pub reference: usize,
    pub context: Value,
    pub args: Vec<Value>,
    pub reverse: bool,
    pub proof: RewriteProof,
}

/// A local induction may quantify a masked argument. Such an equation
/// may be instantiated here but never cached as an unrestricted fact.
#[derive(Debug)]
pub enum RewriteProof {
    Universal(Derivation),
    Restricted {
        lemma: Lemma,
        /// Only these helper equations are universal. The enclosing
        /// induction remains local to the validated call arguments.
        steps: Vec<FoldStep>,
    },
}

/// A structural proof and every auxiliary induction on which it depends.
#[derive(Debug)]
pub enum Derivation {
    Modular(Modular),
    /// Compare the public equations before exposing the constructors of
    /// an arbitrary argument. No induction hypothesis is available.
    Guard(Box<Guarded>),
    Transport(Box<Transport>),
    Supply(Box<Supply>),
    Cursor(Box<CursorProof>),
    Direct(Lemma),
    /// Equality of a single field proves equality of the enclosing
    /// constructors. The slot after the public inputs denotes the field.
    Congruence {
        context: Value,
        hole: Sort,
        lemma: Lemma,
    },
    /// A fresh, exhaustive split inside each constructor case. The
    /// induction hypothesis remains universal over the word parameter.
    Split { lemma: Lemma, slot: usize, value: i64 },
    /// A separately proved equation used while reducing the constructor
    /// cases of a second induction. Neither induction assumes the claim.
    Fold { family: usize, helper: Box<Lemma>, outer: Box<Lemma> },
    /// One or more independently proved universal equations applied inside
    /// the constructor cases of an outer induction.
    FoldSteps {
        steps: Vec<FoldStep>,
        outer: Box<Lemma>,
    },
    /// Every corresponding expression agrees after replacing the
    /// selected callees and applying the induction hypothesis on a child.
    Aligned(Vec<FoldStep>),
    /// A smaller aligned proof after unfolding nonrecursive callees.
    Inline {
        steps: Vec<FoldStep>,
        unfold: Vec<usize>,
    },
    Measure(Measure),
    /// Rewriting through case equations can leave conversion steps
    /// between consecutive equalities. Replay checks those too.
    Rewrite { steps: Vec<Rewrite>, through_cases: bool },
    /// After `at` unconditional substitutions, distribute the consumer
    /// over its conditional first argument. All further substitutions
    /// are unconditional equalities under the original test.
    Dispatch {
        steps: Vec<Rewrite>,
        at: usize,
        call: Box<Value>,
    },
    /// The last frontier used in this replayed equation.
    Closure { round: usize, steps: Vec<Rewrite> },
    Prefixes(Vec<Prefix>),
    /// Exhaustive, nonrecursive prefix cases. A different continuation
    /// must be justified by a separate universal equation.
    Inspect {
        cases: Vec<Inspection>,
        reader: Option<Box<FoldStep>>,
    },
    /// A universal auxiliary equation applied before comparing the
    /// result of each sequence prefix.
    FoldPrefixes {
        family: usize,
        helper: Box<Lemma>,
        split: Option<(usize, i64)>,
        cases: Vec<Prefix>,
    },
    /// Simultaneous equations over the reachable values of a word register.
    Phases(Vec<Lemma>),
    Staged(Staged),
    FoldResults(Box<FoldResults>),
    /// Prove equality on *every* intermediate input, then apply it to
    /// the common producer at the actual arguments of the claim.
    Precompose {
        producer: usize,
        outer: Lemma,
    },
    Compose(Box<Composition>),
}

impl Derivation {
    /// Number of additional structural proofs reconstructed when this
    /// seed is used once. Count every occurrence in a rewritten tree,
    /// including auxiliary equations hidden behind a single application.
    pub fn extra_inductions(&self) -> usize {
        match self {
            Self::Fold { .. } | Self::FoldPrefixes { .. } | Self::Compose(_) => 1,
            Self::Aligned(steps) | Self::Inline { steps, .. } | Self::FoldSteps { steps, .. } => {
                steps
                    .iter()
                    .map(|step| 1 + step.proof.extra_inductions())
                    .sum()
            }
            Self::Inspect { reader, .. } => reader
                .as_ref()
                .map_or(0, |r| 1 + r.proof.extra_inductions()),
            Self::Transport(plan) => plan.helpers.len(),
            // The step summaries, extension and empty-cursor equation
            // precede the induction comparing the two allowances.
            Self::Supply(plan) => plan.summaries.len() + 2,
            Self::Cursor(plan) => plan.observers.len(),
            Self::Phases(lemmas) => lemmas.len(),
            Self::Staged(plan) => plan.lemmas.len(),
            Self::FoldResults(plan) => plan.states.len(),
            Self::Measure(plan) => plan.steps.len(),
            Self::Rewrite { steps, .. }
            | Self::Closure { steps, .. }
            | Self::Dispatch { steps, .. } => {
                steps
                    .iter()
                    .map(|step| match &step.proof {
                        RewriteProof::Universal(p) => 1 + p.extra_inductions(),
                        RewriteProof::Restricted { steps, .. } => {
                            1 + steps
                                .iter()
                                .map(|s| 1 + s.proof.extra_inductions())
                                .sum::<usize>()
                        }
                    })
                    .sum::<usize>()
                    + usize::from(matches!(self, Self::Dispatch { .. }))
            }
            Self::Direct(_)
            | Self::Congruence { .. }
            | Self::Guard(_)
            | Self::Modular(_)
            | Self::Prefixes(_)
            | Self::Split { .. }
            | Self::Precompose { .. } => 0,
        }
    }

    /// Only opt-in inductions and their consumers use these rules.
    pub fn uses_offsets(&self) -> bool {
        let uses = |l: &Lemma| l.guarded.iter().any(|g| !g.offsets.is_empty());
        let prefixes = |cs: &[Prefix]| {
            cs.iter().any(|c| c.guard.as_ref().is_some_and(|g| !g.offsets.is_empty()))
        };
        match self {
            Self::FoldPrefixes { helper, cases, .. } => uses(helper) || prefixes(cases),
            Self::Prefixes(cs) => prefixes(cs),
            Self::Inspect { cases, reader } => {
                reader.as_ref().is_some_and(|r| r.proof.uses_offsets())
                    || cases
                        .iter()
                        .any(|c| c.guard.as_ref().is_some_and(|g| !g.offsets.is_empty()))
            }
            Self::Cursor(p) => p.observers.iter().any(|(_, l)| uses(l)),
            Self::Guard(g) => !g.offsets.is_empty(),
            Self::FoldResults(p) => p
                .states
                .iter()
                .filter_map(|s| s.equality.as_ref())
                .any(|g| !g.offsets.is_empty()),
            Self::Direct(l) | Self::Congruence { lemma: l, .. } | Self::Split { lemma: l, .. } => {
                uses(l)
            }
            Self::Fold { helper, outer, .. } => uses(helper) || uses(outer),
            Self::Aligned(steps) | Self::Inline { steps, .. } => {
                steps.iter().any(|s| s.proof.uses_offsets())
            }
            Self::FoldSteps { steps, outer } => {
                uses(outer) || steps.iter().any(|s| s.proof.uses_offsets())
            }
            Self::Rewrite { steps, .. }
            | Self::Closure { steps, .. }
            | Self::Dispatch { steps, .. } => steps.iter().any(|s| match &s.proof {
                RewriteProof::Universal(p) => p.uses_offsets(),
                RewriteProof::Restricted { lemma, steps } => {
                    uses(lemma) || steps.iter().any(|s| s.proof.uses_offsets())
                }
            }),
            _ => false,
        }
    }

    pub fn uses_bits(&self) -> bool {
        let uses = |l: &Lemma| !l.bits.is_empty() || !l.guarded.is_empty();
        let prefixes = |cs: &[Prefix]| {
            cs.iter().any(|c| c.guard.is_some() || !c.laws.is_empty())
        };
        match self {
            Self::Modular(m) => m.terminal.is_some(),
            Self::Cursor(p) => {
                p.observers.iter().any(|(_, l)| uses(l))
                    || p.cases.iter().any(|c| !c.bits.is_empty())
            }
            Self::Transport(_) | Self::Supply(_) => false,
            Self::Inspect { cases, reader } => {
                reader.as_ref().is_some_and(|r| r.proof.uses_bits())
                    || cases.iter().any(|c| c.guard.is_some())
            }
            Self::Guard(_) => true,
            Self::Fold { helper, outer, .. } => uses(helper) || uses(outer),
            Self::Aligned(steps) | Self::Inline { steps, .. } => {
                steps.iter().any(|s| s.proof.uses_bits())
            }
            Self::FoldSteps { steps, outer } => {
                uses(outer) || steps.iter().any(|s| s.proof.uses_bits())
            }
            Self::Direct(l)
            | Self::Congruence { lemma: l, .. }
            | Self::Split { lemma: l, .. }
            | Self::Precompose { outer: l, .. } => uses(l),
            Self::Measure(m) => !m.laws.is_empty(),
            Self::Rewrite { steps, .. }
            | Self::Closure { steps, .. }
            | Self::Dispatch { steps, .. } => steps.iter().any(|s| match &s.proof {
                RewriteProof::Universal(p) => p.uses_bits(),
                RewriteProof::Restricted { lemma, steps } => {
                    uses(lemma) || steps.iter().any(|s| s.proof.uses_bits())
                }
            }),
            Self::Compose(c) => uses(&c.outer) || uses(&c.inner),
            Self::FoldPrefixes { helper, cases, .. } => uses(helper) || prefixes(cases),
            Self::Prefixes(cs) => prefixes(cs),
            Self::Phases(lemmas) => lemmas.iter().any(uses),
            Self::Staged(p) => p.lemmas.iter().any(uses),
            Self::FoldResults(p) => p.states.iter().any(|s| s.equality.is_some()),
        }
    }
}
