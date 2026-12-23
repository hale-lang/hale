//! Resolved value domains for proof projection. Two domains can share a
//! machine representation without sharing any legal operations.
use crate::{FunctionId, ProvenanceId, TopicId};
use std::collections::BTreeMap;

/// Behavior of the ordinary integer +, - and * operators on overflow.
/// Explicit wrapping and checked operations and division have their own rules.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Overflow {
    Wrap,
    Violate,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Carrier {
    pub bits: u32,
    pub signed: bool,
    pub overflow: Overflow,
}

impl Carrier {
    pub const INT: Self = Self {
        bits: 64,
        signed: true,
        overflow: Overflow::Wrap,
    };
}

/// Scalar and record keys are canonical identities within this model.
/// Compare the meaning before using the carrier. Unknown gives no equality
/// or interchangeability evidence, even against another unknown.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Meaning {
    Integer(Carrier),
    Scalar(String),
    Record(String),
    /// Canonical enum declaration. Payload positions depend on the variant.
    Enum(String),
    Locus(String),
    Array(Box<Meaning>, Option<u64>),
    Bounded(Box<Meaning>, u64),
    Tuple(Vec<Meaning>),
    Decimal(u8),
    Float,
    Bool,
    Unit,
    Unknown,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Identity,
    Range,
    Quantity,
    Point,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Rounding {
    Floor,
    Ceil,
    Trunc,
    HalfEven,
    HalfUp,
}

/// Exact reduced fraction. Decimal integer strings preserve arbitrary
/// precision unit ratios across the source-independent model boundary.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Ratio {
    pub numerator: String,
    pub denominator: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Scalar {
    /// The declaration supplying this meaning, including for a synthesized
    /// denomination. Standard library rows have no user file offsets.
    pub declaration: String,
    pub provenance: Option<ProvenanceId>,
    pub carrier: Carrier,
    pub kind: Kind,
    pub parent: Option<String>,
    /// The identity itself or the identity a range refines.
    pub identity: Option<String>,
    /// Half-open. A quantity's stated range is descriptive only.
    pub range: Option<(i128, i128)>,
    pub principal: bool,
    pub of: Option<String>,
    /// The component's reference unit, or "1" for dimensionless quantities.
    pub dimension: Option<String>,
    /// Unit and exact multiple in the denomination.
    pub unit: Option<String>,
    pub multiple: Option<Ratio>,
    /// One count's value in the dimension's reference unit.
    pub scale: Option<Ratio>,
    /// A point's frame and its zero in the same reference unit.
    pub frame: Option<String>,
    pub origin: Option<Ratio>,
    pub rounding: Option<Rounding>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Slot {
    pub name: String,
    pub ty: Meaning,
    pub provenance: ProvenanceId,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Signature {
    pub name: String,
    pub params: Vec<Slot>,
    pub result: Slot,
    /// The failure channel, when declared, is separate from the return value.
    pub error: Option<Slot>,
    pub provenance: ProvenanceId,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Site {
    Cast(u32),
    Value,
    Divide,
    Printed,
    Operator,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConversionKind {
    Total,
    Widening,
    Narrowing,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Policy {
    Substitute,
    Clamp,
    Wrap,
    Handler,
    Raise,
    Fail,
    Discard,
    Round { policy: Rounding, from_type: bool },
}

/// A checked conversion, including its evaluation path through defaults.
/// A conversion with a factor computes (x * numerator + offset) / denominator.
/// The recorded policy specifies how the source handles a narrowing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Conversion {
    pub provenance: ProvenanceId,
    pub start: u32,
    pub end: u32,
    pub path: Vec<u32>,
    pub site: Site,
    pub from: Meaning,
    pub to: Meaning,
    pub kind: ConversionKind,
    pub range: Option<(i128, i128)>,
    pub policy: Option<Policy>,
    pub scale: Option<Ratio>,
    pub offset: i64,
    pub count: Option<i128>,
    pub split: Option<i128>,
    pub printed: Option<String>,
}

/// Arithmetic uses a carrier under the scalar's operator restrictions.
/// The result and operand conversions come from the selected expression.
#[derive(Clone, Copy, Debug)]
pub struct Domain<'a> {
    pub carrier: Carrier,
    pub scalar: Option<&'a Scalar>,
}

/// Resolved operator and parameter identities of a single scalar result.
/// This is syntax over positional inputs. Domain, overflow and conversion
/// semantics still come from the checked signature and operation sites.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Returned {
    Expression(super::Term),
    Cast { site: u32, input: super::Term },
}

/// A single case of a resolved, monomorphic sum. Payloads are ordered
/// as written. A recursive field refers back to its named declaration.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Variant {
    /// Case name in the enclosing declaration.
    pub name: String,
    /// Source of this case, independent of its machine discriminant.
    pub provenance: ProvenanceId,
    /// One resolved domain for each positional field. No fields for unit cases.
    pub fields: Vec<Meaning>,
}

#[derive(Clone, Debug, Default)]
pub struct Meanings {
    pub returns: BTreeMap<FunctionId, Returned>,
    pub functions: BTreeMap<FunctionId, Signature>,
    pub topics: BTreeMap<TopicId, Slot>,
    pub keys: BTreeMap<TopicId, String>,
    /// Enum cases in source order, scoped by canonical declaration.
    pub enums: BTreeMap<String, Vec<Variant>>,
    pub records: BTreeMap<String, BTreeMap<String, Slot>>,
    pub loci: BTreeMap<String, BTreeMap<String, Slot>>,
    pub scalars: BTreeMap<String, Scalar>,
    pub conversions: BTreeMap<FunctionId, Vec<Conversion>>,
    /// Monomorphic expression results indexed by function and bundle offsets.
    pub expressions: BTreeMap<(FunctionId, u32, u32), Meaning>,
}

impl Meanings {
    /// Where a caller has only the canonical name, require uniqueness.
    pub fn signature(&self, name: &str) -> Option<&Signature> {
        let mut matches = self.functions.values().filter(|s| s.name == name);
        let first = matches.next()?;
        matches.next().is_none().then_some(first)
    }

    pub fn scalar(&self, ty: &Meaning) -> Option<&Scalar> {
        let Meaning::Scalar(name) = ty else {
            return None;
        };
        self.scalars.get(name)
    }

    pub fn carrier(&self, ty: &Meaning) -> Option<Carrier> {
        match ty {
            Meaning::Integer(c) => Some(*c),
            _ => Some(self.scalar(ty)?.carrier),
        }
    }

    pub fn arithmetic(&self, slot: &Slot) -> Option<Domain<'_>> {
        let carrier = self.carrier(&slot.ty)?;
        let scalar = self.scalar(&slot.ty);
        if scalar.is_some_and(|s| s.kind == Kind::Identity || s.identity.is_some()) {
            return None;
        }
        Some(Domain { carrier, scalar })
    }

    /// Resolve one path without expanding shared or recursive types.
    pub fn field(&self, root: &Meaning, path: &[&str]) -> Option<&Slot> {
        let mut ty = root;
        let mut result = None;
        for name in path {
            let fields = match ty {
                Meaning::Record(n) => self.records.get(n)?,
                Meaning::Locus(n) => self.loci.get(n)?,
                _ => return None,
            };
            let slot = fields.get(*name)?;
            ty = &slot.ty;
            result = Some(slot);
        }
        result
    }

    /// A selector is meaningful only after identifying the sum and its
    /// branch. No payload of a sibling branch is available on this path.
    pub fn variant(&self, ty: &Meaning, name: &str) -> Option<&Variant> {
        let Meaning::Enum(id) = ty else { return None };
        let mut found = self.enums.get(id)?.iter().filter(|v| v.name == name);
        let first = found.next()?;
        found.next().is_none().then_some(first)
    }

    pub fn topic_key(&self, topic: TopicId) -> Option<&Slot> {
        self.field(&self.topics.get(&topic)?.ty, &[self.keys.get(&topic)?])
    }

    /// A missing, ambiguous or unsupported expression has no known result.
    pub fn expression(&self, function: FunctionId, start: u32, end: u32) -> Option<&Meaning> {
        self.expressions
            .get(&(function, start, end))
            .filter(|m| **m != Meaning::Unknown)
    }
}
