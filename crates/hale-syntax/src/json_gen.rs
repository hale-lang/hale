//! JSON Tier 2: compiler-generated, schema-specialized parsers.
//!
//! A struct that carries at least one `json:"<key>"` field tag opts into a
//! generated `Type::from_json(s) -> Type fallible(JsonError)`. For each such
//! type we synthesize a `__json_parse_<Type>` function that drives the
//! single-pass `std::json` object cursor (see `../../hale-stdlib/hl/json.hl`),
//! dispatching each key (length-gated) and reading the value by the field's
//! declared type — one pass, no per-field rescan, unknown keys skipped.
//! `Type::from_json(s)` calls are rewritten to the generated function.
//!
//! Semantics:
//!   - key = the `json:` tag value, else the field name.
//!   - a missing field raises `JsonError { kind: "missing_field", field }`,
//!     UNLESS the field declares a default, which the codec keeps (a
//!     literal as the field's initial value, any other expression built
//!     when the key is absent).
//!   - field types: what the api codecs carry of a field (`field_codec_shape`,
//!     spec/api.md § Codecs): Int / Float / Bool / String / `Decimal<S>` (a
//!     JSON number or a JSON string holding one, its exact digits at the
//!     field's scale; a nonzero digit past the scale is the field's
//!     `wrong_type`, never a truncation; written as a number, or as a string
//!     where the tag says `json:"key,string"`), a unit scalar as its `Int`, a `Time`, a `Duration`, a
//!     `std::json::Value`, an enum (a payload-free variant its name), a
//!     record of the same program (its own codec, generated beside the
//!     tagged one's whether or not it carries a tag), and a `bounded[T; N]`
//!     or `[T; N]` of those. No presence pair is read. A tagged type with a
//!     field the codec cannot carry, in it or in what it reaches, is left
//!     ungenerated, and the check refuses the call naming the field
//!     (`hale_types::json_codec_laws`), so a program that checks builds.
//!   - a `@positional` record opts in without a tag and crosses as an array
//!     of its fields in declaration order (spec/api.md § Codecs, Positional
//!     records).
//!
//! The pass runs BEFORE typecheck (so the generated parser is itself
//! checked and `from_json` resolves to a real fallible function the caller
//! must address) and is idempotent.

use std::collections::HashSet;

use crate::ast::{
    Block, ElseBranch, EnumVariant, Expr, Ident, IfStmt, Literal, LocusMember, MatchArmBody,
    MatchStmt, OrDisposition, PrimType, Program, Stmt, TopDecl, TypeDeclBody,
    TypeExpr,
};
use crate::api_names::{is_json_synth_pos, JSON_SYNTH_BASE};
use crate::{parse_source_at, Span};

#[derive(Clone, Copy)]
enum ScalarTy {
    Int,
    Float,
    Bool,
    Str,
    /// `Decimal<S>`, by its scale.
    Decimal(u8),
    /// GH #2121: `U64`, in JSON as `U256` is (a string of its digits, or
    /// `0x` hex; read from a JSON integer that fits too), and on the
    /// protobuf wire a `uint64` varint.
    U64,
    /// GH #1934: `U256` and `I256`, read from a JSON string of decimal
    /// digits or `0x` hex (or a JSON integer that fits) and written as a
    /// JSON string, decimal or, under `json:",hex"`, `0x` hex.
    U256,
    I256,
}

impl ScalarTy {
    fn type_name(self) -> String {
        match self {
            ScalarTy::Int => "Int".into(),
            ScalarTy::Float => "Float".into(),
            ScalarTy::Bool => "Bool".into(),
            ScalarTy::Str => "String".into(),
            ScalarTy::Decimal(s) => format!("Decimal<{s}>"),
            ScalarTy::U64 => "U64".into(),
            ScalarTy::U256 => "U256".into(),
            ScalarTy::I256 => "I256".into(),
        }
    }
    /// The `std` namespace of a 256-bit integer's functions.
    fn wide_ns(self) -> Option<&'static str> {
        match self {
            ScalarTy::U64 => Some("u64"),
            ScalarTy::U256 => Some("u256"),
            ScalarTy::I256 => Some("i256"),
            _ => None,
        }
    }
    fn zero(self) -> &'static str {
        match self {
            ScalarTy::Int => "0",
            ScalarTy::Float => "0.0",
            ScalarTy::Bool => "false",
            ScalarTy::Str => "\"\"",
            ScalarTy::Decimal(_) => "0d",
            ScalarTy::U64 => "std::u64::from_int(0)",
            ScalarTy::U256 => "std::u256::from_int(0)",
            ScalarTy::I256 => "std::i256::from_int(0)",
        }
    }
}

#[derive(Clone)]
enum FieldKind {
    Scalar(ScalarTy),
    /// A field whose type is another generated JSON struct — parsed by
    /// recursing into the nested object's raw text.
    Nested(String),
    /// A `Time` (the api codecs only): on the JSON wire its RFC 3339 text in
    /// UTC (`std::time::iso8601`: the fraction to the nanosecond, its
    /// trailing zeros dropped, none when it is zero), read back by
    /// `std::time::parse_time` with the `Z` required, an instant outside
    /// `Time`'s range `wrong_type`; as protobuf its nanoseconds since the
    /// epoch, an `int64`.
    Time,
    /// A list (the api codecs only): `bounded[T; N]` (`exact` false: up to
    /// `cap` elements, absent is empty) or `[T; N]` (`exact`: all `cap`
    /// of them). A JSON array, a protobuf `repeated` field; more elements
    /// than `cap` is `too_long` and fewer than an exact list's `too_short`,
    /// never a truncation. Decoded into the holder `__ApiList_<T>_<field>`
    /// (`{ b: bounded[<elem_ty>; cap] }`) as it is read, then moved into
    /// the record.
    List { elem: Elem, elem_ty: String, cap: u64, exact: bool, key: Option<String>, value: Option<MapValue> },
    /// An enum (the api codecs only, spec/api.md § Codecs): on the JSON wire
    /// a payload-free variant is its name and one with values an object
    /// keyed by it; in protobuf a payload-free enum is its number and one
    /// with payloads a message of a `oneof`. Read like a record, by the
    /// enum's own decoder (`__api_decode_<E>(text, key)`).
    Enum { name: String, unit_only: bool },
    /// A `std::json::Value` (spec/api.md § Codecs): on the JSON wire the
    /// member's own JSON text, byte for byte, never decoded; refused
    /// `wrong_type` unless well-formed and at most 64 levels deep, and
    /// `too_long` past 64 KiB. Protobuf carries the text as a `string`.
    Raw,
}

/// Whether `te` names `std::json::Value`, by its path or its merged name.
pub fn is_json_value(te: &TypeExpr) -> bool {
    match te {
        TypeExpr::Named { path, generic_args, .. } if generic_args.is_empty() => {
            let segs: Vec<&str> = path.segments.iter().map(|s| s.name.as_str()).collect();
            segs == ["std", "json", "Value"] || segs == [JSON_VALUE]
        }
        _ => false,
    }
}

/// `std::json::Value`'s declaration, by its merged name.
pub const JSON_VALUE: &str = "__StdJsonValue";

/// The most bytes a `std::json::Value` holds.
pub const JSON_VALUE_MAX: usize = 65536;

/// The statements that make the JSON text `text` (a Hale expression) the
/// `std::json::Value` `into`, failing for the field `key`: at most 64 KiB
/// (`too_long`), then `std::json::Value::parse`, which holds it to a
/// `Value`'s rules (well-formed, at most 64 levels deep; `wrong_type`). A
/// codec builds a `Value` only through `parse`, as a program does: it has
/// no constructor of its own a program could call.
fn json_value_read(text: &str, into: &str, key: &str, ind: &str) -> String {
    format!(
        "{ind}if len({text}) > {JSON_VALUE_MAX} {{ fail JsonError {{ kind: \"too_long\", field: \"{key}\" }}; }}\n\
         {ind}{into} = std::json::Value::parse({text}) or fail JsonError {{ kind: \"wrong_type\", field: \"{key}\" }};\n"
    )
}

/// What a codec writes for the `std::json::Value` `v`: its text, as it is.
/// Every `Value` a checked program holds was built by `parse` (a codec's
/// read included) and is never written into: the check refuses a literal,
/// a store into one and any other constructor. Checking the text again
/// here was measured and not kept: `std::json::valid` over a 40 KB value
/// is ~140 µs, nineteen-twentieths of its encode.
fn json_value_text(v: &str) -> String {
    format!("{v}.text")
}

/// A `std::json::Value` the codec holds before it reads one: JSON `null`.
const JSON_VALUE_NULL: &str = "std::json::Value::null()";

/// A map of values (`indexed_by <key> -> <value>`, spec/api.md § Codecs):
/// each record crosses as its `field` alone, keyed by its key, the record
/// being the key and that value. `elem` is what a list element of the
/// value's type is, `elem_ty` its spelling.
#[derive(Clone)]
struct MapValue {
    field: String,
    elem: Elem,
    elem_ty: String,
    /// The record literal's key presence, when the key field is optional
    /// (`, has_name: true`, and `, clear_name: false` for a triple): the
    /// map supplied the key.
    key_inits: String,
    /// The value field's `json:"...,string"`: a Decimal value written as a
    /// JSON string, as the record writes the field.
    quoted: bool,
    /// The value field's `json:"...,hex"`: an `Int` value read from and
    /// written as `0x` hex text, a 256-bit one written as it.
    hex: bool,
}

/// What the value `field` of the records `record` of a map of values
/// crosses as, or why the codec cannot carry it: a list, a record or a
/// type it carries no other way (through its aliases, as the codec reads
/// every field).
fn map_value(
    record: &str,
    field: &str,
    records: &std::collections::BTreeMap<String, Vec<crate::ast::StructField>>,
    scalars: &std::collections::BTreeMap<String, Conv>,
    aliases: &std::collections::BTreeMap<String, TypeExpr>,
    enums: &std::collections::BTreeMap<String, bool>,
) -> Result<MapValue, &'static str> {
    let vf = records.get(record).and_then(|fs| fs.iter().find(|g| g.name.name == field)).ok_or("its records have no such field")?;
    let vt = through_aliases(&vf.ty, aliases);
    if wire_list(&vt).is_some() || matches!(vt, TypeExpr::Bounded { .. } | TypeExpr::Array { .. }) {
        return Err("its value is a list");
    }
    let (elem, elem_ty) = elem_of(&vt, scalars, aliases, enums).ok_or("its value is no type the codec carries")?;
    if matches!(elem, Elem::Nested(_)) {
        return Err("its value is a record");
    }
    if matches!(elem, Elem::Enum { unit_only: false, .. }) {
        return Err("its value is an enum with payloads");
    }
    Ok(MapValue {
        field: field.to_string(),
        elem,
        elem_ty,
        key_inits: String::new(),
        quoted: tag_quoted(&vf.tag),
        hex: tag_hex(&vf.tag),
    })
}

/// The maps of values whose value the codec cannot carry, read as the
/// codec reads them (`map_value`), each with its record's name, the
/// field and why: the check refuses each at the clause, so a program the
/// check admits has every map carried whole, never dropped from its codec.
pub fn uncarried_wire_maps(programs: &[&Program]) -> Vec<(String, String, Span, &'static str)> {
    let ro: Vec<&Program> = programs.to_vec();
    let scalars = scalar_convs(&ro);
    let mut aliases = std::collections::BTreeMap::new();
    let mut enum_kinds = std::collections::BTreeMap::new();
    let mut records = std::collections::BTreeMap::new();
    for p in programs {
        collect_aliases(&p.items, &mut aliases);
        collect_enum_kinds(&p.items, &mut enum_kinds);
        collect_record_fields(&p.items, &mut records);
    }
    let mut out = Vec::new();
    for (name, fields) in &records {
        for f in fields {
            let (Some(_), Some(v)) = (&f.indexed_by, &f.map_value) else { continue };
            let ty = through_aliases(&f.ty, &aliases);
            let Some((elem, _, _)) = wire_list(&ty) else { continue };
            let Some((Elem::Nested(tn), _)) = elem_of(elem, &scalars, &aliases, &enum_kinds) else { continue };
            if let Err(why) = map_value(&tn, &v.name, &records, &scalars, &aliases, &enum_kinds) {
                out.push((name.clone(), f.name.name.clone(), v.span, why));
            }
        }
    }
    out
}

/// The value of a wire map of `t` keyed by its field `k` (`bounded[T; N]
/// indexed_by k`, spec/api.md § Codecs): the record without its key, the
/// key's presence flag and its clear flag, which are the map's. Its codecs
/// are `<prefix><T>__by_<k>`, the decoder taking the map's key as `__key`.
fn lifted_value_type(t: &JsonType, k: &str) -> JsonType {
    let flag = t
        .fields
        .iter()
        .find(|f| matches!(&f.presence, Presence::Flag(of) if of == k))
        .map(|f| f.name.clone());
    let clear = clear_flag(t, k).map(str::to_string);
    JsonType {
        name: t.name.clone(),
        fields: t
            .fields
            .iter()
            .filter(|f| f.name != k && Some(&f.name) != flag.as_ref() && Some(&f.name) != clear.as_ref())
            .cloned()
            .collect(),
        lifted: Some(k.to_string()),
        lifted_flag: flag,
        lifted_clear: clear,
        // a positional record's map value is its fields but the key, in
        // order
        positional: t.positional.clone(),
    }
}

/// The (record, key) pairs the wire maps of `types` are keyed by, each
/// once, in the order first met: the records whose `__by_<key>` codecs
/// the maps' reads and writes call. A map of values names no such codec.
fn wire_map_keys(types: &[JsonType]) -> Vec<(String, String)> {
    let mut lifted: Vec<(String, String)> = Vec::new();
    for t in types {
        for f in &t.fields {
            if let FieldKind::List { elem: Elem::Nested(tn), key: Some(k), value: None, .. } = &f.kind {
                if !lifted.contains(&(tn.clone(), k.clone())) {
                    lifted.push((tn.clone(), k.clone()));
                }
            }
        }
    }
    lifted
}

/// The record a map of values crosses protobuf as, an entry of its
/// `map<string, V>`: `__ApiMapEntry_<T>__<key>`.
fn map_entry_record(record: &str, key: &str) -> String {
    format!("__ApiMapEntry_{record}__{key}")
}

/// A `Time` no payload has set yet: the epoch.
const EPOCH: &str = "`1970-01-01T00:00:00Z`";

/// An element of a list field: what a field of the same type would be.
#[derive(Clone)]
enum Elem {
    Scalar(ScalarTy, Option<Conv>),
    Time,
    /// A `std::json::Value`: its JSON text, carried byte for byte.
    Raw,
    Nested(String),
    /// An enum, and whether it has no payloads.
    Enum { name: String, unit_only: bool },
}

/// A list on the wire: `bounded[T; N]` (`N`, not exact) or `[T; N]` with a
/// literal `N` of at least one (`N`, exact); `None` for any other type,
/// `[T]` and `[T; 0]` among them (spec/api.md § Codecs).
pub fn wire_list(te: &TypeExpr) -> Option<(&TypeExpr, u64, bool)> {
    match te {
        TypeExpr::Bounded { elem, cap, .. } => Some((elem, *cap, false)),
        TypeExpr::Array { elem, size: Some(Expr::Literal(Literal::Int(n), _)), .. } if *n > 0 => {
            Some((elem, *n as u64, true))
        }
        _ => None,
    }
}

/// Whether a field of the (dealiased) type `ty` must be present in a
/// payload: a `bounded[T; N]` never is (absent, it is empty, as its
/// declaration leaves it), a fixed array always is (the codec does not read
/// its default), and any other field unless it declares a default.
pub fn wire_required(ty: &TypeExpr, has_default: bool) -> bool {
    match wire_list(ty) {
        Some((_, _, exact)) => exact,
        None => !has_default,
    }
}

#[derive(Clone)]
struct JsonField {
    name: String,           // struct field name
    key: String,            // JSON key (tag value or field name)
    kind: FieldKind,
    default_src: Option<String>, // scalar literal default; None for nested/required
    /// GH #1417 (R2a): the field's type is a scalar of the unit dialect
    /// (an identity, a range or a quantity): on the wire its `Int`, read
    /// as `Int` and converted at the struct's construction, converted back
    /// where it is emitted (spec/units.md § Layout and the wire).
    conv: Option<Conv>,
    /// GH #1417 (R8b): the field's protobuf number, its place among the
    /// struct's declared fields counted from 1 (0 where no protobuf codec
    /// is made).
    pb_no: u32,
    /// A presence pair (the api codecs only, spec/api.md § Codecs): the
    /// field is optional, or it is another field's presence flag.
    presence: Presence,
    /// The field's declared default where `default_src` does not carry it
    /// (the api codecs only): an enum's, a record's, or a scalar's that is
    /// no literal. A payload may leave the field out, as the description
    /// says, and the decoder builds this default then
    /// ([`default_marker`], spliced in after the codec parses).
    default_expr: Option<Expr>,
    /// `json:"key,string"` on a `Decimal<S>` field (or a list of them): the
    /// encoder writes each Decimal as a JSON string holding its digits
    /// (`"97000.5"`), as an API that quotes its prices expects. The decoder
    /// reads a Decimal from a number or a string whatever the tag says.
    quoted: bool,
    /// GH #1934: `json:"key,hex"` on an `Int`, `U256` or `I256` field (or a
    /// list of them): the encoder writes `0x` and lowercase hex digits in a
    /// JSON string (`"0x4dc"`, `"0x0"` for zero); an `Int` field reads that
    /// text as well as a JSON number (JSON-RPC hex quantities). A 256-bit
    /// field reads decimal or hex text whatever the tag says.
    hex: bool,
}

/// The call a generated codec makes where field `field` of `record` takes
/// its declared default: replaced by a copy of the default expression once
/// the generated source parses ([`splice_defaults`]).
fn default_marker(record: &str, field: &str) -> String {
    format!("__api_default__{record}__{field}()")
}

/// A field's part in a presence pair: `x` with a sibling `has_x: Bool`
/// is optional, present on the JSON wire as a key with a value other
/// than `null`, and `has_x` says whether it was; the flag is no JSON key.
/// A presence triple adds `clear_x: Bool`: `null` is then a value of its
/// own, the field cleared, and `clear_x` says the payload sent it (absent,
/// both flags are false). Protobuf carries every field as declared.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Presence {
    No,
    /// The optional field; its flag's name.
    Tracked(String),
    /// The flag; the optional field's name.
    Flag(String),
    /// A presence triple's clear flag; the optional field's name.
    Cleared(String),
}

impl JsonField {
    /// Whether a payload must carry the field: every field without a
    /// default, but a `bounded[T; N]` (empty when absent) and either half
    /// of a presence pair (an absent optional field is its flag's `false`).
    fn needs_seen(&self) -> bool {
        self.presence == Presence::No
            && self.default_src.is_none()
            && self.default_expr.is_none()
            && !matches!(self.kind, FieldKind::List { exact: false, .. })
    }
    /// Whether the JSON decoder records that the field's key was read:
    /// a required field, an optional one (its flag's value), and one whose
    /// default is built when it is absent.
    fn tracks(&self) -> bool {
        self.needs_seen() || matches!(self.presence, Presence::Tracked(_)) || self.default_expr.is_some()
    }
    /// Whether the protobuf decoder records that the field was read: a
    /// required field, and one whose default is built when it is absent.
    fn pb_tracks(&self) -> bool {
        self.needs_seen() || self.default_expr.is_some()
    }
    /// A presence flag or a clear flag: no JSON key.
    fn is_flag(&self) -> bool {
        matches!(self.presence, Presence::Flag(_) | Presence::Cleared(_))
    }
}

/// The clear flag of the optional field `of` of `t` (its presence
/// triple's `clear_<of>`), if it has one.
fn clear_flag<'a>(t: &'a JsonType, of: &str) -> Option<&'a str> {
    t.fields.iter().find(|f| matches!(&f.presence, Presence::Cleared(o) if o == of)).map(|f| f.name.as_str())
}

/// The presence pairs of a struct's fields (spec/api.md § Codecs): each
/// `(x, has_x)` where `has_x` is a field of the same struct whose type
/// `is_bool` admits and `x` another field of it. `x` is optional on the
/// JSON wire, and `has_x` says whether a payload carried it.
pub fn presence_pairs<'a>(
    fields: &'a [crate::ast::StructField],
    is_bool: &dyn Fn(&TypeExpr) -> bool,
) -> Vec<(&'a str, &'a str)> {
    let mut out = Vec::new();
    for f in fields {
        let Some(of) = f.name.name.strip_prefix("has_") else { continue };
        if of.is_empty() || !is_bool(&f.ty) {
            continue;
        }
        if fields.iter().any(|g| g.name.name == of) {
            out.push((of, f.name.name.as_str()));
        }
    }
    out
}

/// The presence triples of a struct's fields (spec/api.md § Codecs): each
/// `(x, clear_x)` where `(x, has_x)` is a presence pair and `clear_x` a
/// field of the same struct whose type `is_bool` admits. A payload's `null`
/// for `x` is then the field cleared, and `clear_x` says it was sent.
pub fn presence_clears<'a>(
    fields: &'a [crate::ast::StructField],
    is_bool: &dyn Fn(&TypeExpr) -> bool,
) -> Vec<(&'a str, &'a str)> {
    let pairs = presence_pairs(fields, is_bool);
    let mut out = Vec::new();
    for f in fields {
        let Some(of) = f.name.name.strip_prefix("clear_") else { continue };
        if !is_bool(&f.ty) {
            continue;
        }
        if let Some((x, _)) = pairs.iter().find(|(x, _)| *x == of) {
            out.push((*x, f.name.name.as_str()));
        }
    }
    out
}

/// How a scalar of the unit dialect crosses the JSON wire as the integer
/// it counts: an `Int`, or a `U64` (GH #2131), which the wire carries as
/// it carries that integer (a `U64` a JSON string of its digits, a
/// `uint64`). The last field of each is that integer.
#[derive(Clone, Debug, PartialEq)]
pub enum Conv {
    /// `type OrderId = distinct Int;` — `OrderId(n)` and `Int(id)`.
    Identity(String, PrimType),
    /// `type Money = quantity Int in cent;` — `n * 1cent` and `q / 1cent`
    /// (the multiple and the unit).
    Quantity(u64, String, PrimType),
    /// A range (`Int { range: 0..10; }`, or an identity with one):
    /// narrowing from the wire's `Int` may leave the range, which is a
    /// wrong type — `Lvl(n) or fail …` and `Int(l)`. The `Int` is the
    /// range's zero, the value an absent optional field of it holds: `0`
    /// where the range holds it, its least value where it does not (a
    /// `U64`'s may be past `Int`'s max).
    Range(String, i128, PrimType),
}

impl Conv {
    /// GH #2131: the integer the scalar counts, which the wire carries.
    pub fn int(&self) -> PrimType {
        match self {
            Conv::Identity(_, p) | Conv::Quantity(_, _, p) | Conv::Range(_, _, p) => *p,
        }
    }

    /// The expression that reads the wire's `int` as the field's type.
    pub fn from_int(&self, int: &str, key: &str) -> String {
        match self {
            Conv::Identity(n, _) => format!("{}({})", n, int),
            Conv::Quantity(m, u, _) => format!("{} * {}{}", int, m, u),
            Conv::Range(n, _, _) => format!(
                "{}({}) or fail JsonError {{ kind: \"wrong_type\", field: \"{}\" }}",
                n, int, key
            ),
        }
    }
    /// The expression that writes the field's value `v` as the wire's
    /// integer (`Int(v)`, `U64(v)`); an integer literal (a range's
    /// default) is one already.
    pub fn to_int(&self, v: &str) -> String {
        match self {
            Conv::Identity(_, p) | Conv::Range(_, _, p) => {
                let literal = !v.is_empty() && v.trim_start_matches('-').chars().all(|c| c.is_ascii_digit() || c == '_');
                if literal && *p != PrimType::Int {
                    v.to_string()
                } else {
                    format!("{}({})", prim_type_name(*p), v)
                }
            }
            Conv::Quantity(m, u, _) => format!("({} / {}{})", v, m, u),
        }
    }

    /// The wire's scalar: the integer the field counts.
    fn wire(&self) -> ScalarTy {
        scalar_of(&TypeExpr::Primitive(self.int(), Span::new(0, 0))).unwrap_or(ScalarTy::Int)
    }
}

/// GH #2132: a fixed-width integer narrower than 64 bits, by its name.
fn fixed_int_name(p: PrimType) -> Option<&'static str> {
    Some(match p {
        PrimType::I32 => "I32",
        PrimType::U32 => "U32",
        PrimType::I16 => "I16",
        PrimType::U16 => "U16",
        PrimType::I8 => "I8",
        PrimType::U8 => "U8",
        _ => return None,
    })
}

/// A machine integer's name as a program writes it (`Int`, `U64`).
fn prim_type_name(p: PrimType) -> &'static str {
    match p {
        PrimType::U64 => "U64",
        _ => "Int",
    }
}

/// The scalars of the unit dialect a bundle declares that cross the JSON
/// wire as their `Int`, by name (a point does not: its origin is not a
/// count).
pub fn scalar_convs(programs: &[&Program]) -> std::collections::BTreeMap<String, Conv> {
    use crate::ast::{ScalarClause, ScalarDecl, ScalarKind};
    let mut decls: std::collections::BTreeMap<&str, &ScalarDecl> = std::collections::BTreeMap::new();
    let mut order: Vec<(&str, &ScalarDecl)> = Vec::new();
    for p in programs {
        for item in &p.items {
            if let TopDecl::Type(td) = item {
                if let TypeDeclBody::Scalar(sd) = &td.body {
                    decls.insert(td.name.name.as_str(), sd);
                    order.push((td.name.name.as_str(), sd));
                }
            }
        }
    }
    // GH #2131: the integer a scalar counts, `Int` or `U64`: the machine
    // integer at the root of its chain, a refinement's its parent's (as
    // the unit rows read it)
    let counted = |sd: &ScalarDecl| -> PrimType {
        let mut at = sd;
        for _ in 0..=decls.len() {
            match &at.base {
                TypeExpr::Primitive(p, _) if p.machine_int().is_some() => return *p,
                TypeExpr::Named { path, generic_args, .. } if path.segments.len() == 1 && generic_args.is_empty() => {
                    match decls.get(path.segments[0].name.as_str()) {
                        Some(next) => at = next,
                        None => break,
                    }
                }
                _ => break,
            }
        }
        PrimType::Int
    };
    // a range bound: an integer literal, a `U64`'s past `Int`'s max included
    let lit = |e: &Expr| -> Option<i128> {
        match e {
            Expr::Literal(Literal::Int(n), _) => Some(i128::from(*n)),
            Expr::Literal(Literal::U64(n), _) => Some(i128::from(*n)),
            Expr::Unary { op: crate::ast::UnaryOp::Neg, operand, .. } => match operand.as_ref() {
                Expr::Literal(Literal::Int(n), _) => Some(-i128::from(*n)),
                Expr::Literal(Literal::U64(n), _) => Some(-i128::from(*n)),
                _ => None,
            },
            _ => None,
        }
    };
    let mut out = std::collections::BTreeMap::new();
    for (name, sd) in order {
        let name = name.to_string();
        let ranged = sd.clauses.iter().any(|c| matches!(c, ScalarClause::Range { .. }));
        // the range's zero: 0 where it holds it, its least value otherwise
        let zero = sd
            .clauses
            .iter()
            .find_map(|c| match c {
                ScalarClause::Range { lo, hi, inclusive, .. } => {
                    let (lo, hi) = (lit(lo)?, lit(hi)?);
                    let holds = lo <= 0 && if *inclusive { 0 <= hi } else { 0 < hi };
                    Some(if holds { 0 } else { lo })
                }
                _ => None,
            })
            .unwrap_or(0);
        let int = counted(sd);
        let conv = match sd.kind {
            Some(ScalarKind::Point) => None,
            Some(ScalarKind::Quantity) => sd
                .denom
                .as_ref()
                .filter(|_| matches!(sd.base, TypeExpr::Primitive(p, _) if p.machine_int().is_some()))
                .map(|d| Conv::Quantity(d.multiple, d.unit.name.clone(), int)),
            Some(ScalarKind::Distinct) => {
                Some(if ranged { Conv::Range(name.clone(), zero, int) } else { Conv::Identity(name.clone(), int) })
            }
            None => ranged.then(|| Conv::Range(name.clone(), zero, int)),
        };
        if let Some(c) = conv {
            out.insert(name, c);
        }
    }
    out
}

#[derive(Clone)]
struct JsonType {
    name: String,
    fields: Vec<JsonField>,
    /// A wire map's value (spec/api.md § Codecs): the record without its key
    /// field `lifted`, which the decoder takes as `__key` (the map's key) and
    /// the encoder leaves out. Its codecs are `..._<T>__by_<lifted>`.
    lifted: Option<String>,
    /// The lifted key's presence flag, when the key field is optional: the
    /// map supplied the key, so the value decoder sets it.
    lifted_flag: Option<String>,
    /// The lifted key's clear flag, when the key has a presence triple: the
    /// map supplied the key, so it is not cleared.
    lifted_clear: Option<String>,
    /// `@positional type`: on the JSON wire an array of the fields in
    /// declaration order, not an object (spec/api.md § Codecs, Positional
    /// records), with the name a refusal shows for the record. Its fields
    /// have no key: each field's `key` is `<Type>.<field>`, which a refusal
    /// names.
    positional: Option<String>,
}

fn scalar_of(te: &TypeExpr) -> Option<ScalarTy> {
    match te {
        TypeExpr::Primitive(PrimType::Int, _) => Some(ScalarTy::Int),
        TypeExpr::Primitive(PrimType::Float, _) => Some(ScalarTy::Float),
        TypeExpr::Primitive(PrimType::Bool, _) => Some(ScalarTy::Bool),
        TypeExpr::Primitive(PrimType::String, _) => Some(ScalarTy::Str),
        TypeExpr::Primitive(PrimType::Decimal(s), _) => Some(ScalarTy::Decimal(*s)),
        TypeExpr::Primitive(PrimType::U64, _) => Some(ScalarTy::U64),
        TypeExpr::Primitive(PrimType::U256, _) => Some(ScalarTy::U256),
        TypeExpr::Primitive(PrimType::I256, _) => Some(ScalarTy::I256),
        _ => None,
    }
}

/// Render a literal default expression to Hale source: `= 0`, `= -1`,
/// `= 1.5`, `= true`, `= "USD"`, a Decimal's, a Time's or a quantity's
/// literal, each as the declaration wrote it. Any other default is no
/// literal: the codec builds it as an expression instead
/// (`JsonField::default_expr`), when the key is absent.
fn literal_src(e: &Expr) -> Option<String> {
    match e {
        // a negated number is the number's literal with its sign (`-1`
        // parses as the negation of `1`)
        Expr::Unary { op: crate::ast::UnaryOp::Neg, operand, .. } => match operand.as_ref() {
            Expr::Literal(Literal::Int(_) | Literal::Float(_) | Literal::Decimal(_), _) => {
                literal_src(operand).map(|s| format!("-{s}"))
            }
            _ => None,
        },
        Expr::Literal(Literal::Int(n), _) => Some(n.to_string()),
        Expr::Literal(Literal::Bool(b), _) => Some(b.to_string()),
        Expr::Literal(Literal::Float(f), _) => Some(format!("{:?}", f)),
        // The lexer keeps a Decimal's digits; the spelling had its `d`.
        Expr::Literal(Literal::Decimal(d), _) => Some(format!("{}d", d.trim_end_matches('d'))),
        Expr::Literal(Literal::String(s), _) => {
            Some(format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\"")))
        }
        Expr::Literal(Literal::Time(s), _) => Some(format!("`{s}`")),
        Expr::Literal(Literal::Quantity { value, unit }, _) => Some(format!("{value}{unit}")),
        _ => None,
    }
}

/// A field's whole `json:"..."` tag value, when it has one: what opts its
/// record into `T::from_json` / `T::to_json`.
fn tag_json(tag: &Option<String>) -> Option<String> {
    tag.as_deref().and_then(|t| crate::desugar::tag_value(t, "json"))
}

/// The JSON key a field's `json:` tag names: the text before its first
/// comma (`json:"px,string"` names `px`), `None` where the field has no
/// tag or the tag names no key (`json:",string"`), so the key is the
/// field's name.
pub fn json_tag_key(tag: Option<&str>) -> Option<String> {
    let v = crate::desugar::tag_value(tag?, "json")?;
    let key = v.split(',').next().unwrap_or_default();
    (!key.is_empty()).then(|| key.to_string())
}

/// The options a field's `json:` tag gives after its key, in order
/// (`json:"px,string"` gives `["string"]`). The options are `string` (a
/// `Decimal<S>` written as a JSON string) and `hex` (an `Int`, `U256` or
/// `I256` as `0x` hex text, GH #1934); the check refuses any other, and
/// either on a field of a type it is not for (`json_codec_laws`).
pub fn json_tag_options(tag: Option<&str>) -> Vec<String> {
    let Some(v) = tag.and_then(|t| crate::desugar::tag_value(t, "json")) else { return Vec::new() };
    v.split(',').skip(1).map(|o| o.trim().to_string()).collect()
}

fn tag_json_key(tag: &Option<String>) -> Option<String> {
    json_tag_key(tag.as_deref())
}

/// Whether a field's `json:` tag asks for its Decimals as JSON strings.
fn tag_quoted(tag: &Option<String>) -> bool {
    json_tag_options(tag.as_deref()).iter().any(|o| o == "string")
}

/// Whether a field's `json:` tag asks for its integers as `0x` hex text
/// (GH #1934).
fn tag_hex(tag: &Option<String>) -> bool {
    json_tag_options(tag.as_deref()).iter().any(|o| o == "hex")
}

/// GH #1951 item 5: a variant's name on the JSON wire: its `json:` tag's
/// key (``Sell `json:"sell"` `` crosses as `"sell"`), else its declared
/// name. A payload-free variant is written as it; one with values is the
/// key of the object holding them (spec/api.md § Codecs).
pub fn variant_wire_name(v: &EnumVariant) -> String {
    json_tag_key(v.tag.as_deref()).unwrap_or_else(|| v.name.name.clone())
}

/// Whether a variant's `json:` tag makes it its enum's catch-all
/// (``Other(String) `json:",other"` ``): a JSON string that names no
/// payload-free variant decodes to it.
pub fn variant_is_other(v: &EnumVariant) -> bool {
    json_tag_options(v.tag.as_deref()).iter().any(|o| o == "other")
}

/// An enum's catch-all, the first variant tagged `other` (the check refuses
/// a second), and whether it is lossless: it holds the string it caught
/// (its one value, a `String`, the check refuses any other), where a
/// payload-free one keeps no more than that the string was unknown.
pub fn enum_other(vs: &[EnumVariant]) -> Option<(&EnumVariant, bool)> {
    vs.iter().find(|v| variant_is_other(v)).map(|v| (v, !v.fields.is_empty()))
}

/// A string as the body of a Hale string literal (the codecs splice wire
/// names into generated source): a backslash doubled, a quote escaped.
pub(crate) fn hale_str(s: &str) -> String {
    s.replace('\\', "\\\\").replace('"', "\\\"")
}

/// A string as the body of a Hale string literal holding its JSON token:
/// `sell` gives `\"sell\"`, the text `"sell"`.
fn json_token_lit(s: &str) -> String {
    let mut j = String::from("\"");
    for c in s.chars() {
        match c {
            '"' => j.push_str("\\\""),
            '\\' => j.push_str("\\\\"),
            '\n' => j.push_str("\\n"),
            '\r' => j.push_str("\\r"),
            '\t' => j.push_str("\\t"),
            c if (c as u32) < 0x20 => j.push_str(&format!("\\u{:04x}", c as u32)),
            c => j.push(c),
        }
    }
    j.push('"');
    hale_str(&j)
}

/// A single-segment named type (`Inner`, not `mod::Inner` or `Box<T>`).
fn named_single(te: &TypeExpr) -> Option<&str> {
    match te {
        TypeExpr::Named { path, generic_args, .. }
            if generic_args.is_empty() && path.segments.len() == 1 =>
        {
            Some(&path.segments[0].name)
        }
        _ => None,
    }
}

/// Names of all structs that opt into JSON parsing (≥1 `json:` tag).
fn collect_json_type_names(items: &[TopDecl], out: &mut HashSet<String>) {
    for item in items {
        match item {
            TopDecl::Type(td) => {
                if let TypeDeclBody::Struct(fields) = &td.body {
                    // a positional record opts in as a tag does: its wire is
                    // the JSON codec's own
                    if td.positional || fields.iter().any(|f| tag_json(&f.tag).is_some()) {
                        out.insert(td.name.name.clone());
                    }
                }
            }
            _ => {}
        }
    }
}

/// What a record's or an enum's values reach: the records and enums whose
/// codecs theirs call.
enum Reach {
    Record(String),
    Enum(String),
}

fn elem_reach(elem: &Elem, out: &mut Vec<Reach>) {
    match elem {
        Elem::Nested(tn) => out.push(Reach::Record(tn.clone())),
        Elem::Enum { name, .. } => out.push(Reach::Enum(name.clone())),
        Elem::Scalar(..) | Elem::Time | Elem::Raw => {}
    }
}

fn field_reach(kind: &FieldKind, out: &mut Vec<Reach>) {
    match kind {
        FieldKind::Nested(tn) => out.push(Reach::Record(tn.clone())),
        FieldKind::Enum { name, .. } => out.push(Reach::Enum(name.clone())),
        FieldKind::List { elem, value, .. } => {
            elem_reach(elem, out);
            if let Some(v) = value {
                elem_reach(&v.elem, out);
            }
        }
        FieldKind::Scalar(_) | FieldKind::Time | FieldKind::Raw => {}
    }
}

/// The records a program's `json:` tags opt in, with the records and
/// enums their fields reach (spec/semantics.md § Metadata tags): the
/// types the record codecs are generated for, their enums, and the tagged
/// records among them, whose `T::from_json` / `T::to_json` the calls name.
/// A field is what the api codec carries of it ([`field_codec_shape`]): a
/// scalar, a unit scalar, a `Time`, a `Duration`, a `std::json::Value`, an
/// enum, a record of the program, or a list of any of those; a tagged
/// record with a field the codec cannot carry, or that reaches a record or
/// an enum it cannot, is left without a codec, and the check refuses its
/// call naming the field. No presence pair is read: `has_x` is a key like
/// any other field's.
struct Tier2 {
    types: Vec<JsonType>,
    enums: Vec<JsonEnum>,
    tagged: HashSet<String>,
}

fn collect_tier2(program: &Program) -> Tier2 {
    use std::collections::BTreeMap;
    let mut tagged = HashSet::new();
    collect_json_type_names(&program.items, &mut tagged);
    if tagged.is_empty() {
        return Tier2 { types: Vec::new(), enums: Vec::new(), tagged };
    }
    let scalars = scalar_convs(&[program]);
    let mut aliases = BTreeMap::new();
    collect_aliases(&program.items, &mut aliases);
    let mut enum_kinds = BTreeMap::new();
    collect_enum_kinds(&program.items, &mut enum_kinds);
    let mut records = BTreeMap::new();
    collect_record_fields(&program.items, &mut records);
    let mut positional = BTreeMap::new();
    collect_positional(&program.items, &mut positional);
    // every enum, as the codec reads it: `None` for one with a value the
    // codec cannot carry
    let mut enums: BTreeMap<String, Option<JsonEnum>> = BTreeMap::new();
    fn walk_enums(
        items: &[TopDecl],
        scalars: &BTreeMap<String, Conv>,
        aliases: &BTreeMap<String, TypeExpr>,
        kinds: &BTreeMap<String, bool>,
        out: &mut BTreeMap<String, Option<JsonEnum>>,
    ) {
        for item in items {
            match item {
                TopDecl::Type(td) => {
                    let TypeDeclBody::Enum(vs) = &td.body else { continue };
                    let mut variants = Vec::new();
                    let mut ok = true;
                    for v in vs {
                        match v.fields.iter().map(|t| elem_of(t, scalars, aliases, kinds)).collect::<Option<Vec<_>>>() {
                            Some(values) => variants.push((v.name.name.clone(), values)),
                            None => ok = false,
                        }
                    }
                    out.insert(td.name.name.clone(), ok.then(|| JsonEnum::of(&td.name.name, vs, variants)));
                }
                _ => {}
            }
        }
    }
    walk_enums(&program.items, &scalars, &aliases, &enum_kinds, &mut enums);
    // every record, as the codec reads it: `None` for one with a field the
    // codec cannot carry
    let classified: BTreeMap<&String, Option<JsonType>> = records
        .iter()
        .map(|(name, fields)| {
            let jfields: Option<Vec<JsonField>> = fields
                .iter()
                .enumerate()
                .map(|(at, f)| field_codec_shape(f, at, &scalars, &aliases, &enum_kinds, &records))
                .collect();
            let t = jfields.filter(|fs| !fs.is_empty()).map(|fields| {
                let mut t = JsonType {
                    name: name.clone(),
                    fields,
                    lifted: None,
                    lifted_flag: None,
                    lifted_clear: None,
                    positional: None,
                };
                if let Some(shown) = positional.get(name) {
                    make_positional(&mut t, shown);
                }
                t
            });
            (name, t)
        })
        .collect();
    // whether a record or an enum is carried whole: itself and everything
    // it reaches (a cycle is carried if nothing on it is refused)
    fn carried(
        at: &Reach,
        classified: &BTreeMap<&String, Option<JsonType>>,
        enums: &BTreeMap<String, Option<JsonEnum>>,
        seen: &mut Vec<String>,
    ) -> bool {
        let name = match at {
            Reach::Record(n) | Reach::Enum(n) => n,
        };
        if seen.contains(name) {
            return true;
        }
        seen.push(name.clone());
        let mut next = Vec::new();
        match at {
            Reach::Record(n) => match classified.get(n) {
                Some(Some(t)) => t.fields.iter().for_each(|f| field_reach(&f.kind, &mut next)),
                _ => return false,
            },
            Reach::Enum(n) => match enums.get(n) {
                Some(Some(e)) => e.variants.iter().flat_map(|(_, vs)| vs.iter()).for_each(|(elem, _)| elem_reach(elem, &mut next)),
                _ => return false,
            },
        }
        next.iter().all(|r| carried(r, classified, enums, seen))
    }
    let mut types: Vec<JsonType> = Vec::new();
    let mut out_enums: Vec<JsonEnum> = Vec::new();
    let mut carried_tagged = HashSet::new();
    let mut ordered: Vec<&String> = tagged.iter().collect();
    ordered.sort();
    for name in ordered {
        let root = Reach::Record(name.clone());
        let mut seen = Vec::new();
        if !carried(&root, &classified, &enums, &mut seen) {
            continue;
        }
        carried_tagged.insert(name.clone());
        // what the record reaches joins the set, once, in reach order
        for n in seen {
            if let Some(Some(t)) = classified.get(&n) {
                if !types.iter().any(|x| x.name == n) {
                    types.push(t.clone());
                }
            } else if let Some(Some(e)) = enums.get(&n) {
                if !out_enums.iter().any(|x| x.name == n) {
                    out_enums.push(e.clone());
                }
            }
        }
    }
    Tier2 { types, enums: out_enums, tagged: carried_tagged }
}

/// The Hale expression that parses a scalar value span `[__vs, __ve)` into
/// the field's type. Strings slice + unescape (the one real allocation);
/// ints/bools read the range allocation-free.
fn scalar_value_expr(s: ScalarTy) -> &'static str {
    match s {
        ScalarTy::Int => "std::str::range_parse_int(__s, __vs, __ve) or 0",
        ScalarTy::Float => "std::str::parse_float(__s[__vs..__ve]) or 0.0",
        ScalarTy::Bool => "std::str::range_eq(__s, __vs, __ve, \"true\")",
        ScalarTy::Str => "std::json::unescape_string(__s[(__vs + 1)..(__ve - 1)])",
        // Read strictly in either mode (`strict_scalar_value_expr`).
        ScalarTy::Decimal(_) => "std::str::range_parse_decimal(__s, __vs, __ve) or 0d",
        // Read by `wide_read` in either mode; never reached.
        ScalarTy::U64 => "std::u64::from_int(0)",
        ScalarTy::U256 => "std::u256::from_int(0)",
        ScalarTy::I256 => "std::i256::from_int(0)",
    }
}

/// GH #1934: the statements that read the 256-bit integer at `[lo, hi)` of
/// `src` into `into` (`__f_x =`, or `let __ev: U256 =`): a JSON string
/// holding decimal digits or `0x` hex (an I256's with an optional `-`),
/// or a JSON number that is an integer and fits. Anything else (a
/// fraction, an exponent, a space or an escape in the string, a value
/// outside the type) is the field's `wrong_type`, in either mode.
fn wide_read(ns: &str, src: &str, lo: &str, hi: &str, key: &str, into: &str, ind: &str) -> String {
    let wrong = format!("fail JsonError {{ kind: \"wrong_type\", field: \"{key}\" }}");
    format!(
        "{ind}let __wq = {lo} < {hi} && std::str::byte_at_unchecked({src}, {lo}) == 34;\n\
         {ind}let __wl = if __wq {{ {lo} + 1 }} else {{ {lo} }};\n\
         {ind}let __wh = if __wq {{ {hi} - 1 }} else {{ {hi} }};\n\
         {ind}if (__wq && ({hi} - {lo} < 2 || std::str::byte_at_unchecked({src}, {hi} - 1) != 34)) || (!__wq && std::json::number_end({src}, __wl, __wh) != __wh) {{ {wrong}; }}\n\
         {ind}let __wt = {src}[__wl..__wh];\n\
         {ind}if !std::{ns}::__parses(__wt) {{ {wrong}; }}\n\
         {ind}{into} std::{ns}::__parse(__wt);\n"
    )
}

/// GH #1934: the statements that read the `json:",hex"` `Int` at `[lo, hi)`
/// of `src` into `into`: a JSON number, as any `Int` field reads one, or a
/// JSON string of `0x` (or `0X`) and one or more hex digits of either case
/// (`"0x4dc"`, JSON-RPC's hex quantities). No prefix, no digits, a sign, a
/// space or a value past `Int`'s range is the field's `wrong_type`.
fn int_hex_read(src: &str, lo: &str, hi: &str, key: &str, into: &str, ind: &str) -> String {
    let wrong = format!("fail JsonError {{ kind: \"wrong_type\", field: \"{key}\" }}");
    format!(
        "{ind}if {lo} < {hi} && std::str::byte_at_unchecked({src}, {lo}) == 34 {{\n\
         {ind}    if {hi} - {lo} < 2 || std::str::byte_at_unchecked({src}, {hi} - 1) != 34 {{ {wrong}; }}\n\
         {ind}    {into} __json_hex_int({src}, {lo} + 1, {hi} - 1) or {wrong};\n\
         {ind}}} else {{\n\
         {ind}    {into} std::str::range_parse_int({src}, {lo}, {hi}) or {wrong};\n\
         {ind}}}\n"
    )
}

/// The statements that read the Decimal at `[lo, hi)` of `src` into
/// `into` (`__f_px =`, or `let __ev: Decimal<2> =`, whose declared scale
/// `range_parse_decimal` reads at): a JSON number, or a JSON string holding
/// one (`"97000.50"`, as an API that quotes its prices sends it;
/// 2026-11-14, downstream handoff). Either way the text is held to the JSON
/// number grammar (RFC 8259 § 6, `std::json::number_end`) and read exactly,
/// every digit kept and no float on the way: `1e-7` and `1.50E+1` are
/// read at the scale, while `+1`, `.5`, `1.` and `01` (which the Decimal
/// parser's literal spelling would admit; 2026-11-07, downstream handoff),
/// a string holding anything else (a space, an escape, nothing) and a
/// nonzero digit past the scale or a mantissa past i128 are the field's
/// `wrong_type`, never a truncation.
fn decimal_read(src: &str, lo: &str, hi: &str, key: &str, into: &str, ind: &str) -> String {
    let wrong = format!("fail JsonError {{ kind: \"wrong_type\", field: \"{key}\" }}");
    format!(
        "{ind}let __dq = {lo} < {hi} && std::str::byte_at_unchecked({src}, {lo}) == 34;\n\
         {ind}let __dl = if __dq {{ {lo} + 1 }} else {{ {lo} }};\n\
         {ind}let __dh = if __dq {{ {hi} - 1 }} else {{ {hi} }};\n\
         {ind}if (__dq && ({hi} - {lo} < 2 || std::str::byte_at_unchecked({src}, {hi} - 1) != 34)) || std::json::number_end({src}, __dl, __dh) != __dh {{ {wrong}; }}\n\
         {ind}{into} std::str::range_parse_decimal({src}, __dl, __dh) or {wrong};\n"
    )
}

/// The positional records among a set of codecs, by name: a field or an
/// element of one is a JSON array, not an object.
type Rows = HashSet<String>;

/// The positional records of `types`.
fn rows_of(types: &[JsonType]) -> Rows {
    types.iter().filter(|t| t.positional.is_some()).map(|t| t.name.clone()).collect()
}

/// The check that the byte `c` opens record `tn`'s JSON: `[` for a
/// positional record, `{` for any other.
fn open_check(c: &str, tn: &str, rows: &Rows) -> &'static str {
    match (rows.contains(tn), c) {
        (true, "__c0") => "__c0 == 91",
        (true, _) => "__e0 == 91",
        (false, "__c0") => "__c0 == 123",
        (false, _) => "__e0 == 123",
    }
}

/// The scan of a positional record's JSON (spec/api.md § Codecs,
/// Positional records): an array whose element `i` is field `i`, read as
/// the object scan reads that field's value ([`field_read`]). Anything but
/// a well-formed array is `wrong_type` naming the record. An element past
/// the last field is skipped, as an object's unknown key is, so a row that
/// gains a column keeps decoding; a row that ends before a field leaves it
/// absent, as a key left out is: its default, or `missing_field` naming
/// `<Type>.<field>` (`decoder_tail`).
fn positional_scan(t: &JsonType, shown: &str, prefix: &str, strict: bool, rows: &Rows) -> String {
    let mut b = String::new();
    b.push_str("    let __r0 = std::json::next_non_ws(__s, 0, __total);\n");
    b.push_str(&format!(
        "    if __r0 >= __total || std::str::byte_at_unchecked(__s, __r0) != 91 || !std::json::valid(__s) {{ fail JsonError {{ kind: \"wrong_type\", field: \"{shown}\" }}; }}\n"
    ));
    b.push_str("    let mut __li = std::json::array_first_span(__s);\n");
    b.push_str("    let mut __at = 0;\n");
    b.push_str("    while !__li.done {\n");
    b.push_str("        let __vs = __li.cur_start;\n");
    b.push_str("        let mut __ve = __li.cur_end;\n");
    b.push_str("        while __ve > __vs {\n");
    b.push_str("            let __tc = std::str::byte_at_unchecked(__s, __ve - 1);\n");
    b.push_str("            if __tc == 32 || __tc == 9 || __tc == 10 || __tc == 13 { __ve = __ve - 1; } else { break; }\n");
    b.push_str("        }\n");
    // the array is well formed, so a string's escapes are unescaped
    // without first looking for one
    if t.fields.iter().any(|f| matches!(f.kind, FieldKind::Scalar(ScalarTy::Str) | FieldKind::Time)) {
        b.push_str("        let __esc = true;\n");
    }
    for (i, f) in t.fields.iter().enumerate() {
        let kw = if i == 0 { "if" } else { "} else if" };
        b.push_str(&format!("                {kw} __at == {i} {{\n"));
        b.push_str(&field_read(t, f, prefix, strict, rows));
    }
    if !t.fields.is_empty() {
        b.push_str("                }\n");
    }
    b.push_str("        __at = __at + 1;\n");
    b.push_str("        __li = std::json::array_next_span(__li, __s);\n");
    b.push_str("    }\n");
    b
}

/// The strict reading: a number that does not parse is a wrong type,
/// and a bool is exactly `true` or `false`.
fn strict_scalar_value_expr(s: ScalarTy, key: &str) -> String {
    match s {
        ScalarTy::Int => format!(
            "std::str::range_parse_int(__s, __vs, __ve) or fail JsonError {{ kind: \"wrong_type\", field: \"{}\" }}",
            key
        ),
        ScalarTy::Float => format!(
            "std::str::parse_float(__s[__vs..__ve]) or fail JsonError {{ kind: \"wrong_type\", field: \"{}\" }}",
            key
        ),
        ScalarTy::Decimal(_) => format!(
            "std::str::range_parse_decimal(__s, __vs, __ve) or fail JsonError {{ kind: \"wrong_type\", field: \"{}\" }}",
            key
        ),
        // Handled as a statement by the caller; never reached.
        ScalarTy::Bool => format!("std::str::range_eq(__s, __vs, __ve, \"true\") /* {} */", key),
        ScalarTy::U64 | ScalarTy::U256 | ScalarTy::I256 => scalar_value_expr(s).to_string(),
        ScalarTy::Str => "std::json::unescape_string(__s[(__vs + 1)..(__ve - 1)])".to_string(),
    }
}

fn generate_parser_src(t: &JsonType, rows: &Rows) -> String {
    generate_parser_src_mode(t, "__json_parse_", false, rows)
}

/// `strict` refuses a value of the wrong JSON kind for its field
/// (`JsonError { kind: "wrong_type", field }`) instead of reading it
/// as the type's zero; the api binding's decoders are strict so a
/// handler only ever sees a payload the caller actually sent.
fn generate_parser_src_mode(t: &JsonType, prefix: &str, strict: bool, rows: &Rows) -> String {
    let mut b = String::new();
    match &t.lifted {
        Some(k) => b.push_str(&format!(
            "fn {prefix}{n}__by_{k}(__s: String, __key: String) -> {n} fallible(JsonError) {{\n",
            n = t.name
        )),
        None => b.push_str(&format!(
            "fn {}{}(__s: String) -> {} fallible(JsonError) {{\n",
            prefix, t.name, t.name
        )),
    }
    b.push_str("    let __total = len(__s);\n");
    // Field accumulators + presence flags. Scalars hold the parsed value;
    // nested fields hold the matched object's raw text (parsed at
    // construction). A presence flag is omitted when a scalar default
    // covers a missing key.
    for f in &t.fields {
        // a presence flag is no key: its value is whether its field was read
        if f.is_flag() {
            continue;
        }
        match &f.kind {
            FieldKind::Scalar(s) => {
                // an optional field left out holds its zero, a range's own
                let init = if matches!(f.presence, Presence::Tracked(_)) {
                    wire_zero(*s, &f.conv, &f.default_src)
                } else {
                    f.default_src.clone().unwrap_or_else(|| s.zero().to_string())
                };
                b.push_str(&format!(
                    "    let mut __f_{}: {} = {};\n",
                    f.name,
                    s.type_name(),
                    init
                ));
            }
            // a JSON value's text; one left out is `null`
            FieldKind::Raw => b.push_str(&format!("    let mut __f_{}: std::json::Value = {JSON_VALUE_NULL};\n", f.name)),
            FieldKind::Nested(_) | FieldKind::Enum { .. } => {
                b.push_str(&format!("    let mut __raw_{}: String = \"\";\n", f.name));
            }
            FieldKind::Time => {
                let init = f.default_src.as_deref().unwrap_or(EPOCH);
                b.push_str(&format!("    let mut __f_{}: Time = {};\n", f.name, init));
            }
            FieldKind::List { .. } => {
                b.push_str(&format!("    let mut __h_{} = {} {{ }};\n", f.name, holder_name(&t.name, &f.name)));
            }
        }
        if f.tracks() {
            b.push_str(&format!("    let mut __seen_{}: Bool = false;\n", f.name));
        }
        // a triple's field: whether the payload sent it as `null`
        if clear_flag(t, &f.name).is_some() {
            b.push_str(&format!("    let mut __null_{}: Bool = false;\n", f.name));
        }
    }
    if let Some(shown) = &t.positional {
        b.push_str(&positional_scan(t, shown, prefix, strict, rows));
    } else {
        b.push_str(&object_scan(t, prefix, strict, rows));
    }
    b.push_str(&decoder_tail(t, prefix));
    b.push_str("}\n");
    b
}

/// The single-pass scan of an object's members, each key dispatched to
/// its field's reading ([`field_read`]); an unknown key is skipped.
fn object_scan(t: &JsonType, prefix: &str, strict: bool, rows: &Rows) -> String {
    let mut b = String::new();
    // Inlined single-pass scan — no cursor structs, only Int offsets +
    // the leaf SIMD/range primitives. Skip to `{`, then walk members.
    b.push_str("    let mut __p = std::json::next_non_ws(__s, 0, __total);\n");
    b.push_str("    if __p < __total && std::str::byte_at_unchecked(__s, __p) == 123 { __p = __p + 1; }\n");
    b.push_str("    let mut __more = true;\n");
    b.push_str("    while __more {\n");
    b.push_str("        __p = std::json::next_non_ws(__s, __p, __total);\n");
    b.push_str("        while __p < __total && std::str::byte_at_unchecked(__s, __p) == 44 {\n");
    b.push_str("            __p = std::json::next_non_ws(__s, __p + 1, __total);\n");
    b.push_str("        }\n");
    b.push_str("        if __p >= __total || std::str::byte_at_unchecked(__s, __p) != 34 {\n");
    b.push_str("            __more = false;\n");
    b.push_str("        } else {\n");
    // Key span [__ks, __ke).
    b.push_str("            let __ks = __p + 1;\n");
    b.push_str("            let mut __ke = std::json::next_quote_or_bs(__s, __ks, __total);\n");
    b.push_str("            while __ke < __total && std::str::byte_at_unchecked(__s, __ke) == 92 {\n");
    b.push_str("                __ke = std::json::next_quote_or_bs(__s, __ke + 2, __total);\n");
    b.push_str("            }\n");
    // Whitespace, `:`, whitespace.
    b.push_str("            let mut __q = std::json::next_non_ws(__s, __ke + 1, __total);\n");
    b.push_str("            if __q >= __total || std::str::byte_at_unchecked(__s, __q) != 58 {\n");
    b.push_str("                __more = false;\n");
    b.push_str("            } else {\n");
    b.push_str("                __q = std::json::next_non_ws(__s, __q + 1, __total);\n");
    b.push_str("                let __vs = __q;\n");
    // Track whether a string value contained a backslash escape — lets a
    // String field skip the unescape copy entirely in the common
    // escape-free case (it falls out of the value scan for free).
    b.push_str("                let mut __esc = false;\n");
    // Value end: jump structural-to-structural, skipping strings + nesting.
    b.push_str("                let mut __depth = 0;\n");
    b.push_str("                let mut __vscan = true;\n");
    b.push_str("                while __vscan {\n");
    b.push_str("                    __q = std::json::next_struct_or_quote(__s, __q, __total);\n");
    b.push_str("                    if __q >= __total { __q = __total; __vscan = false; }\n");
    b.push_str("                    else {\n");
    b.push_str("                        let __c = std::str::byte_at_unchecked(__s, __q);\n");
    b.push_str("                        if __c == 34 {\n");
    b.push_str("                            let mut __sp = std::json::next_quote_or_bs(__s, __q + 1, __total);\n");
    b.push_str("                            while __sp < __total && std::str::byte_at_unchecked(__s, __sp) == 92 {\n");
    b.push_str("                                __esc = true;\n");
    b.push_str("                                __sp = std::json::next_quote_or_bs(__s, __sp + 2, __total);\n");
    b.push_str("                            }\n");
    b.push_str("                            if __sp >= __total { __q = __total; __vscan = false; } else { __q = __sp + 1; }\n");
    b.push_str("                        } else if __c == 123 || __c == 91 { __depth = __depth + 1; __q = __q + 1; }\n");
    b.push_str("                        else if __c == 125 || __c == 93 { if __depth == 0 { __vscan = false; } else { __depth = __depth - 1; __q = __q + 1; } }\n");
    b.push_str("                        else { if __depth == 0 { __vscan = false; } else { __q = __q + 1; } }\n");
    b.push_str("                    }\n");
    b.push_str("                }\n");
    // Trim trailing whitespace so the value span ends at the value's last
    // byte (number digit / closing quote), not on the delimiter's run of
    // whitespace — range_parse_int and the string-slice both need this.
    b.push_str("                let mut __ve = __q;\n");
    b.push_str("                while __ve > __vs {\n");
    b.push_str("                    let __tc = std::str::byte_at_unchecked(__s, __ve - 1);\n");
    b.push_str("                    if __tc == 32 || __tc == 9 || __tc == 10 || __tc == 13 { __ve = __ve - 1; } else { break; }\n");
    b.push_str("                }\n");
    // Per-field dispatch on the key span.
    let mut first = true;
    for f in t.fields.iter().filter(|f| !f.is_flag()) {
        let kw = if first { "if" } else { "} else if" };
        first = false;
        b.push_str(&format!(
            "                {} (__ke - __ks) == {} && std::str::range_eq(__s, __ks, __ke, \"{}\") {{\n",
            kw,
            f.key.len(),
            f.key
        ));
        b.push_str(&field_read(t, f, prefix, strict, rows));
    }
    if !first {
        b.push_str("                }\n");
    }
    b.push_str("                __p = __q;\n");
    b.push_str("            }\n"); // close the `:` else
    b.push_str("        }\n"); // close the key else
    b.push_str("    }\n"); // close while __more
    b
}

/// The reading of field `f`'s value span `[__vs, __ve)` of `__s` (`__esc`
/// says whether a string in it holds an escape): its `null`, the strict
/// kind check, the value read into the field's local, and its key marked
/// seen.
fn field_read(t: &JsonType, f: &JsonField, prefix: &str, strict: bool, rows: &Rows) -> String {
    let mut b = String::new();
    // a field's `null` is its absence (2026-11-07, downstream handoff:
    // the field takes its declared default, whatever its shape, or is
    // `missing_field` with none, exactly as a key left out; the last
    // of a key sent twice wins, so a `null` after a value leaves
    // nothing of it). A `std::json::Value` field holds `null` as its
    // text, as it holds any value, unless it is optional, where `null`
    // is its absence as for any optional field; a triple's clear flag
    // records that `null` was sent.
    let optional = matches!(f.presence, Presence::Tracked(_));
    let nullable = optional || !matches!(f.kind, FieldKind::Raw);
    if nullable {
        // a `null` after an earlier occurrence leaves nothing of it: the
        // field is back at its default (or zero), a list empty
        let reset = match &f.kind {
            FieldKind::Scalar(s) => format!("__f_{} = {};", f.name, wire_zero(*s, &f.conv, &f.default_src)),
            FieldKind::Time => format!("__f_{} = {};", f.name, f.default_src.as_deref().unwrap_or(EPOCH)),
            FieldKind::Nested(_) | FieldKind::Enum { .. } => format!("__raw_{} = \"\";", f.name),
            FieldKind::List { .. } => format!("__h_{}.b.clear();", f.name),
            FieldKind::Raw => format!("__f_{} = {JSON_VALUE_NULL};", f.name),
        };
        let unseen = if f.tracks() { format!(" __seen_{} = false;", f.name) } else { String::new() };
        // a triple's field records which: `null` clears it
        let (cleared, set) = match clear_flag(t, &f.name) {
            Some(_) => (format!(" __null_{} = true;", f.name), format!(" __null_{} = false;", f.name)),
            None => (String::new(), String::new()),
        };
        b.push_str(&format!(
            "                if std::str::range_eq(__s, __vs, __ve, \"null\") {{{unseen}{cleared} {reset} }} else {{{set}\n"
        ));
    }
    if strict {
        let want = match &f.kind {
            FieldKind::Scalar(ScalarTy::Str) => "__c0 == 34",
            // a number, or (GH #1934) a string of digits or hex
            FieldKind::Scalar(ScalarTy::Int) if f.hex => "__c0 == 45 || (__c0 >= 48 && __c0 <= 57) || __c0 == 34",
            FieldKind::Scalar(ScalarTy::U64 | ScalarTy::U256 | ScalarTy::I256) => "__c0 == 45 || (__c0 >= 48 && __c0 <= 57) || __c0 == 34",
            FieldKind::Scalar(ScalarTy::Int) | FieldKind::Scalar(ScalarTy::Float) => {
                "__c0 == 45 || (__c0 >= 48 && __c0 <= 57)"
            }
            // a number, or a string holding one
            FieldKind::Scalar(ScalarTy::Decimal(_)) => "__c0 == 45 || (__c0 >= 48 && __c0 <= 57) || __c0 == 34",
            FieldKind::Scalar(ScalarTy::Bool) => "__c0 == 116 || __c0 == 102",
            // a record is an object, a positional one an array
            FieldKind::Nested(tn) => open_check("__c0", tn, rows),
            FieldKind::Enum { .. } => "__c0 == 34 || __c0 == 123",
            FieldKind::Time => "__c0 == 34",
            FieldKind::List { key: Some(_), .. } => "__c0 == 123",
            FieldKind::List { .. } => "__c0 == 91",
            // any JSON value, held to its rules below
            FieldKind::Raw => "__c0 != 0",
        };
        b.push_str(&format!(
            "                    let __c0 = if __vs < __ve {{ std::str::byte_at_unchecked(__s, __vs) }} else {{ 0 }};\n                    if !({}) {{ fail JsonError {{ kind: \"wrong_type\", field: \"{}\" }}; }}\n",
            want, f.key
        ));
    }
    match &f.kind {
        // a JSON value: its text as sent, held to a `Value`'s rules
        FieldKind::Raw => {
            b.push_str(&format!("                    let __rt_{} = __s[__vs..__ve];\n", f.name));
            b.push_str(&json_value_read(&format!("__rt_{}", f.name), &format!("__f_{}", f.name), &f.key, "                    "));
        }
        // String: slice directly when escape-free (the common case),
        // only unescape-copy when the scan saw a backslash.
        FieldKind::Scalar(ScalarTy::Str) => b.push_str(&format!(
            "                    if __esc {{ __f_{} = std::json::unescape_string(__s[(__vs + 1)..(__ve - 1)]); }} \
             else {{ __f_{} = __s[(__vs + 1)..(__ve - 1)]; }}\n",
            f.name, f.name
        )),
        // A strict bool is a statement, not an expression: `fail`
        // ends a block and does not produce a value.
        FieldKind::Scalar(ScalarTy::Bool) if strict => b.push_str(&format!(
            "                    if std::str::range_eq(__s, __vs, __ve, \"true\") {{ __f_{n} = true; }} \
             else if std::str::range_eq(__s, __vs, __ve, \"false\") {{ __f_{n} = false; }} \
             else {{ fail JsonError {{ kind: \"wrong_type\", field: \"{k}\" }}; }}\n",
            n = f.name,
            k = f.key
        )),
        // A Decimal is a JSON number, or a string holding one (RFC 8259
        // § 6: `1e-7` and `1.50E+1` read exactly at the scale; `+1`, `.5`,
        // `1.` and `01` are no number) with no nonzero digit past its
        // field's scale: refused in either mode, never read as zero.
        FieldKind::Scalar(ScalarTy::Decimal(_)) => b.push_str(&decimal_read(
            "__s",
            "__vs",
            "__ve",
            &f.key,
            &format!("__f_{} =", f.name),
            "                    ",
        )),
        // GH #1934: a 256-bit integer from a string (decimal or hex) or an
        // integer number; an `Int` under `json:",hex"` from `0x` text too
        FieldKind::Scalar(w @ (ScalarTy::U64 | ScalarTy::U256 | ScalarTy::I256)) => b.push_str(&wide_read(
            w.wide_ns().expect("a 256-bit integer"),
            "__s",
            "__vs",
            "__ve",
            &f.key,
            &format!("__f_{} =", f.name),
            "                    ",
        )),
        FieldKind::Scalar(ScalarTy::Int) if f.hex => b.push_str(&int_hex_read(
            "__s",
            "__vs",
            "__ve",
            &f.key,
            &format!("__f_{} =", f.name),
            "                    ",
        )),
        FieldKind::Scalar(s) if strict => b.push_str(&format!(
            "                    __f_{} = {};\n",
            f.name,
            strict_scalar_value_expr(*s, &f.key)
        )),
        FieldKind::Scalar(s) => b.push_str(&format!(
            "                    __f_{} = {};\n",
            f.name,
            scalar_value_expr(*s)
        )),
        FieldKind::Nested(_) | FieldKind::Enum { .. } => b.push_str(&format!(
            "                    __raw_{} = __s[__vs..__ve];\n",
            f.name
        )),
        FieldKind::Time => {
            let wrong = format!("fail JsonError {{ kind: \"wrong_type\", field: \"{}\" }}", f.key);
            b.push_str("                    let mut __tt = __s[(__vs + 1)..(__ve - 1)];\n");
            b.push_str("                    if __esc { __tt = std::json::unescape_string(__tt); }\n");
            b.push_str(&format!("                    if !std::str::ends_with(__tt, \"Z\") {{ {wrong}; }}\n"));
            b.push_str(&format!("                    __f_{} = std::time::parse_time(__tt) or {wrong};\n", f.name));
        }
        FieldKind::List { elem: Elem::Nested(tn), key: Some(k), value: Some(v), .. } => {
            b.push_str(&json_value_map_read(f, tn, k, v, prefix, rows))
        }
        FieldKind::List { elem: Elem::Nested(tn), key: Some(k), .. } => b.push_str(&json_map_read(f, tn, k, prefix, rows)),
        FieldKind::List { elem, .. } => b.push_str(&json_list_read(f, elem, prefix, rows)),
    }
    if f.tracks() {
        b.push_str(&format!("                    __seen_{} = true;\n", f.name));
    }
    if nullable {
        b.push_str("                }\n");
    }
    b
}

/// The end of a decoder: every required field checked seen, the nested
/// records and enums decoded from their texts (or their defaults built),
/// and the record constructed.
fn decoder_tail(t: &JsonType, prefix: &str) -> String {
    let mut b = String::new();
    // Presence checks.
    for f in &t.fields {
        if f.needs_seen() {
            b.push_str(&format!(
                "    if !__seen_{} {{ fail JsonError {{ kind: \"missing_field\", field: \"{}\" }}; }}\n",
                f.name, f.key
            ));
        }
    }
    // Recurse into nested fields (their JsonError propagates via `or raise`);
    // an absent optional record is its type's zero.
    for f in &t.fields {
        // a field with a declared default the codec builds: the default
        // when the payload left it out
        if f.default_expr.is_some() {
            let decoded = match &f.kind {
                FieldKind::Nested(tn) => Some(format!("{prefix}{tn}(__raw_{}) or raise", f.name)),
                FieldKind::Enum { name, .. } => Some(format!("{prefix}{name}(__raw_{}, \"{}\") or raise", f.name, f.key)),
                _ => None,
            };
            if let Some(decoded) = decoded {
                b.push_str(&format!(
                    "    let __p_{n} = if __seen_{n} {{ {decoded} }} else {{ {} }};\n",
                    default_marker(&t.name, &f.name),
                    n = f.name
                ));
                continue;
            }
        }
        if let FieldKind::Nested(tn) = &f.kind {
            if matches!(f.presence, Presence::Tracked(_)) {
                b.push_str(&format!("    let __p_{n} = __api_optional_{tn}(__seen_{n}, __raw_{n}) or raise;\n", n = f.name));
                continue;
            }
            b.push_str(&format!(
                "    let __p_{} = {}{}(__raw_{}) or raise;\n",
                f.name, prefix, tn, f.name
            ));
        }
        // an enum's decoder names the field it reads
        if let FieldKind::Enum { name, .. } = &f.kind {
            if matches!(f.presence, Presence::Tracked(_)) {
                // an absent optional enum is its zero, built only then
                b.push_str(&format!(
                    "    let __p_{n} = __api_optional_{name}(__seen_{n}, __raw_{n}, \"{}\") or raise;\n",
                    f.key,
                    n = f.name
                ));
            } else {
                b.push_str(&format!("    let __p_{} = {prefix}{name}(__raw_{}, \"{}\") or raise;\n", f.name, f.name, f.key));
            }
        }
    }
    b.push_str(&construct_src(t, true));
    b
}

/// The prefix of a record's zero (`__api_zero_<T>`): the value an absent
/// optional record of type `T` holds, every field its default or its
/// type's zero (spec/api.md § Codecs). Fallible only for a range a zero
/// leaves (`wrong_type`).
const ZERO: &str = "__api_zero_";

/// The wire value a scalar field holds before a payload sets it: its
/// default, else its type's zero (a range's own, spec/api.md § Codecs).
fn wire_zero(s: ScalarTy, conv: &Option<Conv>, default: &Option<String>) -> String {
    match (default, conv) {
        (Some(d), _) => d.clone(),
        (None, Some(Conv::Range(_, z, _))) => z.to_string(),
        (None, _) => s.zero().to_string(),
    }
}

/// A list element's zero: its scalar's (through its conversion), the
/// epoch, or its record's zero.
fn elem_zero(elem: &Elem, key: &str) -> String {
    match elem {
        Elem::Scalar(s, Some(c)) => c.from_int(&wire_zero(*s, &Some(c.clone()), &None), key),
        Elem::Scalar(s, None) => s.zero().to_string(),
        Elem::Time => EPOCH.to_string(),
        Elem::Raw => JSON_VALUE_NULL.to_string(),
        Elem::Nested(tn) | Elem::Enum { name: tn, .. } => format!("{ZERO}{tn}() or raise"),
    }
}

/// The reader of the optional fixed array `field` of `record`.
fn optional_array_name(record: &str, field: &str) -> String {
    format!("__api_optional_{record}__{field}")
}

/// The readers of an optional value, which build its zero only when it is
/// absent (a zero can fail, for a range that leaves it out, where the value
/// sent is valid): `__api_optional_<T>(present, text)` and
/// `__api_pb_optional_<T>(bytes)` for a record, and
/// `__api_optional_<T>__<field>(present, holder)` for each optional fixed
/// array of `t`.
fn generate_optional_src(t: &JsonType, protobuf: bool) -> String {
    let n = &t.name;
    let mut b = if protobuf {
        format!(
            "fn __api_pb_optional_{n}(__raw: Bytes) -> {n} fallible(JsonError) {{\n    if len(__raw) > 0 {{ return __api_pb_decode_{n}(__raw) or raise; }}\n    return {ZERO}{n}() or raise;\n}}\n"
        )
    } else {
        format!(
            "fn __api_optional_{n}(__present: Bool, __raw: String) -> {n} fallible(JsonError) {{\n    if __present {{ return __api_decode_{n}(__raw) or raise; }}\n    return {ZERO}{n}() or raise;\n}}\n"
        )
    };
    if protobuf {
        return b;
    }
    for f in &t.fields {
        let FieldKind::List { elem, elem_ty, cap, exact: true, .. } = &f.kind else { continue };
        if !matches!(f.presence, Presence::Tracked(_)) {
            continue;
        }
        let short = format!("fail JsonError {{ kind: \"too_short\", field: \"{}\" }}", f.key);
        b.push_str(&format!(
            "fn {}(__present: Bool, __h: {}) -> [{elem_ty}; {cap}] fallible(JsonError) {{\n",
            optional_array_name(n, &f.name),
            holder_name(n, &f.name)
        ));
        b.push_str(&format!("    if !__present {{ return [{}; {cap}]; }}\n", elem_zero(elem, &f.key)));
        b.push_str(&format!("    if __h.b.count() != {cap} {{ {short}; }}\n"));
        b.push_str(&format!("    let __a0 = __h.b.at(0) or {short};\n"));
        b.push_str(&format!("    let mut __a = [{}; {cap}];\n", unheld(elem, "__a0")));
        b.push_str("    let mut __ai = 1;\n");
        b.push_str(&format!("    while __ai < {cap} {{\n"));
        b.push_str(&format!("        let __av = __h.b.at(__ai) or {short};\n"));
        b.push_str(&format!("        __a[__ai] = {};\n", unheld(elem, "__av")));
        b.push_str("        __ai = __ai + 1;\n    }\n");
        b.push_str("    return __a;\n}\n");
    }
    b
}

/// `__api_zero_<T>() -> T fallible(JsonError)`.
fn generate_zero_src(t: &JsonType) -> String {
    let mut inits = Vec::new();
    for f in &t.fields {
        // a declared default the codec builds is the field's zero as well
        if f.default_expr.is_some() && !matches!(f.kind, FieldKind::List { .. }) {
            inits.push(format!("{}: {}", f.name, default_marker(&t.name, &f.name)));
            continue;
        }
        let v = match &f.kind {
            FieldKind::Scalar(s) => {
                let d = wire_zero(*s, &f.conv, &f.default_src);
                match &f.conv {
                    Some(c) => c.from_int(&d, &f.key),
                    None => d,
                }
            }
            FieldKind::Time => f.default_src.clone().unwrap_or_else(|| EPOCH.to_string()),
            FieldKind::Raw => JSON_VALUE_NULL.to_string(),
            FieldKind::Nested(tn) | FieldKind::Enum { name: tn, .. } => format!("{ZERO}{tn}() or raise"),
            FieldKind::List { exact: false, .. } => continue,
            FieldKind::List { elem, cap, exact: true, .. } => format!("[{}; {cap}]", elem_zero(elem, &f.key)),
        };
        inits.push(format!("{}: {v}", f.name));
    }
    format!(
        "fn {ZERO}{n}() -> {n} fallible(JsonError) {{\n    return {n} {{ {} }};\n}}\n",
        inits.join(", "),
        n = t.name
    )
}

/// The name of the holder a list field is decoded into.
fn holder_name(record: &str, field: &str) -> String {
    format!("__ApiList_{record}_{field}")
}

/// The holder of the list field `field` of `t`: `type __ApiList_<T>_<f> { b:
/// bounded[<elem>; <cap>]; }`, a local the decoders push each element into
/// as it is read (a `bounded` field is a type's, never a local's).
fn holder_src(t: &JsonType, field: &str) -> String {
    let mut out = String::new();
    for f in t.fields.iter().filter(|f| f.name == field) {
        if let FieldKind::List { elem, elem_ty, cap, .. } = &f.kind {
            let held = if matches!(elem, Elem::Time) { "Int" } else { elem_ty.as_str() };
            out.push_str(&format!("type {} {{ b: bounded[{held}; {cap}]; }}\n", holder_name(&t.name, &f.name)));
        }
    }
    out
}

/// What the holder keeps of an element `v`: the element itself, but an
/// instant as its nanoseconds (a `bounded` holds no `Time`; a `[Time; N]`
/// is a record's field all the same).
fn held(elem: &Elem, v: &str) -> String {
    match elem {
        Elem::Time => format!("std::time::nanos({v})"),
        _ => v.to_string(),
    }
}

/// The element the holder's `v` is.
fn unheld(elem: &Elem, v: &str) -> String {
    match elem {
        Elem::Time => format!("std::time::from_nanos({v})"),
        _ => v.to_string(),
    }
}

/// The end of a decoder: a fixed array built from its holder (refused
/// `too_short` when the payload held fewer than its length), the record
/// constructed from the fields read, and each `bounded` field filled from
/// its holder (the record's own field starts empty, and the holder holds
/// no more than it does).
fn construct_src(t: &JsonType, json: bool) -> String {
    let mut b = String::new();
    for f in &t.fields {
        if let FieldKind::List { elem, cap, exact: true, .. } = &f.kind {
            let short = format!("fail JsonError {{ kind: \"too_short\", field: \"{}\" }}", f.key);
            // an optional fixed array the payload does not carry is its
            // elements' zeros: absent from JSON (or `null`), or no occurrence
            // in a message
            if matches!(f.presence, Presence::Tracked(_)) {
                let present = if json { format!("__seen_{}", f.name) } else { format!("__h_{}.b.count() > 0", f.name) };
                b.push_str(&format!(
                    "    let __a_{n} = {}({present}, __h_{n}) or raise;\n",
                    optional_array_name(&t.name, &f.name),
                    n = f.name
                ));
                continue;
            }
            b.push_str(&format!("    if __h_{n}.b.count() != {cap} {{ {short}; }}\n", n = f.name));
            b.push_str(&format!("    let __a0_{n} = __h_{n}.b.at(0) or {short};\n", n = f.name));
            b.push_str(&format!("    let mut __a_{n} = [{}; {cap}];\n", unheld(elem, &format!("__a0_{}", f.name)), n = f.name));
            b.push_str(&format!("    let mut __ai_{n} = 1;\n", n = f.name));
            b.push_str(&format!("    while __ai_{n} < {cap} {{\n", n = f.name));
            b.push_str(&format!("        let __av_{n} = __h_{n}.b.at(__ai_{n}) or {short};\n", n = f.name));
            b.push_str(&format!("        __a_{n}[__ai_{n}] = {};\n", unheld(elem, &format!("__av_{}", f.name)), n = f.name));
            b.push_str(&format!("        __ai_{n} = __ai_{n} + 1;\n    }}\n", n = f.name));
        }
    }
    let lifted = t
        .lifted
        .iter()
        .map(|k| format!("{k}: __key"))
        .chain(t.lifted_flag.iter().map(|flag| format!("{flag}: true")))
        .chain(t.lifted_clear.iter().map(|clear| format!("{clear}: false")));
    let inits: Vec<String> = lifted
        .chain(t.fields.iter().filter_map(|f| match (&f.kind, &f.conv) {
            // on the JSON wire a presence flag is whether its field was read
            _ if json && f.is_flag() => match &f.presence {
                Presence::Flag(of) => Some(format!("{}: __seen_{of}", f.name)),
                // a clear flag is whether its field was sent as `null`
                Presence::Cleared(of) => Some(format!("{}: __null_{of}", f.name)),
                _ => unreachable!("a flag"),
            },
            // a scalar whose declared default the codec builds: the
            // default when the payload left it out
            (FieldKind::Scalar(_) | FieldKind::Time, c) if f.default_expr.is_some() => {
                let read = match c {
                    Some(c) => c.from_int(&format!("__f_{}", f.name), &f.key),
                    None => format!("__f_{}", f.name),
                };
                Some(format!("{}: if __seen_{} {{ {read} }} else {{ {} }}", f.name, f.name, default_marker(&t.name, &f.name)))
            }
            (FieldKind::Scalar(_), Some(c)) => Some(format!("{}: {}", f.name, c.from_int(&format!("__f_{}", f.name), &f.key))),
            (FieldKind::Scalar(_), None) => Some(format!("{}: __f_{}", f.name, f.name)),
            (FieldKind::Nested(_) | FieldKind::Enum { .. }, _) => Some(format!("{}: __p_{}", f.name, f.name)),
            (FieldKind::Time, _) => Some(format!("{}: __f_{}", f.name, f.name)),
            (FieldKind::Raw, _) => Some(format!("{}: __f_{}", f.name, f.name)),
            (FieldKind::List { exact: true, .. }, _) => Some(format!("{}: __a_{}", f.name, f.name)),
            (FieldKind::List { exact: false, .. }, _) => None,
        }))
        .collect();
    let bounded: Vec<&JsonField> =
        t.fields.iter().filter(|f| matches!(f.kind, FieldKind::List { exact: false, .. })).collect();
    if bounded.is_empty() {
        b.push_str(&format!("    return {} {{ {} }};\n", t.name, inits.join(", ")));
        return b;
    }
    b.push_str(&format!("    let mut __r = {} {{ {} }};\n", t.name, inits.join(", ")));
    for f in bounded {
        let FieldKind::List { elem, .. } = &f.kind else { continue };
        b.push_str(&format!("    for __x in __h_{n}.b {{ __r.{n}.push({}) or discard; }}\n", unheld(elem, "__x"), n = f.name));
    }
    b.push_str("    return __r;\n");
    b
}

/// The statements that read one JSON element whose text is `[{src}[__es..__ee])`
/// as `elem`, binding `__ev`; a value of the wrong kind is `wrong_type`
/// for the list's `key`.
fn json_elem_read(elem: &Elem, src: &str, key: &str, prefix: &str, ind: &str, rows: &Rows, hex: bool) -> String {
    let wrong = format!("fail JsonError {{ kind: \"wrong_type\", field: \"{key}\" }}");
    let mut b = format!("{ind}let __e0 = std::str::byte_at_unchecked({src}, __es);\n");
    let want = match elem {
        Elem::Scalar(ScalarTy::Str, _) => "__e0 == 34",
        // a number, or (GH #1934) a string of digits or hex
        Elem::Scalar(ScalarTy::Int, _) if hex => "__e0 == 45 || (__e0 >= 48 && __e0 <= 57) || __e0 == 34",
        Elem::Scalar(ScalarTy::U64 | ScalarTy::U256 | ScalarTy::I256, _) => "__e0 == 45 || (__e0 >= 48 && __e0 <= 57) || __e0 == 34",
        Elem::Scalar(ScalarTy::Int, _) | Elem::Scalar(ScalarTy::Float, _) => "__e0 == 45 || (__e0 >= 48 && __e0 <= 57)",
        // a number, or a string holding one
        Elem::Scalar(ScalarTy::Decimal(_), _) => "__e0 == 45 || (__e0 >= 48 && __e0 <= 57) || __e0 == 34",
        Elem::Scalar(ScalarTy::Bool, _) => "__e0 == 116 || __e0 == 102",
        Elem::Time => "__e0 == 34",
        // a record is an object, a positional one an array
        Elem::Nested(tn) => open_check("__e0", tn, rows),
        Elem::Enum { .. } => "__e0 == 34 || __e0 == 123",
        Elem::Raw => "__e0 != 0",
    };
    b.push_str(&format!("{ind}if !({want}) {{ {wrong}; }}\n"));
    match elem {
        // a JSON value: its text as sent, held to a `Value`'s rules
        Elem::Raw => {
            b.push_str(&format!("{ind}let __et = {src}[__es..__ee];\n"));
            b.push_str(&format!("{ind}let mut __ev = {JSON_VALUE_NULL};\n"));
            b.push_str(&json_value_read("__et", "__ev", key, ind));
        }
        Elem::Scalar(ScalarTy::Str, _) => {
            b.push_str(&format!("{ind}let __ev = std::json::unescape_string({src}[(__es + 1)..(__ee - 1)]);\n"));
        }
        Elem::Scalar(w @ (ScalarTy::U64 | ScalarTy::U256 | ScalarTy::I256), conv) => {
            let ns = w.wide_ns().expect("a 256-bit integer");
            // GH #2131: a scalar counting a `U64`, through its conversion
            let into = if conv.is_some() { "__eu" } else { "__ev" };
            b.push_str(&wide_read(ns, src, "__es", "__ee", key, &format!("let {into}: {} =", w.type_name()), ind));
            if let Some(c) = conv {
                b.push_str(&format!("{ind}let __ev = {};\n", c.from_int("__eu", key)));
            }
        }
        Elem::Scalar(ScalarTy::Int, conv) => {
            if hex {
                b.push_str(&format!("{ind}let mut __ei = 0;\n"));
                b.push_str(&int_hex_read(src, "__es", "__ee", key, "__ei =", ind));
            } else {
                b.push_str(&format!("{ind}let __ei = std::str::range_parse_int({src}, __es, __ee) or {wrong};\n"));
            }
            match conv {
                Some(c) => b.push_str(&format!("{ind}let __ev = {};\n", c.from_int("__ei", key))),
                None => b.push_str(&format!("{ind}let __ev = __ei;\n")),
            }
        }
        Elem::Scalar(ScalarTy::Float, _) => {
            b.push_str(&format!("{ind}let __ev = std::str::parse_float({src}[__es..__ee]) or {wrong};\n"));
        }
        // a Decimal<S> element is a JSON number, or a string holding one,
        // read at the element's scale, every digit kept: the binding is
        // declared `Decimal<S>`, so `range_parse_decimal` takes that scale,
        // and a nonzero digit past it is `wrong_type`, as for a field
        Elem::Scalar(d @ ScalarTy::Decimal(_), _) => {
            b.push_str(&decimal_read(src, "__es", "__ee", key, &format!("let __ev: {} =", d.type_name()), ind));
        }
        Elem::Scalar(ScalarTy::Bool, _) => {
            b.push_str(&format!("{ind}let __ev = std::str::range_eq({src}, __es, __ee, \"true\");\n"));
            b.push_str(&format!(
                "{ind}if !__ev && !std::str::range_eq({src}, __es, __ee, \"false\") {{ {wrong}; }}\n"
            ));
        }
        Elem::Time => {
            b.push_str(&format!("{ind}let __et = std::json::unescape_string({src}[(__es + 1)..(__ee - 1)]);\n"));
            b.push_str(&format!("{ind}if !std::str::ends_with(__et, \"Z\") {{ {wrong}; }}\n"));
            b.push_str(&format!("{ind}let __ev = std::time::parse_time(__et) or {wrong};\n"));
        }
        Elem::Nested(tn) => {
            b.push_str(&format!("{ind}let __ev = {prefix}{tn}({src}[__es..__ee]) or raise;\n"));
        }
        Elem::Enum { name, .. } => {
            b.push_str(&format!("{ind}let __ev = {prefix}{name}({src}[__es..__ee], \"{key}\") or raise;\n"));
        }
    }
    b
}

/// The statements that read a wire map's value span `[__vs, __ve)`: the
/// object checked whole (a malformed one is `wrong_type`), the holder
/// cleared, and each member read as the record whose key is the member's
/// key (`<prefix><T>__by_<key>`, the value's own key field, if it sends
/// one, skipped as an unknown key); a key already read is `duplicate_key`,
/// more members than the holder holds `too_long`.
fn json_map_read(f: &JsonField, tn: &str, k: &str, prefix: &str, rows: &Rows) -> String {
    let ind = "                    ";
    let wrong = format!("fail JsonError {{ kind: \"wrong_type\", field: \"{}\" }}", f.key);
    let dup = format!("fail JsonError {{ kind: \"duplicate_key\", field: \"{}\" }}", f.key);
    let mut b = String::new();
    b.push_str(&format!("{ind}let __ma = __s[__vs..__ve];\n"));
    // GH #1944: the map is an object, and each member's value the record
    // without its key (an object, a positional record's array): anything
    // else is the field's `wrong_type`, never a map read as empty (the
    // object cursor walks no member of an array) or a record read as its
    // defaults
    b.push_str(&format!("{ind}if !std::json::valid(__ma) || std::str::byte_at_unchecked(__ma, 0) != 123 {{ {wrong}; }}\n"));
    b.push_str(&format!("{ind}__h_{}.b.clear();\n", f.name));
    b.push_str(&format!("{ind}let mut __mi = std::json::object_first(__ma);\n"));
    b.push_str(&format!("{ind}while !__mi.done {{\n"));
    b.push_str(&format!(
        "{ind}    let __e0 = if __mi.val_start < __mi.val_end {{ std::str::byte_at_unchecked(__ma, __mi.val_start) }} else {{ 0 }};\n"
    ));
    b.push_str(&format!("{ind}    if !({}) {{ {wrong}; }}\n", open_check("__e0", tn, rows)));
    b.push_str(&format!("{ind}    let __mk = std::json::unescape_string(__ma[__mi.key_start..__mi.key_end]);\n"));
    b.push_str(&format!("{ind}    for __mx in __h_{}.b {{ if __mx.{k} == __mk {{ {dup}; }} }}\n", f.name));
    b.push_str(&format!(
        "{ind}    let __mv = {prefix}{tn}__by_{k}(__ma[__mi.val_start..__mi.val_end], __mk) or raise;\n"
    ));
    b.push_str(&format!(
        "{ind}    __h_{}.b.push(__mv) or fail JsonError {{ kind: \"too_long\", field: \"{}\" }};\n",
        f.name, f.key
    ));
    b.push_str(&format!("{ind}    __mi = std::json::object_next(__mi, __ma);\n"));
    b.push_str(&format!("{ind}}}\n"));
    b
}

/// The statements that read a map of values' span `[__vs, __ve)`: as a
/// wire map's, each member's value read as the value field's type (a list
/// element's reading of it) and the record built of the member's key and
/// it; a key already read is `duplicate_key`, more members than the holder
/// holds `too_long`.
fn json_value_map_read(f: &JsonField, tn: &str, k: &str, v: &MapValue, prefix: &str, rows: &Rows) -> String {
    let ind = "                    ";
    // the loop body, a level in
    let inner = format!("{ind}    ");
    let wrong = format!("fail JsonError {{ kind: \"wrong_type\", field: \"{}\" }}", f.key);
    let dup = format!("fail JsonError {{ kind: \"duplicate_key\", field: \"{}\" }}", f.key);
    let mut b = String::new();
    b.push_str(&format!("{ind}let __ma = __s[__vs..__ve];\n"));
    // the map is an object (GH #1944: never an array read as empty)
    b.push_str(&format!("{ind}if !std::json::valid(__ma) || std::str::byte_at_unchecked(__ma, 0) != 123 {{ {wrong}; }}\n"));
    b.push_str(&format!("{ind}__h_{}.b.clear();\n", f.name));
    b.push_str(&format!("{ind}let mut __mi = std::json::object_first(__ma);\n"));
    b.push_str(&format!("{ind}while !__mi.done {{\n"));
    b.push_str(&format!("{inner}let __mk = std::json::unescape_string(__ma[__mi.key_start..__mi.key_end]);\n"));
    b.push_str(&format!("{inner}for __mx in __h_{}.b {{ if __mx.{k} == __mk {{ {dup}; }} }}\n", f.name));
    b.push_str(&format!("{inner}let __es = __mi.val_start;\n"));
    b.push_str(&format!("{inner}let __ee = __mi.val_end;\n"));
    b.push_str(&json_elem_read(&v.elem, "__ma", &f.key, prefix, &inner, rows, v.hex));
    b.push_str(&format!(
        "{inner}__h_{}.b.push({tn} {{ {k}: __mk, {}: __ev{} }}) or fail JsonError {{ kind: \"too_long\", field: \"{}\" }};\n",
        f.name, v.field, v.key_inits, f.key
    ));
    b.push_str(&format!("{inner}__mi = std::json::object_next(__mi, __ma);\n"));
    b.push_str(&format!("{ind}}}\n"));
    b
}

/// The statements that read one entry of a wire map's `map<string, T>`
/// field: the entry message's key (1) and record (2), the record decoded
/// whole and given the entry's key (the map's key wins over the record's
/// own); a key already read is `duplicate_key`, more entries than the
/// holder holds `too_long`.
fn pb_map_read(f: &JsonField, tn: &str, k: &str, bad: &str) -> String {
    let ind = "            ";
    let wrong = format!("fail JsonError {{ kind: \"wrong_type\", field: \"{}\" }}", f.key);
    let dup = format!("fail JsonError {{ kind: \"duplicate_key\", field: \"{}\" }}", f.key);
    let mut b = String::new();
    b.push_str(&format!("{ind}if __wire != 2 {{ {wrong}; }}\n"));
    b.push_str(&format!("{ind}let __me = __api_pb_vend(__b, __p);\n"));
    b.push_str(&format!("{ind}if __me < 0 {{ {bad} }}\n"));
    b.push_str(&format!("{ind}let __ml = __api_pb_vval(__b, __p, __me);\n"));
    b.push_str(&format!("{ind}if __ml < 0 || __me + __ml > __n {{ {bad} }}\n"));
    b.push_str(&format!("{ind}let __mv = __api_pb_entry_{tn}__by_{k}(std::bytes::slice(__b, __me, __me + __ml), \"{}\") or raise;\n", f.key));
    b.push_str(&format!("{ind}for __mx in __h_{}.b {{ if __mx.{k} == __mv.{k} {{ {dup}; }} }}\n", f.name));
    b.push_str(&format!(
        "{ind}__h_{}.b.push(__mv) or fail JsonError {{ kind: \"too_long\", field: \"{}\" }};\n",
        f.name, f.key
    ));
    b.push_str(&format!("{ind}__p = __me + __ml;\n"));
    b
}

/// The statements that read one entry of a map of values'
/// `map<string, V>` field: the entry decoded as its entry record and the
/// record built of its key and value; a key already read is
/// `duplicate_key`, more entries than the holder holds `too_long`.
fn pb_value_map_read(f: &JsonField, tn: &str, k: &str, v: &MapValue, bad: &str) -> String {
    let ind = "            ";
    let wrong = format!("fail JsonError {{ kind: \"wrong_type\", field: \"{}\" }}", f.key);
    let dup = format!("fail JsonError {{ kind: \"duplicate_key\", field: \"{}\" }}", f.key);
    let rec = map_entry_record(tn, k);
    let mut b = String::new();
    b.push_str(&format!("{ind}if __wire != 2 {{ {wrong}; }}\n"));
    b.push_str(&format!("{ind}let __me = __api_pb_vend(__b, __p);\n"));
    b.push_str(&format!("{ind}if __me < 0 {{ {bad} }}\n"));
    b.push_str(&format!("{ind}let __ml = __api_pb_vval(__b, __p, __me);\n"));
    b.push_str(&format!("{ind}if __ml < 0 || __me + __ml > __n {{ {bad} }}\n"));
    b.push_str(&format!("{ind}let __en = __api_pb_decode_{rec}(std::bytes::slice(__b, __me, __me + __ml)) or raise;\n"));
    b.push_str(&format!("{ind}for __mx in __h_{}.b {{ if __mx.{k} == __en.key {{ {dup}; }} }}\n", f.name));
    b.push_str(&format!(
        "{ind}__h_{}.b.push({tn} {{ {k}: __en.key, {}: __en.value{} }}) or fail JsonError {{ kind: \"too_long\", field: \"{}\" }};\n",
        f.name, v.field, v.key_inits, f.key
    ));
    b.push_str(&format!("{ind}__p = __me + __ml;\n"));
    b
}

/// `__api_pb_entry_<T>__by_<k>(bytes, field)`: one entry of a
/// `map<string, T>`, its key (field 1) and its record (field 2, decoded
/// whole), the record given the entry's key; the last key sent twice
/// wins, a value message sent twice merges (its occurrences' payloads
/// concatenated, as proto3 merges a singular message), and an unknown
/// field is skipped. The key is put before the value's own fields as its
/// field `key_no`, so a value that leaves its key out is no
/// `missing_field`, then the entry's key replaces the value's (and sets
/// its presence `flag`, when the key field is optional).
fn generate_pb_entry_src(tn: &str, k: &str, key_no: u32, flag: Option<&str>, clear: Option<&str>) -> String {
    let wrong = "fail JsonError { kind: \"wrong_type\", field: __f };";
    let mut b = format!("fn __api_pb_entry_{tn}__by_{k}(__b: Bytes, __f: String) -> {tn} fallible(JsonError) {{\n");
    b.push_str("    let __n = len(__b);\n    let mut __p = 0;\n    let mut __key = \"\";\n");
    b.push_str("    let mut __raw = std::bytes::from_string(\"\");\n");
    b.push_str("    while __p < __n {\n");
    b.push_str("        let __te = __api_pb_vend(__b, __p);\n");
    b.push_str(&format!("        if __te < 0 {{ {wrong} }}\n"));
    b.push_str("        let __tag = __api_pb_vval(__b, __p, __te);\n");
    b.push_str("        let __no = __tag >> 3;\n        let __wire = __tag & 7;\n");
    b.push_str("        if (__no == 1 || __no == 2) && __wire == 2 {\n");
    b.push_str("            let __e = __api_pb_vend(__b, __te);\n");
    b.push_str("            let __l = __api_pb_vval(__b, __te, __e);\n");
    b.push_str(&format!("            if __e < 0 || __l < 0 || __e + __l > __n {{ {wrong} }}\n"));
    b.push_str("            if __no == 1 {\n");
    b.push_str("                __key = std::str::from_bytes(std::bytes::slice(__b, __e, __e + __l));\n");
    b.push_str(&format!("                if len(__key) != __l {{ {wrong} }}\n"));
    b.push_str("            } else {\n");
    b.push_str("                __raw = std::bytes::concat(__raw, std::bytes::slice(__b, __e, __e + __l));\n");
    b.push_str("            }\n");
    b.push_str("            __p = __e + __l;\n");
    b.push_str("        } else {\n");
    b.push_str("            let __e = __api_pb_skip(__b, __te, __wire);\n");
    b.push_str(&format!("            if __e < 0 {{ {wrong} }}\n"));
    b.push_str("            __p = __e;\n");
    b.push_str("        }\n");
    b.push_str("    }\n");
    b.push_str(&format!(
        "    let mut __v = __api_pb_decode_{tn}(std::bytes::concat(__api_pb_put_str({key_no}, __key), __raw)) or raise;\n"
    ));
    b.push_str(&format!("    __v.{k} = __key;\n"));
    if let Some(flag) = flag {
        b.push_str(&format!("    __v.{flag} = true;\n"));
    }
    // a triple's key is set, not cleared, whatever the record sent
    if let Some(clear) = clear {
        b.push_str(&format!("    __v.{clear} = false;\n"));
    }
    b.push_str("    return __v;\n}\n");
    b
}

/// The statements that read a list field's value span `[__vs, __ve)`: the
/// array checked whole (a malformed one is `wrong_type`), the holder
/// cleared (the last of a key sent twice wins, as for any field), and
/// each element read and pushed; more than the holder holds is `too_long`.
fn json_list_read(f: &JsonField, elem: &Elem, prefix: &str, rows: &Rows) -> String {
    let ind = "                    ";
    let wrong = format!("fail JsonError {{ kind: \"wrong_type\", field: \"{}\" }}", f.key);
    let mut b = String::new();
    b.push_str(&format!("{ind}let __la = __s[__vs..__ve];\n"));
    b.push_str(&format!("{ind}if !std::json::valid(__la) {{ {wrong}; }}\n"));
    b.push_str(&format!("{ind}__h_{}.b.clear();\n", f.name));
    b.push_str(&format!("{ind}let mut __li = std::json::array_first_span(__la);\n"));
    b.push_str(&format!("{ind}while !__li.done {{\n"));
    b.push_str(&format!("{ind}    let __es = __li.cur_start;\n"));
    b.push_str(&format!("{ind}    let mut __ee = __li.cur_end;\n"));
    b.push_str(&format!("{ind}    while __ee > __es {{\n"));
    b.push_str(&format!("{ind}        let __et = std::str::byte_at_unchecked(__la, __ee - 1);\n"));
    b.push_str(&format!(
        "{ind}        if __et == 32 || __et == 9 || __et == 10 || __et == 13 {{ __ee = __ee - 1; }} else {{ break; }}\n"
    ));
    b.push_str(&format!("{ind}    }}\n"));
    b.push_str(&json_elem_read(elem, "__la", &f.key, prefix, &format!("{ind}    "), rows, f.hex));
    b.push_str(&format!(
        "{ind}    __h_{}.b.push({}) or fail JsonError {{ kind: \"too_long\", field: \"{}\" }};\n",
        f.name,
        held(elem, "__ev"),
        f.key
    ));
    b.push_str(&format!("{ind}    __li = std::json::array_next_span(__li, __la);\n"));
    b.push_str(&format!("{ind}}}\n"));
    b
}

/// The Hale string-literal `"<sep>\"<key>\":"` — the member prefix for the
/// emitted object (sep is "" for the first field, "," after).
fn prefix_lit(sep: &str, key: &str) -> String {
    format!("\"{}\\\"{}\\\":\"", sep, key)
}

/// Emit-side: `__json_to_json_<T>(v: T) -> String`, building the object by
/// string concat. Numbers/bools via `to_string`, strings quoted +
/// escaped, nested structs recurse. Not fallible — serialization always
/// succeeds.
fn generate_emit_src(t: &JsonType) -> String {
    generate_emit_src_mode(t, "__json_to_json_")
}

fn generate_emit_src_mode(t: &JsonType, fn_prefix: &str) -> String {
    let mut b = String::new();
    let suffix = t.lifted.as_ref().map_or(String::new(), |k| format!("__by_{k}"));
    b.push_str(&format!(
        "fn {}{}{suffix}(__v: {}) -> String {{\n",
        fn_prefix, t.name, t.name
    ));
    // One builder for the whole text: each piece is appended once, so what
    // a record writes is linear in its text (re-concatenating `__b` with
    // every element kept each prefix alive until the record was written,
    // quadratic in a list: ~800 MB for a page of 1000 records).
    // a positional record is an array of its fields in order, no keys
    // (spec/api.md § Codecs, Positional records)
    let (open, close) = if t.positional.is_some() { ("[", "]") } else { ("{", "}") };
    b.push_str(&format!("    let __b = std::str::builder_new();\n    std::str::builder_append(__b, \"{open}\");\n"));
    // A record with an optional field writes a key only when its field is
    // present (and never its flag), so its separators are decided as it is
    // written; any other record's are fixed here, as they always were.
    let dynamic = t.fields.iter().any(|f| f.presence != Presence::No);
    if dynamic {
        b.push_str("    let mut __sep: String = \"\";\n");
    }
    for (i, f) in t.fields.iter().enumerate() {
        if f.is_flag() {
            continue;
        }
        let sep = if i == 0 { "" } else { "," };
        let prefix = if t.positional.is_some() {
            format!("\"{sep}\"")
        } else if dynamic {
            format!("__sep + {}", prefix_lit("", &f.key))
        } else {
            prefix_lit(sep, &f.key)
        };
        if let Presence::Tracked(flag) = &f.presence {
            // an optional `std::json::Value` holding `null` is written as
            // absent, never as `null`: a reader takes an optional field's
            // `null` as its absence, and a triple's as its clear flag
            // (GH #1951 item 3)
            if matches!(f.kind, FieldKind::Raw) {
                b.push_str(&format!("    if __v.{flag} && __v.{}.text != \"null\" {{\n", f.name));
            } else {
                b.push_str(&format!("    if __v.{flag} {{\n"));
            }
        }
        let value = match &f.kind {
            FieldKind::Scalar(ScalarTy::Str) => format!(
                "\"\\\"\" + std::json::escape_string(__v.{}) + \"\\\"\"",
                f.name
            ),
            // a Float as the shortest text that reads back as the same
            // double (spec/api.md § Codecs)
            FieldKind::Scalar(ScalarTy::Float) if f.conv.is_none() => format!("{FLOAT_TEXT}(__v.{})", f.name),
            // `json:"...,string"`: a Decimal's digits in a JSON string
            FieldKind::Scalar(ScalarTy::Decimal(_)) if f.quoted => quoted_text(&format!("to_string(__v.{})", f.name)),
            // GH #1934: a 256-bit integer is a JSON string, its decimal
            // digits or (`json:",hex"`) its `0x` hex; an `Int` under
            // `json:",hex"` its `0x` hex (a negative one a JSON number)
            FieldKind::Scalar(w @ (ScalarTy::U64 | ScalarTy::U256 | ScalarTy::I256)) => {
                let v = format!("__v.{}", f.name);
                wide_text(*w, &f.conv.as_ref().map_or(v.clone(), |c| c.to_int(&v)), f.hex)
            }
            FieldKind::Scalar(ScalarTy::Int) if f.hex => match &f.conv {
                Some(c) => format!("__json_int_hex_text({})", c.to_int(&format!("__v.{}", f.name))),
                None => format!("__json_int_hex_text(__v.{})", f.name),
            },
            FieldKind::Scalar(_) => match &f.conv {
                Some(c) => format!("to_string({})", c.to_int(&format!("__v.{}", f.name))),
                None => format!("to_string(__v.{})", f.name),
            },
            FieldKind::Nested(tn) => format!("{}{}(__v.{})", fn_prefix, tn, f.name),
            FieldKind::Enum { name, .. } => format!("{fn_prefix}{name}(__v.{})", f.name),
            FieldKind::Time => format!("\"\\\"\" + std::time::iso8601(__v.{}) + \"\\\"\"", f.name),
            // a JSON value: its text, byte for byte
            FieldKind::Raw => json_value_text(&format!("__v.{}", f.name)),
            // a wire map: an object keyed by each record's key, the record
            // without it as the value (or a map of values', its value
            // alone), in the list's order
            FieldKind::List { elem: Elem::Nested(tn), key: Some(k), value, .. } => {
                b.push_str(&format!("    std::str::builder_append(__b, {} + \"{{\");\n", prefix));
                b.push_str(&format!("    let mut __n_{} = 0;\n", f.name));
                b.push_str(&format!("    for __x in __v.{} {{\n", f.name));
                b.push_str(&format!("        if __n_{} > 0 {{ std::str::builder_append(__b, \",\"); }}\n", f.name));
                let member = match value {
                    Some(v) => {
                        b.push_str(&format!("        let __xe: {} = __x.{};\n", v.elem_ty, v.field));
                        json_elem_write_q(&v.elem, "__xe", fn_prefix, v.quoted, v.hex)
                    }
                    None => format!("{fn_prefix}{tn}__by_{k}(__x)"),
                };
                b.push_str(&format!(
                    "        std::str::builder_append(__b, \"\\\"\" + std::json::escape_string(__x.{k}) + \"\\\":\");\n        std::str::builder_append(__b, {member});\n"
                ));
                b.push_str(&format!("        __n_{n} = __n_{n} + 1;\n    }}\n", n = f.name));
                b.push_str("    std::str::builder_append(__b, \"}\");\n");
                if dynamic {
                    b.push_str("    __sep = \",\";\n");
                }
                b.push_str(&close_tracked(t, f, &prefix));
                continue;
            }
            FieldKind::List { elem, elem_ty, .. } => {
                b.push_str(&format!("    std::str::builder_append(__b, {} + \"[\");\n", prefix));
                b.push_str(&format!("    let mut __n_{} = 0;\n", f.name));
                b.push_str(&format!("    for __x in __v.{} {{\n", f.name));
                b.push_str(&elem_bind(elem, elem_ty, "        "));
                b.push_str(&format!("        if __n_{} > 0 {{ std::str::builder_append(__b, \",\"); }}\n", f.name));
                b.push_str(&format!("        std::str::builder_append(__b, {});\n", json_elem_write_q(elem, "__xe", fn_prefix, f.quoted, f.hex)));
                b.push_str(&format!("        __n_{n} = __n_{n} + 1;\n    }}\n", n = f.name));
                b.push_str("    std::str::builder_append(__b, \"]\");\n");
                if dynamic {
                    b.push_str("    __sep = \",\";\n");
                }
                b.push_str(&close_tracked(t, f, &prefix));
                continue;
            }
        };
        b.push_str(&format!("    std::str::builder_append(__b, {});\n    std::str::builder_append(__b, {});\n", prefix, value));
        if dynamic {
            b.push_str("    __sep = \",\";\n");
        }
        b.push_str(&close_tracked(t, f, &prefix));
    }
    b.push_str(&format!("    std::str::builder_append(__b, \"{close}\");\n"));
    b.push_str("    return std::str::builder_finish(__b);\n}\n");
    b
}

/// The end of an optional field's write, which `if __v.has_x {` opened: a
/// triple's field cleared writes its key with `null` (a field both set and
/// cleared is written as set); any other field writes nothing more.
fn close_tracked(t: &JsonType, f: &JsonField, prefix: &str) -> String {
    if !matches!(f.presence, Presence::Tracked(_)) {
        return String::new();
    }
    match clear_flag(t, &f.name) {
        Some(clear) => format!("    }} else if __v.{clear} {{\n    std::str::builder_append(__b, {prefix} + \"null\");\n    __sep = \",\";\n    }}\n"),
        None => "    }\n".to_string(),
    }
}

/// The loop's element `__x` bound as `__xe` of its declared type: the
/// iteration variable of a list of a unit-dialect scalar does not carry the
/// scalar's type into its conversion (`__x / 1cent` stays a quantity), the
/// annotated binding does.
fn elem_bind(elem: &Elem, elem_ty: &str, ind: &str) -> String {
    match elem {
        Elem::Scalar(_, Some(_))
        | Elem::Scalar(ScalarTy::Decimal(_) | ScalarTy::U64 | ScalarTy::U256 | ScalarTy::I256, _)
        | Elem::Time => {
            format!("{ind}let __xe: {elem_ty} = __x;\n")
        }
        _ => format!("{ind}let __xe = __x;\n"),
    }
}

/// What a JSON codec writes a Float with: the shortest text that reads
/// back, through `std::str::parse_float`, as the identical double.
const FLOAT_TEXT: &str = "std::str::__float_text";

/// The JSON text of the list element `v`.
/// A JSON string holding the text the Hale expression `text` makes, which
/// needs no escape (a Decimal's digits).
fn quoted_text(text: &str) -> String {
    format!("\"\\\"\" + {text} + \"\\\"\"")
}

/// GH #1934: the JSON text of the 256-bit integer `v`: a JSON string of its
/// decimal digits, or of its `0x` hex where the tag says `hex`.
fn wide_text(w: ScalarTy, v: &str, hex: bool) -> String {
    let ns = w.wide_ns().expect("a 256-bit integer");
    if hex {
        quoted_text(&format!("std::{ns}::to_hex({v})"))
    } else {
        quoted_text(&format!("to_string({v})"))
    }
}

/// [`json_elem_write`], a Decimal element as a JSON string where its
/// field's tag says `string` (`quoted`), an integer as `0x` hex where it
/// says `hex`.
fn json_elem_write_q(elem: &Elem, v: &str, fn_prefix: &str, quoted: bool, hex: bool) -> String {
    match elem {
        Elem::Scalar(ScalarTy::Decimal(_), None) if quoted => quoted_text(&format!("to_string({v})")),
        Elem::Scalar(w @ (ScalarTy::U64 | ScalarTy::U256 | ScalarTy::I256), c) => {
            wide_text(*w, &c.as_ref().map_or(v.to_string(), |c| c.to_int(v)), hex)
        }
        Elem::Scalar(ScalarTy::Int, Some(c)) if hex => format!("__json_int_hex_text({})", c.to_int(v)),
        Elem::Scalar(ScalarTy::Int, None) if hex => format!("__json_int_hex_text({v})"),
        _ => json_elem_write(elem, v, fn_prefix),
    }
}

fn json_elem_write(elem: &Elem, v: &str, fn_prefix: &str) -> String {
    match elem {
        Elem::Scalar(ScalarTy::Str, _) => format!("\"\\\"\" + std::json::escape_string({v}) + \"\\\"\""),
        Elem::Scalar(w @ (ScalarTy::U64 | ScalarTy::U256 | ScalarTy::I256), c) => {
            wide_text(*w, &c.as_ref().map_or(v.to_string(), |c| c.to_int(v)), false)
        }
        Elem::Scalar(_, Some(c)) => format!("to_string({})", c.to_int(v)),
        Elem::Scalar(ScalarTy::Float, None) => format!("{FLOAT_TEXT}({v})"),
        Elem::Scalar(_, None) => format!("to_string({v})"),
        Elem::Time => format!("\"\\\"\" + std::time::iso8601({v}) + \"\\\"\""),
        Elem::Raw => json_value_text(v),
        Elem::Nested(tn) | Elem::Enum { name: tn, .. } => format!("{fn_prefix}{tn}({v})"),
    }
}

// ---- GH #1417 (R8b): the protobuf codec of a record ----------------------

/// `__api_pb_decode_<T>`: the strict reading of proto3's wire format. The
/// fields are read as the JSON decoder reads them (a field with no default
/// that is absent is `missing_field`, one of the wrong wire type is
/// `wrong_type`, the value of a unit-dialect scalar passes through its
/// conversion), by field number; an unknown field is skipped by its wire
/// type; the last of a scalar field sent twice wins, and a nested message sent
/// twice is merged (the occurrences are concatenated and decoded once, which is
/// the merge, recursively). The helpers (`__api_pb_vend`,
/// `__api_pb_vval`, `__api_pb_skip`) are `api_grpc.hl`'s.
fn generate_pb_parser_src(t: &JsonType) -> String {
    let mut b = String::new();
    let bad = "fail JsonError { kind: \"wrong_type\", field: \"payload\" };";
    b.push_str(&format!("fn __api_pb_decode_{}(__b: Bytes) -> {} fallible(JsonError) {{\n", t.name, t.name));
    b.push_str("    let __n = len(__b);\n");
    for f in &t.fields {
        match &f.kind {
            FieldKind::Scalar(s) => {
                // an optional field left out holds its zero, a range's own
                let init = if matches!(f.presence, Presence::Tracked(_)) {
                    wire_zero(*s, &f.conv, &f.default_src)
                } else {
                    f.default_src.clone().unwrap_or_else(|| s.zero().to_string())
                };
                b.push_str(&format!("    let mut __f_{}: {} = {};\n", f.name, s.type_name(), init));
            }
            // a JSON value's text, a `string`; one left out is `null`
            FieldKind::Raw => b.push_str(&format!("    let mut __f_{}: std::json::Value = {JSON_VALUE_NULL};\n", f.name)),
            FieldKind::Nested(_) | FieldKind::Enum { unit_only: false, .. } => {
                b.push_str(&format!("    let mut __raw_{}: Bytes = std::bytes::from_string(\"\");\n", f.name));
            }
            // a payload-free enum is its number
            FieldKind::Enum { unit_only: true, .. } => {
                b.push_str(&format!("    let mut __n_{}: Int = 0;\n", f.name));
            }
            FieldKind::Time => {
                let init = f.default_src.as_deref().unwrap_or(EPOCH);
                b.push_str(&format!("    let mut __f_{}: Time = {};\n", f.name, init));
            }
            FieldKind::List { .. } => {
                b.push_str(&format!("    let mut __h_{} = {} {{ }};\n", f.name, holder_name(&t.name, &f.name)));
            }
        }
        if f.pb_tracks() {
            b.push_str(&format!("    let mut __seen_{}: Bool = false;\n", f.name));
        }
    }
    b.push_str("    let mut __p = 0;\n");
    b.push_str("    while __p < __n {\n");
    b.push_str("        let __te = __api_pb_vend(__b, __p);\n");
    b.push_str(&format!("        if __te < 0 {{ {bad} }}\n"));
    b.push_str("        let __tag = __api_pb_vval(__b, __p, __te);\n");
    b.push_str("        let __no = __tag >> 3;\n");
    b.push_str("        let __wire = __tag & 7;\n");
    b.push_str("        __p = __te;\n");
    for (i, f) in t.fields.iter().enumerate() {
        let kw = if i == 0 { "if" } else { "} else if" };
        b.push_str(&format!("        {kw} __no == {} {{\n", f.pb_no));
        if let FieldKind::List { elem: Elem::Nested(tn), key: Some(k), value, .. } = &f.kind {
            match value {
                Some(v) => b.push_str(&pb_value_map_read(f, tn, k, v, bad)),
                None => b.push_str(&pb_map_read(f, tn, k, bad)),
            }
            continue;
        }
        if let FieldKind::List { elem, .. } = &f.kind {
            b.push_str(&pb_list_read(f, elem, bad));
            if f.pb_tracks() {
                b.push_str(&format!("            __seen_{} = true;\n", f.name));
            }
            continue;
        }
        let (want, what) = match &f.kind {
            FieldKind::Scalar(ScalarTy::Float) => (1, "f64"),
            FieldKind::Scalar(ScalarTy::Str)
            | FieldKind::Scalar(ScalarTy::Decimal(_))
            | FieldKind::Scalar(ScalarTy::U256 | ScalarTy::I256)
            | FieldKind::Nested(_)
            | FieldKind::Raw
            | FieldKind::Enum { unit_only: false, .. } => (2, "len"),
            FieldKind::Scalar(_) | FieldKind::Time | FieldKind::Enum { unit_only: true, .. } => (0, "varint"),
            FieldKind::List { .. } => unreachable!("read above"),
        };
        b.push_str(&format!(
            "            if __wire != {want} {{ fail JsonError {{ kind: \"wrong_type\", field: \"{}\" }}; }}\n",
            f.key
        ));
        match what {
            "f64" => {
                b.push_str(&format!("            if __p + 8 > __n {{ {bad} }}\n"));
                b.push_str(&format!("            __f_{} = std::bytes::read_f64_le(__b, __p) or 0.0;\n", f.name));
                b.push_str("            __p = __p + 8;\n");
            }
            "len" => {
                b.push_str("            let __e = __api_pb_vend(__b, __p);\n");
                b.push_str(&format!("            if __e < 0 {{ {bad} }}\n"));
                b.push_str("            let __l = __api_pb_vval(__b, __p, __e);\n");
                b.push_str(&format!("            if __l < 0 || __e + __l > __n {{ {bad} }}\n"));
                match &f.kind {
                    // a message sent twice is merged: the occurrences are
                    // concatenated (a `oneof`'s last member then wins)
                    FieldKind::Nested(_) | FieldKind::Enum { .. } => {
                        b.push_str(&format!("            __raw_{0} = std::bytes::concat(__raw_{0}, std::bytes::slice(__b, __e, __e + __l));\n", f.name));
                    }
                    _ => {
                        b.push_str("            let __s = std::str::from_bytes(std::bytes::slice(__b, __e, __e + __l));\n");
                        b.push_str(&format!(
                            "            if len(__s) != __l {{ fail JsonError {{ kind: \"wrong_type\", field: \"{}\" }}; }}\n",
                            f.key
                        ));
                        if let FieldKind::Raw = f.kind {
                            // a JSON value's text, held to a `Value`'s rules
                            b.push_str(&json_value_read("__s", &format!("__f_{}", f.name), &f.key, "            "));
                        } else if let FieldKind::Scalar(ScalarTy::Decimal(_)) = f.kind {
                            // A Decimal is its digits (proto3 has no decimal).
                            b.push_str(&format!(
                                "            __f_{} = std::str::parse_decimal(__s) or fail JsonError {{ kind: \"wrong_type\", field: \"{}\" }};\n",
                                f.name, f.key
                            ));
                        } else if let FieldKind::Scalar(w @ (ScalarTy::U256 | ScalarTy::I256)) = f.kind {
                            // GH #1934: a 256-bit integer is its text, decimal
                            // or hex (proto3 has no 256-bit integer).
                            let ns = w.wide_ns().expect("a 256-bit integer");
                            b.push_str(&format!(
                                "            if !std::{ns}::__parses(__s) {{ fail JsonError {{ kind: \"wrong_type\", field: \"{}\" }}; }}\n            __f_{} = std::{ns}::__parse(__s);\n",
                                f.key, f.name
                            ));
                        } else {
                            b.push_str(&format!("            __f_{} = __s;\n", f.name));
                        }
                    }
                }
                b.push_str("            __p = __e + __l;\n");
            }
            _ => {
                b.push_str("            let __e = __api_pb_vend(__b, __p);\n");
                b.push_str(&format!("            if __e < 0 {{ {bad} }}\n"));
                let value = "__api_pb_vval(__b, __p, __e)";
                if matches!(f.kind, FieldKind::Scalar(ScalarTy::Bool)) {
                    b.push_str(&format!("            __f_{} = {value} != 0;\n", f.name));
                } else if matches!(f.kind, FieldKind::Time) {
                    b.push_str(&format!("            __f_{} = std::time::from_nanos({value});\n", f.name));
                } else if matches!(f.kind, FieldKind::Scalar(ScalarTy::U64)) {
                    // GH #2121: a `uint64` varint is its 64 bits
                    b.push_str(&format!("            __f_{} = std::u64::from_bits({value});\n", f.name));
                } else if matches!(f.kind, FieldKind::Enum { .. }) {
                    b.push_str(&format!("            __n_{} = {value};\n", f.name));
                } else {
                    b.push_str(&format!("            __f_{} = {value};\n", f.name));
                }
                b.push_str("            __p = __e;\n");
            }
        }
        if f.pb_tracks() {
            b.push_str(&format!("            __seen_{} = true;\n", f.name));
        }
    }
    let kw = if t.fields.is_empty() { "" } else { "} else " };
    b.push_str(&format!("        {kw}{{\n"));
    b.push_str("            let __e = __api_pb_skip(__b, __p, __wire);\n");
    b.push_str(&format!("            if __e < 0 {{ {bad} }}\n"));
    b.push_str("            __p = __e;\n");
    b.push_str("        }\n");
    b.push_str("    }\n");
    for f in &t.fields {
        if f.needs_seen() {
            b.push_str(&format!(
                "    if !__seen_{} {{ fail JsonError {{ kind: \"missing_field\", field: \"{}\" }}; }}\n",
                f.name, f.key
            ));
        }
    }
    for f in &t.fields {
        // a field with a declared default the codec builds: the default
        // when the message did not carry it
        if f.default_expr.is_some() {
            let decoded = match &f.kind {
                FieldKind::Nested(tn) => Some(format!("__api_pb_decode_{tn}(__raw_{}) or raise", f.name)),
                FieldKind::Enum { name, unit_only: true } => {
                    Some(format!("__api_pb_enum_{name}(__n_{}, \"{}\") or raise", f.name, f.key))
                }
                FieldKind::Enum { name, unit_only: false } => {
                    Some(format!("__api_pb_decode_{name}(__raw_{}, \"{}\") or raise", f.name, f.key))
                }
                _ => None,
            };
            if let Some(decoded) = decoded {
                b.push_str(&format!(
                    "    let __p_{n} = if __seen_{n} {{ {decoded} }} else {{ {} }};\n",
                    default_marker(&t.name, &f.name),
                    n = f.name
                ));
                continue;
            }
        }
        if let FieldKind::Nested(tn) = &f.kind {
            // an optional record its message does not carry is its type's zero
            if matches!(f.presence, Presence::Tracked(_)) {
                b.push_str(&format!("    let __p_{n} = __api_pb_optional_{tn}(__raw_{n}) or raise;\n", n = f.name));
                continue;
            }
            b.push_str(&format!("    let __p_{} = __api_pb_decode_{}(__raw_{}) or raise;\n", f.name, tn, f.name));
        }
        match &f.kind {
            FieldKind::Enum { name, unit_only: true } => {
                b.push_str(&format!("    let __p_{} = __api_pb_enum_{name}(__n_{}, \"{}\") or raise;\n", f.name, f.name, f.key));
            }
            FieldKind::Enum { name, unit_only: false } if matches!(f.presence, Presence::Tracked(_)) => {
                b.push_str(&format!("    let __p_{} = __api_pb_optional_{name}(__raw_{}, \"{}\") or raise;\n", f.name, f.name, f.key));
            }
            FieldKind::Enum { name, unit_only: false } => {
                b.push_str(&format!("    let __p_{} = __api_pb_decode_{name}(__raw_{}, \"{}\") or raise;\n", f.name, f.name, f.key));
            }
            _ => {}
        }
    }
    b.push_str(&construct_src(t, false));
    b.push_str("}\n");
    b
}

/// The wire type of a list element as proto3 writes one: 0 a varint, 1 a
/// `double`, 2 length-delimited.
fn pb_elem_wire(elem: &Elem) -> u32 {
    match elem {
        Elem::Scalar(ScalarTy::Float, _) => 1,
        // a Decimal is its digits in a string, as a field's is
        Elem::Scalar(ScalarTy::Str, _)
        | Elem::Scalar(ScalarTy::Decimal(_), _)
        | Elem::Scalar(ScalarTy::U256 | ScalarTy::I256, _)
        | Elem::Nested(_)
        | Elem::Raw
        | Elem::Enum { unit_only: false, .. } => 2,
        Elem::Scalar(_, _) | Elem::Time | Elem::Enum { unit_only: true, .. } => 0,
    }
}

/// The statements that read one element of wire type `pb_elem_wire(elem)`
/// at `__p` (no further than `end`), bind it as `__ev` and step `__p` past it.
fn pb_elem_read(elem: &Elem, key: &str, end: &str, bad: &str, ind: &str) -> String {
    let wrong = format!("fail JsonError {{ kind: \"wrong_type\", field: \"{key}\" }}");
    let mut b = String::new();
    match elem {
        Elem::Scalar(ScalarTy::Float, _) => {
            b.push_str(&format!("{ind}if __p + 8 > {end} {{ {bad} }}\n"));
            b.push_str(&format!("{ind}let __ev = std::bytes::read_f64_le(__b, __p) or 0.0;\n"));
            b.push_str(&format!("{ind}__p = __p + 8;\n"));
        }
        Elem::Scalar(ScalarTy::Str, _)
        | Elem::Scalar(ScalarTy::Decimal(_), _)
        | Elem::Scalar(ScalarTy::U256 | ScalarTy::I256, _)
        | Elem::Nested(_)
        | Elem::Raw
        | Elem::Enum { unit_only: false, .. } => {
            b.push_str(&format!("{ind}let __ee = __api_pb_vend(__b, __p);\n"));
            b.push_str(&format!("{ind}if __ee < 0 {{ {bad} }}\n"));
            b.push_str(&format!("{ind}let __el = __api_pb_vval(__b, __p, __ee);\n"));
            b.push_str(&format!("{ind}if __el < 0 || __ee + __el > {end} {{ {bad} }}\n"));
            match elem {
                Elem::Nested(tn) => {
                    b.push_str(&format!(
                        "{ind}let __ev = __api_pb_decode_{tn}(std::bytes::slice(__b, __ee, __ee + __el)) or raise;\n"
                    ));
                }
                Elem::Enum { name, .. } => {
                    b.push_str(&format!(
                        "{ind}let __ev = __api_pb_decode_{name}(std::bytes::slice(__b, __ee, __ee + __el), \"{key}\") or raise;\n"
                    ));
                }
                // a JSON value's text, held to a `Value`'s rules
                Elem::Raw => {
                    b.push_str(&format!(
                        "{ind}let __et = std::str::from_bytes(std::bytes::slice(__b, __ee, __ee + __el));\n"
                    ));
                    b.push_str(&format!("{ind}if len(__et) != __el {{ {wrong}; }}\n"));
                    b.push_str(&format!("{ind}let mut __ev = {JSON_VALUE_NULL};\n"));
                    b.push_str(&json_value_read("__et", "__ev", key, ind));
                }
                Elem::Scalar(d @ ScalarTy::Decimal(_), _) => {
                    b.push_str(&format!(
                        "{ind}let __ed = std::str::from_bytes(std::bytes::slice(__b, __ee, __ee + __el));\n"
                    ));
                    b.push_str(&format!("{ind}if len(__ed) != __el {{ {wrong}; }}\n"));
                    b.push_str(&format!("{ind}let __ev: {} = std::str::parse_decimal(__ed) or {wrong};\n", d.type_name()));
                }
                Elem::Scalar(w @ (ScalarTy::U256 | ScalarTy::I256), _) => {
                    let ns = w.wide_ns().expect("a 256-bit integer");
                    b.push_str(&format!(
                        "{ind}let __ed = std::str::from_bytes(std::bytes::slice(__b, __ee, __ee + __el));\n"
                    ));
                    b.push_str(&format!("{ind}if len(__ed) != __el || !std::{ns}::__parses(__ed) {{ {wrong}; }}\n"));
                    b.push_str(&format!("{ind}let __ev: {} = std::{ns}::__parse(__ed);\n", w.type_name()));
                }
                _ => {
                    b.push_str(&format!(
                        "{ind}let __ev = std::str::from_bytes(std::bytes::slice(__b, __ee, __ee + __el));\n"
                    ));
                    b.push_str(&format!("{ind}if len(__ev) != __el {{ {wrong}; }}\n"));
                }
            }
            b.push_str(&format!("{ind}__p = __ee + __el;\n"));
        }
        Elem::Time => {
            b.push_str(&format!("{ind}let __ee = __api_pb_vend(__b, __p);\n"));
            b.push_str(&format!("{ind}if __ee < 0 || __ee > {end} {{ {bad} }}\n"));
            b.push_str(&format!("{ind}let __ev = std::time::from_nanos(__api_pb_vval(__b, __p, __ee));\n"));
            b.push_str(&format!("{ind}__p = __ee;\n"));
        }
        Elem::Scalar(s, conv) => {
            b.push_str(&format!("{ind}let __ee = __api_pb_vend(__b, __p);\n"));
            b.push_str(&format!("{ind}if __ee < 0 || __ee > {end} {{ {bad} }}\n"));
            b.push_str(&format!("{ind}let __ei = __api_pb_vval(__b, __p, __ee);\n"));
            b.push_str(&format!("{ind}__p = __ee;\n"));
            match (s, conv) {
                (ScalarTy::Bool, _) => b.push_str(&format!("{ind}let __ev = __ei != 0;\n")),
                (ScalarTy::U64, None) => b.push_str(&format!("{ind}let __ev = std::u64::from_bits(__ei);\n")),
                // GH #2131: a scalar counting a `U64`, through its conversion
                (ScalarTy::U64, Some(c)) => b.push_str(&format!(
                    "{ind}let __ev = {};\n",
                    c.from_int("std::u64::from_bits(__ei)", key)
                )),
                (_, Some(c)) => b.push_str(&format!("{ind}let __ev = {};\n", c.from_int("__ei", key))),
                (_, None) => b.push_str(&format!("{ind}let __ev = __ei;\n")),
            }
        }
        // a payload-free enum is its number
        Elem::Enum { name, unit_only: true } => {
            b.push_str(&format!("{ind}let __ee = __api_pb_vend(__b, __p);\n"));
            b.push_str(&format!("{ind}if __ee < 0 || __ee > {end} {{ {bad} }}\n"));
            b.push_str(&format!("{ind}let __ev = __api_pb_enum_{name}(__api_pb_vval(__b, __p, __ee), \"{key}\") or raise;\n"));
            b.push_str(&format!("{ind}__p = __ee;\n"));
        }
    }
    b
}

/// The statements that read one occurrence of a `repeated` field: one
/// element of its own wire type, or, for a numeric element, a packed run
/// (a length-delimited field of elements, which proto3 writes by default and
/// a parser must accept either way); each pushed into the holder, more than it
/// holds `too_long`.
fn pb_list_read(f: &JsonField, elem: &Elem, bad: &str) -> String {
    let ind = "            ";
    let wire = pb_elem_wire(elem);
    let push = format!(
        "__h_{}.b.push({}) or fail JsonError {{ kind: \"too_long\", field: \"{}\" }};",
        f.name,
        held(elem, "__ev"),
        f.key
    );
    let mut b = format!("{ind}if __wire == {wire} {{\n");
    b.push_str(&pb_elem_read(elem, &f.key, "__n", bad, &format!("{ind}    ")));
    b.push_str(&format!("{ind}    {push}\n"));
    if wire != 2 {
        b.push_str(&format!("{ind}}} else if __wire == 2 {{\n"));
        b.push_str(&format!("{ind}    let __pe0 = __api_pb_vend(__b, __p);\n"));
        b.push_str(&format!("{ind}    if __pe0 < 0 {{ {bad} }}\n"));
        b.push_str(&format!("{ind}    let __pl = __api_pb_vval(__b, __p, __pe0);\n"));
        b.push_str(&format!("{ind}    if __pl < 0 || __pe0 + __pl > __n {{ {bad} }}\n"));
        b.push_str(&format!("{ind}    let __pe = __pe0 + __pl;\n"));
        b.push_str(&format!("{ind}    __p = __pe0;\n"));
        b.push_str(&format!("{ind}    while __p < __pe {{\n"));
        b.push_str(&pb_elem_read(elem, &f.key, "__pe", bad, &format!("{ind}        ")));
        b.push_str(&format!("{ind}        {push}\n"));
        b.push_str(&format!("{ind}    }}\n"));
    }
    b.push_str(&format!(
        "{ind}}} else {{ fail JsonError {{ kind: \"wrong_type\", field: \"{}\" }}; }}\n",
        f.key
    ));
    b
}

/// `__api_pb_encode_<T>`: every field is written, in number order, whether
/// or not it equals its default (the `.proto` marks every scalar `optional`,
/// so a zero is a value).
fn generate_pb_emit_src(t: &JsonType) -> String {
    let mut b = String::new();
    b.push_str(&format!("fn __api_pb_encode_{}(__v: {}) -> Bytes {{\n", t.name, t.name));
    b.push_str("    let mut __o = std::bytes::from_string(\"\");\n");
    for f in &t.fields {
        let v = format!("__v.{}", f.name);
        let put = match &f.kind {
            FieldKind::Scalar(ScalarTy::Str) => format!("__api_pb_put_str({}, {v})", f.pb_no),
            FieldKind::Scalar(ScalarTy::Float) => format!("__api_pb_put_f64({}, {v})", f.pb_no),
            FieldKind::Scalar(ScalarTy::Bool) => format!("__api_pb_put_bool({}, {v})", f.pb_no),
            FieldKind::Scalar(ScalarTy::Decimal(_)) => format!("__api_pb_put_str({}, to_string({v}))", f.pb_no),
            FieldKind::Scalar(w @ (ScalarTy::U256 | ScalarTy::I256)) => {
                format!("__api_pb_put_str({}, {})", f.pb_no, wide_pb_text(*w, &v, f.hex))
            }
            // GH #2121: a `uint64` varint of its 64 bits
            FieldKind::Scalar(ScalarTy::U64) => match &f.conv {
                Some(c) => format!("__api_pb_put_int({}, std::u64::to_bits({}))", f.pb_no, c.to_int(&v)),
                None => format!("__api_pb_put_int({}, std::u64::to_bits({v}))", f.pb_no),
            },
            FieldKind::Scalar(ScalarTy::Int) => match &f.conv {
                Some(c) => format!("__api_pb_put_int({}, {})", f.pb_no, c.to_int(&v)),
                None => format!("__api_pb_put_int({}, {v})", f.pb_no),
            },
            FieldKind::Nested(tn) => format!("__api_pb_put_msg({}, __api_pb_encode_{tn}({v}))", f.pb_no),
            // a JSON value: its text, a `string`
            FieldKind::Raw => format!("__api_pb_put_str({}, {})", f.pb_no, json_value_text(&v)),
            FieldKind::Enum { name, unit_only: true } => format!("__api_pb_put_int({}, __api_pb_enum_no_{name}({v}))", f.pb_no),
            FieldKind::Enum { name, unit_only: false } => {
                format!("__api_pb_put_msg({}, __api_pb_encode_{name}({v}))", f.pb_no)
            }
            FieldKind::Time => format!("__api_pb_put_int({}, std::time::nanos({v}))", f.pb_no),
            // a wire map: `map<string, T>`, each entry an occurrence of a
            // message of its key (1) and the whole record (2)
            FieldKind::List { elem: Elem::Nested(tn), key: Some(k), value: Some(mv), .. } => {
                // a map of values: each entry its entry record, the key (1)
                // and the value (2)
                let rec = map_entry_record(tn, k);
                b.push_str(&format!("    for __x in {v} {{\n"));
                b.push_str(&format!(
                    "        __o = std::bytes::concat(__o, __api_pb_put_msg({}, __api_pb_encode_{rec}({rec} {{ key: __x.{k}, value: __x.{} }})));\n",
                    f.pb_no, mv.field
                ));
                b.push_str("    }\n");
                continue;
            }
            FieldKind::List { elem: Elem::Nested(tn), key: Some(k), .. } => {
                b.push_str(&format!("    for __x in {v} {{\n"));
                b.push_str(&format!(
                    "        __o = std::bytes::concat(__o, __api_pb_put_msg({}, std::bytes::concat(__api_pb_put_str(1, __x.{k}), __api_pb_put_msg(2, __api_pb_encode_{tn}(__x)))));\n",
                    f.pb_no
                ));
                b.push_str("    }\n");
                continue;
            }
            FieldKind::List { elem, elem_ty, .. } => {
                // each element its own field occurrence, which a proto3
                // parser reads as it reads the packed form
                b.push_str(&format!("    for __x in {v} {{\n"));
                b.push_str(&elem_bind(elem, elem_ty, "        "));
                b.push_str(&format!("        __o = std::bytes::concat(__o, {});\n", pb_elem_put(elem, f.pb_no, "__xe")));
                b.push_str("    }\n");
                continue;
            }
        };
        b.push_str(&format!("    __o = std::bytes::concat(__o, {put});\n"));
    }
    b.push_str("    return __o;\n}\n");
    b
}

/// GH #1934: a 256-bit integer as protobuf carries it, a `string` of its
/// decimal digits (its `0x` hex under `json:",hex"`).
fn wide_pb_text(w: ScalarTy, v: &str, hex: bool) -> String {
    let ns = w.wide_ns().expect("a 256-bit integer");
    if hex {
        format!("std::{ns}::to_hex({v})")
    } else {
        format!("to_string({v})")
    }
}

/// The field occurrence `no` that writes the list element `v`.
fn pb_elem_put(elem: &Elem, no: u32, v: &str) -> String {
    match elem {
        Elem::Scalar(ScalarTy::Str, _) => format!("__api_pb_put_str({no}, {v})"),
        Elem::Scalar(ScalarTy::Float, _) => format!("__api_pb_put_f64({no}, {v})"),
        Elem::Scalar(ScalarTy::Bool, _) => format!("__api_pb_put_bool({no}, {v})"),
        Elem::Scalar(ScalarTy::Int, Some(c)) => format!("__api_pb_put_int({no}, {})", c.to_int(v)),
        Elem::Scalar(ScalarTy::Int, None) => format!("__api_pb_put_int({no}, {v})"),
        Elem::Scalar(ScalarTy::U64, Some(c)) => format!("__api_pb_put_int({no}, std::u64::to_bits({}))", c.to_int(v)),
        Elem::Scalar(ScalarTy::U64, None) => format!("__api_pb_put_int({no}, std::u64::to_bits({v}))"),
        Elem::Scalar(ScalarTy::Decimal(_), _) => format!("__api_pb_put_str({no}, to_string({v}))"),
        Elem::Scalar(w @ (ScalarTy::U256 | ScalarTy::I256), _) => format!("__api_pb_put_str({no}, {})", wide_pb_text(*w, v, false)),
        Elem::Time => format!("__api_pb_put_int({no}, std::time::nanos({v}))"),
        Elem::Raw => format!("__api_pb_put_str({no}, {})", json_value_text(v)),
        Elem::Nested(tn) => format!("__api_pb_put_msg({no}, __api_pb_encode_{tn}({v}))"),
        Elem::Enum { name, unit_only: true } => format!("__api_pb_put_int({no}, __api_pb_enum_no_{name}({v}))"),
        Elem::Enum { name, unit_only: false } => format!("__api_pb_put_msg({no}, __api_pb_encode_{name}({v}))"),
    }
}

/// Where the next chunk of generated codecs parses: past the end of every
/// declaration of `programs` already in the JSON codecs' parse space
/// ([`JSON_SYNTH_BASE`]), so no two chunks of a bundle, and no chunk and
/// any file, share an offset. A span is the only key several tables have
/// for a node (the owned-view pass's copies, the allocation survey's
/// lookup of them), so two nodes at one offset are one node to them.
pub(crate) fn next_synth_base<'p>(programs: impl IntoIterator<Item = &'p Program>) -> u32 {
    programs
        .into_iter()
        .flat_map(|p| p.items.iter())
        .map(|d| d.span())
        .filter(|s| is_json_synth_pos(s.start.0))
        .map(|s| s.end.0 + 1)
        .max()
        .unwrap_or(JSON_SYNTH_BASE)
}

/// Synthesize `__json_parse_<T>` / `__json_to_json_<T>` / `JsonError`,
/// inject them, then rewrite every `T::from_json(s)` and `T::to_json(o)`
/// call to the generated function.
///
/// One program alone; a bundle's programs go through
/// [`generate_json_parsers_in`], which keeps their chunks apart.
pub fn generate_json_parsers(program: &mut Program) {
    let base = next_synth_base([&*program]);
    generate_json_parsers_at(program, base);
}

/// [`generate_json_parsers`] over every program of a bundle, each
/// program's chunk past every chunk generated before it. Then a call
/// through an import, `alias::T::from_json(s)` or `alias::T::to_json(v)`,
/// names the library's declaration the way a construction through an
/// import does: `renames` is the build's cross-seed table (`alias::T` →
/// merged), and a path it maps to a record whose codec a program wrote
/// is rewritten to that codec. A path the table does not know, or whose
/// record has no codec, is left as written, for the checker to refuse
/// (`json_codec_laws`).
pub fn generate_json_parsers_in(programs: &mut [&mut Program], renames: &[(Vec<String>, String)]) {
    let mut carried: HashSet<String> = HashSet::new();
    for i in 0..programs.len() {
        let base = next_synth_base(programs.iter().map(|p| &**p));
        carried.extend(generate_json_parsers_at(programs[i], base));
    }
    if renames.is_empty() || carried.is_empty() {
        return;
    }
    for p in programs.iter_mut() {
        rewrite_items(&mut p.items, &mut |e: &mut Expr| {
            let Expr::Call { callee, args, span, .. } = e else { return };
            if args.len() != 1 {
                return;
            }
            let Expr::Path(qn) = callee.as_ref() else { return };
            let n = qn.segments.len();
            if n < 3 {
                return;
            }
            let prefix = match qn.segments[n - 1].name.as_str() {
                "from_json" => TIER2.decode,
                "to_json" => TIER2.encode,
                _ => return,
            };
            let head: Vec<&str> = qn.segments[..n - 1].iter().map(|s| s.name.as_str()).collect();
            let Some((_, merged)) = renames.iter().find(|(k, _)| k.iter().map(String::as_str).eq(head.iter().copied())) else {
                return;
            };
            if !carried.contains(merged) {
                return;
            }
            *callee = Box::new(Expr::Ident(Ident::new(format!("{prefix}{merged}"), *span)));
        });
    }
}

/// The program's codecs, generated; the tagged records they are for.
fn generate_json_parsers_at(program: &mut Program, base: u32) -> HashSet<String> {
    let Tier2 { types, enums, tagged } = collect_tier2(program);
    if types.is_empty() {
        return tagged;
    }
    let rows = rows_of(&types);

    let mut existing_fns: HashSet<String> = HashSet::new();
    walk_fns(&program.items, &mut |name| {
        existing_fns.insert(name.to_string());
    });
    let mut declared_types: HashSet<String> = HashSet::new();
    walk_types(&program.items, &mut |name| {
        declared_types.insert(name.to_string());
    });
    let have_jsonerror = items_declare_type(&program.items, "JsonError");

    let mut src = String::new();
    if !have_jsonerror {
        src.push_str("type JsonError { kind: String; field: String; }\n");
    }
    for t in &types {
        // the holders of the record's lists, which the api codecs share
        for f in &t.fields {
            if matches!(f.kind, FieldKind::List { .. }) && declared_types.insert(holder_name(&t.name, &f.name)) {
                src.push_str(&holder_src(t, &f.name));
            }
        }
        if !existing_fns.contains(&format!("{}{}", TIER2.decode, t.name)) {
            src.push_str(&generate_parser_src(t, &rows));
        }
        if !existing_fns.contains(&format!("{}{}", TIER2.encode, t.name)) {
            src.push_str(&generate_emit_src(t));
        }
    }
    for e in &enums {
        if !existing_fns.contains(&format!("{}{}", TIER2.decode, e.name)) {
            src.push_str(&generate_enum_json_src(e, TIER2, &rows));
        }
    }
    // GH #1944: a wire map's value codecs, `__json_parse_<T>__by_<key>` and
    // `__json_to_json_<T>__by_<key>`, as the api codec has its own. Without
    // them a `json:`-tagged or `@positional` record with an `indexed_by`
    // field had codecs that called helpers nothing declared, refused with
    // their generated names and no location.
    for (tn, k) in wire_map_keys(&types) {
        let Some(t) = types.iter().find(|t| t.name == tn) else { continue };
        let value = lifted_value_type(t, &k);
        if existing_fns.insert(format!("{}{tn}__by_{k}", TIER2.decode)) {
            src.push_str(&generate_parser_src_mode(&value, TIER2.decode, false, &rows));
            src.push_str(&generate_emit_src_mode(&value, TIER2.encode));
        }
    }
    if !src.trim().is_empty() {
        match parse_source_at(&src, base) {
            Ok(generated) => {
                let mut items = mark_synthetic(generated.items);
                splice_defaults(&mut items, &types);
                write_holder_ops(&mut items);
                program.items.extend(items)
            }
            // The generator emits well-formed source; a parse failure is a
            // generator bug, not user error. Say so on stderr and leave the
            // program unchanged so the (un-rewritten) call surfaces a normal
            // diagnostic.
            Err(ds) => {
                eprintln!(
                    "json_gen: generated parser did not parse: {}",
                    ds.iter().map(|d| d.message.clone()).collect::<Vec<_>>().join("; ")
                );
                return HashSet::new();
            }
        }
    }

    rewrite_tier2_calls(&mut program.items, &tagged);
    tagged
}

/// `T::from_json(s)` / `T::to_json(o)` with `T` one of `names` ->
/// `__json_parse_T(s)` / `__json_to_json_T(o)`. A call of any other type,
/// or of another arity, is left as written, for the checker to refuse
/// (`json_codec_laws`).
fn rewrite_tier2_calls(items: &mut [TopDecl], names: &HashSet<String>) {
    rewrite_items(items, &mut |e: &mut Expr| {
        let Expr::Call { callee, args, span, .. } = e else { return };
        if args.len() != 1 {
            return;
        }
        let Expr::Path(qn) = callee.as_ref() else { return };
        if qn.segments.len() != 2 || !names.contains(&qn.segments[0].name) {
            return;
        }
        let prefix = match qn.segments[1].name.as_str() {
            "from_json" => TIER2.decode,
            "to_json" => TIER2.encode,
            _ => return,
        };
        let fname = format!("{}{}", prefix, qn.segments[0].name);
        *callee = Box::new(Expr::Ident(Ident::new(fname, *span)));
    });
}

/// Mark the generated `JsonError` as synthesized. The generated fns
/// carry their marker in their names (`__json_parse_`, `__json_to_json_`,
/// `__api_decode_`, `__api_encode_`); `JsonError` is a name a program
/// may declare itself, so it carries a flag instead.
fn mark_synthetic(mut items: Vec<TopDecl>) -> Vec<TopDecl> {
    for item in &mut items {
        if let TopDecl::Type(t) = item {
            t.synthetic = true;
        }
    }
    items
}

// ---- `T::from_json(s)` -> `__json_parse_T(s)` rewrite (full expr walk) ----

/// Every expression a program evaluates: the bodies, and the initializers
/// (a `params` field's, a parameter's default, a struct field's default, a
/// `const`'s), where a call is as much a call as in a body.
/// Visit every call (after its callee and arguments) and every value-
/// position path in `items`' bodies, defaults and initializers, a
/// closure's assertion and a match arm's guard included.
pub fn rewrite_items(items: &mut [TopDecl], visit: &mut dyn FnMut(&mut Expr)) {
    fn defaults(ps: &mut [crate::ast::Param], visit: &mut dyn FnMut(&mut Expr)) {
        for p in ps {
            if let Some(d) = &mut p.default {
                rewrite_expr(d, visit);
            }
        }
    }
    fn type_defaults(t: &mut crate::ast::TypeDecl, visit: &mut dyn FnMut(&mut Expr)) {
        if let crate::ast::TypeDeclBody::Struct(fields) = &mut t.body {
            for f in fields {
                if let Some(d) = &mut f.default {
                    rewrite_expr(d, visit);
                }
            }
        }
    }
    for item in items {
        match item {
            TopDecl::Fn(f) => {
                defaults(&mut f.params, visit);
                rewrite_block(&mut f.body, visit);
            }
            TopDecl::Type(t) => type_defaults(t, visit),
            TopDecl::Const(c) => rewrite_expr(&mut c.value, visit),
            TopDecl::Locus(l) => {
                for m in &mut l.members {
                    match m {
                        LocusMember::Lifecycle(lc) => {
                            defaults(&mut lc.params, visit);
                            rewrite_block(&mut lc.body, visit);
                        }
                        LocusMember::Fn(fd) => {
                            defaults(&mut fd.params, visit);
                            rewrite_block(&mut fd.body, visit);
                        }
                        LocusMember::Failure(fd) => {
                            defaults(&mut fd.params, visit);
                            rewrite_block(&mut fd.body, visit);
                        }
                        LocusMember::BirthCheck(bc) => rewrite_expr(&mut bc.cond, visit),
                        LocusMember::Bus(b) => {
                            for m in &mut b.members {
                                if let crate::ast::BusMember::Subscribe {
                                    key_filter: Some(crate::ast::KeyFilter::Specific { expr, .. }),
                                    ..
                                } = m
                                {
                                    rewrite_expr(expr, visit);
                                }
                            }
                        }
                        LocusMember::Closure(cd) => {
                            if let Some(a) = &mut cd.assertion {
                                rewrite_expr(&mut a.left, visit);
                                rewrite_expr(&mut a.right, visit);
                                rewrite_expr(&mut a.tolerance, visit);
                            }
                        }
                        LocusMember::Params(pb) => {
                            for p in &mut pb.params {
                                if let crate::ast::ParamInit::Value(e) = &mut p.init {
                                    rewrite_expr(e, visit);
                                }
                            }
                        }
                        LocusMember::Const(c) => rewrite_expr(&mut c.value, visit),
                        LocusMember::Type(t) => type_defaults(t, visit),
                        _ => {}
                    }
                }
            }
            _ => {}
        }
    }
}

fn rewrite_block(b: &mut Block, visit: &mut dyn FnMut(&mut Expr)) {
    for s in &mut b.stmts {
        rewrite_stmt(s, visit);
    }
    if let Some(t) = &mut b.tail {
        rewrite_expr(t, visit);
    }
}

fn rewrite_stmt(s: &mut Stmt, visit: &mut dyn FnMut(&mut Expr)) {
    match s {
        Stmt::Let { value, .. } | Stmt::LetTuple { value, .. } => rewrite_expr(value, visit),
        Stmt::Assign { target, value, .. } => {
            rewrite_expr(value, visit);
            for seg in &mut target.tail {
                if let crate::ast::LValueSeg::Index(e) = seg {
                    rewrite_expr(e, visit);
                }
            }
        }
        Stmt::If(if_stmt) => rewrite_if(if_stmt, visit),
        Stmt::Match(m) => rewrite_match(m, visit),
        Stmt::For { iter, body, .. } => {
            rewrite_expr(iter, visit);
            rewrite_block(body, visit);
        }
        Stmt::While { cond, body, .. } => {
            rewrite_expr(cond, visit);
            rewrite_block(body, visit);
        }
        Stmt::Return(Some(e), _) => rewrite_expr(e, visit),
        Stmt::Fail { value, .. } => rewrite_expr(value, visit),
        Stmt::Send { subject, value, .. } => {
            rewrite_expr(subject, visit);
            rewrite_expr(value, visit);
        }
        Stmt::Block(b) => rewrite_block(b, visit),
        Stmt::Recovery { args, .. } => {
            for a in args {
                rewrite_expr(a, visit);
            }
        }
        Stmt::Violate { payload, .. } => {
            if let Some(p) = payload {
                rewrite_expr(p, visit);
            }
        }
        Stmt::ShmWrite { max, body, .. } => {
            rewrite_expr(max, visit);
            rewrite_block(body, visit);
        }
        Stmt::Expr(e) => rewrite_expr(e, visit),
        Stmt::Return(None, _)
        | Stmt::Break(_)
        | Stmt::Continue(_)
        | Stmt::Yield(_)
        | Stmt::Terminate(_) => {}
    }
}

fn rewrite_if(if_stmt: &mut IfStmt, visit: &mut dyn FnMut(&mut Expr)) {
    rewrite_expr(&mut if_stmt.cond, visit);
    rewrite_block(&mut if_stmt.then_block, visit);
    if let Some(eb) = &mut if_stmt.else_block {
        match eb.as_mut() {
            ElseBranch::Else(b) => rewrite_block(b, visit),
            ElseBranch::ElseIf(inner) => rewrite_if(inner, visit),
        }
    }
}

fn rewrite_match(m: &mut MatchStmt, visit: &mut dyn FnMut(&mut Expr)) {
    rewrite_expr(&mut m.scrutinee, visit);
    for arm in &mut m.arms {
        if let Some(g) = &mut arm.guard {
            rewrite_expr(g, visit);
        }
        match &mut arm.body {
            MatchArmBody::Block(b) => rewrite_block(b, visit),
            MatchArmBody::Expr(e) => rewrite_expr(e, visit),
        }
    }
}

/// Visits every call, after its callee and arguments, and every path in
/// value position (`E::variants`, RFC #1995 E1); a path in callee position
/// names what is called and is seen through its call.
fn rewrite_expr(e: &mut Expr, visit: &mut dyn FnMut(&mut Expr)) {
    match e {
        Expr::Call { callee, args, .. } => {
            if !matches!(callee.as_ref(), Expr::Path(_)) {
                rewrite_expr(callee, visit);
            }
            for a in args.iter_mut() {
                rewrite_expr(a, visit);
            }
            visit(e);
        }
        Expr::Binary { left, right, .. } => {
            rewrite_expr(left, visit);
            rewrite_expr(right, visit);
        }
        Expr::Unary { operand, .. } => rewrite_expr(operand, visit),
        Expr::Field { receiver, .. } => rewrite_expr(receiver, visit),
        Expr::Index { receiver, index, .. } => {
            rewrite_expr(receiver, visit);
            rewrite_expr(index, visit);
        }
        Expr::Path2 { receiver, .. } => rewrite_expr(receiver, visit),
        Expr::Tuple(es, _) | Expr::Array(es, _) => {
            for x in es {
                rewrite_expr(x, visit);
            }
        }
        Expr::Struct { inits, .. } => {
            for i in inits {
                rewrite_expr(&mut i.value, visit);
            }
        }
        Expr::Block(b) => rewrite_block(b, visit),
        Expr::If(if_stmt) => rewrite_if(if_stmt, visit),
        Expr::Match(m) => rewrite_match(m, visit),
        Expr::Sum(inner, _) | Expr::Prod(inner, _) => rewrite_expr(inner, visit),
        Expr::Approx { left, right, tolerance, .. } => {
            rewrite_expr(left, visit);
            rewrite_expr(right, visit);
            rewrite_expr(tolerance, visit);
        }
        Expr::Range { lo, hi, .. } => {
            rewrite_expr(lo, visit);
            rewrite_expr(hi, visit);
        }
        Expr::ArrayRepeat { val, .. } => rewrite_expr(val, visit),
        Expr::Or { inner, disposition, .. } => {
            rewrite_expr(inner, visit);
            if let OrDisposition::Substitute(s) | OrDisposition::Fail(s, _) = disposition {
                rewrite_expr(s, visit);
            }
        }
        Expr::Path(_) => visit(e),
        Expr::Literal(..) | Expr::Ident(_) | Expr::KwSelf(_) => {}
    }
}


// ---- GH #1530 step 0: the api codec, called by a program ----

/// The types a program asks the api codec of (spec/api.md § Codecs):
/// An imported type's codec call, `alias::T::api_encode(v)`, spelled by the
/// name its declaration was merged under (`__lib_…_T::api_encode(v)`), the
/// way a construction through an import is: `renames` is the build's
/// cross-seed table (`alias::Name` → merged). A path the table does not
/// know is left as written, for the checker to refuse.
pub fn canonicalize_api_codec_paths(programs: &mut [&mut Program], renames: &[(Vec<String>, String)]) {
    if renames.is_empty() {
        return;
    }
    for p in programs.iter_mut() {
        rewrite_items(&mut p.items, &mut |e: &mut Expr| {
            let Expr::Call { callee, args, .. } = e else { return };
            if args.len() != 1 {
                return;
            }
            let Expr::Path(qn) = callee.as_mut() else { return };
            let n = qn.segments.len();
            if n < 3 || !matches!(qn.segments[n - 1].name.as_str(), "api_decode" | "api_encode") {
                return;
            }
            let head: Vec<String> = qn.segments[..n - 1].iter().map(|s| s.name.clone()).collect();
            let Some((_, merged)) = renames.iter().find(|(k, _)| *k == head) else { return };
            let span = qn.segments[n - 2].span;
            let m = qn.segments[n - 1].clone();
            qn.segments = vec![Ident::new(merged.clone(), span), m];
        });
    }
}

/// `T::api_decode(text)` and `T::api_encode(value)`, each type once, with the
/// index of the first program that asks.
pub fn api_codec_targets(programs: &mut [&mut Program]) -> Vec<(usize, String)> {
    let mut out: Vec<(usize, String)> = Vec::new();
    for (i, p) in programs.iter_mut().enumerate() {
        rewrite_items(&mut p.items, &mut |e: &mut Expr| {
            let Expr::Call { callee, args, .. } = e else { return };
            if args.len() != 1 {
                return;
            }
            let Expr::Path(qn) = callee.as_ref() else { return };
            if let [t, m] = qn.segments.as_slice() {
                if matches!(m.name.as_str(), "api_decode" | "api_encode") && !out.iter().any(|(_, n)| *n == t.name) {
                    out.push((i, t.name.clone()));
                }
            }
        });
    }
    out
}

/// Rewrite `T::api_decode(text)` to `__api_decode_T(text)` and
/// `T::api_encode(v)` to `__api_encode_T(v)` for each `T` in `carried`, the
/// codecs `generate_rpc_codecs` wrote; an enum's decoder (one of `enums`)
/// names the field it reads, and a whole value's is `payload`, as a row's
/// is. A call of another type is left as written, for the checker to refuse.
pub fn rewrite_api_codec_calls(programs: &mut [&mut Program], carried: &HashSet<String>, enums: &HashSet<String>) {
    for p in programs.iter_mut() {
        rewrite_items(&mut p.items, &mut |e: &mut Expr| {
            let Expr::Call { callee, args, span, .. } = e else { return };
            if args.len() != 1 {
                return;
            }
            let Expr::Path(qn) = callee.as_ref() else { return };
            let [t, m] = qn.segments.as_slice() else { return };
            if !carried.contains(&t.name) {
                return;
            }
            let prefix = match m.name.as_str() {
                "api_decode" => "__api_decode_",
                "api_encode" => "__api_encode_",
                _ => return,
            };
            let fname = format!("{prefix}{}", t.name);
            if prefix == "__api_decode_" && enums.contains(&t.name) {
                args.push(Expr::Literal(Literal::String("payload".to_string()), *span));
            }
            *callee = Box::new(Expr::Ident(Ident::new(fname, *span)));
        });
    }
}

// ---- GH #1417: codecs for a surface's type set --------------------------

/// GH #1417 (R2a): the codecs of a surface's rows: strict decoders
/// `__api_decode_<T>` and encoders `__api_encode_<T>` for every struct
/// named in `names`, looked up across the bundle's programs, into
/// `programs[main_idx]`, whose fields are scalars or structs of the same
/// set (the surface laws already refused anything else; callers pass the
/// transitive closure). A field whose type is a scalar of the unit
/// dialect (an identity, a range, a quantity) is read and written as its
/// `Int`, and one whose type is a plain alias as what the alias stands for
/// (spec/api.md § Codecs). `builtins` are the builtin records in `names`
/// (`IndexError`, …), each with the primitive fields the contract shape
/// renders: no declaration carries them, so the caller names them.
pub fn generate_rpc_codecs(
    programs: &mut [&mut Program],
    main_idx: usize,
    names: &[String],
    builtins: &[(String, Vec<(String, PrimType)>)],
) {
    generate_codecs(programs, main_idx, names, true, builtins, false);
}

/// GH #1417 (R8b): the protobuf codecs of the same type set, beside the JSON
/// ones: `__api_pb_decode_<T>(Bytes) -> T fallible(JsonError)` and
/// `__api_pb_encode_<T>(T) -> Bytes`, proto3's wire format with the field
/// numbers of the struct's declaration order (spec/api.md § gRPC). The
/// helpers they call are the gRPC transport's source (`api_grpc.hl`), so a
/// program joins these only when it serves over `grpc::Rpc`.
pub fn generate_rpc_pb_codecs(
    programs: &mut [&mut Program],
    main_idx: usize,
    names: &[String],
    builtins: &[(String, Vec<(String, PrimType)>)],
) {
    generate_codecs(programs, main_idx, names, true, builtins, true);
}

/// Every record a bundle declares, by name, with its fields.
fn collect_record_fields(items: &[TopDecl], out: &mut std::collections::BTreeMap<String, Vec<crate::ast::StructField>>) {
    for item in items {
        match item {
            TopDecl::Type(td) => {
                if let TypeDeclBody::Struct(fs) = &td.body {
                    out.insert(td.name.name.clone(), fs.clone());
                }
            }
            _ => {}
        }
    }
}

/// The positional records a bundle declares (`@positional type Row`), each
/// by its name with the name a refusal shows: the author's last segment of
/// an imported one (`lib::Row` is `Row`), else its own.
fn collect_positional(items: &[TopDecl], out: &mut std::collections::BTreeMap<String, String>) {
    for item in items {
        match item {
            TopDecl::Type(td) if td.positional => {
                let shown = td
                    .display
                    .as_deref()
                    .and_then(|d| d.rsplit("::").next())
                    .unwrap_or(&td.name.name)
                    .to_string();
                out.insert(td.name.name.clone(), shown);
            }
            _ => {}
        }
    }
}

/// A positional record as its codec reads it: every declared field one
/// element, in order, so no field is a presence flag (`has_x` is the
/// `Bool` element it is), and each named in a refusal `<Type>.<field>`.
fn make_positional(t: &mut JsonType, shown: &str) {
    t.positional = Some(shown.to_string());
    for f in &mut t.fields {
        f.presence = Presence::No;
        f.key = format!("{shown}.{}", f.name);
    }
}

/// The plain aliases a bundle declares (`type Count = Int;`), by name.
fn collect_aliases(items: &[TopDecl], out: &mut std::collections::BTreeMap<String, TypeExpr>) {
    for item in items {
        match item {
            TopDecl::Type(td) => {
                if let TypeDeclBody::Alias(t) = &td.body {
                    out.insert(td.name.name.clone(), t.clone());
                }
            }
            _ => {}
        }
    }
}

/// What an alias chain ends at: `te` when it names no alias.
fn through_aliases(te: &TypeExpr, aliases: &std::collections::BTreeMap<String, TypeExpr>) -> TypeExpr {
    let mut cur = te.clone();
    for _ in 0..=aliases.len() {
        match named_single(&cur).and_then(|n| aliases.get(n)) {
            Some(next) => cur = next.clone(),
            None => break,
        }
    }
    cur
}

fn generate_codecs(
    programs: &mut [&mut Program],
    main_idx: usize,
    names: &[String],
    units: bool,
    builtins: &[(String, Vec<(String, PrimType)>)],
    protobuf: bool,
) {
    let wanted: HashSet<String> = names.iter().cloned().collect();
    let mut types: Vec<JsonType> = Vec::new();
    let mut have_jsonerror = false;
    let mut existing_fns: HashSet<String> = HashSet::new();
    let mut declared_types: HashSet<String> = HashSet::new();
    let scalars = if units {
        let ro: Vec<&Program> = programs.iter().map(|p| &**p).collect();
        scalar_convs(&ro)
    } else {
        std::collections::BTreeMap::new()
    };
    let mut aliases = std::collections::BTreeMap::new();
    if units {
        for p in programs.iter() {
            collect_aliases(&p.items, &mut aliases);
        }
    }
    let mut enum_kinds = std::collections::BTreeMap::new();
    for p in programs.iter() {
        collect_enum_kinds(&p.items, &mut enum_kinds);
    }
    // each record's fields, for the value a map of values carries
    let mut records = std::collections::BTreeMap::new();
    for p in programs.iter() {
        collect_record_fields(&p.items, &mut records);
    }
    let mut enums: Vec<JsonEnum> = Vec::new();
    for p in programs.iter() {
        collect_api_types(&p.items, &wanted, &scalars, &aliases, &enum_kinds, &records, &mut types);
        collect_api_enums(&p.items, &wanted, &scalars, &aliases, &enum_kinds, &mut enums);
        walk_fns(&p.items, &mut |name| {
            existing_fns.insert(name.to_string());
        });
        if items_declare_type(&p.items, "JsonError") {
            have_jsonerror = true;
        }
        walk_types(&p.items, &mut |name| {
            declared_types.insert(name.to_string());
        });
    }
    for (name, fields) in builtins {
        let jfields: Option<Vec<JsonField>> = fields
            .iter()
            .enumerate()
            .map(|(at, (f, p))| {
                scalar_of(&TypeExpr::Primitive(*p, Span::new(0, 0))).map(|s| JsonField {
                    name: f.clone(),
                    key: f.clone(),
                    kind: FieldKind::Scalar(s),
                    default_src: None,
                    conv: None,
                    pb_no: at as u32 + 1,
                    presence: Presence::No,
                    default_expr: None,
                    quoted: false,
                    hex: false,
                })
            })
            .collect();
        if let (Some(fields), false) = (jfields, types.iter().any(|t| &t.name == name)) {
            types.push(JsonType { name: name.clone(), fields, lifted: None, lifted_flag: None, lifted_clear: None, positional: None });
        }
    }
    let rows = rows_of(&types);
    let mut src = String::new();
    if !have_jsonerror && !protobuf {
        src.push_str("type JsonError { kind: String; field: String; }\n");
    }
    // the zeros an absent optional record holds, made only where a field
    // is optional (every record of the set: a zero is built of its fields'
    // zeros)
    let zeros = types.iter().any(|t| t.fields.iter().any(|f| matches!(f.presence, Presence::Tracked(_))));
    if zeros {
        for t in &types {
            if existing_fns.insert(format!("{ZERO}{}", t.name)) {
                src.push_str(&generate_zero_src(t));
            }
            let reader = if protobuf { format!("__api_pb_optional_{}", t.name) } else { format!("__api_optional_{}", t.name) };
            if existing_fns.insert(reader) {
                src.push_str(&generate_optional_src(t, protobuf));
            }
        }
        for e in &enums {
            let reader = if protobuf { format!("__api_pb_optional_{}", e.name) } else { format!("__api_optional_{}", e.name) };
            if existing_fns.insert(reader) {
                src.push_str(&generate_enum_zero_src(e, protobuf));
            }
        }
    }
    for t in &types {
        // the holders of the record's lists, which both codecs decode into
        for f in &t.fields {
            if matches!(f.kind, FieldKind::List { .. }) && declared_types.insert(holder_name(&t.name, &f.name)) {
                src.push_str(&holder_src(t, &f.name));
            }
        }
        if protobuf {
            if !existing_fns.contains(&format!("__api_pb_decode_{}", t.name)) {
                src.push_str(&generate_pb_parser_src(t));
            }
            if !existing_fns.contains(&format!("__api_pb_encode_{}", t.name)) {
                src.push_str(&generate_pb_emit_src(t));
            }
            continue;
        }
        if !existing_fns.contains(&format!("__api_decode_{}", t.name)) {
            src.push_str(&generate_parser_src_mode(t, "__api_decode_", true, &rows));
        }
        if !existing_fns.contains(&format!("__api_encode_{}", t.name)) {
            src.push_str(&generate_emit_src_mode(t, "__api_encode_"));
        }
    }
    // the enums' codecs, and for protobuf the records a variant of several
    // values crosses as, with theirs
    for e in &enums {
        if protobuf {
            for (decl, rec) in variant_records(e) {
                if declared_types.insert(rec.name.clone()) {
                    src.push_str(&decl);
                }
                if !existing_fns.contains(&format!("__api_pb_decode_{}", rec.name)) {
                    src.push_str(&generate_pb_parser_src(&rec));
                    src.push_str(&generate_pb_emit_src(&rec));
                }
            }
            let probe = if e.unit_only() { format!("__api_pb_enum_{}", e.name) } else { format!("__api_pb_decode_{}", e.name) };
            if !existing_fns.contains(&probe) {
                src.push_str(&generate_enum_pb_src(e));
            }
            continue;
        }
        if !existing_fns.contains(&format!("__api_decode_{}", e.name)) {
            src.push_str(&generate_enum_json_src(e, API, &rows));
        }
    }
    // the wire maps' value codecs: each (record, key) a map is keyed by
    let lifted = wire_map_keys(&types);
    // and the maps of values', which protobuf carries as entry records
    let mut entries: Vec<(String, String, MapValue)> = Vec::new();
    for t in &types {
        for f in &t.fields {
            if let FieldKind::List { elem: Elem::Nested(tn), key: Some(k), value: Some(v), .. } = &f.kind {
                if !entries.iter().any(|(a, b, _)| a == tn && b == k) {
                    entries.push((tn.clone(), k.clone(), v.clone()));
                }
            }
        }
    }
    if protobuf {
        for (tn, k, v) in &entries {
            let rec = map_entry_record(tn, k);
            if declared_types.insert(rec.clone()) {
                src.push_str(&format!("type {rec} {{ key: String; value: {}; }}\n", v.elem_ty));
            }
            if existing_fns.insert(format!("__api_pb_decode_{rec}")) {
                let entry = map_entry_type(&rec, v);
                src.push_str(&generate_pb_parser_src(&entry));
                src.push_str(&generate_pb_emit_src(&entry));
            }
        }
    }
    for (tn, k) in &lifted {
        let Some(t) = types.iter().find(|t| &t.name == tn) else { continue };
        if protobuf {
            if existing_fns.insert(format!("__api_pb_entry_{tn}__by_{k}")) {
                let key_no = t.fields.iter().find(|f| &f.name == k).map_or(1, |f| f.pb_no);
                let flag = t
                    .fields
                    .iter()
                    .find(|f| matches!(&f.presence, Presence::Flag(of) if of == k))
                    .map(|f| f.name.clone());
                let clear = clear_flag(t, k).map(str::to_string);
                src.push_str(&generate_pb_entry_src(tn, k, key_no, flag.as_deref(), clear.as_deref()));
            }
            continue;
        }
        let value = lifted_value_type(t, k);
        if existing_fns.insert(format!("__api_decode_{tn}__by_{k}")) {
            src.push_str(&generate_parser_src_mode(&value, "__api_decode_", true, &rows));
            src.push_str(&generate_emit_src_mode(&value, "__api_encode_"));
        }
    }
    if src.trim().is_empty() {
        return;
    }
    let base = next_synth_base(programs.iter().map(|p| &**p));
    match parse_source_at(&src, base) {
        Ok(generated) => {
            let mut items = mark_synthetic(generated.items);
            splice_defaults(&mut items, &types);
            write_holder_ops(&mut items);
            programs[main_idx].items.extend(items)
        }
        Err(ds) => eprintln!(
            "json_gen: generated api codec did not parse: {}",
            ds.iter().map(|d| d.message.clone()).collect::<Vec<_>>().join("; ")
        ),
    }
}

/// F.66: the codecs' operations on their own lists, written as the calls
/// the snapshot writes for a program's (`crate::bounded_ops`): a holder's
/// `__h….b` and the decoded record's `__r.<field>` are lists by
/// construction, and the codecs are generated into the bundled stdlib too,
/// which no check settles.
fn write_holder_ops(items: &mut [TopDecl]) {
    crate::bounded_ops::rewrite_where(items, &|receiver: &Expr| {
        let Expr::Field { receiver, name, .. } = receiver else { return false };
        match receiver.as_ref() {
            Expr::Ident(root) => (root.name.starts_with("__h") && name.name == "b") || root.name == "__r",
            _ => false,
        }
    });
}

/// Put each field's declared default where the generated codecs call its
/// [`default_marker`]: a copy of the expression the declaration wrote, so
/// an absent field decodes to exactly what the record's own literal would
/// build for it.
fn splice_defaults(items: &mut [TopDecl], types: &[JsonType]) {
    let mut defaults: std::collections::BTreeMap<String, Expr> = std::collections::BTreeMap::new();
    for t in types {
        for f in &t.fields {
            if let Some(d) = &f.default_expr {
                let marker = default_marker(&t.name, &f.name);
                defaults.insert(marker.trim_end_matches("()").to_string(), d.clone());
            }
        }
    }
    if defaults.is_empty() {
        return;
    }
    rewrite_items(items, &mut |e: &mut Expr| {
        let Expr::Call { callee, args, .. } = e else { return };
        if !args.is_empty() {
            return;
        }
        let Expr::Ident(i) = callee.as_ref() else { return };
        if let Some(d) = defaults.get(&i.name) {
            *e = d.clone();
        }
    });
}

// ---- GH #1530 step 0: the codecs of an enum ------------------------------

/// An enum a surface's rows carry: its variants, each with the values it
/// holds (what a list element of their type is, and its spelling).
#[derive(Clone)]
struct JsonEnum {
    name: String,
    variants: Vec<(String, Vec<(Elem, String)>)>,
    /// GH #1951 item 5: the variants a `json:` tag renames, by declared
    /// name: their wire names (spec/api.md § Codecs).
    wires: std::collections::BTreeMap<String, String>,
    /// The catch-all variant (`json:",other"`), and whether it is lossless
    /// (holds the string).
    other: Option<(String, bool)>,
}

impl JsonEnum {
    /// The enum as the codecs read its declaration: `variants` the values of
    /// each variant they carry, and the wire names and catch-all its tags
    /// give.
    fn of(name: &str, vs: &[EnumVariant], variants: Vec<(String, Vec<(Elem, String)>)>) -> JsonEnum {
        let wires = vs
            .iter()
            .filter(|v| json_tag_key(v.tag.as_deref()).is_some())
            .map(|v| (v.name.name.clone(), variant_wire_name(v)))
            .collect();
        let other = enum_other(vs).map(|(v, lossless)| (v.name.name.clone(), lossless));
        JsonEnum { name: name.to_string(), variants, wires, other }
    }

    fn unit_only(&self) -> bool {
        self.variants.iter().all(|(_, v)| v.is_empty())
    }

    /// A variant's name on the JSON wire.
    fn wire<'a>(&'a self, v: &'a str) -> &'a str {
        self.wires.get(v).map_or(v, String::as_str)
    }

    /// Whether `v` is the lossless catch-all, which crosses as the string it
    /// holds rather than as an object keyed by its name.
    fn is_lossless_other(&self, v: &str) -> bool {
        matches!(&self.other, Some((o, true)) if o == v)
    }
}

/// Every enum a bundle declares, by name: whether it is payload-free.
fn collect_enum_kinds(items: &[TopDecl], out: &mut std::collections::BTreeMap<String, bool>) {
    for item in items {
        match item {
            TopDecl::Type(td) => {
                if let TypeDeclBody::Enum(vs) = &td.body {
                    out.insert(td.name.name.clone(), vs.iter().all(|v| v.fields.is_empty()));
                }
            }
            _ => {}
        }
    }
}

/// The enums of the named set (the surface laws already refused a value a
/// codec does not carry: a list, an enum with payloads).
fn collect_api_enums(
    items: &[TopDecl],
    wanted: &HashSet<String>,
    scalars: &std::collections::BTreeMap<String, Conv>,
    aliases: &std::collections::BTreeMap<String, TypeExpr>,
    enums: &std::collections::BTreeMap<String, bool>,
    out: &mut Vec<JsonEnum>,
) {
    for item in items {
        match item {
            TopDecl::Type(td) => {
                let TypeDeclBody::Enum(vs) = &td.body else { continue };
                if !wanted.contains(&td.name.name) || out.iter().any(|e| e.name == td.name.name) {
                    continue;
                }
                let mut variants = Vec::new();
                for v in vs {
                    let values: Option<Vec<(Elem, String)>> =
                        v.fields.iter().map(|t| elem_of(t, scalars, aliases, enums)).collect();
                    let Some(values) = values else { continue };
                    variants.push((v.name.name.clone(), values));
                }
                out.push(JsonEnum::of(&td.name.name, vs, variants));
            }
            _ => {}
        }
    }
}

/// The key expression a value's reader names in a refusal: the field the
/// enum is read for, which its decoder takes as `__k` (spliced into the
/// readers' string literal of the key).
const RUNTIME_KEY: &str = "\" + __k + \"";

/// The names a family of JSON codecs is generated under: a record's or an
/// enum's decoder and encoder, and the readers of an enum's values.
#[derive(Clone, Copy)]
struct Prefixes {
    decode: &'static str,
    encode: &'static str,
    reader: &'static str,
}

/// The api codecs (`__api_decode_<T>`, `__api_encode_<T>`, strict).
const API: Prefixes = Prefixes { decode: "__api_decode_", encode: "__api_encode_", reader: "__api_jv_" };

/// A record's own codecs (`T::from_json` / `T::to_json`, spec/semantics.md
/// § Metadata tags): `__json_parse_<T>`, `__json_to_json_<T>`.
const TIER2: Prefixes = Prefixes { decode: "__json_parse_", encode: "__json_to_json_", reader: "__json_jv_" };

/// The name of the reader of value `i` of variant `v` of `e` from JSON.
fn json_value_reader(p: Prefixes, e: &str, v: &str, i: usize) -> String {
    format!("{}{e}_{v}_{i}", p.reader)
}

/// The record a variant with several values crosses protobuf as.
fn variant_record(e: &str, v: &str) -> String {
    format!("__ApiVariant_{e}_{v}")
}

/// `__api_decode_<E>(text, key)` and `__api_encode_<E>(v)`, the JSON codec
/// (spec/api.md § Codecs): a payload-free variant is its name as a string;
/// a variant with one value `{"<Variant>": <value>}`, with several
/// `{"<Variant>": [<value>, ...]}`, exactly as many; anything else, an
/// unknown variant among it, is `wrong_type` for the field read. A
/// variant's `json:` tag renames it on the wire (GH #1951 item 5), and a
/// catch-all (`json:",other"`) takes every string no payload-free variant
/// names: a lossless one (`Other(String)`) holds the string and writes it
/// back, a lossy one writes its own wire name.
fn generate_enum_json_src(e: &JsonEnum, p: Prefixes, rows: &Rows) -> String {
    let n = &e.name;
    let wrong = "fail JsonError { kind: \"wrong_type\", field: __k };";
    let mut b = String::new();
    // one reader per value: a JSON value span of `__src` read as its type
    // (the lossless catch-all's string is the JSON string itself)
    for (v, values) in e.variants.iter().filter(|(v, _)| !e.is_lossless_other(v)) {
        for (i, (elem, ty)) in values.iter().enumerate() {
            b.push_str(&format!(
                "fn {}(__src: String, __es: Int, __ee0: Int, __k: String) -> {ty} fallible(JsonError) {{\n",
                json_value_reader(p, n, v, i)
            ));
            b.push_str("    let mut __ee = __ee0;\n");
            b.push_str("    while __ee > __es {\n");
            b.push_str("        let __tc = std::str::byte_at_unchecked(__src, __ee - 1);\n");
            b.push_str("        if __tc == 32 || __tc == 9 || __tc == 10 || __tc == 13 { __ee = __ee - 1; } else { break; }\n");
            b.push_str("    }\n");
            b.push_str(&format!("    if __ee <= __es {{ {wrong} }}\n"));
            b.push_str(&json_elem_read(elem, "__src", RUNTIME_KEY, p.decode, "    ", rows, false));
            b.push_str("    return __ev;\n}\n");
        }
    }
    b.push_str(&format!("fn {}{n}(__s: String, __k: String) -> {n} fallible(JsonError) {{\n", p.decode));
    b.push_str("    let __t = std::str::trim(__s);\n");
    b.push_str("    let __tn = len(__t);\n");
    b.push_str(&format!("    if __tn < 2 || !std::json::valid(__t) {{ {wrong} }}\n"));
    b.push_str("    let __c = std::str::byte_at_unchecked(__t, 0);\n");
    b.push_str("    if __c == 34 {\n");
    b.push_str("        let __name = std::json::unescape_string(__t[1..(__tn - 1)]);\n");
    for (v, values) in &e.variants {
        if values.is_empty() {
            b.push_str(&format!("        if __name == \"{}\" {{ return {n}::{v}; }}\n", hale_str(e.wire(v))));
        }
    }
    // GH #1951 item 5: a string no payload-free variant names is the
    // catch-all's: the string itself for a lossless one, and the variant
    // alone for a lossy one
    match &e.other {
        Some((o, true)) => b.push_str(&format!("        return {n}::{o}(__name);\n    }}\n")),
        Some((o, false)) => b.push_str(&format!("        return {n}::{o};\n    }}\n")),
        None => b.push_str(&format!("        {wrong}\n    }}\n")),
    }
    // the variants an object carries: those with values, but the lossless
    // catch-all, which is a string
    let objects = e.variants.iter().any(|(v, values)| !values.is_empty() && !e.is_lossless_other(v));
    if objects {
        b.push_str("    if __c == 123 {\n");
        b.push_str("        let __it = std::json::object_first(__t);\n");
        b.push_str(&format!("        if __it.done {{ {wrong} }}\n"));
        b.push_str(&format!("        if !std::json::object_next(__it, __t).done {{ {wrong} }}\n"));
        b.push_str("        let __vs = __it.val_start;\n");
        b.push_str("        let __ve = __it.val_end;\n");
        for (v, values) in &e.variants {
            if values.is_empty() || e.is_lossless_other(v) {
                continue;
            }
            b.push_str(&format!("        if std::json::obj_key_eq(__it, __t, \"{}\") {{\n", hale_str(e.wire(v))));
            if values.len() == 1 {
                b.push_str(&format!("            let __a0 = {}(__t, __vs, __ve, __k) or raise;\n", json_value_reader(p, n, v, 0)));
                b.push_str(&format!("            return {n}::{v}(__a0);\n"));
            } else {
                b.push_str(&format!("            if std::str::byte_at_unchecked(__t, __vs) != 91 {{ {wrong} }}\n"));
                b.push_str("            let __la = __t[__vs..__ve];\n");
                b.push_str("            let mut __li = std::json::array_first_span(__la);\n");
                let mut args = Vec::new();
                for i in 0..values.len() {
                    b.push_str(&format!("            if __li.done {{ {wrong} }}\n"));
                    b.push_str(&format!(
                        "            let __a{i} = {}(__la, __li.cur_start, __li.cur_end, __k) or raise;\n",
                        json_value_reader(p, n, v, i)
                    ));
                    b.push_str("            __li = std::json::array_next_span(__li, __la);\n");
                    args.push(format!("__a{i}"));
                }
                b.push_str(&format!("            if !__li.done {{ {wrong} }}\n"));
                b.push_str(&format!("            return {n}::{v}({});\n", args.join(", ")));
            }
            b.push_str("        }\n");
        }
        b.push_str(&format!("        {wrong}\n    }}\n"));
    }
    b.push_str(&format!("    {wrong}\n}}\n"));
    // the encoder
    b.push_str(&format!("fn {}{n}(__v: {n}) -> String {{\n    match __v {{\n", p.encode));
    for (v, values) in &e.variants {
        if values.is_empty() {
            b.push_str(&format!("        {n}::{v} -> {{ return \"{}\"; }},\n", json_token_lit(e.wire(v))));
            continue;
        }
        // the lossless catch-all writes the string it holds
        if e.is_lossless_other(v) {
            b.push_str(&format!("        {n}::{v}(__a0) -> {{\n"));
            b.push_str("            let __x0: String = __a0;\n");
            b.push_str(&format!("            return {};\n        }},\n", json_elem_write(&Elem::Scalar(ScalarTy::Str, None), "__x0", p.encode)));
            continue;
        }
        let binds: Vec<String> = (0..values.len()).map(|i| format!("__a{i}")).collect();
        b.push_str(&format!("        {n}::{v}({}) -> {{\n", binds.join(", ")));
        let mut parts = Vec::new();
        for (i, (elem, ty)) in values.iter().enumerate() {
            b.push_str(&format!("            let __x{i}: {ty} = __a{i};\n"));
            parts.push(json_elem_write(elem, &format!("__x{i}"), p.encode));
        }
        let body = if parts.len() == 1 {
            parts[0].clone()
        } else {
            format!("\"[\" + {} + \"]\"", parts.join(" + \",\" + "))
        };
        let key = json_token_lit(e.wire(v));
        b.push_str(&format!("            return \"{{{key}:\" + {body} + \"}}\";\n        }},\n"));
    }
    b.push_str("    }\n}\n");
    b
}

/// An enum's zero and its optional readers (spec/api.md § Codecs): the
/// zero is its first variant with its values' zeros, built only when an
/// optional enum is absent: `__api_zero_<E>()`, `__api_optional_<E>(present,
/// text, key)` and, for an enum with payloads, `__api_pb_optional_<E>(bytes,
/// key)` (a payload-free one reads its number, absent its zero).
fn generate_enum_zero_src(e: &JsonEnum, protobuf: bool) -> String {
    let n = &e.name;
    if protobuf {
        if e.unit_only() {
            return String::new();
        }
        return format!(
            "fn __api_pb_optional_{n}(__raw: Bytes, __k: String) -> {n} fallible(JsonError) {{\n    if len(__raw) > 0 {{ return __api_pb_decode_{n}(__raw, __k) or raise; }}\n    return {ZERO}{n}() or raise;\n}}\n"
        );
    }
    let Some((v, values)) = e.variants.first() else { return String::new() };
    let zero = if values.is_empty() {
        format!("{n}::{v}")
    } else {
        let zs: Vec<String> = values.iter().map(|(elem, _)| elem_zero(elem, "payload")).collect();
        format!("{n}::{v}({})", zs.join(", "))
    };
    format!(
        "fn {ZERO}{n}() -> {n} fallible(JsonError) {{\n    return {zero};\n}}\nfn __api_optional_{n}(__present: Bool, __raw: String, __k: String) -> {n} fallible(JsonError) {{\n    if __present {{ return __api_decode_{n}(__raw, __k) or raise; }}\n    return {ZERO}{n}() or raise;\n}}\n"
    )
}

/// The protobuf codec of an enum. A payload-free enum is its variant's
/// number from 0 in declaration order: `__api_pb_enum_<E>(n, key)` and
/// `__api_pb_enum_no_<E>(v)`, a number no variant has `wrong_type`, or its
/// catch-all when it has one (`json:",other"`; a `json:` rename is the JSON
/// wire's alone, the protobuf one keeps the variants' numbers). An enum
/// with payloads is a message of one `oneof`, its members numbered from 1 in
/// declaration order (a payload-free variant a `bool`, a variant of one value
/// that value's field, one of several the record `__ApiVariant_<E>_<V>` of
/// fields `v0`, `v1`, ...): `__api_pb_encode_<E>(v)` and
/// `__api_pb_decode_<E>(bytes, key)`, the last member a message carries
/// winning, as proto3 merges a `oneof`; a message with none is
/// `missing_field`.
fn generate_enum_pb_src(e: &JsonEnum) -> String {
    let n = &e.name;
    let wrong = "fail JsonError { kind: \"wrong_type\", field: __k };";
    let mut b = String::new();
    if e.unit_only() {
        b.push_str(&format!("fn __api_pb_enum_{n}(__no: Int, __k: String) -> {n} fallible(JsonError) {{\n"));
        for (i, (v, _)) in e.variants.iter().enumerate() {
            b.push_str(&format!("    if __no == {i} {{ return {n}::{v}; }}\n"));
        }
        // GH #1951 item 5: a number no variant has is the lossy catch-all,
        // as an unknown name is on the JSON wire
        match &e.other {
            Some((o, false)) => b.push_str(&format!("    return {n}::{o};\n}}\n")),
            _ => b.push_str(&format!("    {wrong}\n}}\n")),
        }
        b.push_str(&format!("fn __api_pb_enum_no_{n}(__v: {n}) -> Int {{\n    match __v {{\n"));
        for (i, (v, _)) in e.variants.iter().enumerate() {
            b.push_str(&format!("        {n}::{v} -> {{ return {i}; }},\n"));
        }
        b.push_str("    }\n}\n");
        return b;
    }
    // the encoder
    b.push_str(&format!("fn __api_pb_encode_{n}(__v: {n}) -> Bytes {{\n    match __v {{\n"));
    for (i, (v, values)) in e.variants.iter().enumerate() {
        let no = i as u32 + 1;
        match values.len() {
            0 => b.push_str(&format!("        {n}::{v} -> {{ return __api_pb_put_bool({no}, true); }},\n")),
            1 => {
                let (elem, ty) = &values[0];
                b.push_str(&format!("        {n}::{v}(__a0) -> {{\n"));
                b.push_str(&format!("            let __x0: {ty} = __a0;\n"));
                b.push_str(&format!("            return {};\n        }},\n", pb_elem_put(elem, no, "__x0")));
            }
            k => {
                let binds: Vec<String> = (0..k).map(|i| format!("__a{i}")).collect();
                let inits: Vec<String> = (0..k).map(|i| format!("v{i}: __a{i}")).collect();
                let rec = variant_record(n, v);
                b.push_str(&format!("        {n}::{v}({}) -> {{\n", binds.join(", ")));
                b.push_str(&format!(
                    "            return __api_pb_put_msg({no}, __api_pb_encode_{rec}({rec} {{ {} }}));\n        }},\n",
                    inits.join(", ")
                ));
            }
        }
    }
    b.push_str("    }\n}\n");
    // the decoder: find the last member carried, then read it
    let bad = wrong;
    b.push_str(&format!("fn __api_pb_decode_{n}(__b: Bytes, __k: String) -> {n} fallible(JsonError) {{\n"));
    b.push_str("    let __n = len(__b);\n");
    b.push_str("    let mut __p = 0;\n");
    b.push_str("    let mut __which = 0;\n");
    b.push_str("    let mut __wire0 = 0;\n");
    b.push_str("    let mut __ws = 0;\n");
    b.push_str("    let mut __we = 0;\n");
    // the payload of a message-valued member: its occurrences merged (their
    // contents concatenated, which is the merge) while the member repeats
    b.push_str("    let mut __acc = std::bytes::from_string(\"\");\n");
    b.push_str("    while __p < __n {\n");
    b.push_str("        let __te = __api_pb_vend(__b, __p);\n");
    b.push_str(&format!("        if __te < 0 {{ {bad} }}\n"));
    b.push_str("        let __tag = __api_pb_vval(__b, __p, __te);\n");
    b.push_str("        let __no = __tag >> 3;\n");
    b.push_str("        let __wire = __tag & 7;\n");
    b.push_str("        let __e = __api_pb_skip(__b, __te, __wire);\n");
    b.push_str(&format!("        if __e < 0 {{ {bad} }}\n"));
    b.push_str(&format!("        if __no >= 1 && __no <= {} {{\n", e.variants.len()));
    // the members whose value is a message: a record, or several values
    let merged: Vec<String> = e
        .variants
        .iter()
        .enumerate()
        .filter(|(_, (_, values))| values.len() > 1 || matches!(values.as_slice(), [(Elem::Nested(_) | Elem::Enum { unit_only: false, .. }, _)]))
        .map(|(i, _)| format!("__no == {}", i + 1))
        .collect();
    let merged = if merged.is_empty() { "false".to_string() } else { merged.join(" || ") };
    b.push_str("            if __wire == 2 {\n");
    b.push_str("                let __le = __api_pb_vend(__b, __te);\n");
    b.push_str("                let __ll = __api_pb_vval(__b, __te, __le);\n");
    b.push_str(&format!("                if __le < 0 || __ll < 0 || __le + __ll > __e {{ {bad} }}\n"));
    b.push_str("                let __pl = std::bytes::slice(__b, __le, __le + __ll);\n");
    b.push_str(&format!(
        "                if __no == __which && __wire0 == 2 && ({merged}) {{ __acc = std::bytes::concat(__acc, __pl); }} else {{ __acc = __pl; }}\n"
    ));
    b.push_str("            }\n");
    b.push_str("            __which = __no;\n            __wire0 = __wire;\n            __ws = __te;\n            __we = __e;\n        }\n");
    b.push_str("        __p = __e;\n");
    b.push_str("    }\n");
    b.push_str("    if __which == 0 { fail JsonError { kind: \"missing_field\", field: __k }; }\n");
    for (i, (v, values)) in e.variants.iter().enumerate() {
        let no = i + 1;
        b.push_str(&format!("    if __which == {no} {{\n"));
        match values.len() {
            0 => {
                b.push_str(&format!("        if __wire0 != 0 {{ {wrong} }}\n"));
                b.push_str(&format!("        return {n}::{v};\n"));
            }
            1 => {
                let (elem, _) = &values[0];
                b.push_str(&format!("        if __wire0 != {} {{ {wrong} }}\n", pb_elem_wire(elem)));
                // a message value: its merged occurrences
                match elem {
                    Elem::Nested(tn) => {
                        b.push_str(&format!("        return {n}::{v}(__api_pb_decode_{tn}(__acc) or raise);\n"));
                    }
                    Elem::Enum { name, unit_only: false } => {
                        b.push_str(&format!("        return {n}::{v}(__api_pb_decode_{name}(__acc, __k) or raise);\n"));
                    }
                    _ => {
                        b.push_str("        __p = __ws;\n");
                        b.push_str(&pb_elem_read(elem, RUNTIME_KEY, "__we", bad, "        "));
                        b.push_str(&format!("        return {n}::{v}(__ev);\n"));
                    }
                }
            }
            k => {
                let rec = variant_record(n, v);
                b.push_str(&format!("        if __wire0 != 2 {{ {wrong} }}\n"));
                b.push_str(&format!("        let __r = __api_pb_decode_{rec}(__acc) or raise;\n"));
                let args: Vec<String> = (0..k).map(|i| format!("__r.v{i}")).collect();
                b.push_str(&format!("        return {n}::{v}({});\n", args.join(", ")));
            }
        }
        b.push_str("    }\n");
    }
    b.push_str(&format!("    {wrong}\n}}\n"));
    b
}

/// The entry record of a map of values: its key (1) and value (2), plain
/// proto3 fields as a `map<string, V>` entry's are, so an absent one is its
/// proto3 zero, never `missing_field`.
fn map_entry_type(rec: &str, v: &MapValue) -> JsonType {
    let (kind, conv, default_src) = match &v.elem {
        Elem::Scalar(s, c) => (FieldKind::Scalar(*s), c.clone(), Some(wire_zero(*s, c, &None))),
        Elem::Time => (FieldKind::Time, None, Some(EPOCH.to_string())),
        Elem::Raw => (FieldKind::Raw, None, None),
        Elem::Nested(tn) => (FieldKind::Nested(tn.clone()), None, None),
        Elem::Enum { name, unit_only } => {
            (FieldKind::Enum { name: name.clone(), unit_only: *unit_only }, None, unit_only.then(|| "0".to_string()))
        }
    };
    let key = JsonField {
        name: "key".into(),
        key: "key".into(),
        kind: FieldKind::Scalar(ScalarTy::Str),
        default_src: Some("\"\"".into()),
        conv: None,
        pb_no: 1,
        presence: Presence::No,
        default_expr: None,
        quoted: false,
        hex: false,
    };
    let value = JsonField {
        name: "value".into(),
        key: "value".into(),
        kind,
        default_src,
        conv,
        pb_no: 2,
        presence: Presence::No,
        default_expr: None,
        quoted: false,
        hex: false,
    };
    JsonType { name: rec.to_string(), fields: vec![key, value], lifted: None, lifted_flag: None, lifted_clear: None, positional: None }
}

/// The records the variants with several values cross protobuf as, with
/// the codec they carry: `type __ApiVariant_<E>_<V> { v0: T0; ... }`.
fn variant_records(e: &JsonEnum) -> Vec<(String, JsonType)> {
    let mut out = Vec::new();
    for (v, values) in &e.variants {
        if values.len() < 2 {
            continue;
        }
        let rec = variant_record(&e.name, v);
        let decl = format!(
            "type {rec} {{ {} }}\n",
            values.iter().enumerate().map(|(i, (_, ty))| format!("v{i}: {ty};")).collect::<Vec<_>>().join(" ")
        );
        let fields = values
            .iter()
            .enumerate()
            .map(|(i, (elem, _))| {
                // the `.proto` declares these plain proto3 fields (implicit
                // presence: a client leaves a zero out), so an absent one is
                // its proto3 zero, never `missing_field`; a record value is a
                // message, whose presence is explicit
                let (kind, conv, default_src) = match elem {
                    Elem::Scalar(s, c) => (FieldKind::Scalar(*s), c.clone(), Some(wire_zero(*s, c, &None))),
                    Elem::Time => (FieldKind::Time, None, Some(EPOCH.to_string())),
                    Elem::Raw => (FieldKind::Raw, None, None),
                    Elem::Nested(tn) => (FieldKind::Nested(tn.clone()), None, None),
                    Elem::Enum { name, unit_only } => {
                        (FieldKind::Enum { name: name.clone(), unit_only: *unit_only }, None, unit_only.then(|| "0".to_string()))
                    }
                };
                JsonField {
                    name: format!("v{i}"),
                    key: format!("v{i}"),
                    kind,
                    default_src,
                    conv,
                    pb_no: i as u32 + 1,
                    presence: Presence::No,
                    default_expr: None,
                    quoted: false,
                    hex: false,
                }
            })
            .collect();
        out.push((decl, JsonType { name: rec, fields, lifted: None, lifted_flag: None, lifted_clear: None, positional: None }));
    }
    out
}

fn items_declare_type(items: &[TopDecl], name: &str) -> bool {
    items.iter().any(|i| match i {
        TopDecl::Type(t) => t.name.name == name,
        _ => false,
    })
}

fn walk_types(items: &[TopDecl], f: &mut dyn FnMut(&str)) {
    for i in items {
        match i {
            TopDecl::Type(d) => f(&d.name.name),
            _ => {}
        }
    }
}

fn walk_fns(items: &[TopDecl], f: &mut dyn FnMut(&str)) {
    for i in items {
        match i {
            TopDecl::Fn(d) => f(&d.name.name),
            _ => {}
        }
    }
}

/// What a value of `ty` is to the codec, and the type's spelling: a scalar
/// (a unit-dialect scalar with its conversion to the wire's `Int`, a plain
/// alias as what it stands for) or a record; `None` for anything else (a
/// list among them: a list's element is never a list).
fn elem_of(
    ty: &TypeExpr,
    scalars: &std::collections::BTreeMap<String, Conv>,
    aliases: &std::collections::BTreeMap<String, TypeExpr>,
    enums: &std::collections::BTreeMap<String, bool>,
) -> Option<(Elem, String)> {
    let ty = through_aliases(ty, aliases);
    if is_json_value(&ty) {
        Some((Elem::Raw, JSON_VALUE.to_string()))
    } else if let TypeExpr::Primitive(PrimType::Time, _) = ty {
        Some((Elem::Time, "Time".to_string()))
    } else if let TypeExpr::Primitive(PrimType::Duration, _) = ty {
        // the stdlib's `quantity Int in ns`: its count of nanoseconds
        Some((Elem::Scalar(ScalarTy::Int, Some(Conv::Quantity(1, "ns".to_string(), PrimType::Int))), "Duration".to_string()))
    } else if let Some(s) = scalar_of(&ty) {
        Some((Elem::Scalar(s, None), s.type_name().to_string()))
    } else if let TypeExpr::Primitive(p, _) = ty.clone() {
        // GH #2132: a fixed-width integer narrower than 64 bits is a JSON
        // number and a protobuf `int32` / `uint32`, carried as the `Int`
        // it is and narrowed back with its range checked: a value outside
        // it is the wrong type, as a range type's is
        let name = fixed_int_name(p)?;
        Some((Elem::Scalar(ScalarTy::Int, Some(Conv::Range(name.to_string(), 0, PrimType::Int))), name.to_string()))
    } else if let Some((tn, c)) = named_single(&ty).and_then(|tn| scalars.get(tn).map(|c| (tn, c))) {
        // a scalar of the unit dialect: the integer it counts on the wire
        // (GH #2131: a `U64`'s as a `U64` is)
        Some((Elem::Scalar(c.wire(), Some(c.clone())), tn.to_string()))
    } else if let Some((tn, unit_only)) = named_single(&ty).and_then(|tn| enums.get(tn).map(|u| (tn, *u))) {
        Some((Elem::Enum { name: tn.to_string(), unit_only }, tn.to_string()))
    } else {
        named_single(&ty).map(|tn| (Elem::Nested(tn.to_string()), tn.to_string()))
    }
}

/// What field `f` of a record is to the codec, at place `at` among the
/// record's fields (its protobuf number counts from 1): its kind, its
/// literal default (a unit scalar's held as its wire `Int`) or the
/// default the codec builds when the field is absent, and no presence
/// (the record's pairs are marked over its fields). `None` where the
/// codec cannot carry the field: a list of lists, a map whose value it
/// cannot carry, a type it carries no way.
fn field_codec_shape(
    f: &crate::ast::StructField,
    at: usize,
    scalars: &std::collections::BTreeMap<String, Conv>,
    aliases: &std::collections::BTreeMap<String, TypeExpr>,
    enums: &std::collections::BTreeMap<String, bool>,
    records: &std::collections::BTreeMap<String, Vec<crate::ast::StructField>>,
) -> Option<JsonField> {
    let mut conv = None;
    // a field typed by a plain alias is what the alias stands for
    let ty = through_aliases(&f.ty, aliases);
    let kind = if let Some((elem, cap, exact)) = wire_list(&ty) {
        // a list: its elements are what a field of their type is
        let (elem, elem_ty) = elem_of(elem, scalars, aliases, enums)?;
        // `indexed_by <key>`: a wire map of the records,
        // keyed by their `<key>` (spec/api.md § Codecs); a
        // map whose value this codec cannot carry is
        // refused by the check from this codec's own answer
        // (`uncarried_wire_maps`), so it is never dropped
        // from a program that checks
        let key = f.indexed_by.as_ref().map(|k| k.name.clone()).filter(|_| matches!(elem, Elem::Nested(_)));
        // `indexed_by <key> -> <value>`: a map of the
        // records' `<value>`s
        let value = match (&elem, &f.map_value, key.is_some()) {
            (Elem::Nested(tn), Some(v), true) => match map_value(tn, &v.name, records, scalars, aliases, enums) {
                Ok(mut mv) => {
                    // the map supplied the key: present,
                    // and not cleared
                    let k = key.as_deref().unwrap_or_default();
                    let is_bool = |te: &TypeExpr| matches!(through_aliases(te, aliases), TypeExpr::Primitive(PrimType::Bool, _));
                    if let Some(rf) = records.get(tn) {
                        for (of, flag) in presence_pairs(rf, &is_bool) {
                            if of == k {
                                mv.key_inits.push_str(&format!(", {flag}: true"));
                            }
                        }
                        for (of, clear) in presence_clears(rf, &is_bool) {
                            if of == k {
                                mv.key_inits.push_str(&format!(", {clear}: false"));
                            }
                        }
                    }
                    Some(mv)
                }
                Err(_) => return None,
            },
            _ => None,
        };
        FieldKind::List { elem, elem_ty, cap, exact, key, value }
    } else {
        match elem_of(&ty, scalars, aliases, enums)? {
            (Elem::Scalar(s, c), _) => {
                conv = c;
                FieldKind::Scalar(s)
            }
            (Elem::Time, _) => FieldKind::Time,
            (Elem::Raw, _) => FieldKind::Raw,
            (Elem::Nested(tn), _) => FieldKind::Nested(tn),
            (Elem::Enum { name, unit_only }, _) => FieldKind::Enum { name, unit_only },
        }
    };
    // a literal default; a unit scalar's is held as its wire `Int`
    let default_src = match (&kind, &conv) {
        (FieldKind::Scalar(_), None) | (FieldKind::Time, _) => f.default.as_ref().and_then(literal_src),
        (FieldKind::Scalar(_), Some(c)) => f.default.as_ref().and_then(literal_src).map(|d| c.to_int(&d)),
        _ => None,
    };
    // any other default (an enum's, a record's, a scalar's
    // that is no literal) is built when the field is absent,
    // as the description's `required` promises; a list's is
    // not read (a `bounded` absent is empty, a fixed array is
    // always sent: spec/api.md § Codecs)
    let default_expr = match &kind {
        FieldKind::List { .. } => None,
        _ if default_src.is_some() => None,
        _ => f.default.clone(),
    };
    Some(JsonField {
        name: f.name.name.clone(),
        key: tag_json_key(&f.tag).unwrap_or_else(|| f.name.name.clone()),
        kind,
        default_src,
        conv,
        pb_no: at as u32 + 1,
        presence: Presence::No,
        default_expr,
        quoted: tag_quoted(&f.tag),
        hex: tag_hex(&f.tag),
    })
}

/// The presence pairs and triples of `fields` marked over `jfields`
/// (spec/api.md § Codecs): the optional field, its flag and its clear flag.
fn mark_presence(
    fields: &[crate::ast::StructField],
    aliases: &std::collections::BTreeMap<String, TypeExpr>,
    jfields: &mut [JsonField],
) {
    let is_bool = |te: &TypeExpr| matches!(through_aliases(te, aliases), TypeExpr::Primitive(PrimType::Bool, _));
    for (of, flag) in presence_pairs(fields, &is_bool) {
        for jf in jfields.iter_mut() {
            if jf.name == of {
                jf.presence = Presence::Tracked(flag.to_string());
            } else if jf.name == flag {
                jf.presence = Presence::Flag(of.to_string());
            }
        }
    }
    for (of, clear) in presence_clears(fields, &is_bool) {
        for jf in jfields.iter_mut() {
            if jf.name == clear {
                jf.presence = Presence::Cleared(of.to_string());
            }
        }
    }
}

/// Like `collect_json_types`, but for a named set and with every field
/// admitted (the api surface already classified the closure).
fn collect_api_types(
    items: &[TopDecl],
    wanted: &HashSet<String>,
    scalars: &std::collections::BTreeMap<String, Conv>,
    aliases: &std::collections::BTreeMap<String, TypeExpr>,
    enums: &std::collections::BTreeMap<String, bool>,
    records: &std::collections::BTreeMap<String, Vec<crate::ast::StructField>>,
    out: &mut Vec<JsonType>,
) {
    for item in items {
        match item {
            TopDecl::Type(td) => {
                if !wanted.contains(&td.name.name) {
                    continue;
                }
                if out.iter().any(|t| t.name == td.name.name) {
                    continue;
                }
                let TypeDeclBody::Struct(fields) = &td.body else { continue };
                let mut jfields: Vec<JsonField> = fields
                    .iter()
                    .enumerate()
                    .filter_map(|(at, f)| field_codec_shape(f, at, scalars, aliases, enums, records))
                    .collect();
                mark_presence(fields, aliases, &mut jfields);
                let mut t = JsonType { name: td.name.name.clone(), fields: jfields, lifted: None, lifted_flag: None, lifted_clear: None, positional: None };
                if td.positional {
                    let mut shown = std::collections::BTreeMap::new();
                    collect_positional(std::slice::from_ref(item), &mut shown);
                    make_positional(&mut t, shown.get(&td.name.name).map_or(td.name.name.as_str(), String::as_str));
                }
                out.push(t);
            }
            _ => {}
        }
    }
}
