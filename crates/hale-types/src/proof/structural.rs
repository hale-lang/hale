//! Discovery of structural refinement lemmas for ordinary recursive data.
mod observation;
pub mod range;
mod traversal;
pub use traversal::Traversal;
mod consumption;
pub use consumption::Consumption;
mod expansion;
pub use expansion::{Expansion, Segment};
pub use reduce::count::{MapCount, MapSize};
pub use reduce::payload::{Payload, PayloadProof};
pub use reduce::reachable::FoldResults;
pub use observation::Observation;
mod project;
pub(super) use project::project;

mod failure;
mod reduce;
pub use reduce::supply;
pub use reduce::spine;
pub use reduce::modular::{Modular, ModularCase};
pub use reduce::cursor;
pub use reduce::concrete::command_succeeds;
mod closure;
use super::{Evidence, Refusal};
use hale_model::{
    proof::structural::{Equations, Op, Program, Sort, Value},
    ApplicationModel, EntityRef, FunctionId, GroupId,
};
use std::collections::BTreeSet;

use hale_model::proof::{Compare, Condition, Term};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BitLaw {
    pub inputs: usize,
    pub left: Term,
    pub right: Term,
    /// A universally inverted output bit, or None for word equality.
    pub different_at: Option<u8>,
}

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
    pub range: Option<crate::proof::bits::Window>,
    pub structure: Comparison,
    /// Word tests discharged by the opt-in offset comparison.
    pub offsets: Vec<Offset>,
    /// Original terms and the checked field or mask projection.
    pub recovery: Option<Recovery>,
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

impl Comparison {
    fn uses_alignment(&self) -> bool {
        match self {
            Self::Aligned(..) | Self::Balanced(..) | Self::Sum(..) => true,
            Self::Left(a, b) | Self::Right(a, b) | Self::Shared(a, b) | Self::Apply(a, b) => {
                a.uses_alignment() || b.uses_alignment()
            }
            Self::Same | Self::Impossible | Self::Words | Self::Routed(..) => false,
        }
    }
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

/// A consumer commutes with each builder at the indicated argument.
#[derive(Debug)]
pub struct Transport {
    pub producer: usize,
    pub consumer: usize,
    pub helpers: Vec<(usize, usize)>,
    pub lemma: Lemma,
}

/// A structural proof and every auxiliary induction on which it depends.
#[derive(Debug)]
pub enum Derivation {
    Modular(Modular),
    /// Compare the public equations before exposing the constructors of
    /// an arbitrary argument. No induction hypothesis is available.
    Guard(Box<Guarded>),
    Transport(Box<Transport>),
    Supply(Box<supply::Supply>),
    Cursor(Box<cursor::CursorProof>),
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
    fn extra_inductions(&self) -> usize {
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

/// Data types needed by these projected definitions, in declaration
/// order. Include fields whose types occur only inside a constructor.
pub fn families(ir: &Program, order: &[usize]) -> BTreeSet<usize> {
    let mut sorts = BTreeSet::new();
    for &i in order {
        let f = &ir.functions[i];
        for t in f.inputs.iter().chain([&f.result]) {
            if let Sort::Data(k) = t {
                sorts.insert(*k);
            }
        }
    }
    // Embedded types may occur only inside a constructor. The
    // projection numbers them before the types that use them.
    for k in (0..ir.families.len()).rev() {
        if sorts.contains(&k) {
            for (_, fields) in &ir.families[k].variants {
                for sort in fields {
                    if let Sort::Data(j) = sort {
                        sorts.insert(*j);
                    }
                }
            }
        }
    }
    sorts
}

#[derive(Debug)]
pub struct Proof<'a> {
    pub program: &'a Program,
    pub family: usize,
    pub group: GroupId,
    pub spec: (FunctionId, usize),
    pub entries: Vec<(FunctionId, usize, Derivation)>,
    pub order: Vec<usize>,
    pub capacity: Option<Capacity>,
    /// When present, the prefix and quota proofs apply in this arm.
    pub quota_case: Option<spine::QuotaCase>,
    /// Outer to inner, each operation keeps a prefix of its selected input.
    pub delivery: Vec<spine::PrefixStep<'a>>,
    pub bytes: Option<range::Plan>,
    /// Additional execution invariants discovered only by opted-in search.
    pub state_guards: Vec<(usize, spine::StateGuard)>,
    pub remainders: Vec<spine::Remainder<'a>>,
    /// The full reader under the declared capacity observation, if any.
    pub observed_reader: Option<spine::ObservedReader>,
    /// An exact size for a writer without an explicit room argument.
    pub expansion: Option<Expansion>,
    /// Output bound inferred from the reader's input consumption.
    pub consumption: Option<Consumption>,
    /// Exact nonterminal count for a fixed expansion or an aligned sequence.
    pub map_size: Option<MapSize>,
    /// Sequence inside a tagged result, including the empty-success case.
    pub payload: Option<Payload>,
    /// Bound by the actual sequence supplied to a chain of passes.
    pub traversal: Option<Traversal<'a>>,
}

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

/// A reversible view of each emitted cell. The terminal itself is
/// returned separately, with any fields it carries. A word must still
/// fit a byte before the caller can publish the result.
#[derive(Debug)]
pub struct ByteOutput {
    pub tag: usize,
    pub tail: usize,
}

// Slot zero is the structural input. All other slots are numbered
// by their position in the original signature, including state inputs.
const MAX_INPUTS: usize = 8;

impl Capacity {
    /// A second recursive constructor would lose its tag. Extra fields
    /// would disappear on readback. Keep those families length-only.
    pub fn byte_output(&self, ir: &Program) -> Option<ByteOutput> {
        Self::cell(ir, self.result, &self.tails)
    }

    fn cell(ir: &Program, result: usize, tails: &[Option<usize>]) -> Option<ByteOutput> {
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

    /// The model, linked binding and importer use the same public slot.
    /// Preserve the original two-input name for a bound on argument one.
    pub fn theorem_at(ordinal: u64, slot: u64) -> Option<String> {
        match slot {
            1 => Some(format!("c_{ordinal}_capacity")),
            k if (2..MAX_INPUTS as u64).contains(&k) => {
                Some(format!("c_{ordinal}_capacity_arg{k}"))
            }
            _ => None,
        }
    }

    pub fn theorem(&self, ordinal: u32) -> String {
        Self::theorem_at(ordinal.into(), self.budget as u64)
            .expect("a discovered capacity has a projected word slot")
    }

    fn discover(ir: &Program, subject: usize, with_state: bool) -> Option<Self> {
        let f = &ir.functions[subject];
        let Sort::Data(result) = f.result else {
            return None;
        };
        // A specification may bound the output of another traversal.
        // The traversal itself need not have any size invariant.
        let (limiter, budget) = match f.equations.as_ref().ok()? {
            Equations::Cases(_) => (subject, 1),
            Equations::Return(Value::Apply(g, args)) => {
                let [_, Value::Slot(slot), ..] = args.as_slice() else {
                    return None;
                };
                if !with_state && args.len() != 2 {
                    return None;
                }
                (*g, *slot)
            }
            _ => return None,
        };
        if !(1..MAX_INPUTS).contains(&budget) || f.inputs.get(budget) != Some(&Sort::Word) {
            return None;
        }
        // A chain of checked nonrecursive wrappers can change the data
        // input while passing the budget on unchanged. Keep the original
        // public slot, and never follow arithmetic on that slot.
        let mut limiter = limiter;
        while let Ok(Equations::Return(Value::Apply(next, args))) = &ir.functions[limiter].equations
        {
            if (!with_state && args.len() != 2)
                || !matches!(args.as_slice(), [_, Value::Slot(1), ..])
            {
                return None;
            }
            limiter = *next;
        }
        let g = &ir.functions[limiter];
        let [Sort::Data(input), Sort::Word, ..] = g.inputs[..] else {
            return None;
        };
        if !with_state && g.inputs.len() != 2 {
            return None;
        }
        let Equations::Cases(rows) = g.equations.as_ref().ok()? else {
            return None;
        };
        let tails = Self::tails(ir, result)?;
        let c = Self {
            subject,
            limiter,
            budget,
            input,
            result,
            tails,
            constructors: BTreeSet::new(),
        };
        c.check_rows(ir, rows, with_state, &Value::Slot(1))
    }

    // A failure arm may return a terminal before the consumer starts.
    // Only the consumer's own capacity matters, even when the test uses
    // a different public word. Never infer a bound from the test.
    fn guarded(ir: &Program, subject: usize) -> Option<Self> {
        use Value::*;
        let f = &ir.functions[subject];
        let Equations::Return(Branch(_, _, yes, no)) = f.equations.as_ref().ok()? else {
            return None;
        };
        let (callee, args, family, tag) = match (&**yes, &**no) {
            (Apply(i, xs), Construct(k, tag, _)) | (Construct(k, tag, _), Apply(i, xs)) => {
                (i, xs, k, tag)
            }
            _ => return None,
        };
        let mut c = Self::discover(ir, *callee, true)?;
        if *family != c.result || c.tails.get(*tag)?.is_some() {
            return None;
        }
        let Slot(slot) = args.get(c.budget)? else {
            return None;
        };
        if !(1..MAX_INPUTS).contains(slot) || f.inputs.get(*slot) != Some(&Sort::Word) {
            return None;
        }
        c.subject = subject;
        c.budget = *slot;
        Some(c)
    }

    fn tails(ir: &Program, result: usize) -> Option<Vec<Option<usize>>> {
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

    // Share the exact same constructor and budget checks for the
    // public bound and the internal extents used in indexed lookups.
    fn check_rows(
        mut self,
        ir: &Program,
        rows: &[Value],
        helpers: bool,
        available: &Value,
    ) -> Option<Self> {
        let mut spends = false;
        for v in rows {
            let expanded;
            let row = if helpers {
                expanded = expose(ir, self.limiter, v, &mut self.constructors)?;
                &expanded
            } else {
                v
            };
            if !self.bound(row, available, false, &mut spends) {
                return None;
            }
        }
        spends.then_some(self)
    }

    // For a prepend, one slot is already charged. The caller proves
    // n != 0. Each emission in the tail must additionally establish
    // n - 1 != 0 before instantiating the induction hypothesis there.
    fn reserve_one(self, ir: &Program) -> Option<Self> {
        let Equations::Cases(rows) = ir.functions[self.limiter].equations.as_ref().ok()? else {
            return None;
        };
        let rest = Value::Binary(Op::Sub, Value::Slot(1).into(), Value::Lit(1).into());
        self.check_rows(ir, rows, true, &rest)
    }

    // A recursive emission needs an available slot and must pass one
    // less to a child. Traversing without emitting may reuse the budget.
    fn bound(&self, v: &Value, available: &Value, positive: bool, spends: &mut bool) -> bool {
        use Value::*;
        match v {
            Branch(op, test, yes, no) => {
                let check = *op == Compare::Eq
                    && matches!(&**test, [a, Lit(0)] | [Lit(0), a] if a == available);
                self.bound(yes, available, positive, spends)
                    && self.bound(no, available, positive || check, spends)
            }
            Apply(i, args) => {
                *i == self.limiter && matches!(args.as_slice(), [Slot(_), Slot(1), ..])
            }
            Construct(t, k, fields) if *t == self.result => {
                let Some(index) = self.tails[*k] else {
                    return true;
                };
                let Apply(i, args) = &fields[index] else {
                    return false;
                };
                if !positive || *i != self.limiter {
                    return false;
                }
                *spends = true;
                matches!(args.as_slice(), [Slot(_), Binary(Op::Sub, x, y), ..]
                    if **x == Slot(1) && **y == Lit(1))
            }
            _ => false,
        }
    }
}

// Expose only a direct constructor with positional fields. Replay
// unfolds the corresponding definition in the capacity induction.
fn expose(ir: &Program, i: usize, v: &Value, names: &mut BTreeSet<usize>) -> Option<Value> {
    match v {
        Value::Branch(op, test, x, y) => Some(Value::Branch(
            *op,
            test.clone(),
            expose(ir, i, x, names)?.into(),
            expose(ir, i, y, names)?.into(),
        )),
        Value::Apply(j, xs) if *j != i => {
            let Equations::Return(Value::Construct(k, tag, fields)) =
                ir.functions[*j].equations.as_ref().ok()?
            else {
                return None;
            };
            let actual = fields
                .iter()
                .map(|field| {
                    let Value::Slot(pos) = field else {
                        return None;
                    };
                    xs.get(*pos).cloned()
                })
                .collect::<Option<_>>()?;
            names.insert(*j);
            Some(Value::Construct(*k, *tag, actual))
        }
        _ => Some(v.clone()),
    }
}

fn visit_calls(v: &Value, visit: &mut impl FnMut(usize, &[Value])) {
    use Value::*;
    if let Apply(f, args) = v {
        visit(*f, args);
    }
    match v {
        Apply(_, xs) | Construct(_, _, xs) => xs.iter().for_each(|x| visit_calls(x, visit)),
        Branch(_, test, yes, no) => {
            test.iter().for_each(|x| visit_calls(x, visit));
            visit_calls(yes, visit);
            visit_calls(no, visit);
        }
        Binary(_, a, b) => {
            visit_calls(a, visit);
            visit_calls(b, visit);
        }
        _ => (),
    }
}

fn callees(v: &Value, out: &mut BTreeSet<usize>) {
    visit_calls(v, &mut |f, _| {
        out.insert(f);
    });
}

#[cfg(test)]
mod limits;

// Reject mutual recursion, incomplete arms and unsupported callees
// before attempting a single reduction. Constructors bound self calls.
fn visit(
    ir: &Program,
    f: usize,
    order: &mut Vec<usize>,
    active: &mut BTreeSet<usize>,
) -> Result<(), Refusal> {
    use failure::Failure;
    use hale_model::proof::ProjectionIssue::Unsupported;
    if order.contains(&f) {
        return Ok(());
    }
    let decl = &ir.functions[f];
    let refuse = |error: Failure| error.project(&decl.name);
    if active.contains(&f) {
        return Err(refuse(
            Unsupported("cyclic structural dependency graph").into(),
        ));
    }
    const DEPTH: usize = 64;
    const COUNT: usize = 192;
    if active.len() >= DEPTH {
        return Err(refuse(Failure::limit(
            "structural_dependency_depth",
            DEPTH,
            active.len() + 1,
            "structural dependency depth exceeds 64",
        )));
    }
    if active.len() + order.len() >= COUNT {
        return Err(refuse(Failure::limit(
            "structural_dependency_count",
            COUNT,
            active.len() + order.len() + 1,
            "structural dependency count exceeds 192",
        )));
    }
    active.insert(f);
    let mut needs = BTreeSet::new();
    match decl
        .equations
        .as_ref()
        .map_err(|issue| refuse(issue.clone().into()))?
    {
        Equations::Return(v) => callees(v, &mut needs),
        Equations::Cases(rows) => rows.iter().for_each(|v| callees(v, &mut needs)),
    }
    for dep in needs {
        if dep != f {
            visit(ir, dep, order, active)?;
        }
    }
    active.remove(&f);
    order.push(f);
    Ok(())
}

#[derive(Default)]
pub(super) struct Reuse<'a> {
    hints: std::cell::OnceCell<Vec<(usize, usize)>>,
    plan: std::cell::OnceCell<Option<closure::Plan<'a>>>,
    // Keep the most recent bounded selections in this evaluation only.
    // Never cache a caller's proof, dependency order or search budget.
    focused: std::cell::RefCell<Vec<closure::Plan<'a>>>,
}

// A declaration can suggest a useful intermediate equality without
// having a verdict yet. Resolve both sides in this model and reprove
// any selected pair independently, even for forward references.
fn hints(
    model: &ApplicationModel,
    table: &hale_model::ClaimIrTable,
    ir: &Program,
    canonical: bool,
    mut accept: impl FnMut(&hale_model::ClaimRow, usize, usize) -> bool,
) -> Vec<(usize, usize)> {
    use closure::MAX_PAIRS;
    let mut pairs = vec![];
    let mut selected = BTreeSet::new();
    for row in &table.rows {
        let hale_model::ClaimIr::Proof(goal) = &row.law else {
            continue;
        };
        let hale_model::proof::Predicate::Refines(name) = &goal.predicate else {
            continue;
        };
        let [g] = goal.groups.as_slice() else {
            continue;
        };
        let Some(group) = g
            .group
            .filter(|_| crate::judgment::domain_is_judgable(table, g))
        else {
            continue;
        };
        let Some(&reference) = ir.symbols.get(name) else {
            continue;
        };
        let Ok(members) = super::members(model, group) else {
            continue;
        };
        for member in members {
            let EntityRef::Function(id) = member else {
                continue;
            };
            let decl = &model.entities.functions[id.index()];
            if decl.kind != hale_model::FunctionKind::Free {
                continue;
            }
            let Some(&entry) = ir.symbols.get(&decl.name) else {
                continue;
            };
            let pair = (entry, reference);
            if canonical {
                // The closure frontier depends on model identities, including
                // at the selection limit. Claim ordering must not break ties.
                // Scalar declarations and unavailable projections cannot
                // supply structural equations. Keep one overflow entry
                // so that omitted goals can report the refused operation.
                let (f, g) = (&ir.functions[entry], &ir.functions[reference]);
                if !matches!(f.inputs.first(), Some(Sort::Data(_)))
                    || f.inputs != g.inputs || f.result != g.result
                    || f.equations.is_err() || g.equations.is_err()
                {
                    continue;
                }
                if !accept(row, entry, reference) {
                    continue;
                }
                selected.insert(pair);
                if selected.len() > MAX_PAIRS + 1 {
                    selected.pop_last();
                }
            } else if !pairs.contains(&pair) {
                // Keep the original rewrite path's ordered hints unchanged.
                pairs.push(pair);
                if pairs.len() >= MAX_PAIRS {
                    return pairs;
                }
            }
        }
    }
    if canonical { selected.into_iter().collect() } else { pairs }
}

pub(super) fn try_refinement<'a>(
    batch: &super::Evaluation<'a, '_>,
    group: GroupId,
    reference: FunctionId,
    members: &[EntityRef],
) -> Option<Result<Evidence<'a>, Refusal>> {
    let (model, table) = (batch.model, batch.table);
    let ir = &model.analyses.proof_bodies.structural;
    let key = |id: FunctionId| {
        ir.symbols
            .get(&model.entities.functions[id.index()].name)
            .copied()
    };
    let spec = key(reference)?;
    let decl = &ir.functions[spec];
    let [Sort::Data(family), ..] = &decl.inputs[..] else {
        return None;
    };
    let mut proof = Proof {
        program: ir,
        family: *family,
        group,
        spec: (reference, spec),
        entries: vec![],
        order: vec![],
        capacity: None,
        quota_case: None,
        delivery: vec![],
        bytes: None,
        state_guards: vec![],
        remainders: vec![],
        observed_reader: None,
        expansion: None,
        consumption: None,
        map_size: None,
        payload: None,
        traversal: None,
    };
    Some((|| {
        use Refusal::{Invalid, Missing};
        let mut active = BTreeSet::new();
        visit(ir, spec, &mut proof.order, &mut active)?;
        let mut ids = BTreeSet::new();
        for &member in members {
            super::free(model, member)?;
            let EntityRef::Function(id) = member else {
                return Err(Missing("expected a function".into()));
            };
            ids.insert(id);
        }
        let single = ids.len() == 1;
        let plan = || {
            batch
                .reuse
                .plan
                .get_or_init(|| {
                    closure::Plan::new(ir, &hints(model, table, ir, true, |_, _, _| true))
                })
                .as_ref()
        };
        for id in ids {
            let f = key(id).ok_or_else(|| Missing("unresolved inductive implementation".into()))?;
            let imp = &ir.functions[f];
            if imp.inputs != decl.inputs || imp.result != decl.result {
                return Err(Invalid(format!(
                    "different inductive signatures for `{}` and `{}`",
                    imp.name, decl.name
                )));
            }
            let start = proof.order.len();
            if let Err(reason) = visit(ir, f, &mut proof.order, &mut active) {
                // Keep the ordinary refusal unless both roots fit
                // separately and we can prove a call-site substitution.
                let overflow = matches!(&reason, Refusal::Open(d)
                    if d.budgets.iter().any(|b| b.name == "structural_dependency_count"));
                if batch.search && single && overflow {
                    proof.order.truncate(start);
                    if let Some(d) =
                        plan().and_then(|p| p.forwarding(batch, f, spec, &mut proof.order))
                    {
                        proof.entries.push((id, f, d));
                        continue;
                    }
                }
                return Err(reason);
            }
            let mut exhausted = None;
            let lemma = reduce::discover_with_search(ir, f, spec, &mut proof.order, batch.search)
                .or_else(|why| {
                    let rows = batch
                        .reuse
                        .hints
                        .get_or_init(|| hints(model, table, ir, false, |_, _, _| true));
                    reduce::rewrite::search(ir, f, spec, &mut proof.order, rows)
                        .or_else(|| {
                            if !batch.search {
                                return None;
                            }
                            plan()?.prove(batch, f, spec, &mut proof.order, &mut exhausted)
                        })
                        .ok_or(why)
                })
                .map_err(|why| match reduce::witness(ir, *family, f, spec, batch.search) {
                    Some(example) => Refusal::Violated(example),
                    None => why.report(&imp.name, &decl.name, exhausted),
                })?;
            proof.entries.push((id, f, lemma));
        }
        proof.capacity = Capacity::discover(ir, spec, batch.search);
        if batch.search {
            // Every member equality is already established on the complete
            // input tuple. A bound on one side transfers through that equation.
            if proof.capacity.is_none() {
                proof.capacity = proof
                    .entries
                    .iter()
                    .find_map(|&(_, member, _)| Capacity::discover(ir, member, true));
            }
            if proof.capacity.is_none() {
                let mut subjects = std::iter::once(spec)
                    .chain(proof.entries.iter().map(|&(_, member, _)| member));
                if let Some((bound, steps)) = subjects.find_map(|i| spine::delivered(ir, i)) {
                    proof.capacity = Some(bound);
                    proof.delivery = steps;
                }
            }
            if decl.inputs.len() == 1 {
                proof.expansion = proof.entries.iter().find_map(|&(_, i, _)| Expansion::discover(ir, i));
                if proof.expansion.is_none() && proof.capacity.is_none() {
                    proof.consumption = proof.entries.iter().find_map(|&(_, i, _)| Consumption::discover(ir, i));
                }
            }
            if proof.capacity.is_none() && proof.expansion.is_none() && proof.consumption.is_none() {
                proof.map_size = MapSize::discover(ir, spec);
                if proof.map_size.is_none() {
                    proof.payload = Payload::discover(ir, spec);
                    if proof.payload.is_none() {
                        proof.traversal = Traversal::discover(ir, spec);
                        // Preserve existing size observations. A guarded
                        // bound can add a quota to a byte-only result.
                        if proof.traversal.is_none() {
                            proof.capacity = std::iter::once(spec)
                                .chain(proof.entries.iter().map(|&(_, member, _)| member))
                                .find_map(|i| Capacity::guarded(ir, i));
                            if proof.capacity.is_none() {
                                let mut candidates = std::iter::once(spec)
                                    .chain(proof.entries.iter().map(|&(_, f, _)| f));
                                if let Some((bound, case, steps)) =
                                    candidates.find_map(|f| spine::dispatched(ir, f))
                                {
                                    proof.capacity = Some(bound);
                                    proof.quota_case = Some(case);
                                    proof.delivery = steps;
                                }
                            }
                        }
                    }
                }
            }
            proof.bytes = range::discover(&proof);
            proof.observed_reader = spine::observed_reader(&proof);
            for &(_, member, _) in &proof.entries {
                if let Some(guard) = spine::remainder(ir, member) {
                    proof.remainders.push(guard);
                }
                if let Some(guard) = spine::state_guard(ir, member) {
                    proof.state_guards.push((member, guard));
                }
            }
        }
        Ok(Evidence::Structural(Box::new(proof)))
    })())
}
