//! Proof-producing algebraic normalization and guarded signed-word
//! certificates over resolved value domains (`proof::meaning`).
//!
//! Carrier representation never overrides semantic meaning: distinct
//! identities admit no arithmetic, descriptive quantity ranges supply no
//! value bounds, and unconditional modular cancellation holds only on
//! wrapping 64-bit signed words (`Carrier::INT`).
use crate::{
    proof::{
        meaning::{Carrier, Kind, Meaning, Meanings, Ratio, Slot},
        Compare, Condition, Term,
    },
    FunctionId,
};
use std::collections::BTreeMap;

/// Why a declaration, slot or cross-function comparison cannot enter
/// arithmetic normalization.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DomainError {
    MissingSignature(FunctionId),
    UnknownMeaning(String),
    DistinctIdentity(String),
    NonArithmetic(String),
    UnsupportedCarrierWidth(u32),
    InvalidRange { name: String, lo: i128, hi: i128 },
    IncompatibleRange {
        left: Option<(i128, i128)>,
        right: Option<(i128, i128)>,
    },
    IncompatibleCarrier { left: Carrier, right: Carrier },
    IncompatibleKind { left: Option<Kind>, right: Option<Kind> },
    IncompatibleDimension { left: Option<String>, right: Option<String> },
    IncompatibleScale { left: Option<Ratio>, right: Option<Ratio> },
    IncompatibleOrigin {
        left_frame: Option<String>,
        left_origin: Option<Ratio>,
        right_frame: Option<String>,
        right_origin: Option<Ratio>,
    },
    LossyConversion { start: u32, end: u32 },
    FallibleSignature(FunctionId),
    ReturnMismatch(FunctionId),
    MissingExpressions(FunctionId),
}

impl std::fmt::Display for DomainError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::MissingSignature(id) => write!(f, "missing resolved signature for function #{}", id.0),
            Self::UnknownMeaning(s) => write!(f, "slot `{s}` has unresolved meaning"),
            Self::DistinctIdentity(s) => write!(f, "distinct identity `{s}` admits no arithmetic"),
            Self::NonArithmetic(s) => write!(f, "slot `{s}` has non-arithmetic domain"),
            Self::UnsupportedCarrierWidth(w) => write!(f, "unsupported integer width {w}"),
            Self::InvalidRange { name, lo, hi } => {
                write!(f, "invalid enforced range [{lo}, {hi}) on `{name}`")
            }
            Self::IncompatibleRange { left, right } => {
                write!(f, "incompatible enforced ranges {left:?} and {right:?}")
            }
            Self::IncompatibleCarrier { left, right } => {
                write!(f, "incompatible carriers {left:?} and {right:?}")
            }
            Self::IncompatibleKind { left, right } => {
                write!(f, "incompatible scalar kinds {left:?} and {right:?}")
            }
            Self::IncompatibleDimension { left, right } => {
                write!(f, "incompatible unit dimensions {left:?} and {right:?}")
            }
            Self::IncompatibleScale { left, right } => {
                write!(f, "incompatible denomination scales {left:?} and {right:?}")
            }
            Self::IncompatibleOrigin {
                left_frame,
                left_origin,
                right_frame,
                right_origin,
            } => write!(
                f,
                "incompatible point frames ({left_frame:?} @ {left_origin:?} vs {right_frame:?} @ {right_origin:?})"
            ),
            Self::LossyConversion { start, end } => {
                write!(f, "unmodeled narrowing or policy conversion at {start}..{end}")
            }
            Self::FallibleSignature(id) => {
                write!(f, "fallible signature on function #{} requires error-channel evidence", id.0)
            }
            Self::ReturnMismatch(id) => {
                write!(f, "return projection mismatch or cast on function #{}", id.0)
            }
            Self::MissingExpressions(id) => {
                write!(f, "missing checked expression sites on function #{}", id.0)
            }
        }
    }
}

/// Resolved semantic domain and physical carrier of one positional input or result.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InputDomain {
    /// Canonical value meaning from `Meanings`.
    pub meaning: Meaning,
    /// Machine integer width, signedness and overflow behavior.
    pub carrier: Carrier,
    /// Enforced half-open bounds `[lo, hi)` from `Kind::Range` (without identity).
    /// Descriptive ranges on `Kind::Quantity` / `Kind::Point` are never copied here.
    pub range: Option<(i128, i128)>,
    /// Declared scalar kind, if backed by a unit or refinement declaration.
    pub kind: Option<Kind>,
    /// Reference unit of the unit component, or `"1"` for dimensionless quantities.
    pub dimension: Option<String>,
    /// Declared denomination symbol for `Kind::Quantity` / `Kind::Point`.
    pub unit: Option<String>,
    /// Exact value of one count in the dimension's reference unit.
    pub scale: Option<Ratio>,
    /// Origin frame declaration for `Kind::Point`.
    pub frame: Option<String>,
    /// Point zero offset in the dimension's reference unit.
    pub origin: Option<Ratio>,
}

impl InputDomain {
    /// Standard signed 64-bit wrapping `Int` word with no unit or range refinement.
    pub fn int_word() -> Self {
        Self {
            meaning: Meaning::Integer(Carrier::INT),
            carrier: Carrier::INT,
            range: None,
            kind: None,
            dimension: None,
            unit: None,
            scale: None,
            frame: None,
            origin: None,
        }
    }

    /// Inclusive `(min, max)` representable bounds of the underlying machine carrier.
    pub fn carrier_bounds(&self) -> Result<(i128, i128), DomainError> {
        let bits = self.carrier.bits;
        if bits == 0 || bits > 64 {
            return Err(DomainError::UnsupportedCarrierWidth(bits));
        }
        if self.carrier.signed {
            let min = -(1_i128 << (bits - 1));
            let max = (1_i128 << (bits - 1)) - 1;
            Ok((min, max))
        } else {
            let max = if bits == 64 {
                i128::from(u64::MAX)
            } else {
                (1_i128 << bits) - 1
            };
            Ok((0, max))
        }
    }

    /// Whether unconditional modular ring arithmetic in `Z/2^64Z` is sound on this slot.
    pub fn is_wrapping_i64(&self) -> bool {
        self.carrier == Carrier::INT
    }

    /// Resolve a slot through `Meanings::arithmetic`, preserving identity, range,
    /// denomination scale, dimension, point frame/origin and overflow semantics.
    pub fn from_slot(meanings: &Meanings, slot: &Slot) -> Result<Self, DomainError> {
        if slot.ty == Meaning::Unknown {
            return Err(DomainError::UnknownMeaning(slot.name.clone()));
        }
        if let Some(s) = meanings.scalar(&slot.ty) {
            if s.kind == Kind::Identity || s.identity.is_some() {
                return Err(DomainError::DistinctIdentity(s.declaration.clone()));
            }
        }
        let Some(domain) = meanings.arithmetic(slot) else {
            return Err(DomainError::NonArithmetic(slot.name.clone()));
        };
        let mut out = Self {
            meaning: slot.ty.clone(),
            carrier: domain.carrier,
            range: None,
            kind: domain.scalar.map(|s| s.kind),
            dimension: domain.scalar.and_then(|s| s.dimension.clone()),
            unit: domain.scalar.and_then(|s| s.unit.clone()),
            scale: domain.scalar.and_then(|s| s.scale.clone()),
            frame: domain.scalar.and_then(|s| s.frame.clone()),
            origin: domain.scalar.and_then(|s| s.origin.clone()),
        };
        let (cmin, cmax) = out.carrier_bounds()?;
        if let Some(s) = domain.scalar {
            // Only `Kind::Range` (without an identity root) enforces its half-open
            // range at runtime; a quantity's range is descriptive headroom metadata.
            if s.kind == Kind::Range && s.identity.is_none() {
                if let Some((lo, hi)) = s.range {
                    if lo >= hi || lo < cmin || hi - 1 > cmax {
                        return Err(DomainError::InvalidRange {
                            name: s.declaration.clone(),
                            lo,
                            hi,
                        });
                    }
                    out.range = Some((lo, hi));
                }
            }
        }
        Ok(out)
    }

    /// Resolve parameter domains and result domain of a function from `Meanings`.
    pub fn from_function(
        meanings: &Meanings,
        id: FunctionId,
    ) -> Result<(Vec<Self>, Option<Self>), DomainError> {
        let sig = meanings
            .functions
            .get(&id)
            .ok_or(DomainError::MissingSignature(id))?;
        if sig.error.is_some() {
            return Err(DomainError::FallibleSignature(id));
        }
        let params = sig
            .params
            .iter()
            .map(|slot| Self::from_slot(meanings, slot))
            .collect::<Result<Vec<_>, _>>()?;
        let result = match &sig.result.ty {
            Meaning::Unit | Meaning::Bool => None,
            _ => Some(Self::from_slot(meanings, &sig.result)?),
        };
        Ok((params, result))
    }

    /// Verify that an expression span in `function` resolves to an arithmetic
    /// meaning compatible with `expected` when required.
    pub fn check_expression(
        meanings: &Meanings,
        function: FunctionId,
        start: u32,
        end: u32,
    ) -> Result<Self, DomainError> {
        let Some(ty) = meanings.expression(function, start, end) else {
            return Err(DomainError::UnknownMeaning(format!("{start}..{end}")));
        };
        let slot = Slot {
            name: format!("{start}..{end}"),
            ty: ty.clone(),
            provenance: crate::ProvenanceId(0),
        };
        Self::from_slot(meanings, &slot)
    }

    /// Two domains are interchangeable in a value equality or inequality only
    /// when their carriers, scalar kinds, unit dimensions, denomination scales,
    /// and point origins agree. Range refinements over the same carrier and
    /// unit share their arithmetic interpretation.
    pub fn check_compatible(&self, other: &Self) -> Result<(), DomainError> {
        if self.carrier != other.carrier {
            return Err(DomainError::IncompatibleCarrier {
                left: self.carrier,
                right: other.carrier,
            });
        }
        let norm_kind = |k: Option<Kind>| match k {
            Some(Kind::Range) => None,
            other => other,
        };
        if norm_kind(self.kind) != norm_kind(other.kind) {
            return Err(DomainError::IncompatibleKind {
                left: self.kind,
                right: other.kind,
            });
        }
        if self.dimension != other.dimension {
            return Err(DomainError::IncompatibleDimension {
                left: self.dimension.clone(),
                right: other.dimension.clone(),
            });
        }
        if self.scale != other.scale {
            return Err(DomainError::IncompatibleScale {
                left: self.scale.clone(),
                right: other.scale.clone(),
            });
        }
        if self.frame != other.frame || self.origin != other.origin {
            return Err(DomainError::IncompatibleOrigin {
                left_frame: self.frame.clone(),
                left_origin: self.origin.clone(),
                right_frame: other.frame.clone(),
                right_origin: other.origin.clone(),
            });
        }
        Ok(())
    }

    /// Human-readable label of this domain's resolved meaning for diagnostics.
    pub fn meaning_label(&self) -> String {
        match &self.meaning {
            Meaning::Integer(c) => {
                format!("{}{}", if c.signed { "I" } else { "U" }, c.bits)
            }
            Meaning::Scalar(s)
            | Meaning::Record(s)
            | Meaning::Enum(s)
            | Meaning::Locus(s) => s.clone(),
            Meaning::Array(_, _) => "array".to_string(),
            Meaning::Bounded(_, _) => "bounded".to_string(),
            Meaning::Tuple(_) => "tuple".to_string(),
            Meaning::Decimal(scale) => format!("decimal({scale})"),
            Meaning::Float => "Float".to_string(),
            Meaning::Bool => "Bool".to_string(),
            Meaning::Unit => "Unit".to_string(),
            Meaning::Unknown => "unknown".to_string(),
        }
    }

    /// Signature-level domain equality for function equivalence: requires
    /// compatible carrier, scalar kind, unit dimension, denomination scale,
    /// point origin and identical enforced runtime range `[lo, hi)`.
    pub fn check_signature_compatible(&self, other: &Self) -> Result<(), DomainError> {
        self.check_compatible(other)?;
        if self.range != other.range {
            return Err(DomainError::IncompatibleRange {
                left: self.range,
                right: other.range,
            });
        }
        Ok(())
    }
}

/// Deterministic resource limits for algebraic normalization and proof discovery.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    /// Maximum polynomial operations per query.
    pub max_steps: usize,
    /// Maximum total monomial degree during expansion.
    pub max_degree: usize,
    /// Maximum nonzero monomials per polynomial.
    pub max_monomials: usize,
    /// Maximum active comparison assumptions in one branch.
    pub max_facts: usize,
    /// Maximum distinct comparison endpoint terms in saturation.
    pub max_terms: usize,
    /// Maximum Fourier-Motzkin / linear elimination steps per obligation.
    pub max_linear_steps: usize,
    /// Maximum logical and branch-splitting recursion depth.
    pub max_depth: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            max_steps: 4096,
            max_degree: 16,
            max_monomials: 128,
            max_facts: 64,
            max_terms: 48,
            max_linear_steps: 2048,
            max_depth: 32,
        }
    }
}

/// An atom in a `Z/2^64Z` commutative-ring polynomial.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum RingAtom {
    Input(usize),
    Opaque(Term),
}

/// Sorted non-decreasing sequence of `RingAtom` indices.
pub type Monomial = Vec<usize>;

/// Canonical sparse multivariate polynomial over `Z/2^64Z` (nonzero coefficients only).
pub type RingPoly = BTreeMap<Monomial, u64>;

/// One polynomial multiplier applied to an active positive equality assumption `u == v`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IdealFactor {
    /// Index of the positive equality assumption `u == v` in the active branch context.
    pub hypothesis: usize,
    /// Multiplier polynomial `q_k` applied to `u - v` in `Z/2^64Z`.
    pub multiplier: RingPoly,
}

/// Certificate that `lhs - rhs == sum_k multiplier_k * (u_k - v_k)` in `Z/2^64Z`.
/// Odd-unit multiplicative cancellations (`c * a == c * b => a == b` for odd `c`)
/// encode `c^{-1} mod 2^64` directly in `multiplier`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RingCert {
    /// Ordered variable and opaque-subterm atoms referenced by the polynomials.
    pub atoms: Vec<RingAtom>,
    /// Linear combination over active equality assumptions, empty for pure identities.
    pub factors: Vec<IdealFactor>,
}

/// Integer linear inequality `sum_{(i, c)} c * z_i + constant >= 0` over `SignedNode` slots.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct LinIneq {
    /// Nonzero variable coefficients keyed by `SignedNode` index.
    pub coeffs: BTreeMap<usize, i128>,
    /// Additive constant term.
    pub constant: i128,
}

impl LinIneq {
    pub fn from_terms(terms: &[(usize, i128)], constant: i128) -> Option<Self> {
        let mut coeffs = BTreeMap::new();
        for &(i, c) in terms {
            if c == 0 {
                continue;
            }
            let next = coeffs.get(&i).copied().unwrap_or(0_i128).checked_add(c)?;
            if next == 0 {
                coeffs.remove(&i);
            } else {
                coeffs.insert(i, next);
            }
        }
        Some(Self { coeffs, constant })
    }

    pub fn negate(&self) -> Option<Self> {
        let mut coeffs = BTreeMap::new();
        for (&i, &c) in &self.coeffs {
            coeffs.insert(i, c.checked_neg()?);
        }
        let constant = self.constant.checked_neg()?.checked_sub(1)?;
        Some(Self { coeffs, constant })
    }
}

/// One step in a reflected Farkas / Chvátal-Gomory refutation DAG.
/// Index `0` of `Hyp` addresses the negated target inequality; `1 + j`
/// addresses `used_facts[j]` in the enclosing `LinRefuteCert`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LinStep {
    Hyp(usize),
    Combine {
        left: usize,
        scale_left: u128,
        right: usize,
        scale_right: u128,
    },
    Divide {
        step: usize,
        divisor: u128,
    },
    Weaken {
        step: usize,
        slack: u128,
    },
}

/// Refutation certificate proving a target `LinIneq` by deriving `0 + c >= 0` (`c < 0`)
/// from `target.negate()` and `used_facts` (each strictly earlier in stratification order).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LinRefuteCert {
    /// Indices into `SignedProof.base_facts` (each strictly earlier in stratification order).
    pub used_facts: Vec<usize>,
    /// Reflected DAG steps deriving a negative constant inequality from `target.negate()` and `used_facts`.
    pub steps: Vec<LinStep>,
    /// Step index in `steps` whose derived inequality has empty `coeffs` and `constant == contradiction_const`.
    pub contradiction_step: usize,
    /// Negative derived constant (`< 0`) witnessing refutation of `¬target`.
    pub contradiction_const: i128,
}

/// Stratified word-to-integer (`SignedFits`) node. Every index into `nodes` or `base_facts`
/// referenced inside a node's certificates must be strictly earlier.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SignedNode {
    Input(usize),
    Literal(i64),
    Neg {
        operand: usize,
        no_overflow: LinRefuteCert,
    },
    Add {
        left: usize,
        right: usize,
        lo: LinRefuteCert,
        hi: LinRefuteCert,
    },
    Sub {
        left: usize,
        right: usize,
        lo: LinRefuteCert,
        hi: LinRefuteCert,
    },
    Scale {
        factor: i64,
        scale_on_left: bool,
        operand: usize,
        lo: LinRefuteCert,
        hi: LinRefuteCert,
    },
    Square {
        left: usize,
        right: usize,
        bound: i64,
        lo: LinRefuteCert,
        hi: LinRefuteCert,
    },
    MulBounded {
        left: usize,
        right: usize,
        lx: i64,
        ux: i64,
        ly: i64,
        uy: i64,
        pmin: i64,
        pmax: i64,
        left_lo: LinRefuteCert,
        left_hi: LinRefuteCert,
        right_lo: LinRefuteCert,
        right_hi: LinRefuteCert,
    },
    /// Transport `SignedFits` from `simplified` back to `original` via a `BitVec 64`
    /// ring equality `original == word(simplified)`. Valid only on `Carrier::INT`.
    Rewrite {
        original: Term,
        simplified: usize,
        ring_eq: RingCert,
    },
}

/// Sign justification for guarded integral multiplicative cancellation
/// over non-overflowing products `c * a` and `c * b`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CancelKind {
    Positive {
        strict: bool,
        factor_pos: LinRefuteCert,
        prod_cmp: LinRefuteCert,
    },
    Negative {
        strict: bool,
        factor_neg: LinRefuteCert,
        prod_cmp: LinRefuteCert,
    },
    NonZeroEq {
        upper: bool,
        nz_hypothesis: usize,
        factor_on_left_in_hyp: bool,
        prod_le: LinRefuteCert,
        prod_ge: LinRefuteCert,
    },
}

/// Provenance of one base integer inequality `LinIneq` in a `SignedProof`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BaseFact {
    CarrierLower { node: usize },
    CarrierUpper { node: usize },
    TypeRangeLower { node: usize },
    TypeRangeUpper { node: usize },
    LiteralExact { node: usize, upper: bool },
    DefAdd { node: usize, upper: bool },
    DefSub { node: usize, upper: bool },
    DefNeg { node: usize, upper: bool },
    DefScale { node: usize, upper: bool },
    SquareLower { node: usize },
    SquareUpper { node: usize },
    MulLower { node: usize },
    MulUpper { node: usize },
    Assumption {
        hypothesis: usize,
        left_node: usize,
        right_node: usize,
        eq_upper: bool,
    },
    IntegralCancel {
        factor_node: usize,
        left_node: usize,
        right_node: usize,
        mul_left_node: usize,
        mul_right_node: usize,
        kind: CancelKind,
    },
}

/// Terminal judgment of a `SignedProof`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SignedConclusion {
    /// Active assumptions + bounds are contradictory (`0 + c >= 0` with `c < 0`).
    Contradiction(LinRefuteCert),
    /// Certifies only that `left_node` and `right_node` (and all their subterms) fit
    /// within the carrier bounds without overflow; valid only inside [`WellDefined`].
    Defined {
        /// Certified node index of the left comparison endpoint (or checked subterm).
        left_node: usize,
        /// Certified node index of the right comparison endpoint (or checked subterm).
        right_node: usize,
    },
    /// Proves `Le`, `Lt`, `Ge` or `Gt` between `left_node` and `right_node`.
    Order {
        /// Order operator (`Le`, `Lt`, `Ge` or `Gt`).
        op: Compare,
        /// Certified node index of the left comparison endpoint.
        left_node: usize,
        /// Certified node index of the right comparison endpoint.
        right_node: usize,
        /// Linear refutation certificate of the negated order target.
        cert: LinRefuteCert,
    },
    /// Proves `Eq` via `z_l <= z_r` and `z_r <= z_l`.
    Equal {
        /// Certified node index of the left comparison endpoint.
        left_node: usize,
        /// Certified node index of the right comparison endpoint.
        right_node: usize,
        /// Refutation certificate for `z_l <= z_r`.
        le_cert: LinRefuteCert,
        /// Refutation certificate for `z_r <= z_l`.
        ge_cert: LinRefuteCert,
    },
    /// Proves `Ne` via `z_l < z_r` (`greater == false`) or `z_l > z_r` (`greater == true`).
    NotEqual {
        /// Certified node index of the left comparison endpoint.
        left_node: usize,
        /// Certified node index of the right comparison endpoint.
        right_node: usize,
        /// `false` for `z_l < z_r`, `true` for `z_l > z_r`.
        greater: bool,
        /// Refutation certificate for the strict order direction.
        cert: LinRefuteCert,
    },
}

/// Complete stratified certificate for one signed inequality, equality, disequality
/// or dead-branch contradiction.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SignedProof {
    /// Stratified `SignedFits` nodes in strict topological order.
    pub nodes: Vec<SignedNode>,
    /// Base integer inequalities paired with the count of `nodes` certified when admitted.
    pub base_facts: Vec<(usize, BaseFact)>,
    /// Final order, equality, disequality, definedness or contradiction judgment.
    pub conclusion: SignedConclusion,
}

/// Certificate that evaluating a `Condition<usize>` cannot trigger an intermediate
/// carrier overflow violation (`Overflow::Violate`) under active branch assumptions.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WellDefined {
    /// Every reachable comparison resolves to wrapping 64-bit `Carrier::INT`
    /// (or is `Condition::Bool`), so evaluation is total.
    Total,
    /// Active branch assumptions prove `Condition::Bool(false)`, so this site is unreachable.
    Unreachable(Box<Derivation>),
    /// `Condition::Compare` whose endpoints and intermediate arithmetic nodes have
    /// certified `SignedFits` carrier bounds (concluding `Defined` or `Contradiction`).
    Compare(Box<SignedProof>),
    /// Definedness of `Condition::Not(inner)`.
    Not(Box<Self>),
    /// Left operand `a` of `And(a, b)` / `Or(a, b)` / `Implies(a, b)` evaluates cleanly
    /// to its short-circuiting truth value, so `b` is never evaluated.
    AlwaysShortCircuits(Box<Derivation>),
    /// Left-to-right short-circuit definedness for `And(a, b)`, `Or(a, b)` or `Implies(a, b)`.
    ShortCircuit {
        /// Definedness of the left operand `a`.
        left: Box<Self>,
        /// Definedness of the right operand `b` assuming `a` did not short-circuit.
        right: Box<Self>,
    },
    /// Branch split on an inner `Term::If` or `Term::Repeat` guard inside a comparison.
    Branch {
        /// Inner branch condition (`p` for `Term::If(p, ..)`, `n > 0` for `Term::Repeat(n, ..)`).
        guard: Condition<usize>,
        /// Definedness of `guard` itself.
        guard_defined: Box<Self>,
        /// Definedness certificates for any `Term::Repeat` step `x` on `Overflow::Violate`
        /// erased when `guard` (`n > 0`) evaluates to `false`.
        erased_defined: Vec<SignedProof>,
        /// Definedness of the condition with `guard` rewritten to `true` under `(guard, true)`.
        when_true: Box<Self>,
        /// Definedness of the condition with `guard` rewritten to `false` under `(guard, false)`.
        when_false: Box<Self>,
    },
}

/// Structured proof derivation over Boolean connectives, branch splits,
/// wrapping ring normalization and guarded signed arithmetic.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Derivation {
    BoolLiteral,
    ExactAssumption(usize),
    Not(Box<Self>),
    Both(Box<Self>, Box<Self>),
    Either {
        /// `true` when proving the left operand (which short-circuits the right operand);
        /// `false` when proving the right operand after evaluating the left operand.
        left: bool,
        /// Required (`Some`) when `left == false` to prove the evaluated left operand cannot trap;
        /// `None` when `left == true`.
        left_defined: Option<Box<WellDefined>>,
        /// Derivation of the selected operand.
        proof: Box<Self>,
    },
    VacuousImplies(Box<Self>),
    Implies {
        /// Proof that evaluating the implication premise cannot trap before assuming it holds.
        premise_defined: Box<WellDefined>,
        /// Derivation of the consequent assuming the premise holds.
        body: Box<Self>,
    },
    ClassicalSplit {
        /// Decidable comparison or proposition split by excluded middle without term rewriting.
        hypothesis: Condition<usize>,
        /// Proof that `hypothesis` evaluates without trapping on checked carriers.
        defined: Box<WellDefined>,
        /// Derivation of the goal assuming `hypothesis` holds.
        when_true: Box<Self>,
        /// Derivation of the goal assuming `hypothesis` is false.
        when_false: Box<Self>,
    },
    CaseSplit {
        /// Inner `Term::If` or `Term::Repeat` guard condition being split.
        guard: Condition<usize>,
        /// Proof that evaluating `guard` cannot trap.
        guard_defined: Box<WellDefined>,
        /// Definedness certificates for any `Term::Repeat` step `x` on `Overflow::Violate`
        /// erased when `guard` (`n > 0`) evaluates to `false`.
        erased_defined: Vec<SignedProof>,
        /// Derivation of the rewritten goal assuming `guard` holds.
        when_true: Box<Self>,
        /// Derivation of the rewritten goal assuming `guard` is false.
        when_false: Box<Self>,
    },
    DeadBranch {
        /// Inner `Term::If` or `Term::Repeat` guard condition whose opposite branch is unreachable.
        guard: Condition<usize>,
        /// Truth value of `guard` proved by `dead_proof`.
        live_polarity: bool,
        /// Definedness certificates for any `Term::Repeat` step `x` on `Overflow::Violate`
        /// erased when `live_polarity == false`.
        erased_defined: Vec<SignedProof>,
        /// Proof that `guard` evaluates cleanly to `live_polarity`.
        dead_proof: Box<Self>,
        /// Derivation of the rewritten goal under `(guard, live_polarity)`.
        live_proof: Box<Self>,
    },
    RingEq(RingCert),
    RingNeConst {
        cert: RingCert,
        constant: u64,
    },
    RingContradiction {
        hypothesis: usize,
        cert: RingCert,
        constant: u64,
    },
    Signed(Box<SignedProof>),
}

/// Self-contained compiler-generated algebraic proof package for one closed `Condition<usize>`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Proof {
    /// Resolved domains for positional inputs `0..domains.len()`.
    pub domains: Vec<InputDomain>,
    /// Optional resolved return-slot domain of the subject function, preserving
    /// its carrier and unit metadata even for nullary functions (`domains.is_empty()`).
    pub result_domain: Option<InputDomain>,
    /// Original unnormalized verification condition proved by `root`.
    pub goal: Condition<usize>,
    /// Compiler-generated derivation tree.
    pub root: Derivation,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        proof::meaning::{Overflow, Scalar, Signature},
        ProvenanceId,
    };

    fn base_scalar(name: &str, kind: Kind, carrier: Carrier) -> Scalar {
        Scalar {
            declaration: name.into(),
            provenance: Some(ProvenanceId(1)),
            carrier,
            kind,
            parent: None,
            identity: None,
            range: None,
            principal: kind == Kind::Quantity,
            of: None,
            dimension: None,
            unit: None,
            multiple: None,
            scale: None,
            frame: None,
            origin: None,
            rounding: None,
        }
    }

    #[test]
    fn domains_preserve_identities_ranges_units_and_carriers() {
        let mut meanings = Meanings::default();

        let mut order_id = base_scalar("OrderId", Kind::Identity, Carrier::INT);
        order_id.identity = Some("OrderId".into());
        meanings.scalars.insert("OrderId".into(), order_id);

        let mut seq_no = base_scalar("SeqNo", Kind::Range, Carrier::INT);
        seq_no.identity = Some("OrderId".into());
        seq_no.range = Some((0, 65536));
        meanings.scalars.insert("SeqNo".into(), seq_no);

        let mut byte = base_scalar("Byte", Kind::Range, Carrier::INT);
        byte.range = Some((0, 256));
        meanings.scalars.insert("Byte".into(), byte);

        let mut cents = base_scalar("Money", Kind::Quantity, Carrier::INT);
        cents.dimension = Some("cent".into());
        cents.scale = Some(Ratio {
            numerator: "1".into(),
            denominator: "1".into(),
        });
        // Descriptive quantity range must NOT become an enforced value bound.
        cents.range = Some((0, 1_000_000));
        meanings.scalars.insert("Money".into(), cents);

        let mut dollars = base_scalar("Dollars", Kind::Quantity, Carrier::INT);
        dollars.dimension = Some("cent".into());
        dollars.scale = Some(Ratio {
            numerator: "100".into(),
            denominator: "1".into(),
        });
        meanings.scalars.insert("Dollars".into(), dollars);

        let mut duration = base_scalar("Duration", Kind::Quantity, Carrier::INT);
        duration.dimension = Some("ns".into());
        duration.scale = Some(Ratio {
            numerator: "1".into(),
            denominator: "1".into(),
        });
        meanings.scalars.insert("Duration".into(), duration);

        let u64_carrier = Carrier {
            bits: 64,
            signed: false,
            overflow: Overflow::Violate,
        };
        let mut wei = base_scalar("Wei", Kind::Quantity, u64_carrier);
        wei.dimension = Some("wei".into());
        wei.scale = Some(Ratio {
            numerator: "1".into(),
            denominator: "1".into(),
        });
        meanings.scalars.insert("Wei".into(), wei);

        let slot = |name: &str, ty: Meaning| Slot {
            name: name.into(),
            ty,
            provenance: ProvenanceId(1),
        };

        // Distinct identities and identity-refined ranges reject arithmetic.
        assert!(matches!(
            InputDomain::from_slot(&meanings, &slot("id", Meaning::Scalar("OrderId".into()))),
            Err(DomainError::DistinctIdentity(_))
        ));
        assert!(matches!(
            InputDomain::from_slot(&meanings, &slot("seq", Meaning::Scalar("SeqNo".into()))),
            Err(DomainError::DistinctIdentity(_))
        ));
        assert!(matches!(
            InputDomain::from_slot(&meanings, &slot("u", Meaning::Unknown)),
            Err(DomainError::UnknownMeaning(_))
        ));

        // Enforced `Range` retains bounds; descriptive `Quantity` range does not.
        let byte_dom =
            InputDomain::from_slot(&meanings, &slot("b", Meaning::Scalar("Byte".into()))).unwrap();
        assert_eq!(byte_dom.range, Some((0, 256)));
        assert!(byte_dom.is_wrapping_i64());

        let cents_dom =
            InputDomain::from_slot(&meanings, &slot("m", Meaning::Scalar("Money".into()))).unwrap();
        assert_eq!(cents_dom.range, None);

        let dollars_dom =
            InputDomain::from_slot(&meanings, &slot("d", Meaning::Scalar("Dollars".into())))
                .unwrap();
        let dur_dom =
            InputDomain::from_slot(&meanings, &slot("t", Meaning::Scalar("Duration".into())))
                .unwrap();
        let wei_dom =
            InputDomain::from_slot(&meanings, &slot("w", Meaning::Scalar("Wei".into()))).unwrap();

        // Plain Int and Byte (`Int { range: 0..256 }`) share arithmetic interpretation.
        assert!(byte_dom.check_compatible(&InputDomain::int_word()).is_ok());

        // Quantity vs plain Int, cent vs USD scale, cent vs ns dimension, and Int vs U64 fail.
        assert!(matches!(
            cents_dom.check_compatible(&InputDomain::int_word()),
            Err(DomainError::IncompatibleKind { .. })
        ));
        assert!(matches!(
            cents_dom.check_compatible(&dollars_dom),
            Err(DomainError::IncompatibleScale { .. })
        ));
        assert!(matches!(
            cents_dom.check_compatible(&dur_dom),
            Err(DomainError::IncompatibleDimension { .. })
        ));
        assert!(matches!(
            cents_dom.check_compatible(&wei_dom),
            Err(DomainError::IncompatibleCarrier { .. })
        ));
        assert!(!wei_dom.is_wrapping_i64());
        assert_eq!(
            wei_dom.carrier_bounds().unwrap(),
            (0, i128::from(u64::MAX))
        );

        meanings.functions.insert(
            FunctionId(0),
            Signature {
                name: "charge".into(),
                params: vec![slot("m", Meaning::Scalar("Money".into()))],
                result: slot("result", Meaning::Scalar("Money".into())),
                error: None,
                provenance: ProvenanceId(1),
            },
        );
        let (params, ret) = InputDomain::from_function(&meanings, FunctionId(0)).unwrap();
        assert_eq!(params.len(), 1);
        assert_eq!(ret.unwrap(), cents_dom);
    }
}
