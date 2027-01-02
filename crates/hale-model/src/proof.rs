//! Proof requirements share selection, provenance and admission with the
//! other claims. A predicate specifies a property, never a proof strategy.
use crate::{GroupRef, TopicIrRef};
pub mod algebra;
pub mod bits;
pub mod closure;
pub mod index;
pub mod interval;
#[path = "proof/index/surface.rs"]
mod index_surface;
pub mod lifecycle;
pub mod logic;
pub mod meaning;
pub mod structural;
pub use logic::{Compare, Condition, Formula, Reference, Word};

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Predicate {
    Ensures(String, i64),
    Contract(Formula),
    State(Formula),
    Preserves(Formula),
    IllFormed(String),
    Invariant(String, i64),
    ExactlyOnce(String),
    SessionOnce(String),
    Equivalent,
    Noninterference(String),
    ConstantTime(String),
    Linearizable(String),
    Terminates,
    DeadlockFree,
    StepBound(i64),
    Deadline(i64),
    Budget { ns: i64, step: i64, delay: i64 },
    Theorem(String),
    Index(index::Statement),
    InvalidIndex(String),
    /// The resolved source name of an ordinary reference definition.
    Refines(String),
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Goal<G = GroupRef, T = TopicIrRef> {
    /// Property and scalar operands decoded from the source form.
    pub predicate: Predicate,
    /// Resolved groups in source order, including both sides of equivalence.
    pub groups: Vec<G>,
    /// Request and response topics for a history property.
    pub topics: Vec<T>,
}

/// Coefficients in declaration order. Int arithmetic wraps mod 2^64.
/// For a supported body the result is constant + dot(coefficients, inputs).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Affine {
    /// One value for every argument, including unused arguments.
    pub coefficients: Vec<i64>,
    /// The result at the all-zero input.
    pub constant: i64,
}

/// Keep the original expression tree. A second checker can reason over
/// the terms independently of the compiler's affine normalization.
pub type Term = Word<usize>;

#[derive(Clone, Debug)]
pub struct Ranking {
    /// Whether continuing requires a strict greater-than comparison.
    pub strict: bool,
    /// Signed constant on the right of the continuation test.
    pub threshold: i64,
    /// Positive amount subtracted on every back edge.
    pub amount: i64,
    /// A literal result or the final counter when absent.
    pub exit: Option<i64>,
}

/// A value projection through ranked loops. Each call binds a new slot
/// after the function inputs, in evaluation order.
#[derive(Clone, Debug)]
pub struct RankedValue {
    /// Countdown applications in evaluation order, each with its initial argument.
    pub calls: Vec<(Ranking, Term)>,
    /// Returned word over the original inputs and the preceding countdown results.
    pub result: Term,
}

/// Pure evaluation order, before elimination of local slots or calls.
#[derive(Clone, Debug)]
pub enum Routine {
    /// Return a word in the current frame.
    Result(Term),
    /// Bind the evaluated word to a fresh slot for the continuation.
    Save(Term, Box<Routine>),
    /// Canonical callee, ordered arguments and continuation with the reply appended.
    Call(String, Vec<Term>, Box<Routine>),
    /// Exactly one arm executes in the incoming frame.
    Branch(Condition<usize>, Box<Routine>, Box<Routine>),
}

/// Where scalar projection stopped, recorded before any further attempt
/// to project a ranking or another property of the same body.
#[derive(Clone, Debug)]
pub enum ProjectionIssue {
    /// The current fragment has no execution rule for this operation.
    Unsupported(&'static str),
    /// Resource, configured allowance, consumed work and first request refused.
    Limit(&'static str, usize, usize, usize),
}

#[derive(Clone, Debug)]
pub struct Body {
    /// Optional diagnostic metadata, never used to discharge a claim.
    pub projection_issue: Option<ProjectionIssue>,
    /// A countdown relation inferred from the complete control path.
    pub ranking: Option<Ranking>,
    /// Value expression with ranked calls retained as explicit bindings.
    pub ranked_value: Option<RankedValue>,
    /// None when a body has any possibly blocking local operation.
    pub dependencies: Option<Vec<String>>,
    /// Parameter names in declaration order.
    pub inputs: Vec<String>,
    /// Whether the declaration has an explicit @export.
    pub export: bool,
    /// A counted range, including one expanded from a callee. The
    /// backend may retain a create/destroy pair after loop unrolling.
    pub scratch: bool,
    /// A single arithmetic expression whose control and cost are known.
    pub straight_line: bool,
    /// Original operations or a reason the body is outside the fragment.
    pub term: Result<Term, &'static str>,
}

impl Body {
    /// Progress can be established without expanding a recursive result.
    pub fn has_projection(&self) -> bool {
        self.term.is_ok() || self.ranking.is_some() || self.dependencies.is_some()
    }
}

/// One complete method step on a projected receiver. Argument slots
/// follow the receiver fields in the same order for the state and reply.
#[derive(Clone, Debug)]
pub struct Method {
    /// Receiver fields in declaration order.
    pub fields: Vec<String>,
    /// Logical list paths with count slot and capacity. Live elements
    /// follow the count. Outside the prefix the canonical value is zero.
    pub bounded: std::collections::BTreeMap<String, (usize, usize)>,
    /// Explicit parameters in declaration order.
    pub arguments: Vec<String>,
    /// Final state after all assignments, using the state engine's term language.
    pub after: Vec<Term>,
    /// Success reply in declaration order. Empty for unit.
    pub reply: Vec<Term>,
    /// Record layout, if the success reply is a record.
    pub reply_fields: Option<Vec<String>>,
    /// Original operation before substitution of values or call arguments.
    pub program: MethodSource,
    /// First matching pre-write guard wins. Otherwise the update runs.
    pub rejections: Vec<Rejection>,
}

/// Checked implementation of one receiver operation.
#[derive(Clone, Debug)]
pub enum MethodSource {
    /// A sequence of local assignments and explicit returns.
    Frame(MethodProgram),
    /// A call on this receiver or its child, including both adapters.
    Call(Adapter),
}

/// A frame starts with fields and arguments, followed by fresh let slots.
#[derive(Clone, Debug)]
pub struct MethodProgram {
    /// Number of slots, including request words and all local bindings.
    pub width: usize,
    /// Each destination and unmodified right hand side in program order.
    pub writes: Vec<(usize, Term)>,
    /// Half-open instruction ranges of complete bounded-list operations.
    /// Each captures new words in private slots before installing them.
    pub list_writes: Vec<(usize, usize)>,
    /// Final reply words evaluated in the last frame, empty for unit.
    pub returns: Vec<Term>,
}

/// A typed, payload-free failure before any mutation of the receiver.
#[derive(Clone, Debug)]
pub struct Rejection {
    /// Condition on the receiver and request before the first write.
    pub guard: Condition<usize>,
    /// Canonical error type and nullary constructor.
    pub variant: String,
    /// The constructor's position in its enum, which is the number a
    /// compiled method stores for it where the enum is `tagged`.
    pub index: usize,
    /// Whether no constructor of the error type carries a payload. Then
    /// a compiled method hands an error over as its number. With a
    /// payload anywhere in the type it hands every error over as an
    /// object it allocates, the constructors without one included.
    pub tagged: bool,
}

/// A pure request adapter followed by one resolved method and a pure
/// reply adapter. Slots contain the frame, request, earlier bindings,
/// returned word and later bindings in that order.
/// The selected child's storage is opaque to the adapters.
#[derive(Clone, Debug)]
pub struct Adapter {
    /// Resolved identity of the direct callee.
    pub target: crate::FunctionId,
    /// Ordinal of this invocation in the caller's resolved call relation.
    pub site: u32,
    /// None for a call on the same receiver.
    pub child: Option<String>,
    /// Position of the child among the caller fields, zero for self.
    pub offset: usize,
    /// Outer receiver fields preserved across the child update.
    pub frame: Vec<String>,
    /// Caller request paths in declaration order, after the frame slots.
    pub arguments: Vec<String>,
    /// Ordered locals evaluated before forming the request.
    pub before: Vec<Term>,
    /// Actual inputs to the callee over the captured frame.
    pub prepare: Vec<Term>,
    /// Expression to evaluate on a typed rejection, using only captured slots.
    pub fallback: Option<Term>,
    /// Ordered locals evaluated after binding the returned word.
    pub after: Vec<Term>,
    /// Caller reply over the completed frame.
    pub response: Term,
    /// A single-field record result retains its field name.
    pub result_field: Option<String>,
}

/// One visible assignment. Inputs are the prior fields followed by parameters.
#[derive(Clone, Debug)]
pub struct Write {
    /// Method that performs this assignment.
    pub method: String,
    /// Number of method arguments following the prior state.
    pub parameters: usize,
    /// Complete field vector immediately after the assignment.
    pub after: Vec<Term>,
}

/// Descending fixed point of state predicates. A nonempty basis
/// must be jointly inductive over *every* constructor and write.
#[derive(Clone, Debug, Default)]
pub struct Saturation {
    /// Number of predicates proposed before inductive filtering.
    pub candidates: usize,
    /// Count of discarded predicates at each iteration, including convergence.
    pub removed_per_round: Vec<usize>,
    /// Jointly inductive predicates over the signed field slots.
    pub basis: Vec<Condition<usize>>,
    /// Whether an inference budget prevented a complete fixed point.
    pub limited: bool,
}

/// Closed signed state. Each constructor contributes one initial vector.
#[derive(Clone, Debug)]
pub struct StateMachine {
    /// The signed paths include fields stored in separate child receivers.
    pub composed: bool,
    /// Each child receiver's parameter and the locus it is an instance
    /// of. A linked proof reads the child's words from that locus's
    /// own layout.
    pub children: Vec<(String, String)>,
    /// Inferred facts and convergence information for the signed projection.
    pub saturation: Saturation,
    /// Signed fields in declaration order. Resolve the corresponding
    /// byte offsets from Facts.layouts at the actual pointer width.
    pub fields: Vec<String>,
    /// Neighboring scalar defaults (byte width, low bits). Only closed
    /// commands observe these values. Method proofs quantify over them.
    pub framed: std::collections::BTreeMap<String, (u32, u64)>,
    /// Count slot and fixed capacity of each inline signed list. Its
    /// elements follow the count in increasing index order.
    pub bounded: std::collections::BTreeMap<String, (usize, usize)>,
    /// Defaults followed by all distinct constructor vectors.
    pub initial: Vec<Vec<Term>>,
    /// Complete sequential effect of each serialized method, including no-ops.
    pub updates: Vec<Write>,
    /// All assignments, in source order.
    pub writes: Vec<Write>,
}

/// A payload operand of a single unconditional method send.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SendWord {
    /// Zero-based argument index in the resolved signature, excluding the receiver.
    Param(usize),
    /// Checked signed literal at this field.
    Literal(i64),
}

/// A word in a typed delivery. Names belong to the input record, not
/// to a local variable of the handler.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DeliveryWord {
    Field(String),
    Literal(i64),
}

/// Both operations must resolve to the same private, initially empty
/// non-evicting collection. Payloads are observed by their index only.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Membership {
    Set,
    HashMap,
}

/// The transition on a missing key publishes first, then records the
/// key. The already-present path returns without publishing or writing.
/// The three word sources are kept distinct until a claim is selected.
#[derive(Clone, Debug)]
pub struct KeyedLedger {
    /// Site of the observed send on the miss path.
    pub publication: crate::ProvenanceId,
    /// Private receiver parameter shared by the lookup and insertion.
    pub slot: String,
    /// Resolved collection locus stored in the private parameter.
    pub collection: String,
    /// Canonical element record in the checked collection.
    pub cell: String,
    /// Nominal index domain. Absence denotes a primitive Int, never an unresolved key.
    pub identity: Option<String>,
    /// Checked implementation of membership in the collection.
    pub storage: Membership,
    /// Field that indexes the stored record.
    pub index: String,
    /// Request value tested for membership on both paths.
    pub guard: DeliveryWord,
    /// Published field values on a miss, keyed by reply field name.
    pub reply: std::collections::BTreeMap<String, DeliveryWord>,
    /// Value installed as the stored record’s index on a miss.
    pub insert: DeliveryWord,
}

/// A guarded publish followed by a local ledger update.
#[derive(Clone, Debug)]
pub struct Ledger {
    /// Flag value at the beginning of a worker session.
    pub initial: bool,
    /// Whether a set flag suppresses a second publication.
    pub suppress: bool,
    /// Flag value immediately after a successful publication.
    pub mark: bool,
    /// Explicit integer fields in the response literal.
    pub fields: std::collections::BTreeMap<String, i64>,
}

/// A closed command with private, stack-resident receivers. Each term
/// may refer only to earlier slots. A commit appends all fields at once.
#[derive(Clone, Debug, Default)]
pub struct Command {
    /// Canonical name of the command's eager entry locus.
    pub root: String,
    /// Locus names in private receiver construction order.
    pub owners: Vec<String>,
    /// Initializers and computed values in evaluation order.
    pub slots: Vec<Term>,
    /// Final slots in receiver creation order, then field declaration order.
    pub receivers: Vec<Vec<usize>>,
    /// Number of modeled method commits before printing.
    pub commits: usize,
    /// The print operation selected by the final statement.
    pub output: Print,
}

#[derive(Clone, Debug)]
pub enum Print {
    Signed(usize),
    Text { input: String, ops: Vec<TextOp> },
}

impl Default for Print {
    fn default() -> Self {
        Self::Signed(0)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TextOp {
    Trim,
    Lower,
    Upper,
}

impl TextOp {
    pub fn name(self) -> &'static str {
        match self {
            Self::Trim => "trim",
            Self::Lower => "lower",
            Self::Upper => "upper",
        }
    }
}

/// A body admitted through the checked quantity domain. The regular
/// Int projection remains unavailable to untyped clients. Conversion
/// indices refer to this function's actual checked conversion sites.
#[derive(Clone, Debug)]
pub enum Measured {
    Additive(Term),
    Conversion { site: usize },
}

/// Only the checked rows used to admit this projected body. Reusing a
/// projected expression against a different signature or cast is unsafe
/// even when the values have identical machine widths.
#[derive(Clone, Debug)]
pub struct MeasuredBody {
    /// Admitted operation, rechecked against the declared return expression.
    pub operation: Measured,
    /// Checked parameter and result slots at projection time.
    pub signature: meaning::Signature,
    /// Exact cast and coercion rows, including the narrowing policy.
    pub conversions: Vec<meaning::Conversion>,
    /// Resolved subexpression domains paired with their source intervals.
    pub expressions: Vec<(u32, u32, meaning::Meaning)>,
    /// Canonical scalar declarations referenced by the signature and conversions.
    pub domains: std::collections::BTreeMap<String, meaning::Scalar>,
}

impl MeasuredBody {
    pub fn checked(&self, types: &meaning::Meanings, id: crate::FunctionId) -> Option<&Measured> {
        if types.functions.get(&id) != Some(&self.signature)
            || types.conversions.get(&id).map(Vec::as_slice).unwrap_or_default() != self.conversions
            || self.expressions.iter().any(|(a, b, ty)| types.expression(id, *a, *b) != Some(ty))
            || self.domains.iter().any(|(name, row)| types.scalars.get(name) != Some(row))
        {
            return None;
        }
        match (&self.operation, types.returns.get(&id)?) {
            (Measured::Additive(term), meaning::Returned::Expression(value)) if term == value => {
                Some(&self.operation)
            }
            (Measured::Conversion { site }, meaning::Returned::Cast { site: call, input: Term::Arg(0) })
                if self.conversions.get(*site)?.site == meaning::Site::Cast(*call) => Some(&self.operation),
            _ => None,
        }
    }
}

/// One independent element assignment.
#[derive(Clone, Debug)]
pub struct WordStore {
    /// Closed word expression selecting the destination element.
    pub index: Term,
    /// Word assigned, expressed over the pre-state slots of this buffer.
    pub value: Term,
    /// Subsequent subscript expressions, each checked against the
    /// destination index. Repeated reads remain distinct here.
    pub readback: Vec<Term>,
}

/// Terminal writes to distinct elements of a single parameter.
#[derive(Clone, Debug)]
pub struct Assignment {
    /// Zero-based position of the destination in the outer signature.
    pub port: usize,
    /// One or more writes, in execution order.
    pub stores: Vec<WordStore>,
    /// Return expression before substituting the post-state slots,
    /// one for each written word in execution order.
    pub result: Term,
}

/// Ordered operations before substituting local bindings, evaluating
/// subscript expressions, or replacing mutable reads by result slots.
#[derive(Clone, Debug)]
pub struct BufferSource {
    /// Scalar parameter positions. Array operands retain their entry ports.
    pub params: Vec<usize>,
    /// Bindings, calls and memory actions in execution order.
    pub steps: Vec<BufferStep>,
    /// Return expression over the final local environment.
    pub result: Term,
}

/// One action of an ordered array routine.
#[derive(Clone, Debug)]
pub enum BufferStep {
    /// Establish a literal range with its original endpoint convention.
    Range(i64, i64, bool),
    /// Consume and bind the next index supplied by the iterator.
    Iteration,
    /// Require exhaustion before leaving this range.
    Done,
    /// Evaluate the expression in the current frame and bind its value.
    Save(Term),
    /// Read the element at the evaluated index in the current memory.
    Load(usize, Term),
    /// Store one word at the evaluated destination in the current memory.
    Store(usize, Term, Term),
    /// Invoke a resolved callee using the given scalar arguments and
    /// the same array allocations. Bind the reply in the caller.
    Call(String, Vec<Term>, Box<BufferSource>),
    /// Where the condition holds, finish the frame with these steps and
    /// their result over the current environment. Otherwise continue.
    Exit(Condition<usize>, Box<BufferSource>),
}

impl BufferStep {
    /// Does executing the step append a word to the current environment?
    pub fn binds(&self) -> bool {
        matches!(self, Self::Iteration | Self::Load(..) | Self::Save(_) | Self::Call(..))
    }
}

/// The ordered steps of an array function without a symbolic buffer:
/// it branches, reads what it wrote, or writes what it read.
#[derive(Clone, Debug)]
pub struct Sequence {
    /// Signature in declaration order, as in `Buffer`.
    pub widths: Vec<Option<usize>>,
    /// The recorded steps. No subscript has been checked.
    pub source: BufferSource,
}

/// Resolved status-returning C invocation. On any other status the
/// caller runs the fallback on its original array and scalar ports.
#[derive(Clone, Debug)]
pub struct DeviceCall {
    /// Canonical external symbol.
    pub external: String,
    /// Canonical source fallback.
    pub fallback: String,
    /// Final wrapper parameter, passed first to the device.
    pub handle: usize,
    /// Subsequent arguments in exact order.
    pub reads: Vec<(usize, Option<usize>)>,
    /// The only status for which the source fallback is skipped.
    pub success: i64,
}

/// A word computation over the finite footprint of fixed arrays.
#[derive(Clone, Debug)]
pub struct Buffer {
    /// Signature in declaration order. Scalars have no array extent.
    pub widths: Vec<Option<usize>>,
    /// Each slot is an input parameter and optionally a word index.
    /// Repeated reads share slots. Unused reads remain in the footprint.
    pub reads: Vec<(usize, Option<usize>)>,
    /// Each load, including repeats. Parameter, closed index expression,
    /// and slot in the read footprint.
    pub loads: Vec<(usize, Term, usize)>,
    /// Each subsequent load of a written location shares its
    /// corresponding post-state slot.
    pub assignment: Option<Assignment>,
    /// For mutable arrays, an independently recorded ordered execution,
    /// or the reason its projection to this buffer remains open.
    pub source: Option<Result<BufferSource, &'static str>>,
    /// Positional expression, with post-state reads substituted.
    pub value: Term,
}

/// First stage of a sequential two-stage fixed-array pipeline.
#[derive(Clone, Debug)]
pub enum PipelineStage1 {
    /// Direct source buffer routine writing the intermediate array.
    Direct(String),
    /// Status-checked external accelerator wrapper with local fallback.
    Accelerated {
        wrapper: String,
        external: String,
        fallback: String,
        handle_port: usize,
        success: i64,
    },
}

/// Provenance of one Stage-2 read slot in a two-stage buffer pipeline.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PipelineReadSource {
    /// Pre-state outer read slot in `BufferPipeline::reads`.
    Outer(usize),
    /// Destination word slot written by Stage 1 in `mid_port`.
    Stage1(usize),
}

/// Sequential two-stage fixed-array computation `stage1(...); stage2(...);`
/// writing an intermediate buffer `mid_port` and final output `out_port`.
#[derive(Clone, Debug)]
pub struct BufferPipeline {
    /// Outer parameter signature in declaration order (`Some(n)` for `[Int; n]`).
    pub widths: Vec<Option<usize>>,
    /// Pre-state outer reads `(port, index)`.
    pub reads: Vec<(usize, Option<usize>)>,
    /// Pre-state outer loads `(port, index_expr, slot)`.
    pub loads: Vec<(usize, Term, usize)>,
    /// Stage 1 callee (either direct scatter routine or external dispatch wrapper).
    pub stage1: PipelineStage1,
    /// Outer parameter index passed to each parameter of Stage 1's buffer signature.
    pub ports1: Vec<usize>,
    /// Canonical name of Stage 2's scatter buffer routine.
    pub stage2: String,
    /// Outer parameter index passed to each parameter of Stage 2's buffer signature.
    pub ports2: Vec<usize>,
    /// Outer parameter index written by Stage 1.
    pub mid_port: usize,
    /// Outer parameter index written by Stage 2 (`out_port != mid_port`).
    pub out_port: usize,
    /// Mapping from each Stage-1 read slot to its outer read slot.
    pub map1: Vec<usize>,
    /// Mapping from each Stage-2 read slot to either an outer read slot or a Stage-1 store slot.
    pub src2: Vec<PipelineReadSource>,
    /// Stage-2 destination stores with Stage-1 outputs substituted over `reads`.
    pub composed_stores: Vec<WordStore>,
    /// Return expression over `(reads.len() + composed_stores.len())`, before substituting Stage-2 reads.
    pub result: Term,
}

/// A finite rectangular sweep that prints one zero-seeded reduction
/// per coordinate, consuming one fresh word at each update.
#[derive(Clone, Debug)]
pub struct SampledOutput {
    /// A failed lexical projection leaves the reduction proof available.
    pub source: Result<SampledCommand, &'static str>,
    /// Literal lines emitted before visiting the index space.
    pub prefix: Vec<String>,
    /// Positive bounds in outer-to-inner order, all zero based.
    pub axes: Vec<u64>,
    /// Number of calls to the update function at each coordinate.
    pub draws: u64,
    /// Exclusive positive upper bound of the random word.
    pub domain: u64,
    /// Canonical resolved name of the update function.
    pub callee: String,
    /// Input replaced by the evolving accumulator.
    pub slot: usize,
    /// Word expressions over the draw followed by coordinate indices.
    pub arguments: Vec<Term>,
    /// The workers and the collector, when no single loop visits the cells.
    pub crew: Option<SampledCrew>,
}

/// One worker's `run`: ranges, then a cell's draws, then one message.
#[derive(Clone, Debug)]
pub struct SampledTask {
    /// Positive bounds in outer-to-inner order, all zero based.
    pub dims: Vec<u64>,
    /// The coordinates it sends, over the range indices.
    pub coords: Vec<Term>,
    /// Draws taken for each cell, a share of the command's.
    pub draws: u64,
    /// Update operands over the range indices, then the draw. The
    /// accumulator's operand is zero.
    pub arguments: Vec<Term>,
    /// The worker's locus.
    pub locus: String,
    /// How many `Int` fields the locus declares.
    pub fields: u64,
}

/// Workers that each send `coordinates, partial total` over one topic,
/// and the locus that adds them into its cells and prints.
#[derive(Clone, Debug)]
pub struct SampledCrew {
    /// The lines the collector prints before its cells.
    pub header: Vec<SampledLine>,
    /// The workers, in the order `main` declares them.
    pub tasks: Vec<SampledTask>,
    /// The collector's cell, over the coordinates of a message.
    pub index: Term,
    /// The number of cells it holds and prints.
    pub size: u64,
    /// The number of messages after which the collector prints.
    pub expect: u64,
    /// How many of the workers have a thread of their own.
    pub threads: u64,
    /// The collector's locus.
    pub collector: String,
    /// Its message handler.
    pub handler: String,
    /// The topic of the messages.
    pub topic: String,
    /// Where each coordinate, and then the total, is in the payload.
    pub payload: Vec<u64>,
    /// The word of the collector that counts the messages, over its
    /// fields in the order the compiler lays them out.
    pub counter: u64,
}

/// Source literal passed to a header print, before decimal rendering.
#[derive(Clone, Debug)]
pub enum SampledLine {
    Text(String),
    Signed(i64),
}

/// A loop-local binding. The sole draw position is observable.
#[derive(Clone, Debug)]
pub enum SampledBinding {
    Word(Term),
    Draw(u64),
}

/// Typed operands before eliminating the immutable locals. Lexical slots
/// are the range indices in order, mutable word, iteration counter, then
/// the preceding local declarations. Bounds and the resolved update
/// identity are shared with the enclosing sampled command.
#[derive(Clone, Debug)]
pub struct SampledCommand {
    /// Lines emitted once, before the first point in the grid.
    pub header: Vec<SampledLine>,
    /// Signed accumulator value before drawing the first sample at a point.
    pub initial: i64,
    /// Bindings evaluated in source order on each iteration, including the draw.
    pub locals: Vec<SampledBinding>,
    /// Ordered update operands over the lexical slots, including the accumulator.
    pub arguments: Vec<Term>,
    /// Observation emitted for the point after its last update.
    pub output: Print,
}

#[derive(Clone, Debug, Default)]
pub struct Facts {
    /// Conditional external calls indexed by the enclosing free function.
    pub devices: std::collections::BTreeMap<String, DeviceCall>,
    /// Fixed-array projections indexed by canonical function name.
    pub buffers: std::collections::BTreeMap<String, Result<Buffer, &'static str>>,
    /// Sequential two-stage fixed-array pipelines indexed by canonical function name.
    pub pipelines: std::collections::BTreeMap<String, BufferPipeline>,
    /// Ordered routines of the array functions `buffers` refuses.
    pub sequences: std::collections::BTreeMap<String, Sequence>,
    /// Ordered source steps of explicitly declared run hooks.
    pub lifecycles: std::collections::BTreeMap<crate::FunctionId, lifecycle::Trace>,
    /// Sequenced bodies over the same slots and expressions as the word model.
    pub routines: std::collections::BTreeMap<String, Routine>,
    /// Domain-checked operations for claims over quantity counts.
    pub measured: std::collections::BTreeMap<crate::FunctionId, MeasuredBody>,
    /// Resolved declarations, value domains and conversion evidence.
    pub meanings: meaning::Meanings,
    /// The whole command, only when all statements were projected.
    pub sampled_output: Option<SampledOutput>,
    /// First-order structural equations for refinement on inductive inputs.
    pub structural: structural::Program,
    /// Unary string primitives in evaluation order.
    pub text: std::collections::BTreeMap<String, Vec<TextOp>>,
    /// Complete command projection when every statement is supported.
    pub command: Option<Command>,
    /// Declared field order of the entire record on one unconditional publication.
    /// Join both the resolved function and the publication provenance to Publish.
    pub sends: std::collections::BTreeMap<
        (crate::FunctionId, crate::ProvenanceId),
        Vec<(String, SendWord)>,
    >,
    /// Integer literals of explicit message fields, by publication site.
    pub published:
        std::collections::BTreeMap<crate::ProvenanceId, std::collections::BTreeMap<String, i64>>,
    /// Selected method steps outside the retry table. An unsupported
    /// outcome can also block a functional claim independently of retry.
    pub subjects: std::collections::BTreeMap<crate::FunctionId, Result<Method, &'static str>>,
    /// Unit method to receiver, complete update index and input names.
    pub unit_steps: std::collections::BTreeMap<crate::FunctionId, (String, usize, Vec<String>)>,
    /// Checked private membership transitions by canonical handler name.
    pub keyed_ledgers: std::collections::BTreeMap<String, KeyedLedger>,
    /// Checked session ledgers indexed by canonical handler name.
    pub ledgers: std::collections::BTreeMap<String, Ledger>,
    /// Nullary unit methods whose only operation is an unconditional
    /// raising send. The Publish row supplies its topic and payload.
    pub senders: std::collections::BTreeSet<crate::FunctionId>,
    /// Checked Boolean functions over positional inputs and the return word.
    pub predicates: std::collections::BTreeMap<String, (usize, Condition<usize>)>,
    /// State machines or projection refusals by canonical locus name.
    pub states: std::collections::BTreeMap<String, Result<StateMachine, &'static str>>,
    /// Methods asserting @idempotent, keyed by the model's resolved function id.
    /// Each projection or refusal concerns only that method.
    pub methods: std::collections::BTreeMap<crate::FunctionId, Result<Method, &'static str>>,
    /// Callers of annotated operations, in callee-before-caller order.
    pub adapters: Vec<(crate::FunctionId, Result<Adapter, &'static str>)>,
    /// Free functions by canonical symbol.
    pub functions: std::collections::BTreeMap<String, Body>,
    /// Only primitive annotations supply range facts. A printed type
    /// name cannot distinguish a named type from a primitive.
    pub unsigned: std::collections::BTreeMap<(String, String), u8>,
    /// Param names and ABI byte widths in physical order. Unknown storage
    /// ends the prefix that can be reconstructed independently of LLVM.
    pub layouts: std::collections::BTreeMap<String, Vec<(String, Option<u32>)>>,
}

impl Facts {
    /// Whether the function writes a caller's array and its ordered
    /// steps were recorded. Its linked entry can then be held to them.
    pub fn ordered(&self, function: &str) -> bool {
        self.sequences.contains_key(function)
            || matches!(self.buffers.get(function), Some(Ok(b)) if matches!(b.source, Some(Ok(_))))
    }
}

impl Predicate {
    /// The grammar and the topology reader both pass through this gate.
    pub fn decode(word: &str, arg: Option<&str>, n: Option<i64>) -> Option<Self> {
        use Predicate::*;
        Some(match (word, arg, n) {
            ("ensures", Some(x), Some(k)) => Ensures(x.into(), k),
            ("invariant", Some(x), Some(k)) => Invariant(x.into(), k),
            ("exactly_once_session", Some(x), None) => SessionOnce(x.into()),
            ("exactly_once", Some(x), None) => ExactlyOnce(x.into()),
            ("equivalent", None, None) => Equivalent,
            ("noninterference", Some(x), None) => Noninterference(x.into()),
            ("constant_time", Some(x), None) => ConstantTime(x.into()),
            ("linearizable", Some(x), None) => Linearizable(x.into()),
            ("terminates", None, None) => Terminates,
            ("deadlock_free", None, None) => DeadlockFree,
            ("step_bound", None, Some(n)) if n > 0 => StepBound(n),
            ("deadline", None, Some(n)) if n > 0 => Deadline(n),
            ("theorem", Some(x), None) => Theorem(x.into()),
            ("refines", Some(x), None) => Refines(x.into()),
            _ => return None,
        })
    }

    pub fn parts(&self) -> (&'static str, Option<&str>, Option<i64>) {
        use Predicate::*;
        match self {
            Contract(_) => ("ensures", None, None),
            State(_) => ("invariant", None, None),
            Preserves(_) => ("preserves", None, None),
            IllFormed(_) => ("invalid_formula", None, None),
            Ensures(x, k) => ("ensures", Some(x), Some(*k)),
            Invariant(x, k) => ("invariant", Some(x), Some(*k)),
            SessionOnce(x) => ("exactly_once_session", Some(x), None),
            ExactlyOnce(x) => ("exactly_once", Some(x), None),
            Equivalent => ("equivalent", None, None),
            Noninterference(x) => ("noninterference", Some(x), None),
            ConstantTime(x) => ("constant_time", Some(x), None),
            Linearizable(x) => ("linearizable", Some(x), None),
            Terminates => ("terminates", None, None),
            DeadlockFree => ("deadlock_free", None, None),
            Budget { ns, .. } => ("deadline", None, Some(*ns)),
            StepBound(n) => ("step_bound", None, Some(*n)),
            Deadline(ns) => ("deadline", None, Some(*ns)),
            Theorem(x) => ("theorem", Some(x), None),
            Index(_) => ("theorem", None, None),
            InvalidIndex(_) => ("invalid_theorem", None, None),
            Refines(x) => ("refines", Some(x), None),
        }
    }

    pub fn operand_expression(&self) -> Option<String> {
        match self {
            Self::Budget { step, delay, .. } => Some(format!("cost({step}, {delay})")),
            Self::Index(s) => Some(s.to_string()),
            _ => self.formula().map(ToString::to_string),
        }
    }

    pub fn formula(&self) -> Option<&Formula> {
        match self {
            Self::Contract(p) | Self::State(p) | Self::Preserves(p) => Some(p),
            _ => None,
        }
    }

    pub fn arity(&self) -> (usize, usize) {
        match self {
            Self::ExactlyOnce(_) | Self::SessionOnce(_) => (0, 2),
            Self::Equivalent => (2, 0),
            Self::Index(_) | Self::InvalidIndex(_) => (0, 0),
            _ => (1, 0),
        }
    }

    pub fn render(&self, groups: &[&str], topics: &[&str]) -> Option<String> {
        if self.arity() != (groups.len(), topics.len()) {
            return None;
        }
        let (word, _, _) = self.parts();
        let args = match self {
            Self::Index(s) => s.to_string(),
            Self::InvalidIndex(_) => String::new(),
            Self::SessionOnce(x) => {
                return Some(format!(
                    "require exactly_once(topic {}, topic {}, {x}, session)",
                    topics[0], topics[1]
                ))
            }
            Self::ExactlyOnce(x) => format!("topic {}, topic {}, {x}", topics[0], topics[1]),
            Self::Equivalent => format!("{}, {}", groups[0], groups[1]),
            other => {
                let tail = match other {
                    Self::Contract(p) | Self::State(p) | Self::Preserves(p) => format!(", {p}"),
                    Self::Ensures(x, k) => format!(", result == {x} * {k}"),
                    Self::Invariant(x, k) => format!(", {x} >= {k}"),
                    Self::Budget { ns, step, delay } => format!(", {ns} ns, cost({step}, {delay})"),
                    Self::StepBound(n) => format!(", {n}"),
                    Self::Deadline(n) => format!(", {n} ns"),
                    _ => self.parts().1.map(|x| format!(", {x}")).unwrap_or_default(),
                };
                format!("all {}{tail}", groups[0])
            }
        };
        Some(format!("require {word}({args})"))
    }
}
